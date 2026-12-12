//! Modell-Download-Orchestrierung — portiert 1:1 aus `electron/models.js`
//! (`downloadModel`, `downloadOnnxModel`).
//!
//! Die niedrigen Bausteine liegen woanders: der einzelne Datei-Download in
//! [`crate::download`], die Prüfsumme in [`crate::integrity`], die Dateilisten
//! in [`crate::hf`] / [`crate::catalog`]. Hier werden sie zu dem Ablauf
//! zusammengesetzt, den die App für `models:download` braucht:
//!
//! * GGUF: Split-Gruppe in `<modelsDir>/<org__repo>/`, jede Teil-Datei nach
//!   `<datei>.part`, Größe prüfen, Hash prüfen, umbenennen.
//! * ONNX: alle Dateien flach nach `<modelsDir>/<repo-name>/`.
//!
//! Reihenfolge wie im Original: **Größe zuerst (billig), dann zwingend der
//! Hash**. Eine gleich große, aber manipulierte Datei darf nie als Modell
//! durchgehen — deshalb ist ein fehlender Digest ein Fehler (fail closed).

use std::io;
use std::path::{Path, PathBuf};

use reqwest::Client;
use serde::Serialize;
use serde_json::Value;

use crate::catalog::FileGroup;
use crate::download::{self, DownloadError};
use crate::hf::{self, HfError};
use crate::integrity::{self, Expected, IntegrityError};

/// Ein Fortschrittsereignis — dieselbe Form wie das Objekt, das die JS-Fassung
/// an `onProgress` gibt (`phase` unterscheidet Start/Verlauf von `done`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    /// `"download"` oder `"done"`.
    pub phase: &'static str,
    pub download_id: Option<String>,
    pub repo: String,
    pub file: String,
    /// GGUF: alle Teil-Dateien der Gruppe.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts: Option<Vec<String>>,
    /// ONNX: Anzahl der Dateien im Ordner.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<usize>,
    pub received: u64,
    pub file_total: u64,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub percent: Option<f64>,
}

/// Fehler des Modell-Downloads. `code()` liefert den i18n-Schlüssel.
#[derive(Debug)]
pub enum ModelDownloadError {
    /// Die angeforderte Datei steht nicht im Repo (`error.fileNotInRepo`).
    FileNotInRepo { file: String },
    /// GGUF-Datei hat eine andere Größe als angekündigt (`error.downloadIncomplete`).
    Incomplete { got_gb: String, expected_gb: String },
    /// ONNX-Ordner enthält keine passenden Dateien (`error.onnxFilesMissing`).
    OnnxFilesMissing { repo: String, sub: String },
    /// ONNX-Datei hat eine andere Größe als angekündigt
    /// (`error.onnxDownloadIncomplete`).
    OnnxIncomplete {
        file: String,
        got_mb: String,
        expected_mb: String,
    },
    /// Metadaten-Abruf gescheitert.
    Hf(HfError),
    /// Einzel-Download gescheitert.
    Download(DownloadError),
    /// Prüfsumme fehlt oder weicht ab.
    Integrity(IntegrityError),
    /// Dateisystemfehler (mkdir, Größe der Zieldatei).
    Io(io::Error),
}

impl ModelDownloadError {
    /// i18n-Schlüssel der Meldung.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::FileNotInRepo { .. } => "error.fileNotInRepo",
            Self::Incomplete { .. } => "error.downloadIncomplete",
            Self::OnnxFilesMissing { .. } => "error.onnxFilesMissing",
            Self::OnnxIncomplete { .. } => "error.onnxDownloadIncomplete",
            Self::Hf(err) => err.code(),
            Self::Download(err) => err.key(),
            Self::Integrity(err) => err.code(),
            Self::Io(_) => "error.io",
        }
    }

    /// Platzhalter der Meldung; `None`, wenn der Schlüssel keine braucht.
    #[must_use]
    pub fn params(&self) -> Option<Value> {
        match self {
            Self::FileNotInRepo { file } => Some(serde_json::json!({ "file": file })),
            Self::Incomplete {
                got_gb,
                expected_gb,
            } => Some(serde_json::json!({ "got": got_gb, "expected": expected_gb })),
            Self::OnnxFilesMissing { repo, sub } => {
                Some(serde_json::json!({ "repo": repo, "sub": sub }))
            }
            Self::OnnxIncomplete {
                file,
                got_mb,
                expected_mb,
            } => Some(serde_json::json!({ "file": file, "got": got_mb, "expected": expected_mb })),
            Self::Hf(err) => err.params(),
            Self::Download(err) => err
                .status()
                .map(|status| serde_json::json!({ "status": status })),
            Self::Integrity(_) | Self::Io(_) => None,
        }
    }
}

impl std::fmt::Display for ModelDownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FileNotInRepo { file } => write!(f, "Datei {file} steht nicht im Repo"),
            Self::Incomplete {
                got_gb,
                expected_gb,
            } => write!(
                f,
                "Download unvollständig: {got_gb} GB von {expected_gb} GB"
            ),
            Self::OnnxFilesMissing { repo, sub } => {
                write!(f, "ONNX-Ordner {repo}/{sub} enthält keine Modell-Dateien")
            }
            Self::OnnxIncomplete {
                file,
                got_mb,
                expected_mb,
            } => write!(f, "Datei {file}: {got_mb} MB von {expected_mb} MB"),
            Self::Hf(err) => write!(f, "HF-Abruf fehlgeschlagen: {}", err.code()),
            Self::Download(err) => write!(f, "Download fehlgeschlagen: {err}"),
            Self::Integrity(err) => write!(f, "Prüfsumme: {err}"),
            Self::Io(err) => write!(f, "Dateizugriff fehlgeschlagen: {err}"),
        }
    }
}

impl std::error::Error for ModelDownloadError {}

impl From<HfError> for ModelDownloadError {
    fn from(err: HfError) -> Self {
        Self::Hf(err)
    }
}

impl From<DownloadError> for ModelDownloadError {
    fn from(err: DownloadError) -> Self {
        Self::Download(err)
    }
}

impl From<IntegrityError> for ModelDownloadError {
    fn from(err: IntegrityError) -> Self {
        Self::Integrity(err)
    }
}

impl From<io::Error> for ModelDownloadError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Ergebnis eines GGML-Downloads (Form wie im JS-Rückgabewert).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelDownload {
    pub repo: String,
    pub file: String,
    pub path: std::path::PathBuf,
    pub parts: Vec<std::path::PathBuf>,
    pub size_bytes: u64,
    pub size_label: Option<String>,
}

/// Ergebnis eines ONNX-Ordner-Downloads (Form wie im JS-Rückgabewert).
#[derive(Debug, Clone, PartialEq)]
pub struct OnnxDownload {
    pub repo: String,
    /// Im Original immer `true` — die UI erkennt ONNX-Modelle daran.
    pub is_onnx: bool,
    pub onnx_sub: Option<String>,
    pub file: String,
    pub path: std::path::PathBuf,
    pub dir: std::path::PathBuf,
    pub bytes: u64,
    pub total: u64,
    pub files: usize,
    pub size_bytes: u64,
    pub size_label: String,
}

/// Download-URL einer Repo-Datei gegen eine beliebige Basis (Tests: lokaler
/// Server). Entspricht `` `${HF}/${repo}/resolve/main/${encodePath(p)}?download=true` ``.
#[must_use]
pub fn resolve_url(base: &str, repo: &str, path: &str) -> String {
    format!(
        "{}/{repo}/resolve/main/{}?download=true",
        base.trim_end_matches('/'),
        download::encode_path(path)
    )
}

/// `path.basename` für Repo-Pfade (immer `/`-getrennt).
fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn gb(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / 1_073_741_824.0)
}

fn mb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

/// Lädt ein GGUF-Modell (Split-Gruppe) nach `<models_dir>/<org__repo>/`.
///
/// Ablauf wie `downloadModel` im Original: Dateiliste holen, Gruppe suchen,
/// jede Teil-Datei nach `<datei>.part` laden, Größe prüfen, Hash prüfen,
/// umbenennen; Fortschritt wird über den Byte-Zähler der Gruppe gemeldet.
pub async fn download_model(
    client: &Client,
    base: &str,
    repo: &str,
    file: &str,
    models_dir: &Path,
    download_id: Option<&str>,
    on_progress: &mut dyn FnMut(DownloadProgress),
) -> Result<ModelDownload, ModelDownloadError> {
    let info = hf::repo_files(client, base, repo).await?;
    let entry: &FileGroup = info
        .files
        .files
        .iter()
        .find(|group| group.name == file)
        .ok_or_else(|| ModelDownloadError::FileNotInRepo {
            file: file.to_string(),
        })?;
    let parts: Vec<String> = if entry.parts.is_empty() {
        vec![entry.name.clone()]
    } else {
        entry.parts.clone()
    };
    let folder = models_dir.join(download::repo_folder_name(repo));
    tokio::fs::create_dir_all(&folder).await?;

    let total_expected = entry.size;
    let mut done_bytes: u64 = 0;
    for part in &parts {
        let url = resolve_url(base, repo, part);
        let final_path = folder.join(base_name(part));
        let part_path = download::part_path(&final_path);
        let meta = info.files.all_files.iter().find(|f| f.name == *part);
        let size = meta.map_or(0, |m| m.size);

        on_progress(DownloadProgress {
            phase: "download",
            download_id: download_id.map(str::to_string),
            repo: repo.to_string(),
            file: part.clone(),
            parts: Some(parts.clone()),
            files: None,
            received: 0,
            file_total: size,
            done_bytes,
            total_bytes: total_expected,
            percent: (total_expected > 0)
                .then(|| (done_bytes as f64 / total_expected as f64) * 100.0),
        });

        let res = download::download_to_file(client, &url, &part_path, true, |p| {
            on_progress(DownloadProgress {
                phase: "download",
                download_id: download_id.map(str::to_string),
                repo: repo.to_string(),
                file: part.clone(),
                parts: Some(parts.clone()),
                files: None,
                received: p.received,
                file_total: p.total.unwrap_or(size),
                done_bytes: done_bytes + p.received,
                total_bytes: total_expected,
                percent: if total_expected > 0 {
                    Some(
                        ((done_bytes + p.received) as f64 / total_expected as f64 * 100.0)
                            .min(100.0),
                    )
                } else {
                    p.percent.map(f64::from)
                },
            });
        })
        .await?;

        // Größe zuerst (billig), dann zwingend der Inhalts-Hash.
        if !res.already_complete && size > 0 && res.bytes != size {
            return Err(ModelDownloadError::Incomplete {
                got_gb: gb(res.bytes),
                expected_gb: gb(size),
            });
        }
        let expected = Expected {
            sha256: meta.and_then(|m| m.sha256.as_deref()),
            blob_id: meta.and_then(|m| m.blob_id.as_deref()),
        };
        integrity::verify_download(&part_path, &expected, part)?;
        // Wie im Original: ein Rename-Fehler (Ziel existiert schon) ist kein
        // Abbruch — der Inhalt wurde gerade geprüft.
        let _ = tokio::fs::rename(&part_path, &final_path).await;
        done_bytes += if size > 0 {
            size
        } else {
            download::file_len(&final_path)
        };
    }

    on_progress(DownloadProgress {
        phase: "done",
        download_id: download_id.map(str::to_string),
        repo: repo.to_string(),
        file: file.to_string(),
        parts: None,
        files: None,
        received: done_bytes,
        file_total: total_expected,
        done_bytes,
        total_bytes: total_expected,
        percent: Some(100.0),
    });

    let part_paths: Vec<PathBuf> = parts.iter().map(|p| folder.join(base_name(p))).collect();
    Ok(ModelDownload {
        repo: repo.to_string(),
        file: entry.name.clone(),
        path: part_paths[0].clone(),
        parts: part_paths,
        size_bytes: entry.size,
        size_label: entry.size_label.clone(),
    })
}

/// Lädt ein ONNX-/GenAI-Modell als kompletten Ordner flach nach
/// `<models_dir>/<letzter-Repo-Teil>/`.
///
/// `onnx_sub = Some(unterordner)` lädt nur diesen Unterordner;
/// `None`/leer lädt den Repo-Root ohne Doku/Logs (Ryzen-AI-Builds).
pub async fn download_onnx_model(
    client: &Client,
    base: &str,
    repo: &str,
    onnx_sub: Option<&str>,
    models_dir: &Path,
    download_id: Option<&str>,
    on_progress: &mut dyn FnMut(DownloadProgress),
) -> Result<OnnxDownload, ModelDownloadError> {
    let info = hf::onnx_repo_files(client, base, repo, onnx_sub).await?;
    let flat = info.onnx_sub.is_none();
    if info.files.is_empty() {
        return Err(ModelDownloadError::OnnxFilesMissing {
            repo: repo.to_string(),
            sub: if flat {
                "root".to_string()
            } else {
                onnx_sub.unwrap_or("root").to_string()
            },
        });
    }

    let dir_name = repo.rsplit('/').next().unwrap_or(repo);
    let folder = models_dir.join(dir_name);
    tokio::fs::create_dir_all(&folder).await?;

    let total_bytes: u64 = info.files.iter().map(|f| f.size).sum();
    let file_count = info.files.len();

    let mut done_bytes: u64 = 0;
    for f in &info.files {
        let url = resolve_url(base, repo, &f.repo_path);
        let dest = folder.join(&f.name);

        on_progress(DownloadProgress {
            phase: "download",
            download_id: download_id.map(str::to_string),
            repo: repo.to_string(),
            file: f.name.clone(),
            parts: None,
            files: Some(file_count),
            received: 0,
            file_total: f.size,
            done_bytes,
            total_bytes,
            percent: (total_bytes > 0).then(|| (done_bytes as f64 / total_bytes as f64) * 100.0),
        });

        let res = download::download_to_file(client, &url, &dest, true, |p| {
            on_progress(DownloadProgress {
                phase: "download",
                download_id: download_id.map(str::to_string),
                repo: repo.to_string(),
                file: f.name.clone(),
                parts: None,
                files: Some(file_count),
                received: p.received,
                file_total: p.total.unwrap_or(f.size),
                done_bytes: done_bytes + p.received,
                total_bytes,
                percent: if total_bytes > 0 {
                    Some(((done_bytes + p.received) as f64 / total_bytes as f64 * 100.0).min(100.0))
                } else {
                    p.percent.map(f64::from)
                },
            });
        })
        .await?;

        let got = if res.already_complete {
            f.size
        } else {
            res.bytes
        };
        if f.size > 0 && got != f.size {
            return Err(ModelDownloadError::OnnxIncomplete {
                file: f.name.clone(),
                got_mb: mb(got),
                expected_mb: mb(f.size),
            });
        }
        // Gleiche Integritätspflicht wie bei GGUF.
        let expected = Expected {
            sha256: f.sha256.as_deref(),
            blob_id: f.blob_id.as_deref(),
        };
        integrity::verify_download(&dest, &expected, &f.name)?;
        done_bytes += if f.size > 0 { f.size } else { got };
    }

    on_progress(DownloadProgress {
        phase: "done",
        download_id: download_id.map(str::to_string),
        repo: repo.to_string(),
        file: dir_name.to_string(),
        parts: None,
        files: Some(file_count),
        received: done_bytes,
        file_total: total_bytes,
        done_bytes,
        total_bytes,
        percent: Some(100.0),
    });

    Ok(OnnxDownload {
        repo: repo.to_string(),
        is_onnx: true,
        onnx_sub: info.onnx_sub.clone(),
        file: dir_name.to_string(),
        path: folder.clone(),
        dir: folder,
        bytes: done_bytes,
        total: total_bytes,
        files: file_count,
        size_bytes: total_bytes,
        size_label: format!("{} GB", gb(total_bytes)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_https;
    use crate::test_https::response;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Ein winziger HTTP/1.1-Server auf Loopback. `handler` bekommt den
    /// Request-Pfad (inkl. Query) und liefert `(status, content_type, body)`.
    struct TestServer {
        base: String,
    }

    async fn serve<F>(requests: usize, handler: F) -> TestServer
    where
        F: Fn(&str) -> (u16, &'static str, Vec<u8>) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            for _ in 0..requests {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    match socket.read(&mut chunk).await {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let path = head
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let (status, ctype, body) = handler(&path);
                let head = format!(
                    "HTTP/1.1 {status} {}\r\nConnection: close\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n\r\n",
                    status_text(status),
                    body.len()
                );
                let mut bytes = head.into_bytes();
                bytes.extend_from_slice(&body);
                let _ = socket.write_all(&bytes).await;
                let _ = socket.shutdown().await;
            }
        });
        TestServer {
            base: format!("http://{addr}"),
        }
    }

    fn status_text(status: u16) -> &'static str {
        match status {
            200 => "OK",
            404 => "Not Found",
            _ => "Status",
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mh-modeldl-{}-{}-{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        format!("{:x}", hasher.finalize())
    }

    fn siblings_json(entries: &[(&str, &[u8], Option<String>)]) -> Vec<u8> {
        let siblings: Vec<Value> = entries
            .iter()
            .map(|(name, body, sha)| {
                let mut item = serde_json::json!({
                    "rfilename": name,
                    "size": body.len(),
                });
                if let Some(sha) = sha {
                    item["lfs"] = serde_json::json!({ "sha256": sha, "size": body.len() });
                }
                item
            })
            .collect();
        serde_json::to_vec(&serde_json::json!({ "siblings": siblings })).unwrap()
    }

    #[tokio::test]
    async fn ggml_download_schreibt_datei_mit_hashpruefung_und_fortschritt() {
        let body = b"harbor-model-bytes".to_vec();
        let sha = sha256_hex(&body);
        let meta = siblings_json(&[("model-q4.gguf", &body, Some(sha))]);
        let served = body.clone();
        let server = serve(4, move |path| {
            if path.starts_with("/api/models/org/repo") {
                (200, "application/json", meta.clone())
            } else if path.contains("/resolve/main/model-q4.gguf") {
                (200, "application/octet-stream", served.clone())
            } else {
                (404, "text/plain", Vec::new())
            }
        })
        .await;
        let dir = scratch("gguf-ok");

        let mut seen = Vec::new();
        let result = download_model(
            &download::client(),
            &server.base,
            "org/repo",
            "model-q4.gguf",
            &dir,
            Some("dl-1"),
            &mut |p| seen.push(p),
        )
        .await
        .expect("Download muss gelingen");

        let expected_path = dir.join("org__repo").join("model-q4.gguf");
        assert_eq!(result.path, expected_path);
        assert_eq!(result.file, "model-q4.gguf");
        assert_eq!(result.size_bytes, body.len() as u64);
        assert_eq!(std::fs::read(&expected_path).unwrap(), body);
        // `.part` ist nach dem Umbenennen weg.
        assert!(!download::part_path(&expected_path).exists());
        assert_eq!(seen.first().unwrap().phase, "download");
        assert_eq!(seen.first().unwrap().received, 0);
        let last = seen.last().unwrap();
        assert_eq!(last.phase, "done");
        assert_eq!(last.percent, Some(100.0));
        assert_eq!(last.download_id.as_deref(), Some("dl-1"));
        // Fortschritt wurde monoton über die Gruppengröße gerechnet.
        let mid = seen
            .iter()
            .find(|p| p.phase == "download" && p.received > 0)
            .expect("mindestens ein Byte-Fortschritt");
        assert!(mid.percent.unwrap() > 0.0 && mid.percent.unwrap() <= 100.0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn unbekannte_datei_meldet_datei_nicht_im_repo() {
        let meta = siblings_json(&[("anders.gguf", b"x", None)]);
        let server = serve(1, move |_| (200, "application/json", meta.clone())).await;
        let dir = scratch("gguf-missing");

        let err = download_model(
            &download::client(),
            &server.base,
            "org/repo",
            "model-q4",
            &dir,
            None,
            &mut |_| {},
        )
        .await
        .unwrap_err();

        assert!(matches!(err, ModelDownloadError::FileNotInRepo { .. }));
        assert_eq!(err.code(), "error.fileNotInRepo");
        assert_eq!(
            err.params(),
            Some(serde_json::json!({ "file": "model-q4" }))
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn falsche_groesse_bricht_ab_bevor_der_hash_geprueft_wird() {
        // Angekündigt: 4096 Bytes mit korrektem Hash; geliefert: 5 Bytes.
        let announced = vec![7u8; 4096];
        let meta = siblings_json(&[("model.gguf", &announced, Some(sha256_hex(&announced)))]);
        let server = serve(2, move |path| {
            if path.starts_with("/api/models/") {
                (200, "application/json", meta.clone())
            } else {
                (200, "application/octet-stream", b"kurz!".to_vec())
            }
        })
        .await;
        let dir = scratch("gguf-short");

        let err = download_model(
            &download::client(),
            &server.base,
            "org/repo",
            "model.gguf",
            &dir,
            None,
            &mut |_| {},
        )
        .await
        .unwrap_err();

        assert!(
            matches!(err, ModelDownloadError::Incomplete { .. }),
            "{err}"
        );
        assert_eq!(err.code(), "error.downloadIncomplete");
        let params = err.params().unwrap();
        // Beide Werte sind GB-Strings mit zwei Nachkommastellen (`toFixed(2)`).
        let got = params["got"].as_str().expect("got ist ein String");
        let expected = params["expected"]
            .as_str()
            .expect("expected ist ein String");
        assert_eq!(got.split('.').nth(1).map(str::len), Some(2), "{got}");
        assert_eq!(
            expected.split('.').nth(1).map(str::len),
            Some(2),
            "{expected}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn fehlender_digest_wird_fail_closed_abgelehnt() {
        let body = b"ohne-hash".to_vec();
        let meta = siblings_json(&[("model.gguf", &body, None)]);
        let served = body.clone();
        let server = serve(2, move |path| {
            if path.starts_with("/api/models/") {
                (200, "application/json", meta.clone())
            } else {
                (200, "application/octet-stream", served.clone())
            }
        })
        .await;
        let dir = scratch("gguf-nodigest");

        let err = download_model(
            &download::client(),
            &server.base,
            "org/repo",
            "model.gguf",
            &dir,
            None,
            &mut |_| {},
        )
        .await
        .unwrap_err();

        assert!(
            matches!(
                err,
                ModelDownloadError::Integrity(IntegrityError::DigestMissing { .. })
            ),
            "{err}"
        );
        assert_eq!(err.code(), "error.digestMissing");
        // Die ungeprüfte Datei darf nicht als Modell liegen bleiben.
        assert!(!dir.join("org__repo").join("model.gguf").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn onnx_download_legt_allel_dateien_flach_ab() {
        let weights = b"onnx-weights".to_vec();
        let config = b"{\"model\":true}".to_vec();
        let meta = siblings_json(&[
            (
                "cpu_and_mobile/model.onnx",
                &weights,
                Some(sha256_hex(&weights)),
            ),
            (
                "cpu_and_mobile/genai_config.json",
                &config,
                Some(sha256_hex(&config)),
            ),
            ("README.md", b"doku", None),
        ]);
        let weights_served = weights.clone();
        let config_served = config.clone();
        let server = serve(3, move |path| {
            if path.starts_with("/api/models/") {
                (200, "application/json", meta.clone())
            } else if path.contains("model.onnx") {
                (200, "application/octet-stream", weights_served.clone())
            } else if path.contains("genai_config.json") {
                (200, "application/octet-stream", config_served.clone())
            } else {
                (404, "text/plain", Vec::new())
            }
        })
        .await;
        let dir = scratch("onnx-ok");

        let mut seen = Vec::new();
        let result = download_onnx_model(
            &download::client(),
            &server.base,
            "amd/Sample-onnx",
            Some("cpu_and_mobile"),
            &dir,
            None,
            &mut |p| seen.push(p),
        )
        .await
        .expect("ONNX-Download muss gelingen");

        let folder = dir.join("Sample-onnx");
        assert_eq!(result.path, folder);
        assert_eq!(result.files, 2, "README.md gehört nicht dazu");
        assert_eq!(std::fs::read(folder.join("model.onnx")).unwrap(), weights);
        assert_eq!(
            std::fs::read(folder.join("genai_config.json")).unwrap(),
            config
        );
        assert!(!folder.join("README.md").exists());
        assert_eq!(result.total, (weights.len() + config.len()) as u64);
        let last = seen.last().unwrap();
        assert_eq!(last.phase, "done");
        assert_eq!(last.files, Some(2));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn onnx_ohne_passende_dateien_meldet_klaren_fehler() {
        let meta = siblings_json(&[("README.md", b"nur doku", None)]);
        let server = serve(1, move |_| (200, "application/json", meta.clone())).await;
        let dir = scratch("onnx-empty");

        let err = download_onnx_model(
            &download::client(),
            &server.base,
            "amd/Leer",
            None,
            &dir,
            None,
            &mut |_| {},
        )
        .await
        .unwrap_err();

        assert!(matches!(err, ModelDownloadError::OnnxFilesMissing { .. }));
        assert_eq!(err.code(), "error.onnxFilesMissing");
        let params = err.params().unwrap();
        assert_eq!(params["repo"], "amd/Leer");
        assert_eq!(params["sub"], "root");
        std::fs::remove_dir_all(&dir).ok();
    }

    /* ------ Paritaet zu test/download-security.test.js (Modell-Pfad) ------ */
    //
    // Im Original laufen die drei Resume-Regressionen je einmal gegen
    // `backends.downloadToFile` und einmal gegen `models.downloadFile`. Im Port
    // teilen sich beide Aufrufer `download::download_to_file`; die Faelle hier
    // belegen, dass der Modell-Pfad (Dateiliste → Teildatei → Hash → Umbenennen)
    // diese Semantik wirklich durchreicht und nicht auf halbem Weg verliert.

    /// Range ignoriert (200): die Teildatei wird ersetzt, nicht aneinandergehaengt.
    #[tokio::test]
    async fn modell_download_ignoriert_einen_ignorierten_range_header() {
        let body = vec![0x41u8; 1000];
        let served = body.clone();
        let meta = siblings_json(&[("model.gguf", &body, Some(sha256_hex(&body)))]);
        let server = test_https::spawn_server(move |head| {
            if head.starts_with("GET /api/models/") {
                response("200 OK", &[("Content-Type", "application/json")], &meta)
            } else {
                // Der Server ignoriert den Range-Header und liefert alles.
                response("200 OK", &[], &served)
            }
        })
        .await;
        let dir = scratch("gguf-range-ignored");
        let folder = dir.join("org__repo");
        std::fs::create_dir_all(&folder).expect("Modellordner");
        let part = download::part_path(folder.join("model.gguf"));
        std::fs::write(&part, vec![0x42u8; 100]).expect("Teildatei");

        let result = download_model(
            &test_https::client(),
            &server.url(""),
            "org/repo",
            "model.gguf",
            &dir,
            None,
            &mut |_| {},
        )
        .await
        .expect("Download muss gelingen");

        let final_path = folder.join("model.gguf");
        assert_eq!(result.size_bytes, 1000);
        assert_eq!(
            std::fs::read(&final_path).expect("Datei"),
            body,
            "200 ersetzt die Teildatei, statt sie um die alten 100 Bytes zu verlaengern"
        );
        assert!(!part.exists(), ".part ist nach dem Umbenennen weg");
        assert!(
            server
                .requests()
                .iter()
                .any(|head| head.to_lowercase().contains("range: bytes=100-")),
            "der Resume-Header ging raus: {:?}",
            server.requests()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Echte Fortsetzung (206): nur der Rest wird geholt und angehaengt.
    #[tokio::test]
    async fn modell_download_setzt_eine_echte_206_fortsetzung_fort() {
        let body: Vec<u8> = (0..400u32).map(|i| (i % 251) as u8).collect();
        let tail = body[100..].to_vec();
        let full = body.clone();
        let meta = siblings_json(&[("model.gguf", &body, Some(sha256_hex(&body)))]);
        let server = test_https::spawn_server(move |head| {
            if head.starts_with("GET /api/models/") {
                response("200 OK", &[("Content-Type", "application/json")], &meta)
            } else if head.to_lowercase().contains("range: bytes=100-") {
                response(
                    "206 Partial Content",
                    &[("Content-Range", "bytes 100-399/400")],
                    &tail,
                )
            } else {
                response("200 OK", &[], &full)
            }
        })
        .await;
        let dir = scratch("gguf-resume");
        let folder = dir.join("org__repo");
        std::fs::create_dir_all(&folder).expect("Modellordner");
        let part = download::part_path(folder.join("model.gguf"));
        std::fs::write(&part, &body[..100]).expect("Teildatei");

        let result = download_model(
            &test_https::client(),
            &server.url(""),
            "org/repo",
            "model.gguf",
            &dir,
            None,
            &mut |_| {},
        )
        .await
        .expect("Download muss gelingen");

        let final_path = folder.join("model.gguf");
        assert_eq!(result.size_bytes, 400);
        assert_eq!(std::fs::read(&final_path).expect("Datei"), body);
        assert!(server
            .requests()
            .iter()
            .any(|head| head.to_lowercase().contains("range: bytes=100-")));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Relativer Redirect der Datei-URL wird gegen die Basis aufgeloest.
    #[tokio::test]
    async fn modell_download_loest_einen_relativen_redirect_auf() {
        let body = b"redirect-nutzlast".to_vec();
        let served = body.clone();
        let meta = siblings_json(&[("model.gguf", &body, Some(sha256_hex(&body)))]);
        let server = test_https::spawn_server(move |head| {
            if head.starts_with("GET /api/models/") {
                response("200 OK", &[("Content-Type", "application/json")], &meta)
            } else if head.starts_with("GET /org/repo/resolve/main/model.gguf") {
                response("302 Found", &[("Location", "/spiegel/model.gguf")], &[])
            } else {
                response("200 OK", &[], &served)
            }
        })
        .await;
        let dir = scratch("gguf-redirect");

        let result = download_model(
            &test_https::client(),
            &server.url(""),
            "org/repo",
            "model.gguf",
            &dir,
            None,
            &mut |_| {},
        )
        .await
        .expect("Download muss gelingen");

        let final_path = dir.join("org__repo").join("model.gguf");
        assert_eq!(result.size_bytes, body.len() as u64);
        assert_eq!(std::fs::read(&final_path).expect("Datei"), body);
        let requests = server.requests();
        assert_eq!(
            requests.len(),
            3,
            "Dateiliste, Redirect und Zielanfrage: {requests:?}"
        );
        assert!(requests[2].starts_with("GET /spiegel/model.gguf"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `416` heißt auch im Modell-Pfad: die Teildatei war schon vollstaendig.
    /// Entscheidend ist, dass der Inhalt von der Platte kommt — die 416-Antwort
    /// hat keinen Rumpf, ein Neuschreiben wuerde die Datei also leeren.
    #[tokio::test]
    async fn modell_download_wertet_416_als_schon_vollstaendig() {
        let body = vec![0x5Au8; 512];
        let meta = siblings_json(&[("model.gguf", &body, Some(sha256_hex(&body)))]);
        let server = test_https::spawn_server(move |head| {
            if head.starts_with("GET /api/models/") {
                response("200 OK", &[("Content-Type", "application/json")], &meta)
            } else {
                response(
                    "416 Range Not Satisfiable",
                    &[("Content-Range", "bytes */512")],
                    &[],
                )
            }
        })
        .await;
        let dir = scratch("gguf-416");
        let folder = dir.join("org__repo");
        std::fs::create_dir_all(&folder).expect("Modellordner");
        let part = download::part_path(folder.join("model.gguf"));
        std::fs::write(&part, &body).expect("vollstaendige Teildatei");

        let result = download_model(
            &test_https::client(),
            &server.url(""),
            "org/repo",
            "model.gguf",
            &dir,
            None,
            &mut |_| {},
        )
        .await
        .expect("416 bedeutet: schon vollstaendig");

        let final_path = folder.join("model.gguf");
        assert_eq!(result.size_bytes, 512);
        assert_eq!(std::fs::read(&final_path).expect("Datei"), body);
        assert!(!part.exists(), ".part ist nach dem Umbenennen weg");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn resolve_url_encodes_the_repo_path_segmentwise() {
        assert_eq!(
            resolve_url("https://huggingface.co/", "org/repo", "sub/model.gguf"),
            "https://huggingface.co/org/repo/resolve/main/sub/model.gguf?download=true"
        );
        assert_eq!(
            resolve_url("http://127.0.0.1:1", "org/repo", "a b/x.gguf"),
            "http://127.0.0.1:1/org/repo/resolve/main/a%20b/x.gguf?download=true"
        );
    }
}
