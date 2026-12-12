//! HTTP-Download mit Resume-Semantik.
//!
//! Port von `downloadFile` (`electron/models.js`) und `downloadToFile`
//! (`electron/backends.js`). Beide teilen dieselbe Zustandsmaschine:
//!
//! * vorhandene `.part`-Datei → `Range: bytes=<start>-`
//! * `206` → an die Datei anhaengen, Zaehler startet bei `<start>`
//! * `200` trotz Range-Header → Datei neu schreiben, Zaehler bei 0
//!   (sonst meldet ein ignoranter Server mehr Bytes, als die Datei hat)
//! * `416` bei vorhandener Datei → die Datei war schon vollstaendig
//! * `401`/`403` → eigener Fehlerfall, damit die UI "verweigert" statt
//!   generisch "HTTP 403" zeigen kann
//!
//! Redirects loest `reqwest` selbst auf (auch relative `Location`-Werte) —
//! die Tests in `tests` decken genau das ab.
//!
//! Dieser Baustein kennt keine Repos und keine Modellmetadaten; er schreibt
//! genau eine URL in genau eine Datei. Alles hoehere (Teilstuecke, Integritaet,
//! Fortschritt ueber mehrere Dateien) baut darauf auf.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::AsyncWriteExt;

/// User-Agent, den Hugging Face und GitHub erwarten.
pub const USER_AGENT: &str = "ModelHarbor/1.0";
/// Basis-URL aller Modell-Downloads.
pub const HF_BASE: &str = "https://huggingface.co";
/// Großzuegiger Client-Timeout; grosse GGUF-Dateien brauchen das.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// Fortschritt einer laufenden Datei.
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    /// Bisher geschriebene Bytes, inklusive des weitergenutzten Rests.
    pub received: u64,
    /// Erwartete Gesamtgroesse, falls der Server `Content-Length` liefert.
    pub total: Option<u64>,
    /// 0..=100, `None` ohne bekannte Gesamtgroesse.
    pub percent: Option<f32>,
}

impl Progress {
    fn new(received: u64, total: Option<u64>) -> Self {
        let percent = total
            .filter(|t| *t > 0)
            .map(|t| (received as f32 / t as f32 * 100.0).min(100.0));
        Self {
            received,
            total,
            percent,
        }
    }
}

/// Ergebnis eines abgeschlossenen Downloads.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// Groesse der Datei nach dem Download (bei `already_complete` die alte).
    pub bytes: u64,
    /// Gesamtgroesse laut Server.
    pub total: Option<u64>,
    /// `416`: die Datei war bereits vollstaendig; es wurde nichts geschrieben.
    pub already_complete: bool,
}

/// Fehler mit i18n-Schluessel — nie Anzeigetext.
#[derive(Debug)]
pub enum DownloadError {
    /// `401`/`403`: Zugriff verweigert (privates Repo, abgelaufener Token).
    Refused,
    /// Jeder andere unerwartete HTTP-Status.
    Http(u16),
    /// Die Verbindung kam nicht zustande oder brach ab.
    Network,
    /// Timeout waehrend des Downloads.
    Timeout,
    /// Schreib-/Lesefehler auf dem Zielvolume.
    Io(io::Error),
}

impl DownloadError {
    /// i18n-Schluessel fuer die UI.
    pub fn key(&self) -> &'static str {
        match self {
            DownloadError::Refused => "error.downloadRefused",
            DownloadError::Http(_) => "error.downloadFailedHttp",
            DownloadError::Network | DownloadError::Io(_) => "error.downloadFailed",
            DownloadError::Timeout => "error.downloadTimeout",
        }
    }

    /// Parameter fuer die Meldung (`{status}`), falls vorhanden.
    pub fn status(&self) -> Option<u16> {
        match self {
            DownloadError::Http(status) => Some(*status),
            _ => None,
        }
    }
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DownloadError::Refused => write!(f, "download refused"),
            DownloadError::Http(status) => write!(f, "download failed: HTTP {status}"),
            DownloadError::Network => write!(f, "download failed: transport"),
            DownloadError::Timeout => write!(f, "download failed: timeout"),
            DownloadError::Io(err) => write!(f, "download failed: {err}"),
        }
    }
}

impl std::error::Error for DownloadError {}

/// Baut den Client, den alle Downloads dieser Anwendung teilen.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .expect("HTTP-Client ist mit gueltiger Konfiguration immer baubar")
}

fn map_transport(err: &reqwest::Error) -> DownloadError {
    if err.is_timeout() {
        DownloadError::Timeout
    } else {
        DownloadError::Network
    }
}

/// Groesse einer vorhandenen Datei, `0` wenn sie fehlt.
pub fn file_len(path: impl AsRef<Path>) -> u64 {
    std::fs::metadata(path.as_ref())
        .map(|meta| meta.len())
        .unwrap_or(0)
}

/// Laedt `url` nach `dest` und setzt einen unterbrochenen Download fort.
///
/// `resume = false` schreibt immer neu. `on_progress` wird pro Chunk
/// aufgerufen; der Rueckruf bekommt nie mehr als `total` Prozent.
pub async fn download_to_file<F>(
    client: &reqwest::Client,
    url: &str,
    dest: impl AsRef<Path>,
    resume: bool,
    mut on_progress: F,
) -> Result<Outcome, DownloadError>
where
    F: FnMut(&Progress),
{
    let dest = dest.as_ref();
    let start = if resume { file_len(dest) } else { 0 };
    if start == 0 {
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(DownloadError::Io)?;
            }
        }
    }

    let mut request = client.get(url);
    if start > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={start}-"));
    }
    let mut response = request.send().await.map_err(|e| map_transport(&e))?;

    let status = response.status().as_u16();
    if status == 416 && start > 0 {
        return Ok(Outcome {
            bytes: start,
            total: None,
            already_complete: true,
        });
    }
    if status == 401 || status == 403 {
        return Err(DownloadError::Refused);
    }
    if status != 200 && status != 206 {
        return Err(DownloadError::Http(status));
    }

    let resumed = status == 206;
    let content_length = response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    let total = content_length.map(|len| len + if resumed { start } else { 0 });

    let mut received = if resumed { start } else { 0 };
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(dest)
        .await
        .map_err(DownloadError::Io)?;

    while let Some(chunk) = response.chunk().await.map_err(|e| map_transport(&e))? {
        received += chunk.len() as u64;
        file.write_all(&chunk).await.map_err(DownloadError::Io)?;
        on_progress(&Progress::new(received, total));
    }
    file.flush().await.map_err(DownloadError::Io)?;

    Ok(Outcome {
        bytes: received,
        total,
        already_complete: false,
    })
}

/// Ordner fuer ein Hugging-Face-Repo: `org/name` → `org__name`.
///
/// Beide Schraegstriche werden ersetzt, weil ein Repo-Name aus der API
/// stammen kann und nie als Pfadtrenner durchschlagen darf.
pub fn repo_folder_name(repo: &str) -> String {
    repo.replace(['/', '\\'], "__")
}

/// Pfad der Zwischendatei eines Downloads.
pub fn part_path(final_path: impl AsRef<Path>) -> PathBuf {
    let path = final_path.as_ref();
    let mut name = path.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

/// Prozentkodiert einen Repo-Pfad segmentweise — wie `encodeURIComponent`,
/// aber ohne die Segmente selbst zu kodieren.
pub fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for (index, segment) in path.split('/').enumerate() {
        if index > 0 {
            out.push('/');
        }
        for byte in segment.bytes() {
            let keep = byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
                );
            if keep {
                out.push(byte as char);
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}

/// Download-URL einer Datei im Repo.
pub fn hf_resolve_url(repo: &str, path: &str) -> String {
    format!(
        "{HF_BASE}/{repo}/resolve/main/{}?download=true",
        encode_path(path)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_https;
    use crate::test_https::response;
    use std::sync::OnceLock;

    // Alle Tests fahren einen echten TLS-Server auf Loopback an
    // (`crate::test_https`). Der Client vertraut ausschliesslich dem
    // Fixture-Zertifikat; die Kette wird also geprueft, nicht abgeschaltet.

    /// Frisches Arbeitsverzeichnis pro Test unter `target/test-tmp`.
    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn headers_of(head: &str) -> String {
        head.to_lowercase()
    }

    #[tokio::test]
    async fn fresh_download_writes_whole_file_and_reports_progress() {
        let body = vec![7u8; 100];
        let expected = body.clone();
        let server = test_https::spawn_server(move |_| {
            response(
                "200 OK",
                &[("Content-Type", "application/octet-stream")],
                &body,
            )
        })
        .await;
        let dir = scratch("download-fresh");
        let _ = std::fs::remove_file(&dir);
        let dest = dir.join("model.gguf");

        let mut seen = Vec::new();
        let outcome = download_to_file(
            &test_https::client(),
            &server.url("/model.gguf"),
            &dest,
            true,
            |p| {
                seen.push((p.received, p.total));
            },
        )
        .await
        .unwrap();

        assert_eq!(outcome.bytes, 100);
        assert_eq!(outcome.total, Some(100));
        assert!(!outcome.already_complete);
        assert_eq!(std::fs::read(&dest).unwrap(), expected);
        assert_eq!(seen.last().unwrap(), &(100, Some(100)));
        // Ohne vorhandene Datei darf kein Range-Header rausgehen.
        assert!(!headers_of(&server.requests()[0]).contains("range:"));
    }

    #[tokio::test]
    async fn resume_sends_range_and_appends() {
        let tail = vec![9u8; 70];
        let server = test_https::spawn_server(move |head| {
            let lower = head.to_lowercase();
            if lower.contains("range: bytes=30-") {
                response(
                    "206 Partial Content",
                    &[("Content-Range", "bytes 30-99/100")],
                    &tail,
                )
            } else {
                response("200 OK", &[], &[])
            }
        })
        .await;
        let dir = scratch("download-resume");
        let dest = dir.join("model.gguf.part");
        std::fs::write(&dest, vec![7u8; 30]).unwrap();

        let outcome = download_to_file(
            &test_https::client(),
            &server.url("/model.gguf"),
            &dest,
            true,
            |_| {},
        )
        .await
        .unwrap();

        assert_eq!(outcome.bytes, 100);
        assert_eq!(outcome.total, Some(100));
        assert_eq!(std::fs::read(&dest).unwrap().len(), 100);
        assert_eq!(&std::fs::read(&dest).unwrap()[..30], &vec![7u8; 30][..]);
        assert!(headers_of(&server.requests()[0]).contains("range: bytes=30-"));
    }

    #[tokio::test]
    async fn server_ignoring_range_truncates_instead_of_counting_twice() {
        let body = vec![5u8; 100];
        let served = body.clone();
        let server = test_https::spawn_server(move |_| response("200 OK", &[], &served)).await;
        let dir = scratch("download-ignore-range");
        let dest = dir.join("model.gguf.part");
        std::fs::write(&dest, vec![1u8; 30]).unwrap();

        let mut last = 0u64;
        let outcome = download_to_file(
            &test_https::client(),
            &server.url("/model.gguf"),
            &dest,
            true,
            |p| {
                last = p.received;
            },
        )
        .await
        .unwrap();

        // Nicht 130: der Server hat die Range ignoriert, die Datei wurde ersetzt.
        assert_eq!(outcome.bytes, 100);
        assert_eq!(last, 100);
        assert_eq!(std::fs::read(&dest).unwrap().len(), 100);
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        // Gegenprobe: der Range-Header ging wirklich raus — ohne ihn waere der
        // Fall „Server ignoriert Range“ gar nicht eingetreten.
        assert!(
            headers_of(&server.requests()[0]).contains("range: bytes=30-"),
            "{:?}",
            server.requests()
        );
    }

    #[tokio::test]
    async fn http_416_on_existing_file_means_already_complete() {
        let server =
            test_https::spawn_server(|_| response("416 Range Not Satisfiable", &[], &[])).await;
        let dir = scratch("download-416");
        let dest = dir.join("model.gguf.part");
        std::fs::write(&dest, vec![2u8; 42]).unwrap();

        let outcome = download_to_file(
            &test_https::client(),
            &server.url("/model.gguf"),
            &dest,
            true,
            |_| {},
        )
        .await
        .unwrap();

        assert!(outcome.already_complete);
        assert_eq!(outcome.bytes, 42);
        // Die vorhandene Datei bleibt unangetastet.
        assert_eq!(std::fs::read(&dest).unwrap().len(), 42);
    }

    #[tokio::test]
    async fn forbidden_is_a_distinct_error_not_a_plain_http_status() {
        let server = test_https::spawn_server(|_| response("403 Forbidden", &[], b"no")).await;
        let dir = scratch("download-403");
        let dest = dir.join("model.gguf");

        let err = download_to_file(
            &test_https::client(),
            &server.url("/model.gguf"),
            &dest,
            true,
            |_| {},
        )
        .await
        .unwrap_err();

        assert!(matches!(err, DownloadError::Refused));
        assert_eq!(err.key(), "error.downloadRefused");
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn other_statuses_carry_their_code() {
        let server =
            test_https::spawn_server(|_| response("500 Internal Server Error", &[], &[])).await;
        let dir = scratch("download-500");
        let dest = dir.join("model.gguf");

        let err = download_to_file(
            &test_https::client(),
            &server.url("/model.gguf"),
            &dest,
            true,
            |_| {},
        )
        .await
        .unwrap_err();

        assert!(matches!(err, DownloadError::Http(500)));
        assert_eq!(err.key(), "error.downloadFailedHttp");
        assert_eq!(err.status(), Some(500));
    }

    /// Gegenprobe zur Zertifikatspruefung: derselbe TLS-Server, aber der
    /// Produktions-Client (`super::client()`) ohne das Fixture als Root.
    /// Ohne diese Probe waere „alle Tests laufen ueber HTTPS“ auch wahr, wenn
    /// die Kette gar nicht geprueft wuerde.
    #[tokio::test]
    async fn untrusted_root_is_rejected() {
        let server = test_https::spawn_server(|_| response("200 OK", &[], b"x")).await;
        let dir = scratch("download-untrusted-root");
        let dest = dir.join("model.gguf");

        let err = download_to_file(
            &super::client(),
            &server.url("/model.gguf"),
            &dest,
            true,
            |_| {},
        )
        .await
        .unwrap_err();

        assert!(
            matches!(err, DownloadError::Network),
            "Zertifikat muss abgelehnt werden, war aber: {err}"
        );
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn relative_redirect_location_is_followed() {
        let body = vec![3u8; 16];
        let served = body.clone();
        let server = test_https::spawn_server(move |head| {
            if head.starts_with("GET /start") {
                response("302 Found", &[("Location", "/real/model.gguf")], &[])
            } else {
                response("200 OK", &[], &served)
            }
        })
        .await;
        let dir = scratch("download-redirect");
        let dest = dir.join("model.gguf");

        let outcome = download_to_file(
            &test_https::client(),
            &server.url("/start"),
            &dest,
            true,
            |_| {},
        )
        .await
        .unwrap();

        assert_eq!(outcome.bytes, 16);
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        let requests = server.requests();
        assert_eq!(
            requests.len(),
            2,
            "Redirect muss zu einer zweiten Anfrage fuehren"
        );
        assert!(requests[1].starts_with("GET /real/model.gguf"));
    }

    /// Gegenstueck zum relativen Redirect: ein absoluter `Location`-Wert
    /// (inklusive Schema, Host und Port) muss ebenso verfolgt werden.
    #[tokio::test]
    async fn absolute_redirect_location_is_followed() {
        let body = vec![4u8; 24];
        let served = body.clone();
        // Die Ziel-URL steht erst fest, wenn der Server seinen Port kennt —
        // gesetzt direkt nach `spawn_server`, also vor der ersten Anfrage.
        let target: std::sync::Arc<OnceLock<String>> = std::sync::Arc::new(OnceLock::new());
        let slot = target.clone();
        let server = test_https::spawn_server(move |head| {
            if head.starts_with("GET /start") {
                let location = slot.get().cloned().unwrap_or_default();
                response("302 Found", &[("Location", location.as_str())], &[])
            } else {
                response("200 OK", &[], &served)
            }
        })
        .await;
        target.set(server.url("/real/model.gguf")).unwrap();
        let dir = scratch("download-absolute-redirect");
        let dest = dir.join("model.gguf");

        let outcome = download_to_file(
            &test_https::client(),
            &server.url("/start"),
            &dest,
            true,
            |_| {},
        )
        .await
        .unwrap();

        assert_eq!(outcome.bytes, 24);
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        let requests = server.requests();
        assert_eq!(
            requests.len(),
            2,
            "Redirect muss zu einer zweiten Anfrage fuehren"
        );
        assert!(requests[1].starts_with("GET /real/model.gguf"));
    }

    #[test]
    fn repo_folder_name_never_contains_a_separator() {
        assert_eq!(
            repo_folder_name("bartowski/Llama-3-8B-GGUF"),
            "bartowski__Llama-3-8B-GGUF"
        );
        assert_eq!(repo_folder_name("a\\b/c"), "a__b__c");
        assert!(!repo_folder_name("../etc/passwd").contains('/'));
        assert!(!repo_folder_name("..\\..\\windows").contains('\\'));
    }

    #[test]
    fn part_path_appends_suffix() {
        assert_eq!(
            part_path(Path::new("/models/m/x.gguf")),
            PathBuf::from("/models/m/x.gguf.part")
        );
    }

    #[test]
    fn encode_path_keeps_separators_and_escapes_unsafe_bytes() {
        assert_eq!(encode_path("model.gguf"), "model.gguf");
        assert_eq!(encode_path("sub/dir/file.bin"), "sub/dir/file.bin");
        assert_eq!(encode_path("a b/c+d.gguf"), "a%20b/c%2Bd.gguf");
        assert_eq!(
            encode_path("weights-UD-Q4_K_XL.gguf"),
            "weights-UD-Q4_K_XL.gguf"
        );
        assert_eq!(encode_path("x#y?z.gguf"), "x%23y%3Fz.gguf");
    }

    #[test]
    fn hf_resolve_url_points_at_main_revision() {
        assert_eq!(
            hf_resolve_url("org/repo", "sub/model.gguf"),
            "https://huggingface.co/org/repo/resolve/main/sub/model.gguf?download=true"
        );
    }

    #[test]
    fn progress_percent_is_capped_at_100() {
        let progress = Progress::new(120, Some(100));
        assert_eq!(progress.percent, Some(100.0));
        assert_eq!(Progress::new(5, None).percent, None);
    }
}
