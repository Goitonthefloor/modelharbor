//! Plan, Streaming und Löschen für Bildmodelle.
//!
//! Port von `electron/image-download.js`, Gruppe 1: `hfFiles`,
//! `modelFilePlan`, `isModelInstalled`, `downloadStream`, `downloadModel` und
//! `deleteModelFiles`. Engine-Install (`installEngine`) und Galerie
//! (`galleryList` …) bleiben eigene Slices.
//!
//! Semantik wie im JS-Original:
//!
//! * Die Dateiliste kommt aus `GET {HF}/api/models/{repo}?blobs=true`;
//!   Einträge ohne Pfad oder mit Größe 0 fallen weg.
//! * Der Plan wählt je Komponente über `prefix` (+ `excludePrefix`), `base`
//!   (Dateiname, nur Gewichte) oder `path` (exakter Treffer). Ohne echten
//!   Treffer wird gemeldet, nicht geraten.
//! * Gestreamt wird https-only (fail closed: kein `http`, kein `file`),
//!   Range-Resume über die `.part`-Datei, `416` heißt "war schon vollständig".
//!   Das Zeitlimit ist ein Untätigkeitslimit (`request.setTimeout(90000)` im
//!   JS), keine Gesamtdauer — sonst wäre ein 90-GB-Modell nie lädbar.
//! * Der Renderer ist unvertrauenswürdig: Löschen bleibt per Pfad-Guard
//!   (lexikalisches `path.resolve` + Präfixprüfung) im Modellverzeichnis.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};

use crate::download::{self, hf_resolve_url, part_path, DownloadError, Outcome};
use crate::hf::{self, HfError};
use crate::image_logic::{self, Component};
use crate::integrity::{self, Expected, IntegrityError};
use crate::paths::{self, PathError};

/// Untätigkeitslimit eines Downloads in Byte-Schritten — im JS
/// `timeoutMs = 90000`.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(90);

/// Client für Bild-Downloads: User-Agent wie im Original, 90 s ohne
/// Datenfluss brechen ab. Bewusst nicht `download::client()`: das ist ein
/// Gesamtlimit über die ganze Übertragung.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(download::USER_AGENT)
        .connect_timeout(IDLE_TIMEOUT)
        .read_timeout(IDLE_TIMEOUT)
        // Das JS prüft jede Weiterleitung erneut auf `https:`; eine Kette, die
        // auf `http:` abbiegt, wird hier genauso verworfen.
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().scheme() == "https" {
                attempt.follow()
            } else {
                attempt.error("Weiterleitung auf Nicht-https abgelehnt")
            }
        }))
        .build()
        .expect("HTTP-Client ist mit gueltiger Konfiguration immer baubar")
}

/// Fehler mit i18n-Schlüssel — nie Anzeigetext. `params()` liefert die
/// Platzhalter, die der jeweilige Schlüssel braucht.
#[derive(Debug)]
pub enum ImageDownloadError {
    /// Unbekanntes Modell (der Katalog kennt die ID nicht).
    UnknownModel(String),
    /// Keine Datei der Komponente im Repo gefunden.
    FileMissing { repo: String, file: String },
    /// Übertragung kürzer als die geplante Dateigröße.
    Incomplete {
        file: String,
        got: u64,
        expected: u64,
    },
    /// Pfad-Guard: Ziel läge nicht echt unterhalb des Modellverzeichnisses.
    InvalidPath,
    /// `signal.aborted` — zwischen zwei Dateien abgebrochen.
    Aborted,
    /// Kein https-Ziel (Schema nicht `https`).
    NotHttps,
    /// URL nicht parsebar (`new URL` würde im JS werfen).
    InvalidUrl,
    /// 401/403 beim Download.
    Refused,
    /// Anderer HTTP-Status als 200/206/416.
    Http(u16),
    /// Verbindung kam nicht zustande oder brach ab.
    Network,
    /// Kein Byte innerhalb des Untätigkeitslimits.
    Timeout,
    /// Prüfsumme fehlt oder weicht ab.
    Digest(IntegrityError),
    /// HuggingFace-API-Abruf gescheitert.
    Hf(HfError),
    /// Dateisystemfehler auf dem Zielvolume.
    Io(io::Error),
}

impl ImageDownloadError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            ImageDownloadError::UnknownModel(_) => "img.error.modelUnknown",
            ImageDownloadError::FileMissing { .. } => "img.error.fileMissing",
            ImageDownloadError::Incomplete { .. } => "img.error.incomplete",
            ImageDownloadError::InvalidPath => "error.invalidPath",
            ImageDownloadError::Aborted => "img.error.aborted",
            ImageDownloadError::NotHttps => "error.httpsOnly",
            ImageDownloadError::InvalidUrl => "error.invalidUrl",
            ImageDownloadError::Refused => "error.downloadRefused",
            ImageDownloadError::Http(_) => "error.downloadFailedHttp",
            ImageDownloadError::Network => "error.downloadFailed",
            ImageDownloadError::Timeout => "img.error.timeout",
            ImageDownloadError::Digest(err) => err.code(),
            ImageDownloadError::Hf(err) => err.code(),
            ImageDownloadError::Io(_) => "error.io",
        }
    }

    /// Platzhalter für die Übersetzung; nur die, die der Schlüssel verlangt.
    pub fn params(&self) -> Option<Value> {
        match self {
            ImageDownloadError::UnknownModel(id) => Some(json!({ "id": id })),
            ImageDownloadError::FileMissing { repo, file } => {
                Some(json!({ "repo": repo, "file": file }))
            }
            // `img.error.incomplete` hat keine Platzhalter; die Größen stehen
            // nur in `Display` für Log und Tests.
            ImageDownloadError::Incomplete { .. } => None,
            ImageDownloadError::Http(status) => Some(json!({ "status": status })),
            ImageDownloadError::Digest(err) => match err {
                IntegrityError::DigestMissing { file }
                | IntegrityError::DigestMismatch { file } => Some(json!({ "file": file })),
                IntegrityError::Io(_) => None,
            },
            ImageDownloadError::Hf(err) => err.params(),
            _ => None,
        }
    }
}

/// Größe in GB mit zwei Nachkommastellen (wie `(bytes / 1073741824).toFixed(2)`).
fn gigabytes(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / 1_073_741_824.0)
}

impl fmt::Display for ImageDownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageDownloadError::UnknownModel(id) => write!(f, "Unbekanntes Bildmodell: {id}"),
            ImageDownloadError::FileMissing { repo, file } => {
                write!(f, "Datei fehlt: {file} (Repo {repo})")
            }
            ImageDownloadError::Incomplete {
                file,
                got,
                expected,
            } => write!(
                f,
                "Download unvollständig: {file} hat {} GB von {} GB",
                gigabytes(*got),
                gigabytes(*expected)
            ),
            ImageDownloadError::InvalidPath => f.write_str("ungültiger Pfad"),
            ImageDownloadError::Aborted => f.write_str("abgebrochen"),
            ImageDownloadError::NotHttps => f.write_str("Nur https-Downloads erlaubt"),
            ImageDownloadError::InvalidUrl => f.write_str("ungültige Download-URL"),
            ImageDownloadError::Refused => f.write_str("Download verweigert"),
            ImageDownloadError::Http(status) => write!(f, "Download fehlgeschlagen: HTTP {status}"),
            ImageDownloadError::Network => f.write_str("Download fehlgeschlagen: Verbindung"),
            ImageDownloadError::Timeout => f.write_str("Zeitüberschreitung"),
            ImageDownloadError::Digest(err) => write!(f, "{err}"),
            ImageDownloadError::Hf(err) => write!(f, "HuggingFace-Abruf gescheitert: {err:?}"),
            ImageDownloadError::Io(err) => write!(f, "Dateizugriff fehlgeschlagen: {err}"),
        }
    }
}

impl std::error::Error for ImageDownloadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ImageDownloadError::Digest(err) => Some(err),
            ImageDownloadError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<DownloadError> for ImageDownloadError {
    fn from(err: DownloadError) -> Self {
        match err {
            DownloadError::Refused => ImageDownloadError::Refused,
            DownloadError::Http(status) => ImageDownloadError::Http(status),
            DownloadError::Network => ImageDownloadError::Network,
            DownloadError::Timeout => ImageDownloadError::Timeout,
            DownloadError::Io(err) => ImageDownloadError::Io(err),
        }
    }
}

impl From<HfError> for ImageDownloadError {
    fn from(err: HfError) -> Self {
        ImageDownloadError::Hf(err)
    }
}

impl From<IntegrityError> for ImageDownloadError {
    fn from(err: IntegrityError) -> Self {
        ImageDownloadError::Digest(err)
    }
}

impl From<PathError> for ImageDownloadError {
    fn from(err: PathError) -> Self {
        match err {
            PathError::Invalid => ImageDownloadError::InvalidPath,
            PathError::Io(err) => ImageDownloadError::Io(err),
        }
    }
}

/* ---------------------------- Dateiliste ---------------------------- */

/// Ein Eintrag der Dateiliste eines HuggingFace-Repos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HfFile {
    /// Pfad im Repo (`siblings[].rfilename`).
    pub path: String,
    pub size: u64,
    /// LFS-Digest, falls die Datei über LFS läuft.
    pub sha256: Option<String>,
    /// Git-Blob-SHA1 kleiner Nicht-LFS-Dateien.
    pub blob_id: Option<String>,
}

/// Dateiliste eines HuggingFace-Repos inklusive Größe und Digest.
pub async fn hf_files(
    client: &reqwest::Client,
    repo: &str,
) -> Result<Vec<HfFile>, ImageDownloadError> {
    // `hf::get_json` bringt sein eigenes 20-s-Limit mit (JS: 30 s).
    let data = hf::get_json(client, &hf::repo_url(hf::HF_BASE, repo)).await?;
    Ok(hf::siblings_of(&data)
        .into_iter()
        .filter_map(|sibling| {
            // JS: `size: Number(entry.size || lfs.size || 0)` — 0 ist falsch.
            let size = sibling
                .size
                .filter(|size| *size > 0)
                .or_else(|| sibling.lfs.as_ref().and_then(|lfs| lfs.size))
                .unwrap_or(0);
            let file = HfFile {
                path: sibling.rfilename,
                size,
                sha256: sibling
                    .lfs
                    .as_ref()
                    .and_then(|lfs| lfs.sha256.clone())
                    .filter(|digest| !digest.is_empty()),
                blob_id: sibling.blob_id.filter(|id| !id.is_empty()),
            };
            (!file.path.is_empty() && file.size > 0).then_some(file)
        })
        .collect())
}

/* ------------------------------ Plan ------------------------------ */

/// Eine geplante Datei eines Modells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanFile {
    pub repo: String,
    /// Pfad im Repo.
    pub source: String,
    /// Ziel relativ zum Modellordner.
    pub dest: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub blob_id: Option<String>,
    pub role: String,
}

/// `path.posix.basename` — Repo-Pfade sind immer `/`-getrennt.
fn posix_basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

/// `.safetensors|.gguf|.ckpt|.pt|.pth|.bin` — nur echte Gewichte.
fn is_weight_name(name: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\.(safetensors|gguf|ckpt|pt|pth|bin)$")
            .expect("Gewichts-Muster ist gültig")
    });
    PATTERN.is_match(name)
}

fn non_empty(value: &Option<String>) -> Option<String> {
    value.clone().filter(|text| !text.is_empty())
}

/// Übersetzt eine Katalog-Komponente in konkrete Dateien.
///
/// `prefix` sammelt den kompletten Unterordner (MiniMax H3), sonst wird genau
/// eine Datei gewählt. Ohne Treffer wird gemeldet, welche Datei fehlt.
fn plan_component(
    component: &Component,
    files: &[HfFile],
) -> Result<Vec<PlanFile>, ImageDownloadError> {
    let repo = component.repo.clone().unwrap_or_default();
    let prefix = non_empty(&component.prefix);
    let base = non_empty(&component.base);
    let path = non_empty(&component.path);
    let exclude = non_empty(&component.exclude_prefix);

    let picked: Vec<&HfFile> = if let Some(prefix) = prefix.as_deref() {
        files
            .iter()
            .filter(|file| file.path.starts_with(prefix))
            .filter(|file| {
                !exclude
                    .as_deref()
                    .is_some_and(|ex| file.path.starts_with(ex))
            })
            .collect()
    } else if let Some(base) = base.as_deref() {
        files
            .iter()
            .filter(|file| file.path == base || posix_basename(&file.path) == base)
            .filter(|file| is_weight_name(&file.path))
            .collect()
    } else if let Some(path) = path.as_deref() {
        files.iter().filter(|file| file.path == path).collect()
    } else {
        Vec::new()
    };

    if picked.is_empty() {
        let file = base.or(path).or(prefix).unwrap_or_else(|| repo.clone());
        return Err(ImageDownloadError::FileMissing { repo, file });
    }

    let role = non_empty(&component.role).unwrap_or_else(|| "file".to_string());
    let explicit_dest = non_empty(&component.dest);
    Ok(picked
        .into_iter()
        .map(|file| PlanFile {
            repo: repo.clone(),
            source: file.path.clone(),
            // JS: `component.dest || (component.prefix ? file.path : componentDest(component))`
            dest: explicit_dest
                .clone()
                .unwrap_or_else(|| match prefix.as_deref() {
                    Some(_) => file.path.clone(),
                    None => image_logic::component_dest(Some(component)),
                }),
            size: file.size,
            sha256: file.sha256.clone(),
            blob_id: file.blob_id.clone(),
            role: role.clone(),
        })
        .collect())
}

/// Download-Plan eines Modells: pro Komponente ein HF-Abruf, dann die Auswahl.
pub async fn model_file_plan(
    client: &reqwest::Client,
    model_id: &str,
) -> Result<Vec<PlanFile>, ImageDownloadError> {
    let entry = image_logic::model(model_id)
        .ok_or_else(|| ImageDownloadError::UnknownModel(model_id.to_string()))?;
    let mut plan = Vec::new();
    for component in &entry.components {
        let repo = component.repo.clone().unwrap_or_default();
        let files = hf_files(client, &repo).await?;
        plan.extend(plan_component(component, &files)?);
    }
    Ok(plan)
}

/* -------------------------- Installiert? -------------------------- */

/// Datei vorhanden und nicht leer (JS-`fileExists`).
fn file_exists(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.len() > 0)
        .unwrap_or(false)
}

/// Liegen alle Dateien des Modells im Modellordner?
///
/// Ohne Netz und ohne Plan: geprüft werden die Ziele aus dem Katalog
/// (Präfix-Modelle: die beiden NCNN-Kerne). Eine leere Datei zählt nicht.
pub fn is_model_installed(models_dir: impl AsRef<Path>, model_id: &str) -> bool {
    let Some(entry) = image_logic::model(model_id) else {
        return false;
    };
    let dir = models_dir.as_ref().join(model_id);
    for component in &entry.components {
        if let Some(prefix) = component.prefix.as_deref().filter(|p| !p.is_empty()) {
            let core = dir
                .join(prefix)
                .join("transformer")
                .join("transformer-core.ncnn.bin");
            let encoder = dir
                .join(prefix)
                .join("text_encoder")
                .join("text_encoder.ncnn.bin");
            if !file_exists(&core) || !file_exists(&encoder) {
                return false;
            }
            continue;
        }
        let base = component.base.as_deref().unwrap_or("");
        let target = match component.dest.as_deref().filter(|dest| !dest.is_empty()) {
            Some(dest) => dir.join(dest),
            None if base.contains('/') => dir.join(posix_basename(base)),
            None => dir.join(image_logic::component_file_name(Some(component))),
        };
        if !file_exists(&target) {
            return false;
        }
    }
    true
}

/* ---------------------------- Streaming ---------------------------- */

/// Lädt eine Datei nach `dest` und setzt einen vorhandenen `.part` per Range
/// fort. Abbruch lässt die Datei absichtlich liegen (Resume).
///
/// Weiterleitungen löst der Client auf; jedes Ziel muss `https:` sein.
pub async fn download_stream<F>(
    client: &reqwest::Client,
    url: &str,
    dest: impl AsRef<Path>,
    on_progress: F,
) -> Result<Outcome, ImageDownloadError>
where
    F: FnMut(&download::Progress),
{
    let parsed = reqwest::Url::parse(url).map_err(|_| ImageDownloadError::InvalidUrl)?;
    if parsed.scheme() != "https" {
        return Err(ImageDownloadError::NotHttps);
    }
    Ok(download::download_to_file(client, url, dest, true, on_progress).await?)
}

/* ------------------------ Modell herunterladen ------------------------ */

/// Fortschritt eines Modell-Downloads; endet mit `phase: "done"`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProgress {
    pub model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub files_done: usize,
    pub files_total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_total: Option<u64>,
    pub percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<&'static str>,
}

/// Ergebnis eines abgeschlossenen Modell-Downloads.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloaded {
    pub model_id: String,
    pub dir: String,
    pub files: usize,
    pub bytes: u64,
}

/// Fortschrittsmeldung für eine Datei; ohne bekannte Gesamtgröße 0 %.
fn file_progress(
    model_id: &str,
    file: &PlanFile,
    done_bytes: u64,
    total_bytes: u64,
    files_done: usize,
    files_total: usize,
    received: u64,
) -> ModelProgress {
    let percent = if total_bytes == 0 {
        0.0
    } else {
        (((done_bytes + received) as f64 / total_bytes as f64) * 100.0).min(100.0)
    };
    ModelProgress {
        model_id: model_id.to_string(),
        file: Some(file.dest.clone()),
        role: Some(file.role.clone()),
        done_bytes,
        total_bytes,
        files_done,
        files_total,
        received: Some(received),
        file_total: Some(file.size),
        percent,
        phase: None,
    }
}

/// Arbeitet den Plan ab: vorhandene Dateien werden übernommen, `.part`-Reste
/// geprüft und umbenannt, alles übrige gestreamt.
///
/// `cancel` entspricht dem `AbortSignal` des Originals und wirkt zwischen zwei
/// Dateien.
pub async fn download_model<F>(
    client: &reqwest::Client,
    model_id: &str,
    models_dir: &Path,
    cancel: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<ModelDownloaded, ImageDownloadError>
where
    F: FnMut(ModelProgress),
{
    let plan = model_file_plan(client, model_id).await?;
    let dir = models_dir.join(model_id);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(ImageDownloadError::Io)?;

    let total_bytes: u64 = plan.iter().map(|file| file.size).sum();
    let files_total = plan.len();
    let mut done_bytes = 0u64;
    let mut files_done = 0usize;

    for file in &plan {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(ImageDownloadError::Aborted);
        }
        let target = dir.join(&file.dest);
        let part = part_path(&target);
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(ImageDownloadError::Io)?;
        }

        // Vorhandene Zieldatei oder fertiger `.part` in voller Größe: übernehmen.
        let mut have = 0u64;
        if let Ok(meta) = tokio::fs::metadata(&target).await {
            if meta.len() == file.size {
                have = meta.len();
            }
        }
        let mut from_part = false;
        if have == 0 {
            if let Ok(meta) = tokio::fs::metadata(&part).await {
                if meta.len() == file.size {
                    have = meta.len();
                    from_part = true;
                }
            }
        }
        if have > 0 {
            if from_part {
                integrity::verify_download(
                    &part,
                    &Expected {
                        sha256: file.sha256.as_deref(),
                        blob_id: file.blob_id.as_deref(),
                    },
                    &file.dest,
                )?;
                let _ = tokio::fs::remove_file(&target).await;
                tokio::fs::rename(&part, &target)
                    .await
                    .map_err(ImageDownloadError::Io)?;
            }
            done_bytes += file.size;
            files_done += 1;
            on_progress(file_progress(
                model_id,
                file,
                done_bytes,
                total_bytes,
                files_done,
                files_total,
                0,
            ));
            continue;
        }

        on_progress(file_progress(
            model_id,
            file,
            done_bytes,
            total_bytes,
            files_done,
            files_total,
            0,
        ));
        let answer = download_stream(
            client,
            &hf_resolve_url(&file.repo, &file.source),
            &part,
            |progress: &download::Progress| {
                on_progress(file_progress(
                    model_id,
                    file,
                    done_bytes,
                    total_bytes,
                    files_done,
                    files_total,
                    progress.received,
                ))
            },
        )
        .await?;

        if !answer.already_complete && answer.bytes != file.size {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(ImageDownloadError::Incomplete {
                file: file.dest.clone(),
                got: answer.bytes,
                expected: file.size,
            });
        }
        integrity::verify_download(
            &part,
            &Expected {
                sha256: file.sha256.as_deref(),
                blob_id: file.blob_id.as_deref(),
            },
            &file.dest,
        )?;
        let _ = tokio::fs::remove_file(&target).await;
        tokio::fs::rename(&part, &target)
            .await
            .map_err(ImageDownloadError::Io)?;
        done_bytes += file.size;
        files_done += 1;
        on_progress(file_progress(
            model_id,
            file,
            done_bytes,
            total_bytes,
            files_done,
            files_total,
            0,
        ));
    }

    on_progress(ModelProgress {
        model_id: model_id.to_string(),
        file: None,
        role: None,
        done_bytes,
        total_bytes,
        files_done,
        files_total,
        received: None,
        file_total: None,
        percent: 100.0,
        phase: Some("done"),
    });
    Ok(ModelDownloaded {
        model_id: model_id.to_string(),
        dir: dir.to_string_lossy().into_owned(),
        files: files_total,
        bytes: total_bytes,
    })
}

/* ------------------------------ Löschen ------------------------------ */

/// Pfad-Guard aus `deleteModelFiles`: `path.resolve(modelsDir, modelId)` muss
/// echt unterhalb von `path.resolve(modelsDir)` liegen.
///
/// Lexikalisch (kein `canonicalize`) wie im Original: `..` wird aufgelöst,
/// Symlinks bleiben außen vor.
fn guarded_model_dir(models_dir: &Path, model_id: &str) -> Result<PathBuf, ImageDownloadError> {
    let root = paths::resolve(models_dir)?;
    let target = paths::resolve(&root.join(model_id))?;
    if target == root || !paths::is_within(&root, &target) {
        return Err(ImageDownloadError::InvalidPath);
    }
    Ok(target)
}

/// Löscht den kompletten Modellordner. Unbekannte IDs werden gemeldet, Pfade
/// außerhalb des Modellverzeichnisses abgelehnt.
pub fn delete_model_files(
    models_dir: impl AsRef<Path>,
    model_id: &str,
) -> Result<String, ImageDownloadError> {
    if image_logic::model(model_id).is_none() {
        return Err(ImageDownloadError::UnknownModel(model_id.to_string()));
    }
    let target = guarded_model_dir(models_dir.as_ref(), model_id)?;
    match std::fs::remove_dir_all(&target) {
        Ok(()) => {}
        // `fsp.rm(..., { force: true })`: fehlt der Ordner, ist nichts zu tun.
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(ImageDownloadError::Io(err)),
    }
    Ok(model_id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Frisches Arbeitsverzeichnis pro Test unter `target/test-tmp`.
    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file(path: &str, size: u64) -> HfFile {
        HfFile {
            path: path.to_string(),
            size,
            sha256: None,
            blob_id: None,
        }
    }

    fn write(path: &Path, bytes: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, vec![1u8; bytes]).unwrap();
    }

    #[test]
    fn basisname_trifft_auch_in_unterordnern() {
        let component = Component {
            role: Some("vae".to_string()),
            repo: Some("black-forest-labs/FLUX.1-schnell".to_string()),
            base: Some("ae.safetensors".to_string()),
            ..Component::default()
        };
        let files = [
            file("vae/ae.safetensors", 1_000),
            file("model_index.json", 200),
        ];
        let plan = plan_component(&component, &files).unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].source, "vae/ae.safetensors");
        assert_eq!(plan[0].dest, "ae.safetensors");
        assert_eq!(plan[0].size, 1_000);
        assert_eq!(plan[0].role, "vae");
        assert_eq!(plan[0].repo, "black-forest-labs/FLUX.1-schnell");
    }

    #[test]
    fn nicht_gewicht_wird_verworfen_und_gemeldet() {
        let component = Component {
            repo: Some("org/repo".to_string()),
            base: Some("config.json".to_string()),
            ..Component::default()
        };
        let files = [file("config.json", 100)];
        let err = plan_component(&component, &files).unwrap_err();
        assert!(matches!(
            &err,
            ImageDownloadError::FileMissing { file, .. } if file == "config.json"
        ));
        assert_eq!(err.code(), "img.error.fileMissing");
    }

    #[test]
    fn prefix_sammelt_den_ordner_und_behaelt_den_quellpfad() {
        let component = Component {
            role: Some("ncnn".to_string()),
            repo: Some("nihui-szyl/h3-image-ncnn".to_string()),
            prefix: Some("h3image/".to_string()),
            exclude_prefix: Some("h3image/transformer/fixed-build/".to_string()),
            ..Component::default()
        };
        let files = [
            file("h3image/transformer/transformer-core.ncnn.bin", 10),
            file("h3image/text_encoder/text_encoder.ncnn.bin", 20),
            file("h3image/transformer/fixed-build/core.bin", 30),
            file("other/datei.bin", 40),
        ];
        let plan = plan_component(&component, &files).unwrap();
        assert_eq!(plan.len(), 2);
        assert_eq!(
            plan[0].dest,
            "h3image/transformer/transformer-core.ncnn.bin"
        );
        assert_eq!(plan[1].dest, "h3image/text_encoder/text_encoder.ncnn.bin");
        assert_eq!(plan[0].role, "ncnn");
        // Der ausgeschlossene Unterordner taucht nirgends auf.
        assert!(plan
            .iter()
            .all(|entry| !entry.source.contains("fixed-build")));
    }

    #[test]
    fn dest_ueberschreibt_das_ziel() {
        let component = Component {
            role: Some("vae".to_string()),
            repo: Some("Comfy-Org/MiniMax-H3".to_string()),
            base: Some("vae/minimax_h3_video_vae_fp16.safetensors".to_string()),
            dest: Some("vae/minimax_h3_video_vae_fp16.safetensors".to_string()),
            ..Component::default()
        };
        let files = [file("vae/minimax_h3_video_vae_fp16.safetensors", 7)];
        let plan = plan_component(&component, &files).unwrap();
        assert_eq!(plan[0].dest, "vae/minimax_h3_video_vae_fp16.safetensors");
    }

    #[test]
    fn pfad_ohne_treffer_meldet_die_fehlende_datei() {
        let component = Component {
            repo: Some("org/repo".to_string()),
            path: Some("sub/weights.safetensors".to_string()),
            ..Component::default()
        };
        let files = [file("sub/andere.safetensors", 5)];
        let err = plan_component(&component, &files).unwrap_err();
        assert!(matches!(
            &err,
            ImageDownloadError::FileMissing { file, .. } if file == "sub/weights.safetensors"
        ));
    }

    #[tokio::test]
    async fn unbekanntes_modell_wird_vor_dem_abruf_abgelehnt() {
        let err = model_file_plan(&client(), "gibt-es-nicht")
            .await
            .unwrap_err();
        assert!(matches!(
            &err,
            ImageDownloadError::UnknownModel(id) if id == "gibt-es-nicht"
        ));
        assert_eq!(err.code(), "img.error.modelUnknown");
    }

    #[test]
    fn installiert_erst_wenn_alle_dateien_vorhanden_sind() {
        let dir = scratch("image-download-installed");
        let models = dir.join("models");
        // sd-1.5: eine Datei, Basisname ohne Unterordner.
        assert!(!is_model_installed(&models, "sd-1.5"));
        write(
            &models
                .join("sd-1.5")
                .join("v1-5-pruned-emaonly.safetensors"),
            16,
        );
        assert!(is_model_installed(&models, "sd-1.5"));
        // Unbekannte IDs sind nie installiert.
        assert!(!is_model_installed(&models, "gibt-es-nicht"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn leere_datei_zaehlt_nicht_als_installiert() {
        let dir = scratch("image-download-empty");
        let models = dir.join("models");
        write(
            &models
                .join("sd-1.5")
                .join("v1-5-pruned-emaonly.safetensors"),
            0,
        );
        assert!(!is_model_installed(&models, "sd-1.5"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn basis_mit_unterordner_landet_unter_seinem_dateinamen() {
        let dir = scratch("image-download-basename");
        let models = dir.join("models");
        let modell = models.join("qwen-image-2.1");
        write(&modell.join("qwen_image_2.1-Q4_K.gguf"), 8);
        write(&modell.join("Qwen3VL-8B-Instruct-Q4_K_M.gguf"), 8);
        // `vae/diffusion_pytorch_model.safetensors` → Ziel ohne Unterordner.
        assert!(!is_model_installed(&models, "qwen-image-2.1"));
        write(&modell.join("diffusion_pytorch_model.safetensors"), 8);
        assert!(is_model_installed(&models, "qwen-image-2.1"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn praefix_modell_braucht_beide_ncnn_kerne() {
        let dir = scratch("image-download-prefix");
        let models = dir.join("models");
        let basis = models.join("minimax-h3-ncnn").join("h3image");
        write(
            &basis.join("transformer").join("transformer-core.ncnn.bin"),
            4,
        );
        assert!(!is_model_installed(&models, "minimax-h3-ncnn"));
        write(&basis.join("text_encoder").join("text_encoder.ncnn.bin"), 4);
        assert!(is_model_installed(&models, "minimax-h3-ncnn"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loeschen_entfernt_nur_den_modellordner() {
        let dir = scratch("image-download-delete");
        let models = dir.join("models");
        write(
            &models
                .join("sd-1.5")
                .join("v1-5-pruned-emaonly.safetensors"),
            8,
        );
        write(&models.join("anderes-modell").join("bleibt.gguf"), 8);

        let deleted = delete_model_files(&models, "sd-1.5").unwrap();
        assert_eq!(deleted, "sd-1.5");
        assert!(!models.join("sd-1.5").exists());
        assert!(models.join("anderes-modell").join("bleibt.gguf").exists());

        // Fehlender Ordner ist kein Fehler (`force: true`).
        assert_eq!(delete_model_files(&models, "sd-1.5").unwrap(), "sd-1.5");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loeschen_lehnt_unbekannte_ids_ab() {
        let dir = scratch("image-download-delete-unknown");
        let models = dir.join("models");
        fs::create_dir_all(&models).unwrap();
        let err = delete_model_files(&models, "gibt-es-nicht").unwrap_err();
        assert!(matches!(err, ImageDownloadError::UnknownModel(_)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pfad_guard_lehnt_traversal_und_wurzel_ab() {
        let dir = scratch("image-download-guard");
        let models = dir.join("models").join("modelle");
        fs::create_dir_all(&models).unwrap();
        let root = paths::resolve(&models).unwrap();

        for bad in ["", ".", "..", "../fremd", "a/../../etc", "/etc/passwd"] {
            assert!(
                matches!(
                    guarded_model_dir(&models, bad),
                    Err(ImageDownloadError::InvalidPath)
                ),
                "Pfad {bad:?} muss abgelehnt werden"
            );
        }
        // Echter Kindpfad bleibt erlaubt.
        assert_eq!(
            guarded_model_dir(&models, "sd-1.5").unwrap(),
            root.join("sd-1.5")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn streaming_ist_https_only() {
        let dir = scratch("image-download-https");
        let dest = dir.join("x.bin");
        for bad in [
            "http://huggingface.co/x",
            "file:///etc/passwd",
            "ftp://huggingface.co/x",
        ] {
            let err = download_stream(&client(), bad, &dest, |_| {})
                .await
                .unwrap_err();
            assert!(
                matches!(err, ImageDownloadError::NotHttps),
                "URL {bad:?} muss als Nicht-https abgelehnt werden"
            );
            assert_eq!(err.code(), "error.httpsOnly");
        }
        // Nicht parsebare URLs fliegen vor dem Netzversuch raus.
        let err = download_stream(&client(), "keine url", &dest, |_| {})
            .await
            .unwrap_err();
        assert!(matches!(err, ImageDownloadError::InvalidUrl));
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gewichtsnamen_werden_erkannt() {
        assert!(is_weight_name("model.safetensors"));
        assert!(is_weight_name("MODEL.GGUF"));
        assert!(is_weight_name("sub/x.ckpt"));
        assert!(!is_weight_name("config.json"));
        assert!(!is_weight_name("tokenizer.model"));
    }

    #[test]
    fn groesse_in_gigabyte_hat_zwei_stellen() {
        assert_eq!(gigabytes(2_147_483_648), "2.00");
        assert_eq!(gigabytes(0), "0.00");
    }
}
