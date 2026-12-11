//! Plan, Streaming und Löschen für Bildmodelle.
//!
//! Port von `electron/image-download.js`: Gruppe 1 (`hfFiles`,
//! `modelFilePlan`, `isModelInstalled`, `downloadStream`, `downloadModel`,
//! `deleteModelFiles`), Gruppe 2 (`engineRelease`, `findEngineBinary`,
//! `installEngine`, `listInstalledEngines`, `removeEngine`) und Gruppe 3
//! (Galerie: `galleryList`, `galleryVersion`, `saveMedia`, `saveImage`,
//! `imagePath`, `imageFull`, `deleteImage`).
//!
//! **Nicht portiert:** `imageData` — erzeugt mit Electron-`nativeImage` ein
//! Thumbnail (Resize auf 420 px, `toPNG().toString('base64')`) und bleibt damit
//! an die Electron-Laufzeit gebunden. `diskFreeGB` gehört ebenfalls nicht zu
//! diesem Slice (Host-Statistik, kein Galerie-Verhalten).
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
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::benchmarks;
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

/* ------------------------ Engine-Installation ------------------------ */

/// Engine-Release-Metadaten (Asset-Auswahl für die Plattform).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineRelease {
    pub name: String,
    pub size: f64,
    pub url: String,
    pub sha256: Option<String>,
    pub tag: String,
}

/// Fehler bei der Engine-Installation.
#[derive(Debug)]
pub enum EngineError {
    /// Unbekannte Engine oder Engine ohne `releaseApi`.
    Unknown(String),
    /// Kein Asset für die Plattform gefunden.
    AssetMissing {
        name: String,
        platform: String,
        arch: String,
    },
    /// Prüfsumme fehlt.
    DigestMissing { file: String },
    /// Binary fehlt im Archiv.
    BinaryMissing { id: String },
    /// Pfad-Guard: Ziel läge nicht echt unterhalb des Backends-Verzeichnisses.
    InvalidPath,
    /// Download-Fehler.
    Download(ImageDownloadError),
    /// Integritätsprüfung fehlgeschlagen.
    Integrity(IntegrityError),
    /// Archiv-Fehler.
    Archive(crate::archive::ArchiveError),
    /// Pfad-Guard-Fehler.
    PathGuard(crate::paths::PathError),
    /// E/A-Fehler.
    Io(io::Error),
}

impl EngineError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            EngineError::Unknown(_) => "img.error.engineUnknown",
            EngineError::AssetMissing { .. } => "img.error.engineAsset",
            EngineError::DigestMissing { .. } => "error.digestMissing",
            EngineError::BinaryMissing { .. } => "img.error.engineBinary",
            EngineError::PathGuard(_) => "error.invalidPath",
            EngineError::InvalidPath => "error.invalidPath",
            EngineError::Io(_) => "error.io",
            EngineError::Download(err) => err.code(),
            EngineError::Integrity(err) => err.code(),
            EngineError::Archive(err) => err.key(),
        }
    }

    /// Parameter für die Übersetzung; nur die, die der Schlüssel verlangt.
    pub fn params(&self) -> Option<Value> {
        match self {
            EngineError::Unknown(id) => Some(json!({ "id": id })),
            EngineError::AssetMissing {
                name,
                platform,
                arch,
            } => Some(json!({ "name": name, "platform": platform, "arch": arch })),
            EngineError::Download(err) => err.params(),
            EngineError::Integrity(err) => match err {
                IntegrityError::DigestMissing { file }
                | IntegrityError::DigestMismatch { file } => Some(json!({ "file": file })),
                _ => None,
            },
            EngineError::Archive(err) => {
                let mut map = serde_json::Map::new();
                for (key, value) in err.detail() {
                    map.insert(key.to_string(), json!(value));
                }
                Some(Value::Object(map))
            }
            _ => None,
        }
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::Unknown(id) => write!(f, "Unbekannte Engine: {id}"),
            EngineError::AssetMissing {
                name,
                platform,
                arch,
            } => {
                write!(f, "Kein Asset für {name} ({platform}/{arch})")
            }
            EngineError::DigestMissing { file } => write!(f, "Prüfsumme fehlt für {file}"),
            EngineError::BinaryMissing { id } => write!(f, "Binary fehlt für Engine {id}"),
            EngineError::InvalidPath => f.write_str("ungültiger Pfad"),
            EngineError::PathGuard(err) => write!(f, "{err}"),
            EngineError::Download(err) => write!(f, "{err}"),
            EngineError::Integrity(err) => write!(f, "{err}"),
            EngineError::Archive(err) => write!(f, "{err}"),
            EngineError::Io(err) => write!(f, "Dateizugriff fehlgeschlagen: {err}"),
        }
    }
}

impl std::error::Error for EngineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            EngineError::Download(err) => Some(err),
            EngineError::Integrity(err) => Some(err),
            EngineError::PathGuard(err) => Some(err),
            EngineError::Archive(err) => Some(err),
            EngineError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<ImageDownloadError> for EngineError {
    fn from(err: ImageDownloadError) -> Self {
        EngineError::Download(err)
    }
}

impl From<IntegrityError> for EngineError {
    fn from(err: IntegrityError) -> Self {
        EngineError::Integrity(err)
    }
}

impl From<crate::archive::ArchiveError> for EngineError {
    fn from(err: crate::archive::ArchiveError) -> Self {
        EngineError::Archive(err)
    }
}

impl From<crate::paths::PathError> for EngineError {
    fn from(err: crate::paths::PathError) -> Self {
        EngineError::PathGuard(err)
    }
}

/// Holt die Release-Metadaten einer Engine und wählt das passende Asset aus.
///
/// Semantik wie im JS-Original:
/// - Engine muss existieren und `releaseApi` haben.
/// - Asset-Auswahl über `pickEngineAsset` (Plattform/Architektur-Muster).
/// - Ohne passendes Asset: Fehler `img.error.engineAsset`.
pub async fn engine_release(
    client: &reqwest::Client,
    engine_id: &str,
) -> Result<EngineRelease, EngineError> {
    let def = image_logic::engine(engine_id)
        .ok_or_else(|| EngineError::Unknown(engine_id.to_string()))?;
    let release_api = def
        .release_api
        .as_deref()
        .ok_or_else(|| EngineError::Unknown(engine_id.to_string()))?;

    let release = hf::get_json(client, release_api)
        .await
        .map_err(|err| EngineError::Download(ImageDownloadError::Hf(err)))?;

    let asset = image_logic::pick_engine_asset(
        engine_id,
        Some(&serde_json::from_value(release).unwrap_or_default()),
        Some(image_logic::node_platform()),
        Some(image_logic::node_arch()),
    )
    .ok_or_else(|| EngineError::AssetMissing {
        name: def.name.clone(),
        platform: image_logic::node_platform().to_string(),
        arch: image_logic::node_arch().to_string(),
    })?;

    Ok(EngineRelease {
        name: asset.name,
        size: asset.size,
        sha256: asset.sha256,
        tag: asset.tag,
        url: asset.url,
    })
}

/// Sucht die Binary-Datei einer Engine im entpackten Verzeichnis.
///
/// Semantik wie im JS-Original:
/// - Rekursive Suche bis Tiefe 4.
/// - Sucht nach `binaryNames` (+ `.exe` auf Windows).
/// - Erste Trefferdatei wird zurückgegeben.
pub fn find_engine_binary(engine_id: &str, root: &Path) -> Option<PathBuf> {
    let names: Vec<String> = image_logic::engine(engine_id)?
        .binary_names
        .iter()
        .flat_map(|name| {
            if image_logic::node_platform() == "win32" {
                vec![name.clone(), format!("{name}.exe")]
            } else {
                vec![name.clone()]
            }
        })
        .collect();

    fn walk(dir: &Path, depth: u32, names: &[String]) -> Option<PathBuf> {
        if depth > 4 {
            return None;
        }
        let entries = std::fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(found) = walk(&path, depth + 1, names) {
                    return Some(found);
                }
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if names.iter().any(|n| n == name) {
                    return Some(path);
                }
            }
        }
        None
    }

    walk(root, 0, &names)
}

/// Installiert eine Engine: Asset herunterladen, entpacken, Binary setzen,
/// Manifest schreiben.
///
/// Semantik wie im JS-Original:
/// - Download nach `backendsDir/.tmp/<engineId>-<timestamp>.zip`.
/// - Integritätsprüfung (SHA256).
/// - Entpacken nach `backendsDir/<engineId>`.
/// - Binary suchen und chmod 755 (nicht Windows).
/// - Manifest `modelharbor-image-engine.json` schreiben.
pub async fn install_engine<F>(
    client: &reqwest::Client,
    engine_id: &str,
    backends_dir: &Path,
    mut on_progress: F,
) -> Result<Value, EngineError>
where
    F: FnMut(Value),
{
    let def = image_logic::engine(engine_id)
        .ok_or_else(|| EngineError::Unknown(engine_id.to_string()))?;
    let _release_api = def
        .release_api
        .as_deref()
        .ok_or_else(|| EngineError::Unknown(engine_id.to_string()))?;

    let release = engine_release(client, engine_id).await?;
    let sha256 = release
        .sha256
        .as_deref()
        .ok_or_else(|| EngineError::DigestMissing {
            file: release.name.clone(),
        })?;

    let tmp_dir = backends_dir.join(".tmp");
    tokio::fs::create_dir_all(&tmp_dir)
        .await
        .map_err(EngineError::Io)?;

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let archive = tmp_dir.join(format!("{engine_id}-{timestamp}.zip"));

    let result: Result<PathBuf, EngineError> = async {
        // Download
        download_stream(client, &release.url, &archive, |progress| {
            on_progress(json!({
                "phase": "download",
                "engineId": engine_id,
                "file": release.name,
                "received": progress.received,
                "total": progress.total.unwrap_or(release.size as u64),
                "percent": progress.percent.unwrap_or(0.0),
            }));
        })
        .await?;

        // Integrität
        integrity::verify_download(
            &archive,
            &Expected {
                sha256: Some(sha256),
                blob_id: None,
            },
            &release.name,
        )?;

        on_progress(json!({
            "phase": "extract",
            "engineId": engine_id,
            "file": release.name,
            "percent": 100.0,
        }));

        // Vorheriges Ziel löschen
        let target_dir = backends_dir.join(engine_id);
        let _ = tokio::fs::remove_dir_all(&target_dir).await;
        tokio::fs::create_dir_all(&target_dir)
            .await
            .map_err(EngineError::Io)?;

        // Entpacken
        crate::archive::extract(&archive, &target_dir, crate::archive::Budget::default())?;

        Ok(target_dir)
    }
    .await;

    // Archiv aufräumen
    let _ = tokio::fs::remove_file(&archive).await;

    let target_dir = result?;

    // Binary suchen
    let binary =
        find_engine_binary(engine_id, &target_dir).ok_or_else(|| EngineError::BinaryMissing {
            id: engine_id.to_string(),
        })?;

    // Chmod (nicht Windows)
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755));
        if let Some(bin_dir) = binary.parent() {
            if let Ok(entries) = std::fs::read_dir(bin_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if name.ends_with(".so")
                            || name.ends_with(".dylib")
                            || name.ends_with(".dll")
                        {
                            let _ = std::fs::set_permissions(
                                &path,
                                std::fs::Permissions::from_mode(0o755),
                            );
                        }
                    }
                }
            }
        }
    }

    // Manifest
    let manifest = json!({
        "id": engine_id,
        "label": def.name,
        "release": release.tag,
        "installedAt": benchmarks::iso_from_millis(timestamp as i64),
        "serverPath": binary.to_string_lossy(),
        "sizeBytes": release.size,
    });

    let manifest_path = target_dir.join("modelharbor-image-engine.json");
    tokio::fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .await
    .map_err(EngineError::Io)?;

    Ok(manifest)
}

/// Listet installierte Engines aus dem Manifest und der Binary-Suche.
///
/// Semantik wie im JS-Original:
/// - Iteriert über `ENGINE_IDS` (ohne `comfyui`).
/// - Liest `modelharbor-image-engine.json`.
/// - Fallback: `findEngineBinary`.
/// - Prüft, ob die Binary existiert.
pub fn list_installed_engines(backends_dir: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    for engine_id in image_logic::engine_ids() {
        if engine_id == "comfyui" {
            continue;
        }
        let dir = backends_dir.join(engine_id);
        let manifest_path = dir.join("modelharbor-image-engine.json");
        if let Ok(manifest_raw) = std::fs::read_to_string(&manifest_path) {
            if let Ok(manifest) = serde_json::from_str::<Value>(&manifest_raw) {
                let binary = manifest
                    .get("serverPath")
                    .and_then(|v| v.as_str())
                    .map(PathBuf::from)
                    .or_else(|| find_engine_binary(engine_id, &dir));
                if let Some(binary) = binary {
                    if binary.exists() {
                        let mut entry = manifest;
                        entry["id"] = json!(engine_id);
                        entry["serverPath"] = json!(binary.to_string_lossy());
                        out.push(entry);
                    }
                }
            }
        }
    }
    out
}

/// Entfernt eine Engine.
///
/// Semantik wie im JS-Original:
/// - Engine muss existieren und nicht `comfyui` sein.
/// - Pfad-Guard: Ziel muss echt unterhalb von `backendsDir` liegen.
/// - Rekursives Löschen.
pub fn remove_engine(backends_dir: &Path, engine_id: &str) -> Result<(), EngineError> {
    if engine_id == "comfyui" {
        return Err(EngineError::Unknown(engine_id.to_string()));
    }
    if image_logic::engine(engine_id).is_none() {
        return Err(EngineError::Unknown(engine_id.to_string()));
    }

    let root = paths::resolve(backends_dir)?;
    let target = paths::resolve(&root.join(engine_id))?;
    if !paths::is_within(&root, &target) {
        return Err(EngineError::InvalidPath);
    }

    match std::fs::remove_dir_all(&target) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(EngineError::Io(err)),
    }
}

/* ------------------------------- Galerie ------------------------------- */

/// Obergrenze für ein Bild — im JS `MAX_IMAGE_BYTES = 40 * 1024 * 1024`.
pub const MAX_IMAGE_BYTES: u64 = 40 * 1024 * 1024;

/// Obergrenze für ein Video — im JS `MAX_VIDEO_BYTES = 250 * 1024 * 1024`.
pub const MAX_VIDEO_BYTES: u64 = 250 * 1024 * 1024;

/// Endungen, die als Medium gelten — im JS `IMAGE_EXT`.
pub const IMAGE_EXT: [&str; 5] = [".png", ".jpg", ".jpeg", ".webp", ".mp4"];

/// Voreinstellung der Galerie-Liste — im JS `galleryList(imagesDir, limit = 24)`.
pub const GALLERY_LIMIT: usize = 24;

/// Fehler der Galerie-Funktionen. `code()` liefert den i18n-Schlüssel, den die
/// UI-Schicht übersetzt.
#[derive(Debug)]
pub enum GalleryError {
    /// ID erfüllt nicht das Bilder-Muster (Pfad-Guard, fail closed).
    InvalidPath,
    /// Kein Medium mit dieser ID im Galerie-Ordner.
    ImageMissing { id: String },
    /// Datei oder Medium überschreitet die Grenze für Bild bzw. Video.
    ImageTooBig,
    /// Galerie-Ordner oder Datei nicht lesbar/schreibbar.
    Io(io::Error),
}

impl GalleryError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            GalleryError::InvalidPath => "error.invalidPath",
            GalleryError::ImageMissing { .. } => "img.error.imageMissing",
            GalleryError::ImageTooBig => "img.error.imageTooBig",
            GalleryError::Io(_) => "error.io",
        }
    }

    /// Parameter für die Übersetzung; nur die, die der Schlüssel verlangt.
    pub fn params(&self) -> Option<Value> {
        match self {
            GalleryError::ImageMissing { id } => Some(json!({ "id": id })),
            _ => None,
        }
    }
}

impl fmt::Display for GalleryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GalleryError::InvalidPath => f.write_str("ungültige Bilder-ID"),
            GalleryError::ImageMissing { id } => write!(f, "Bild {id} fehlt"),
            GalleryError::ImageTooBig => f.write_str("Datei ist zu groß"),
            GalleryError::Io(err) => write!(f, "Dateizugriff fehlgeschlagen: {err}"),
        }
    }
}

impl std::error::Error for GalleryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            GalleryError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for GalleryError {
    fn from(err: io::Error) -> Self {
        GalleryError::Io(err)
    }
}

/// Ein Medium der Galerie in der Form, die `galleryList` an die UI gibt.
/// Feldreihenfolge und Defaults entsprechen dem Objektliteral im JS.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GalleryItem {
    pub id: String,
    pub file: String,
    pub ext: String,
    pub bytes: u64,
    /// Dateizeit in Millisekunden seit der Epoche (`stat.mtimeMs` im JS).
    /// Ganze Werte werden ohne `.0` geschrieben (JS gibt `1700000000123` aus).
    #[serde(serialize_with = "number")]
    pub mtime: f64,
    pub created_at: String,
    pub prompt: String,
    pub negative: String,
    pub model_id: String,
    pub model_name: String,
    pub engine_id: String,
    pub seed: Option<Value>,
    pub steps: Option<Value>,
    pub cfg: Option<Value>,
    pub width: Option<Value>,
    pub height: Option<Value>,
    pub kind: String,
    pub elapsed_ms: Option<Value>,
    pub frames: Option<Value>,
}

/// Rückgabe von [`save_media`] / [`save_image`] (`saveMedia` im JS).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedMedia {
    pub id: String,
    pub file: String,
    pub ext: String,
    pub bytes: u64,
    pub width: Option<Value>,
    pub height: Option<Value>,
    pub seed: Option<Value>,
}

/// Rückgabe von [`image_full`] (`{ id, mime, bytes, data }` im JS).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FullImage {
    pub id: String,
    pub mime: String,
    pub bytes: u64,
    /// Data-URL: `data:<mime>;base64,<…>`.
    pub data: String,
}

/// Schreibt Zahlen wie `JSON.stringify`: integral → ohne Nachkommastellen.
fn number<S: serde::Serializer>(value: &f64, s: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        s.serialize_i64(*value as i64)
    } else {
        s.serialize_f64(*value)
    }
}

/// `meta.feld || ''` für Textfelder: fehlend/`null`/leer → leerer String.
/// Nicht-String-Skalare werden stringifiziert (JS würde sie roh durchreichen;
/// handgeschriebene Sidecars mit falschem Typ sind aber kein gültiger Zustand).
fn meta_text(meta: &Map<String, Value>, key: &str) -> String {
    match meta.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

/// `meta.seed == null ? null : meta.seed` — `null` und fehlend werden `null`,
/// alles andere wird unverändert durchgereicht.
fn present(value: Option<&Value>) -> Option<Value> {
    value.filter(|item| !item.is_null()).cloned()
}

/// `meta.feld || null` — JS-Falsy (leer, `0`, `false`, `null`) wird `null`.
fn truthy(value: Option<&Value>) -> Option<Value> {
    match value? {
        Value::Null => None,
        Value::Bool(false) => None,
        Value::String(text) if text.is_empty() => None,
        Value::Number(number) if number.as_f64() == Some(0.0) => None,
        other => Some(other.clone()),
    }
}

/// Zerlegt einen Dateinamen in ID und Endung (`path.extname` +
/// `path.basename(name, ext)`). `None`, wenn die Endung nicht in
/// [`IMAGE_EXT`] steht — Gross-/Kleinschreibung ist egal.
fn media_parts(file_name: &str) -> Option<(String, String)> {
    let raw_ext = Path::new(file_name).extension()?.to_str()?;
    let ext = format!(".{}", raw_ext.to_ascii_lowercase());
    if !IMAGE_EXT.contains(&ext.as_str()) {
        return None;
    }
    // Endung abschneiden, Schreibweise der ID bleibt erhalten.
    let id = file_name[..file_name.len() - raw_ext.len() - 1].to_string();
    Some((id, ext))
}

/// Liest `<id>.json`; fehlende, kaputte oder Nicht-Objekt-Sidecars ergeben
/// leere Metadaten (JS: `catch → {}`).
fn sidecar_meta(images_dir: &Path, id: &str) -> Map<String, Value> {
    let raw = std::fs::read_to_string(images_dir.join(format!("{id}.json"))).unwrap_or_default();
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// Endung eines Pfads in Kleinschreibung **mit** Punkt; leer, wenn keine.
fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{}", ext.to_ascii_lowercase()))
        .unwrap_or_default()
}

/// MIME-Typ wie `mimeFor` im JS; unbekannte Endung → `image/png`.
pub fn mime_for(path: &Path) -> &'static str {
    match ext_of(path).as_str() {
        ".jpg" | ".jpeg" => "image/jpeg",
        ".webp" => "image/webp",
        ".mp4" => "video/mp4",
        _ => "image/png",
    }
}

/// Byte-Grenze eines Mediums: `.mp4` → Video, alles andere → Bild.
pub fn max_bytes_for(ext: &str) -> u64 {
    if ext.eq_ignore_ascii_case(".mp4") {
        MAX_VIDEO_BYTES
    } else {
        MAX_IMAGE_BYTES
    }
}

/// Prüft die **Rohbytes** gegen die Grenze — nie die Base64-Länge.
pub fn ensure_media_size(ext: &str, bytes: u64) -> Result<(), GalleryError> {
    if bytes > max_bytes_for(ext) {
        return Err(GalleryError::ImageTooBig);
    }
    Ok(())
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|delta| delta.as_millis() as i64)
        .unwrap_or(0)
}

/// Endung wie im JS: nur `^\.[a-z0-9]{2,5}$` (case-insensitive) wird
/// übernommen, sonst `.png`. Trenner oder `..` können so nie in den
/// Dateinamen rutschen.
fn safe_ext(ext: Option<&str>) -> String {
    static EXT_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^\.[a-z0-9]{2,5}$").expect("Endungs-Muster ist gültig"));
    let raw = ext.unwrap_or("");
    if !EXT_RE.is_match(raw) {
        return ".png".to_string();
    }
    format!(".{}", raw.trim_start_matches('.').to_ascii_lowercase())
}

/// Serialisierungsfehler eines JSON-Werts (praktisch unmöglich) in einen
/// E/A-Fehler übersetzen, statt zu panicken.
fn json_error(err: serde_json::Error) -> GalleryError {
    GalleryError::Io(io::Error::new(io::ErrorKind::InvalidData, err))
}

/// `fsp.rm(pfad, { force: true })`: fehlt die Datei, ist das kein Fehler.
fn remove_file_if_present(path: &Path) -> Result<(), GalleryError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(GalleryError::Io(err)),
    }
}

/// Liste der Galerie-Medien, neueste zuerst, auf `limit` gekappt.
///
/// Wie im JS: ein nicht lesbares Verzeichnis ist eine leere Liste (kein
/// Fehler), unbekannte Endungen, ungültige IDs, Ordner und defekte Links
/// fallen weg, Metadaten kommen aus dem `<id>.json`-Sidecar.
pub fn gallery_list(images_dir: &Path, limit: usize) -> Vec<GalleryItem> {
    let Ok(entries) = std::fs::read_dir(images_dir) else {
        return Vec::new();
    };
    let mut images = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let Some((id, ext)) = media_parts(&file_name) else {
            continue;
        };
        if !image_logic::is_image_id(&id) {
            continue;
        }
        // `stat` folgt Symlinks wie im JS; `isFile()` sortiert Ordner aus.
        let Ok(stat) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if !stat.is_file() {
            continue;
        }
        let meta = sidecar_meta(images_dir, &id);
        let mtime = stat
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|delta| delta.as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        let created_at = match meta.get("createdAt") {
            Some(Value::String(text)) if !text.is_empty() => text.clone(),
            _ => benchmarks::iso_from_millis(mtime as i64),
        };
        let kind = match meta_text(&meta, "kind") {
            kind if !kind.is_empty() => kind,
            _ if ext == ".mp4" => "video".to_string(),
            _ => "image".to_string(),
        };
        images.push(GalleryItem {
            id,
            file: file_name,
            ext,
            bytes: stat.len(),
            mtime,
            created_at,
            prompt: meta_text(&meta, "prompt"),
            negative: meta_text(&meta, "negative"),
            model_id: meta_text(&meta, "modelId"),
            model_name: meta_text(&meta, "modelName"),
            engine_id: meta_text(&meta, "engineId"),
            seed: present(meta.get("seed")),
            steps: present(meta.get("steps")),
            cfg: present(meta.get("cfg")),
            width: truthy(meta.get("width")),
            height: truthy(meta.get("height")),
            kind,
            elapsed_ms: truthy(meta.get("elapsedMs")),
            frames: present(meta.get("frames")),
        });
    }
    // Wie `sort((a, b) => b.mtime - a.mtime)`: neueste zuerst, stabil.
    images.sort_by(|a, b| b.mtime.total_cmp(&a.mtime));
    images.truncate(limit);
    images
}

/// Fingerprint der Galerie: `"<anzahl>:<neueste mtime in ms>"` — im JS
/// `list.length + ':' + Math.round(newest)`. Der Renderer erkennt daran,
/// ob sich ein Neuzeichnen lohnt.
pub fn gallery_version(list: &[GalleryItem]) -> String {
    let newest = list.iter().fold(0.0_f64, |acc, item| acc.max(item.mtime));
    format!("{}:{}", list.len(), newest.round() as i64)
}

/// Legt Medium und JSON-Sidecar ab; das Sidecar ist die Galerie-Wahrheit.
///
/// Wie im JS: unbekannte Endungen werden `.png`, eine vorhandene Datei führt zu
/// einer neuen ID (bis zu acht Versuche). Abweichung zum Original: die
/// Größe wird schon beim Schreiben geprüft (dort erst beim Lesen in
/// `imageFull`/`imageData`) — sonst wäre die Videogrenze auf dem Schreibpfad
/// wirkungslos.
pub fn save_media(
    images_dir: &Path,
    bytes: &[u8],
    ext: Option<&str>,
    meta: &Map<String, Value>,
) -> Result<SavedMedia, GalleryError> {
    let safe_ext = safe_ext(ext);
    ensure_media_size(&safe_ext, bytes.len() as u64)?;
    std::fs::create_dir_all(images_dir)?;

    let mut id = image_logic::image_id();
    let mut file = format!("{id}{safe_ext}");
    for _ in 0..8 {
        if !images_dir.join(&file).exists() {
            break;
        }
        id = image_logic::image_id();
        file = format!("{id}{safe_ext}");
    }

    let kind = match meta_text(meta, "kind") {
        kind if !kind.is_empty() => kind,
        _ if safe_ext == ".mp4" => "video".to_string(),
        _ => "image".to_string(),
    };
    let created_at = benchmarks::iso_from_millis(now_millis());

    let mut payload = meta.clone();
    payload.insert("id".to_string(), json!(id.as_str()));
    payload.insert("file".to_string(), json!(file.as_str()));
    payload.insert("ext".to_string(), json!(safe_ext.as_str()));
    payload.insert("kind".to_string(), json!(kind.as_str()));
    payload.insert("createdAt".to_string(), json!(created_at.as_str()));

    std::fs::write(images_dir.join(&file), bytes)?;
    // Schlüssel liegen alphabetisch im Sidecar (`serde_json::Map` sortiert),
    // das JS schreibt Einfüge-Reihenfolge. Inhalt und Format (zwei Leerzeichen
    // pro Ebene, `JSON.stringify(payload, null, 2)`) sind gleich; beim Lesen
    // spielt die Reihenfolge keine Rolle.
    let text = serde_json::to_string_pretty(&Value::Object(payload.clone())).map_err(json_error)?;
    std::fs::write(images_dir.join(format!("{id}.json")), text)?;

    Ok(SavedMedia {
        width: truthy(payload.get("width")),
        height: truthy(payload.get("height")),
        seed: present(payload.get("seed")),
        id,
        file,
        ext: safe_ext,
        bytes: bytes.len() as u64,
    })
}

/// Bild speichern — immer als `.png`, wie `saveImage` im JS.
pub fn save_image(
    images_dir: &Path,
    bytes: &[u8],
    meta: &Map<String, Value>,
) -> Result<SavedMedia, GalleryError> {
    save_media(images_dir, bytes, Some(".png"), meta)
}

/// Defense in Depth zur Muster-Prüfung: keine Trenner, kein `..`.
fn is_plain_image_id(id: &str) -> bool {
    image_logic::is_image_id(id) && !id.contains('/') && !id.contains('\\') && !id.contains("..")
}

/// Löst eine Bilder-ID auf eine Datei im Galerie-Ordner auf (fail closed).
///
/// Zwei Hürden wie im JS: die ID muss dem Bilder-Muster entsprechen, und der
/// kanonisierte Treffer muss **direkt** im Galerie-Ordner liegen. Ein Symlink
/// nach draußen fällt damit durch; `..`-Tricks scheitern schon am Muster.
pub fn image_path(images_dir: &Path, id: &str) -> Result<PathBuf, GalleryError> {
    if !is_plain_image_id(id) {
        return Err(GalleryError::InvalidPath);
    }
    let real_dir = std::fs::canonicalize(images_dir)?;
    for ext in IMAGE_EXT {
        let candidate = real_dir.join(format!("{id}{ext}"));
        let Ok(real) = std::fs::canonicalize(&candidate) else {
            continue;
        };
        // `real === path.join(realDir, path.basename(real))`
        if real.parent() == Some(real_dir.as_path()) {
            return Ok(real);
        }
    }
    Err(GalleryError::ImageMissing { id: id.to_string() })
}

/// Volle Bilddaten als Data-URL (`data:<mime>;base64,…`), inklusive
/// Größenprüfung nach Endung.
pub fn image_full(images_dir: &Path, id: &str) -> Result<FullImage, GalleryError> {
    let file = image_path(images_dir, id)?;
    let stat = std::fs::metadata(&file)?;
    ensure_media_size(&ext_of(&file), stat.len())?;
    let data = std::fs::read(&file)?;
    let mime = mime_for(&file);
    Ok(FullImage {
        id: id.to_string(),
        mime: mime.to_string(),
        bytes: stat.len(),
        data: format!("data:{mime};base64,{}", BASE64.encode(&data)),
    })
}

/// Löscht Medium und Sidecar. Fehlt das Medium, meldet [`image_path`] das
/// (`img.error.imageMissing`) — wie im JS-Original.
pub fn delete_image(images_dir: &Path, id: &str) -> Result<String, GalleryError> {
    let file = image_path(images_dir, id)?;
    remove_file_if_present(&file)?;
    let sidecar = file
        .parent()
        .map(|dir| dir.join(format!("{id}.json")))
        .unwrap_or_else(|| images_dir.join(format!("{id}.json")));
    remove_file_if_present(&sidecar)?;
    Ok(id.to_string())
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

    #[test]
    fn engine_release_unbekannte_engine() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let err = rt
            .block_on(engine_release(&client(), "unbekannt"))
            .unwrap_err();
        assert!(matches!(err, EngineError::Unknown(_)));
        assert_eq!(err.code(), "img.error.engineUnknown");
    }

    #[test]
    fn find_engine_binary_finnt_datei() {
        let dir = scratch("engine-binary-test");
        let _ = fs::create_dir_all(dir.join("subdir"));
        fs::write(dir.join("subdir/sd-server"), b"binary").unwrap();

        let found = find_engine_binary("sd-cpp", &dir);
        assert!(found.is_some());
        assert_eq!(found.unwrap(), dir.join("subdir/sd-server"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_engine_binary_tiefe_begrenzt() {
        let dir = scratch("engine-binary-depth");
        let mut current = dir.clone();
        for i in 0..6 {
            current = current.join(format!("level{i}"));
            let _ = fs::create_dir_all(&current);
        }
        fs::write(current.join("sd-server"), b"binary").unwrap();

        // Tiefe 6 sollte nicht gefunden werden (max Tiefe 4)
        let found = find_engine_binary("sd-cpp", &dir);
        assert!(found.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_engine_lehnt_comfyui_ab() {
        let dir = scratch("engine-remove-comfyui");
        let _ = fs::create_dir_all(&dir);

        let err = remove_engine(&dir, "comfyui").unwrap_err();
        assert!(matches!(err, EngineError::Unknown(_)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_engine_unbekannte_engine() {
        let dir = scratch("engine-remove-unknown");
        let _ = fs::create_dir_all(&dir);

        // Unbekannte Engine sollte abgelehnt werden
        let err = remove_engine(&dir, "unbekannte-engine").unwrap_err();
        assert!(matches!(err, EngineError::Unknown(_)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_installed_engines_ohne_manifest() {
        let dir = scratch("engine-list-empty");
        let _ = fs::create_dir_all(&dir);

        let list = list_installed_engines(&dir);
        assert!(list.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    /* ------------------------- Galerie (Gruppe 3) ------------------------- */

    /// Feste, gültige Bilder-IDs (Muster `mh-<8 Ziffern>-<6 Ziffern>-<4–8>`).
    const ID_A: &str = "mh-20261211-101500-aaaa";
    const ID_B: &str = "mh-20261211-101600-bbbb";
    const ID_C: &str = "mh-20261211-101700-cccc";

    /// Legt eine Galerie-Datei an.
    fn leg_medium(dir: &Path, id: &str, ext: &str, bytes: &[u8]) {
        fs::write(dir.join(format!("{id}{ext}")), bytes).unwrap();
    }

    #[test]
    fn gallery_list_filtert_unbekannte_endungen() {
        let dir = scratch("galerie-endungen");
        leg_medium(&dir, ID_A, ".png", b"bild");
        leg_medium(&dir, ID_B, ".gif", b"gif");
        leg_medium(&dir, ID_C, ".txt", b"text");

        let list = gallery_list(&dir, GALLERY_LIMIT);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].ext, ".png");
        assert_eq!(list[0].file, format!("{ID_A}.png"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_list_nimmt_endung_in_grossschreibung() {
        let dir = scratch("galerie-endung-gross");
        fs::write(dir.join(format!("{ID_A}.JPG")), b"bild").unwrap();

        let list = gallery_list(&dir, GALLERY_LIMIT);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, ID_A);
        assert_eq!(list[0].ext, ".jpg");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_list_ignoriert_ungueltige_ids() {
        let dir = scratch("galerie-ids");
        fs::write(dir.join("not-an-id.png"), b"x").unwrap();
        fs::write(dir.join("mh-kaputt.png"), b"x").unwrap();
        leg_medium(&dir, ID_A, ".png", b"x");

        let list = gallery_list(&dir, GALLERY_LIMIT);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, ID_A);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_list_liest_sidecar() {
        let dir = scratch("galerie-sidecar");
        leg_medium(&dir, ID_A, ".png", b"bild");
        fs::write(
            dir.join(format!("{ID_A}.json")),
            r#"{"createdAt":"2026-12-11T10:15:00.000Z","prompt":"ein Hund","negative":"unscharf",
               "modelId":"sdxl","modelName":"SDXL","engineId":"sd-cpp","seed":42,"steps":20,
               "cfg":7.5,"width":1024,"height":768,"elapsedMs":1234,"frames":null}"#,
        )
        .unwrap();

        let list = gallery_list(&dir, GALLERY_LIMIT);
        let item = &list[0];
        assert_eq!(item.created_at, "2026-12-11T10:15:00.000Z");
        assert_eq!(item.prompt, "ein Hund");
        assert_eq!(item.negative, "unscharf");
        assert_eq!(item.model_id, "sdxl");
        assert_eq!(item.model_name, "SDXL");
        assert_eq!(item.engine_id, "sd-cpp");
        assert_eq!(item.seed, Some(json!(42)));
        assert_eq!(item.steps, Some(json!(20)));
        assert_eq!(item.cfg, Some(json!(7.5)));
        assert_eq!(item.width, Some(json!(1024)));
        assert_eq!(item.height, Some(json!(768)));
        assert_eq!(item.elapsed_ms, Some(json!(1234)));
        assert_eq!(item.frames, None);
        assert_eq!(item.kind, "image");
        assert_eq!(item.bytes, 4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_list_ohne_sidecar_nutzt_dateizeit() {
        let dir = scratch("galerie-ohne-sidecar");
        leg_medium(&dir, ID_A, ".png", b"bild");

        let item = &gallery_list(&dir, GALLERY_LIMIT)[0];
        // `createdAt` fällt auf `new Date(mtimeMs).toISOString()` zurück.
        assert_eq!(
            item.created_at,
            benchmarks::iso_from_millis(item.mtime as i64)
        );
        assert_eq!(item.created_at.len(), 24);
        assert!(item.created_at.ends_with('Z'));
        assert_eq!(item.prompt, "");
        assert_eq!(item.model_id, "");
        assert_eq!(item.seed, None);
        assert_eq!(item.width, None);
        assert_eq!(item.kind, "image");
        assert!(item.mtime > 0.0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_list_video_ohne_sidecar_ist_video() {
        let dir = scratch("galerie-video");
        leg_medium(&dir, ID_B, ".mp4", b"mp4");

        let item = &gallery_list(&dir, GALLERY_LIMIT)[0];
        assert_eq!(item.kind, "video");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_list_sortiert_neueste_zuerst_und_kappt() {
        let dir = scratch("galerie-sortierung");
        leg_medium(&dir, ID_A, ".png", b"a");
        std::thread::sleep(Duration::from_millis(20));
        leg_medium(&dir, ID_B, ".png", b"b");
        std::thread::sleep(Duration::from_millis(20));
        leg_medium(&dir, ID_C, ".png", b"c");

        let list = gallery_list(&dir, GALLERY_LIMIT);
        let ids: Vec<&str> = list.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec![ID_C, ID_B, ID_A]);

        let gekappt = gallery_list(&dir, 2);
        assert_eq!(gekappt.len(), 2);
        assert_eq!(gekappt[0].id, ID_C);
        assert!(gallery_list(&dir, 0).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_list_fehlendes_verzeichnis_ist_leer() {
        let dir = scratch("galerie-fehlt").join("gibt-es-nicht");
        assert!(gallery_list(&dir, GALLERY_LIMIT).is_empty());
    }

    #[test]
    fn gallery_version_zaehlt_und_nimmt_neueste_zeit() {
        let dir = scratch("galerie-version");
        assert_eq!(gallery_version(&[]), "0:0");

        leg_medium(&dir, ID_A, ".png", b"a");
        let list = gallery_list(&dir, GALLERY_LIMIT);
        assert_eq!(
            gallery_version(&list),
            format!("1:{}", list[0].mtime.round() as i64)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_media_schreibt_datei_und_sidecar() {
        let dir = scratch("galerie-save");
        let mut meta = Map::new();
        meta.insert("prompt".to_string(), json!("ein Hund"));
        meta.insert("seed".to_string(), json!(7));
        meta.insert("width".to_string(), json!(512));

        // Endung in Grossschreibung und mit führendem Punkt: `.PNG` → `.png`.
        let saved = save_media(&dir, b"PNGDATEN", Some(".PNG"), &meta).unwrap();
        assert!(image_logic::is_image_id(&saved.id));
        assert_eq!(saved.ext, ".png");
        assert_eq!(saved.file, format!("{}.png", saved.id));
        assert_eq!(saved.bytes, 8);
        assert_eq!(saved.width, Some(json!(512)));
        assert_eq!(saved.height, None);
        assert_eq!(saved.seed, Some(json!(7)));
        assert_eq!(fs::read(dir.join(&saved.file)).unwrap(), b"PNGDATEN");

        let raw = fs::read_to_string(dir.join(format!("{}.json", saved.id))).unwrap();
        // `JSON.stringify(payload, null, 2)`: zwei Leerzeichen pro Ebene.
        assert!(
            raw.contains("\n  \"id\""),
            "Sidecar nicht eingerückt: {raw}"
        );
        let sidecar: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(sidecar["id"], json!(saved.id));
        assert_eq!(sidecar["file"], json!(saved.file));
        assert_eq!(sidecar["ext"], json!(".png"));
        assert_eq!(sidecar["kind"], json!("image"));
        assert_eq!(sidecar["prompt"], json!("ein Hund"));
        assert!(sidecar.get("negative").is_none());
        let created = sidecar["createdAt"].as_str().unwrap();
        assert_eq!(created.len(), 24);
        assert!(created.ends_with('Z'));

        // Das frisch gespeicherte Medium steht in der Galerie.
        let list = gallery_list(&dir, GALLERY_LIMIT);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, saved.id);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_media_setzt_kind_video_fuer_mp4() {
        let dir = scratch("galerie-save-video");
        let saved = save_media(&dir, b"MP4DATEN", Some(".mp4"), &Map::new()).unwrap();
        assert_eq!(saved.ext, ".mp4");

        let raw = fs::read_to_string(dir.join(format!("{}.json", saved.id))).unwrap();
        let sidecar: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(sidecar["kind"], json!("video"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_media_ersetzt_unsichere_endung_durch_png() {
        let dir = scratch("galerie-save-endung");
        let saved = save_media(&dir, b"x", Some("../boese.exe"), &Map::new()).unwrap();
        assert_eq!(saved.ext, ".png");
        assert!(saved.file.ends_with(".png"));
        assert!(!saved.file.contains("boese"));
        assert!(dir.join(&saved.file).is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_media_lehnt_zu_grosses_bild_ab() {
        let dir = scratch("galerie-save-gross");
        let zu_gross = vec![0u8; (MAX_IMAGE_BYTES + 1) as usize];

        let err = save_media(&dir, &zu_gross, Some(".png"), &Map::new()).unwrap_err();
        assert!(matches!(err, GalleryError::ImageTooBig));
        assert_eq!(err.code(), "img.error.imageTooBig");
        // Nichts geschrieben — kein halbes Medium auf der Platte.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn grenzwerte_bild_und_video_exakt() {
        assert_eq!(MAX_IMAGE_BYTES, 40 * 1024 * 1024);
        assert_eq!(MAX_VIDEO_BYTES, 250 * 1024 * 1024);
        assert_eq!(GALLERY_LIMIT, 24);

        // Genau an der Grenze ist erlaubt, ein Byte mehr nicht.
        assert!(ensure_media_size(".png", MAX_IMAGE_BYTES).is_ok());
        assert!(ensure_media_size(".png", MAX_IMAGE_BYTES + 1).is_err());
        assert!(ensure_media_size(".jpg", MAX_IMAGE_BYTES + 1).is_err());
        assert!(ensure_media_size(".webp", MAX_IMAGE_BYTES + 1).is_err());
        assert!(ensure_media_size(".mp4", MAX_VIDEO_BYTES).is_ok());
        assert!(ensure_media_size(".mp4", MAX_VIDEO_BYTES + 1).is_err());
        // Ein Video über der Bildgrenze bleibt zulässig.
        assert!(ensure_media_size(".mp4", MAX_IMAGE_BYTES + 1).is_ok());
        assert_eq!(max_bytes_for(".MP4"), MAX_VIDEO_BYTES);
        assert_eq!(max_bytes_for(".png"), MAX_IMAGE_BYTES);
    }

    #[test]
    fn save_image_legt_png_ab() {
        let dir = scratch("galerie-save-image");
        let saved = save_image(&dir, b"\x89PNG", &Map::new()).unwrap();
        assert_eq!(saved.ext, ".png");
        assert!(dir.join(&saved.file).is_file());
        assert!(dir.join(format!("{}.json", saved.id)).is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_path_lehnt_pfadtricks_ab() {
        let dir = scratch("galerie-pfad-guard");
        for boese in [
            "",
            ".",
            "..",
            "../etc/passwd",
            "mh-20261211-101500-aaaa/../../etc/passwd",
            "mh-20261211-101500-aaaa\\..\\x",
        ] {
            let err = image_path(&dir, boese).unwrap_err();
            assert!(
                matches!(err, GalleryError::InvalidPath),
                "ID {boese:?} muss abgelehnt werden"
            );
            assert_eq!(err.code(), "error.invalidPath");
            // Auch das Löschen geht denselben Guard.
            assert!(matches!(
                delete_image(&dir, boese),
                Err(GalleryError::InvalidPath)
            ));
        }
        // Der Nachbarordner bleibt unangetastet.
        let nachbar = dir.join("nachbar");
        fs::create_dir_all(&nachbar).unwrap();
        let _ = image_path(&dir, "../nachbar");
        assert!(nachbar.is_dir());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_path_findet_erlaubte_endungen() {
        let dir = scratch("galerie-pfad-endungen");
        for ext in IMAGE_EXT {
            leg_medium(&dir, ID_A, ext, b"x");
        }
        // Reihenfolge wie `IMAGE_EXT`: `.png` gewinnt.
        let pfad = image_path(&dir, ID_A).unwrap();
        assert!(pfad.ends_with(format!("{ID_A}.png")));
        assert!(pfad.is_absolute());

        let webp = scratch("galerie-pfad-webp");
        leg_medium(&webp, ID_B, ".webp", b"x");
        assert!(image_path(&webp, ID_B)
            .unwrap()
            .ends_with(format!("{ID_B}.webp")));

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&webp);
    }

    #[test]
    fn image_path_meldet_fehlendes_bild() {
        let dir = scratch("galerie-pfad-fehlt");
        let err = image_path(&dir, ID_A).unwrap_err();
        assert!(matches!(err, GalleryError::ImageMissing { .. }));
        assert_eq!(err.code(), "img.error.imageMissing");
        assert_eq!(err.params(), Some(json!({ "id": ID_A })));

        // Fehlt der Galerie-Ordner selbst, ist das ein E/A-Fehler, kein "Bild weg".
        let ohne = scratch("galerie-pfad-ordner-fehlt").join("nix");
        assert!(matches!(image_path(&ohne, ID_A), Err(GalleryError::Io(_))));

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn image_path_verweigert_symlink_nach_aussen() {
        let dir = scratch("galerie-pfad-symlink");
        let aussen = scratch("galerie-pfad-symlink-aussen");
        let ziel = aussen.join("geheim.png");
        fs::write(&ziel, b"geheim").unwrap();
        std::os::unix::fs::symlink(&ziel, dir.join(format!("{ID_A}.png"))).unwrap();

        let err = image_path(&dir, ID_A).unwrap_err();
        assert!(matches!(err, GalleryError::ImageMissing { .. }));
        // Die Datei außerhalb bleibt unangetastet.
        assert!(ziel.is_file());

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&aussen);
    }

    #[test]
    fn image_full_liefert_data_url() {
        let dir = scratch("galerie-full");
        leg_medium(&dir, ID_A, ".png", b"PNG");

        let full = image_full(&dir, ID_A).unwrap();
        assert_eq!(full.id, ID_A);
        assert_eq!(full.mime, "image/png");
        assert_eq!(full.bytes, 3);
        assert_eq!(full.data, "data:image/png;base64,UE5H");

        let video = scratch("galerie-full-video");
        leg_medium(&video, ID_B, ".mp4", b"MP4");
        let full = image_full(&video, ID_B).unwrap();
        assert_eq!(full.mime, "video/mp4");
        assert!(full.data.starts_with("data:video/mp4;base64,"));

        let jpg = scratch("galerie-full-jpg");
        leg_medium(&jpg, ID_C, ".jpeg", b"J");
        assert_eq!(image_full(&jpg, ID_C).unwrap().mime, "image/jpeg");

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&video);
        let _ = fs::remove_dir_all(&jpg);
    }

    #[test]
    fn image_full_lehnt_zu_grosse_datei_ab() {
        let dir = scratch("galerie-full-gross");
        // Sparse-Datei: Größe ohne echte Bytes auf der Platte.
        fs::File::create(dir.join(format!("{ID_A}.png")))
            .unwrap()
            .set_len(MAX_IMAGE_BYTES + 1)
            .unwrap();

        let err = image_full(&dir, ID_A).unwrap_err();
        assert!(matches!(err, GalleryError::ImageTooBig));
        assert_eq!(err.code(), "img.error.imageTooBig");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_image_loescht_datei_und_sidecar() {
        let dir = scratch("galerie-delete");
        leg_medium(&dir, ID_A, ".png", b"a");
        leg_medium(&dir, ID_B, ".png", b"b");
        fs::write(dir.join(format!("{ID_A}.json")), "{}").unwrap();
        fs::write(dir.join(format!("{ID_B}.json")), "{}").unwrap();

        assert_eq!(delete_image(&dir, ID_A).unwrap(), ID_A);
        assert!(!dir.join(format!("{ID_A}.png")).exists());
        assert!(!dir.join(format!("{ID_A}.json")).exists());
        // Der Nachbar bleibt vollständig erhalten.
        assert!(dir.join(format!("{ID_B}.png")).is_file());
        assert!(dir.join(format!("{ID_B}.json")).is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_image_meldet_fehlendes_bild() {
        let dir = scratch("galerie-delete-fehlt");
        let err = delete_image(&dir, ID_A).unwrap_err();
        assert!(matches!(err, GalleryError::ImageMissing { .. }));
        assert_eq!(err.code(), "img.error.imageMissing");
    }

    #[test]
    fn gallery_item_serialisiert_im_js_format() {
        let item = GalleryItem {
            id: ID_A.to_string(),
            file: format!("{ID_A}.png"),
            ext: ".png".to_string(),
            bytes: 3,
            mtime: 1_700_000_000_123.0,
            created_at: "2026-12-11T10:15:00.000Z".to_string(),
            prompt: String::new(),
            negative: String::new(),
            model_id: String::new(),
            model_name: String::new(),
            engine_id: String::new(),
            seed: None,
            steps: None,
            cfg: None,
            width: None,
            height: None,
            kind: "image".to_string(),
            elapsed_ms: None,
            frames: None,
        };

        let text = serde_json::to_string(&item).unwrap();
        // Ganze Millisekunden ohne `.0`, wie `JSON.stringify`.
        assert!(text.contains("\"mtime\":1700000000123,"), "{text}");
        assert!(text.contains("\"createdAt\":\"2026-12-11T10:15:00.000Z\""));
        assert!(text.contains("\"modelId\":\"\""), "camelCase fehlt: {text}");
        assert!(text.contains("\"elapsedMs\":null"));

        let mut gebrochen = item.clone();
        gebrochen.mtime = 1_700_000_000_123.5;
        let text = serde_json::to_string(&gebrochen).unwrap();
        assert!(text.contains("\"mtime\":1700000000123.5,"), "{text}");
    }
}
