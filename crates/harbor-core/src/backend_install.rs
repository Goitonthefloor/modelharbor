//! Backend-Installation: Download, Prüfsumme, Entpacken, Manifest.
//!
//! Port von `installBackend` (`electron/backends.js`). Die Bausteine sind
//! wiederverwendet statt nachgebaut:
//!
//! * Asset-Auswahl: [`crate::backends::resolve_release_assets`] (Katalogregeln),
//! * Download: [`crate::download::download_to_file`] (Resume/Timeout wie überall),
//! * Prüfung: [`crate::integrity::verify_download`] (fail closed bei fehlendem Digest),
//! * Entpacken: [`crate::archive::extract`] mit [`crate::archive::Budget`],
//! * Zielordner: [`crate::backends::BackendDef::install_dir`],
//! * Manifest: [`crate::backends::InstalledBackend`] in `modelharbor-backend.json`,
//! * Entfernen: [`crate::backends::remove`] (unverändert verdrahtet).
//!
//! ## Was hier bewusst NICHT passiert
//!
//! Der macOS-Schritt des Originals (`xattr -dr com.apple.quarantine <dir>`)
//! ist nicht portiert. `harbor-core` ist eine reine Domänenbibliothek ohne
//! Prozessstart; die Quarantäne-Flagge gehört zum App-Bundle der Shell
//! (Phase 5), die das entpackte Verzeichnis nach der Installation kennt.
//! Ohne diesen Schritt startet `llama-server` auf macOS nicht — der Aufruf
//! muss dort in der Shell landen, nicht hier.
//!
//! Das ONNX-Backend hat kein Archiv: [`install_backend`] reicht es an
//! [`crate::onnx_backend::install_onnx_backend`] weiter (Python-Venv, uv,
//! Hash-Lock). Die Fortschrittsform bleibt dieselbe.
//!
//! ## Reihenfolge (wie im Original)
//!
//! Download nach `<install_root>/.tmp/<id>-<millis>/`, Prüfsumme **vor** dem
//! Entpacken (die Binaries werden gleich ausgeführt), dann Entpacken nach
//! [`BackendDef::install_dir`](crate::backends::BackendDef::install_dir),
//! ausführbar machen, `llama-server` suchen, Manifest schreiben. Schlägt etwas
//! nach dem Anlegen eines NEUEN Zielverzeichnisses fehl, wird es wieder
//! entfernt — ein halb installiertes Backend darf nie als „installiert“
//! erscheinen. Ein bereits vorhandenes Verzeichnis bleibt stehen, damit eine
//! fehlgeschlagene Neuinstallation keine laufende Installation löscht.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::archive::{self, ArchiveError, Budget};
use crate::backends::{self, Arch, BackendError, InstalledBackend, Platform};
use crate::download::{self, DownloadError};
use crate::integrity::{self, Expected, IntegrityError};
use crate::onnx_backend::{
    self, CommandRunner, OnnxContext, OnnxInstallError, SystemCommandRunner,
};
use crate::paths::{self, PathError};

/// Wie tief `findServerBinary` sucht (JS: `if (depth > 4) return;`).
pub const FIND_SERVER_MAX_DEPTH: u8 = 4;

/// Name des Staging-Ordners unterhalb der Installationswurzel.
pub const TMP_DIR: &str = ".tmp";

/// Alles, was eine Installation außer Backend-ID und Rückruf braucht.
///
/// `platform`/`arch` sind injizierbar, weil die Tests sonst nur das Backend
/// der eigenen Plattform prüfen könnten; `release_api`/`prism_release_api`
/// zeigen in Tests auf einen lokalen HTTP-Server. `uv_release_api` und
/// `runner` gehören zum ONNX-Pfad ([`crate::onnx_backend`]): dort wird `uv`
/// geladen und Python/venv/pip werden gestartet.
#[derive(Clone)]
pub struct InstallContext {
    pub client: reqwest::Client,
    pub platform: Platform,
    pub arch: Arch,
    /// Release-Liste des regulären llama.cpp ([`backends::LLAMA_RELEASES_API`]).
    pub release_api: String,
    /// Release-Liste des PrismML-Forks ([`backends::PRISM_RELEASES_API`]).
    pub prism_release_api: String,
    /// Release-Endpunkt von astral/uv ([`onnx_backend::UV_RELEASES_API`]).
    pub uv_release_api: String,
    /// Prozessaufrufe des ONNX-Pfads; Vorgabe startet echte Prozesse.
    pub runner: Arc<dyn CommandRunner + Send + Sync>,
}

impl std::fmt::Debug for InstallContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstallContext")
            .field("platform", &self.platform)
            .field("arch", &self.arch)
            .field("release_api", &self.release_api)
            .field("prism_release_api", &self.prism_release_api)
            .field("uv_release_api", &self.uv_release_api)
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl InstallContext {
    /// Kontext für eine explizit gewählte Plattform (Tests, Cross-Checks).
    pub fn new(platform: Platform, arch: Arch) -> Self {
        InstallContext {
            client: download::client(),
            platform,
            arch,
            release_api: backends::LLAMA_RELEASES_API.to_string(),
            prism_release_api: backends::PRISM_RELEASES_API.to_string(),
            uv_release_api: onnx_backend::UV_RELEASES_API.to_string(),
            runner: Arc::new(SystemCommandRunner),
        }
    }

    /// Kontext der laufenden Plattform — entspricht `process.platform`/`process.arch`.
    pub fn detect() -> Self {
        let platform = if cfg!(target_os = "windows") {
            Platform::Win32
        } else if cfg!(target_os = "macos") {
            Platform::Darwin
        } else {
            Platform::Linux
        };
        let arch = if cfg!(target_arch = "aarch64") {
            Arch::Arm64
        } else {
            Arch::X64
        };
        Self::new(platform, arch)
    }

    /// Ersetzt beide Release-Endpunkte (Tests, Spiegel).
    pub fn with_release_apis(
        mut self,
        release_api: impl Into<String>,
        prism: impl Into<String>,
    ) -> Self {
        self.release_api = release_api.into();
        self.prism_release_api = prism.into();
        self
    }

    /// Ersetzt den uv-Release-Endpunkt (Tests, Spiegel).
    pub fn with_uv_release_api(mut self, api: impl Into<String>) -> Self {
        self.uv_release_api = api.into();
        self
    }

    /// Ersetzt die Prozessaufrufe des ONNX-Pfads (Tests).
    pub fn with_runner(mut self, runner: Arc<dyn CommandRunner + Send + Sync>) -> Self {
        self.runner = runner;
        self
    }
}

/// Ein Fortschrittsereignis — dieselbe Form, die die JS-Fassung an
/// `onProgress` gibt. Fehlende Felder (z. B. kein `received` beim Start eines
/// Assets) werden nicht serialisiert, genau wie im Original `undefined` fehlt.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallProgress {
    /// `"download"`, `"extract"` oder `"done"`.
    pub phase: &'static str,
    pub backend: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_total: Option<u64>,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<InstalledBackend>,
}

/// Fehler der Backend-Installation. `key()` liefert den i18n-Schlüssel.
#[derive(Debug)]
pub enum InstallError {
    /// `error.backendUnknown` mit `{id}`
    Unknown { id: String },
    /// `error.platformMismatch` mit `{label}`, `{platform}`, `{arch}`
    PlatformMismatch {
        label: &'static str,
        platform: &'static str,
        arch: &'static str,
    },
    /// Der ONNX-Zweig meldet seine eigenen Fehler (Python, uv, venv, Lock).
    Onnx(OnnxInstallError),
    /// Release-Liste nicht abrufbar/leer.
    Release(backends::ReleaseError),
    /// Asset fehlt oder Katalogregel kaputt.
    Asset(BackendError),
    /// Download abgebrochen (Status, Netz, Timeout).
    Download(DownloadError),
    /// Prüfsumme fehlt oder weicht ab — die Datei ist dann bereits gelöscht.
    Integrity(IntegrityError),
    /// Archiv kaputt, zu groß, Symlink, Pfadausbruch.
    Archive(ArchiveError),
    /// `error.serverNotFound`
    ServerNotFound,
    /// Pfad-Guard (`error.invalidPath`).
    Path(PathError),
    /// Schreib-/Lesefehler beim Staging, Manifest oder Aufräumen.
    Io(io::Error),
}

impl InstallError {
    /// i18n-Key für die Oberfläche.
    pub fn key(&self) -> &'static str {
        match self {
            InstallError::Unknown { .. } => "error.backendUnknown",
            InstallError::PlatformMismatch { .. } => "error.platformMismatch",
            InstallError::Onnx(err) => err.key(),
            InstallError::Release(err) => err.key(),
            InstallError::Asset(err) => err.key(),
            InstallError::Download(err) => err.key(),
            InstallError::Integrity(err) => err.code(),
            InstallError::Archive(err) => err.key(),
            InstallError::ServerNotFound => "error.serverNotFound",
            InstallError::Path(err) => err.code(),
            InstallError::Io(_) => "error.archiveFailed",
        }
    }

    /// Parameter für die Übersetzung; nur die, die der Key verlangt.
    pub fn detail(&self) -> Vec<(&'static str, String)> {
        match self {
            InstallError::Unknown { id } => vec![("id", id.clone())],
            InstallError::PlatformMismatch {
                label,
                platform,
                arch,
            } => vec![
                ("label", (*label).to_string()),
                ("platform", (*platform).to_string()),
                ("arch", (*arch).to_string()),
            ],
            InstallError::Onnx(err) => err.detail(),
            InstallError::Release(err) => match err {
                backends::ReleaseError::Http { status } => vec![("status", status.to_string())],
                backends::ReleaseError::Network(detail) => vec![("detail", detail.clone())],
                _ => Vec::new(),
            },
            InstallError::Asset(err) => err.detail(),
            InstallError::Download(err) => err
                .status()
                .map(|s| vec![("status", s.to_string())])
                .unwrap_or_default(),
            InstallError::Integrity(err) => match err {
                IntegrityError::DigestMissing { file }
                | IntegrityError::DigestMismatch { file } => {
                    vec![("file", file.clone())]
                }
                IntegrityError::Io(io) => vec![("reason", io.to_string())],
            },
            InstallError::Archive(err) => err.detail(),
            InstallError::ServerNotFound => Vec::new(),
            InstallError::Path(err) => vec![("reason", err.to_string())],
            InstallError::Io(err) => vec![("reason", err.to_string())],
        }
    }
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.key())?;
        for (name, value) in self.detail() {
            write!(f, " {name}={value}")?;
        }
        Ok(())
    }
}

impl std::error::Error for InstallError {}

/// Entfernt das Installationsverzeichnis eines bekannten Backends.
///
/// Nur verdrahtet: die Allowlist- und Traversal-Prüfung steckt bereits in
/// [`crate::backends::remove`] (inklusive „fehlt schon“ = kein Fehler).
pub fn remove_backend(
    install_root: impl AsRef<Path>,
    backend_id: &str,
) -> Result<PathBuf, BackendError> {
    backends::remove(install_root, backend_id)
}

/// Sucht `llama-server` im entpackten Verzeichnis (max. 4 Ebenen tief).
///
/// Name hat Vorrang nach Plattform, die Suche ist Tiefensuche in
/// `readdir`-Reihenfolge wie `findServerBinary`; ein unlesbarer Ordner wird
/// übersprungen (im Original ebenfalls stillschweigend).
pub fn find_server_binary(dir: &Path, platform: Platform) -> Option<PathBuf> {
    let names: &[&str] = if platform == Platform::Win32 {
        &["llama-server.exe", "llama-server"]
    } else {
        &["llama-server", "llama-server.exe"]
    };
    walk_for_server(dir, names, 0)
}

fn walk_for_server(dir: &Path, names: &[&str], depth: u8) -> Option<PathBuf> {
    if depth > FIND_SERVER_MAX_DEPTH {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if let Some(found) = walk_for_server(&path, names, depth + 1) {
                return Some(found);
            }
            continue;
        }
        let name = entry.file_name();
        if names.iter().any(|want| name == std::ffi::OsStr::new(want)) {
            return Some(path);
        }
    }
    None
}

/// Setzt Ausführungsrechte: `llama-server` selbst plus die Bibliotheken
/// daneben (`llama-*`, `*.so`, `*.so.*`) — wie im Electron-Code. Fehler
/// werden ignoriert; ein fehlendes `chmod` soll die Installation nicht
/// verwerfen.
#[cfg(unix)]
fn grant_executable(server: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::Permissions::from_mode(0o755);
    let _ = fs::set_permissions(server, mode.clone());
    let Some(parent) = server.parent() else {
        return;
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let needs_bit =
            name.starts_with("llama-") || name.ends_with(".so") || name.contains(".so.");
        if needs_bit {
            let _ = fs::set_permissions(entry.path(), mode.clone());
        }
    }
}

#[cfg(not(unix))]
fn grant_executable(_server: &Path) {}

/// Welche Assets werden entpackt? Wie im Original nur ZIP und tar.gz/tgz —
/// alles andere wird still übersprungen.
fn is_extractable(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".zip") || lower.ends_with(".tar.gz") || lower.ends_with(".tgz")
}

/// Anteil in Prozent, `None` ohne bekannte Gesamtgröße (wie im Original: dort
/// bleibt `percent` ohne `totalBytes` `null`).
fn percent_of(done: u64, total: u64) -> Option<f64> {
    if total == 0 {
        return None;
    }
    Some(done as f64 / total as f64 * 100.0)
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Wie `new Date().toISOString()` — dieselbe Kennung wie in `benchmarks.rs`,
/// damit es nur eine ISO-Implementierung in der Crate gibt.
fn iso_now() -> String {
    crate::benchmarks::iso_from_millis(now_millis())
}

/// Räumt ein halb fertiges Zielverzeichnis ab, solange `armed` gesetzt ist.
struct Cleanup {
    dir: PathBuf,
    armed: bool,
}

impl Cleanup {
    fn new(dir: PathBuf) -> Self {
        Cleanup { dir, armed: true }
    }

    /// Installation ist vollständig — nichts mehr löschen.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

/// Installiert ein Backend aus seinem Release und schreibt das Manifest.
///
/// Ablauf und Fortschrittsform wie `installBackend`: pro Asset ein
/// `download`-Ereignis, Zwischenstände bei jedem Chunk, dann `extract`,
/// zuletzt `done` mit Manifest.
pub async fn install_backend<F>(
    ctx: &InstallContext,
    install_root: impl AsRef<Path>,
    backend_id: &str,
    mut on_progress: F,
) -> Result<InstalledBackend, InstallError>
where
    F: FnMut(&InstallProgress),
{
    let install_root = install_root.as_ref();
    let def = backends::find(backend_id).ok_or_else(|| InstallError::Unknown {
        id: backend_id.to_string(),
    })?;
    if !def.fits(ctx.platform, ctx.arch) {
        return Err(InstallError::PlatformMismatch {
            label: def.label,
            platform: ctx.platform.as_str(),
            arch: ctx.arch.as_str(),
        });
    }
    if def.onnx {
        // ONNX hat kein llama.cpp-Archiv: das venv ist das Backend
        // (`installOnnxBackend`). Eigene Zustandsmaschine in
        // [`crate::onnx_backend`], mit denselben Fortschrittsereignissen.
        let onnx_ctx = OnnxContext {
            client: ctx.client.clone(),
            platform: ctx.platform,
            arch: ctx.arch,
            uv_release_api: ctx.uv_release_api.clone(),
        };
        return onnx_backend::install_onnx_backend(
            &onnx_ctx,
            install_root,
            ctx.runner.as_ref(),
            on_progress,
        )
        .await
        .map_err(InstallError::Onnx);
    }

    let release = if def.prism {
        backends::latest_prism_release(&ctx.client, &ctx.prism_release_api).await
    } else {
        backends::latest_release(&ctx.client, &ctx.release_api).await
    }
    .map_err(InstallError::Release)?;
    let assets = backends::resolve_release_assets(def, &release).map_err(InstallError::Asset)?;

    let total_bytes: u64 = assets.iter().map(|item| item.asset.size).sum();
    let tmp_dir = paths::child_path(install_root, Some(TMP_DIR))
        .map_err(InstallError::Path)?
        .join(format!("{backend_id}-{}", now_millis()));
    fs::create_dir_all(&tmp_dir).map_err(InstallError::Io)?;

    let mut done_bytes: u64 = 0;
    for item in &assets {
        let asset = item.asset;
        let file_path =
            paths::child_path(&tmp_dir, Some(&asset.name)).map_err(InstallError::Path)?;
        let start_percent = percent_of(done_bytes, total_bytes).unwrap_or(0.0);
        on_progress(&InstallProgress {
            phase: "download",
            backend: backend_id.to_string(),
            file: Some(asset.name.clone()),
            received: None,
            file_total: None,
            done_bytes,
            total_bytes,
            percent: Some(start_percent),
            manifest: None,
        });

        let base = done_bytes;
        download::download_to_file(&ctx.client, &asset.url, &file_path, true, |p| {
            let overall = base + p.received;
            on_progress(&InstallProgress {
                phase: "download",
                backend: backend_id.to_string(),
                file: Some(asset.name.clone()),
                received: Some(p.received),
                file_total: p.total,
                done_bytes: overall,
                total_bytes,
                percent: percent_of(overall, total_bytes),
                manifest: None,
            });
        })
        .await
        .map_err(InstallError::Download)?;

        // Prüfsumme VOR dem Entpacken: diese Binaries werden gleich ausgeführt.
        // Ohne Digest ist der Download wertlos (fail closed) — `verify_download`
        // löscht eine abweichende Datei selbst.
        integrity::verify_download(
            &file_path,
            &Expected {
                sha256: asset.sha256.as_deref(),
                blob_id: None,
            },
            &asset.name,
        )
        .map_err(InstallError::Integrity)?;

        done_bytes += if asset.size > 0 {
            asset.size
        } else {
            download::file_len(&file_path)
        };
    }

    on_progress(&InstallProgress {
        phase: "extract",
        backend: backend_id.to_string(),
        file: None,
        received: None,
        file_total: None,
        done_bytes: total_bytes,
        total_bytes,
        percent: Some(100.0),
        manifest: None,
    });

    let target_dir = def.install_dir(install_root).map_err(InstallError::Asset)?;
    // Nur ein FRISCH angelegtes Zielverzeichnis wird beim Fehlschlag wieder
    // entfernt. War das Backend schon installiert, bleibt der alte Stand
    // liegen — eine fehlgeschlagene Neuinstallation darf keine laufende
    // Installation löschen (das Original überschreibt nur).
    let preexisting = target_dir.exists();
    let mut cleanup = Cleanup::new(target_dir.clone());
    if preexisting {
        cleanup.disarm();
    }
    fs::create_dir_all(&target_dir).map_err(InstallError::Io)?;
    for item in &assets {
        let asset = item.asset;
        if !is_extractable(&asset.name) {
            continue;
        }
        let file_path =
            paths::child_path(&tmp_dir, Some(&asset.name)).map_err(InstallError::Path)?;
        archive::extract(&file_path, &target_dir, Budget::default())
            .map_err(InstallError::Archive)?;
    }

    if let Some(server) = find_server_binary(&target_dir, ctx.platform) {
        grant_executable(&server);
    }

    // Staging aufräumen (wie `fs.rm(..., { force: true })`); bleibt der Ordner
    // stehen, ist das kein Installationsfehler.
    let _ = fs::remove_dir_all(&tmp_dir);

    let server_path =
        find_server_binary(&target_dir, ctx.platform).ok_or(InstallError::ServerNotFound)?;

    let manifest = InstalledBackend {
        id: backend_id.to_string(),
        label: def.label.to_string(),
        release: release.tag.clone(),
        release_url: release.html_url.clone(),
        installed_at: iso_now(),
        dir: target_dir.to_string_lossy().to_string(),
        server_path: server_path.to_string_lossy().to_string(),
        assets: assets.iter().map(|item| item.asset.name.clone()).collect(),
        experimental: def.experimental,
        npu: def.npu,
        onnx: false,
    };
    let manifest_path = target_dir.join(backends::MANIFEST_FILE);
    let text = serde_json::to_string_pretty(&manifest)
        .map_err(|err| InstallError::Io(io::Error::new(io::ErrorKind::InvalidData, err)))?;
    fs::write(&manifest_path, text).map_err(InstallError::Io)?;

    cleanup.disarm();
    on_progress(&InstallProgress {
        phase: "done",
        backend: backend_id.to_string(),
        file: None,
        received: None,
        file_total: None,
        done_bytes: total_bytes,
        total_bytes,
        percent: Some(100.0),
        manifest: Some(manifest.clone()),
    });
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{Cursor, Write};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use zip::write::SimpleFileOptions;

    /* ------------------------------ Testserver ------------------------------ */

    /// Minimaler HTTP/1.1-Server auf Loopback. Die Antworten stehen in einer
    /// gemeinsamen Map (Pfad ohne Query → Bytes), die der Test nach dem Start
    /// füllt — so kann `browser_download_url` auf die echte Server-Adresse
    /// zeigen, obwohl sie erst nach dem Binden bekannt ist.
    struct FixtureServer {
        base: String,
        files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    }

    impl FixtureServer {
        fn put(&self, path: &str, body: Vec<u8>) {
            self.files.lock().unwrap().insert(path.to_string(), body);
        }
    }

    async fn fixture_server() -> FixtureServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
        let shared = Arc::clone(&files);
        tokio::spawn(async move {
            loop {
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
                let raw_path = head
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let path = raw_path.split('?').next().unwrap_or("/").to_string();
                let body = shared.lock().unwrap().get(&path).cloned();
                let (status, body) = match body {
                    Some(bytes) => (200, bytes),
                    None => (404, Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status} {}\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
                    if status == 200 { "OK" } else { "Not Found" },
                    body.len()
                );
                let mut bytes = head.into_bytes();
                bytes.extend_from_slice(&body);
                let _ = socket.write_all(&bytes).await;
                let _ = socket.shutdown().await;
            }
        });
        FixtureServer {
            base: format!("http://{addr}"),
            files,
        }
    }

    /* -------------------------------- Helfer -------------------------------- */

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mh-backend-install-{}-{}-{tag}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        format!("{:x}", hasher.finalize())
    }

    /// ZIP mit einer Datei — Store oder Deflate ist egal, Hauptsache gültig.
    fn build_zip(entry: &str, body: &[u8]) -> Vec<u8> {
        let mut buffer = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            let options = SimpleFileOptions::default().unix_permissions(0o755);
            writer.start_file(entry, options).expect("zip entry");
            writer.write_all(body).expect("zip body");
            writer.finish().expect("zip finish");
        }
        buffer.into_inner()
    }

    /// GitHub-Release-Antwort. `assets` sind (Name, Größe, Digest).
    ///
    /// `parse_releases` akzeptiert nur Releases mit mindestens fünf Assets
    /// (Build-Erkennung), deshalb hängen hier immer Füll-Assets dran.
    fn release_body(files: &[(String, u64, Option<String>)], base: &str) -> Vec<u8> {
        let mut assets: Vec<serde_json::Value> = files
            .iter()
            .map(|(name, size, digest)| {
                let mut item = serde_json::json!({
                    "name": name,
                    "size": size,
                    "browser_download_url": format!("{base}/files/{name}"),
                });
                if let Some(digest) = digest {
                    item["digest"] = serde_json::json!(format!("sha256:{digest}"));
                }
                item
            })
            .collect();
        for filler in [
            "llama-b1234-bin-win-cuda-12.4-x64.zip",
            "cudart-llama-b1234-bin-win-cuda-12.4-x64.zip",
            "llama-b1234-bin-ubuntu-x64.tar.gz",
            "llama-b1234-bin-ubuntu-vulkan-x64.tar.gz",
            "llama-b1234-bin-macos-arm64.zip",
        ] {
            assets.push(serde_json::json!({
                "name": filler,
                "size": 0,
                "browser_download_url": format!("{base}/files/{filler}"),
            }));
        }
        serde_json::to_vec(&serde_json::json!([{
            "tag_name": "b1234",
            "published_at": "2026-01-02T00:00:00Z",
            "html_url": "https://example.invalid/releases/b1234",
            "assets": assets,
        }]))
        .expect("release json")
    }

    fn context(base: &str, platform: Platform, arch: Arch) -> InstallContext {
        InstallContext::new(platform, arch).with_release_apis(
            format!("{base}/releases-llama"),
            format!("{base}/releases-prism"),
        )
    }

    fn zip_name() -> &'static str {
        "llama-b1234-bin-win-cpu-x64.zip"
    }

    /* --------------------------------- Tests -------------------------------- */

    #[tokio::test]
    async fn install_zip_schreibt_manifest_und_meldet_alle_phasen() {
        backends::clear_release_cache();
        let server = fixture_server().await;
        let zip = build_zip("llama-b1234-bin-win-cpu-x64/llama-server.exe", b"exe-bytes");
        let digest = sha256_hex(&zip);
        let body = release_body(
            &[(zip_name().to_string(), zip.len() as u64, Some(digest))],
            &server.base,
        );
        server.put("/releases-llama", body);
        server.put(&format!("/files/{}", zip_name()), zip);

        let root = scratch("happy");
        let ctx = context(&server.base, Platform::Win32, Arch::X64);
        let mut events = Vec::new();
        let manifest = install_backend(&ctx, &root, "win-cpu-x64", |event| {
            events.push(event.clone())
        })
        .await
        .expect("Installation");

        assert_eq!(manifest.id, "win-cpu-x64");
        assert_eq!(manifest.label, "CPU (x64)");
        assert_eq!(manifest.release, "b1234");
        assert_eq!(
            manifest.release_url,
            "https://example.invalid/releases/b1234"
        );
        assert_eq!(
            manifest.dir,
            root.join("win-cpu-x64").to_string_lossy().to_string()
        );
        assert_eq!(
            manifest.server_path,
            root.join("win-cpu-x64")
                .join("llama-b1234-bin-win-cpu-x64")
                .join("llama-server.exe")
                .to_string_lossy()
                .to_string()
        );
        assert!(Path::new(&manifest.server_path).is_file());
        assert_eq!(manifest.assets, vec![zip_name().to_string()]);
        assert!(!manifest.experimental);
        assert!(!manifest.npu);
        assert!(!manifest.onnx);
        assert_eq!(manifest.installed_at.len(), 24, "ISO wie toISOString()");
        assert!(manifest.installed_at.ends_with('Z'));
        assert!(manifest.installed_at.contains('T'));

        // Manifest auf Platte: dieselben Feldnamen wie der Electron-Code.
        let raw = fs::read_to_string(root.join("win-cpu-x64").join(backends::MANIFEST_FILE))
            .expect("Manifest");
        for key in [
            "\"id\"",
            "\"label\"",
            "\"release\"",
            "\"releaseUrl\"",
            "\"installedAt\"",
            "\"dir\"",
            "\"serverPath\"",
            "\"assets\"",
            "\"experimental\"",
            "\"npu\"",
            "\"onnx\"",
        ] {
            assert!(raw.contains(key), "Manifest ohne {key}: {raw}");
        }
        let parsed: InstalledBackend = serde_json::from_str(&raw).expect("Manifest lesbar");
        assert_eq!(parsed, manifest);

        // Und die Installation gilt als installiert.
        let installed = backends::list_installed(&root).expect("list");
        assert_eq!(installed, vec![manifest.clone()]);

        // Staging ist weg, kein Backend-Rest unter .tmp.
        let tmp_entries = fs::read_dir(root.join(TMP_DIR))
            .map(|dir| dir.count())
            .unwrap_or(0);
        assert_eq!(tmp_entries, 0, "Staging-Verzeichnis nicht aufgeräumt");

        // Start-Ereignis plus mindestens ein Verlaufsereignis pro Chunk; die
        // Chunk-Zahl hängt am HTTP-Client und ist deshalb nicht festgenagelt.
        let downloads = events.iter().filter(|e| e.phase == "download").count();
        let extracts = events.iter().filter(|e| e.phase == "extract").count();
        let dones = events.iter().filter(|e| e.phase == "done").count();
        assert!(downloads >= 2, "Fortschritt je Asset fehlt: {events:?}");
        assert_eq!(extracts, 1);
        assert_eq!(dones, 1);
    }

    #[tokio::test]
    async fn fortschritt_ist_monoton_und_endet_mit_done() {
        backends::clear_release_cache();
        let server = fixture_server().await;
        let zip = build_zip("llama-b1234-bin-win-cpu-x64/llama-server.exe", b"exe-bytes");
        let digest = sha256_hex(&zip);
        let body = release_body(
            &[(zip_name().to_string(), zip.len() as u64, Some(digest))],
            &server.base,
        );
        server.put("/releases-llama", body);
        server.put(&format!("/files/{}", zip_name()), zip);

        let root = scratch("order");
        let ctx = context(&server.base, Platform::Win32, Arch::X64);
        let mut events = Vec::new();
        install_backend(&ctx, &root, "win-cpu-x64", |event| {
            events.push(event.clone())
        })
        .await
        .expect("Installation");

        assert_eq!(events.first().map(|e| e.phase), Some("download"));
        assert_eq!(events.first().and_then(|e| e.percent), Some(0.0));
        assert_eq!(events.last().map(|e| e.phase), Some("done"));
        assert_eq!(events.last().and_then(|e| e.percent), Some(100.0));
        assert!(events.last().and_then(|e| e.manifest.as_ref()).is_some());

        // done_bytes läuft nur vorwärts; der Extract-Schritt steht nach allen
        // Downloads und vor `done`.
        let mut seen_extract = false;
        let mut seen_done = false;
        let mut last = 0u64;
        for event in &events {
            match event.phase {
                "download" => {
                    assert!(!seen_extract && !seen_done, "Download nach extract/done");
                    assert!(event.done_bytes >= last, "done_bytes springt zurück");
                    last = event.done_bytes;
                    assert!(event.file.is_some());
                }
                "extract" => {
                    assert!(!seen_extract && !seen_done, "extract doppelt oder zu spät");
                    assert_eq!(event.done_bytes, event.total_bytes);
                    seen_extract = true;
                }
                "done" => {
                    assert!(seen_extract, "done ohne extract");
                    seen_done = true;
                }
                other => panic!("unbekannte Phase: {other}"),
            }
        }
    }

    #[tokio::test]
    async fn fehlender_digest_bricht_ab_und_laesst_kein_zielverzeichnis() {
        backends::clear_release_cache();
        let server = fixture_server().await;
        let zip = build_zip("llama-b1234-bin-win-cpu-x64/llama-server.exe", b"exe-bytes");
        let body = release_body(
            &[(zip_name().to_string(), zip.len() as u64, None)],
            &server.base,
        );
        server.put("/releases-llama", body);
        server.put(&format!("/files/{}", zip_name()), zip);

        let root = scratch("nodigest");
        let ctx = context(&server.base, Platform::Win32, Arch::X64);
        let error = install_backend(&ctx, &root, "win-cpu-x64", |_| {})
            .await
            .expect_err("ohne Digest darf nicht installiert werden");

        assert_eq!(error.key(), "error.digestMissing");
        assert!(
            !root.join("win-cpu-x64").exists(),
            "Zielverzeichnis nach Fehler vorhanden"
        );
        assert!(backends::list_installed(&root).expect("list").is_empty());
    }

    #[tokio::test]
    async fn kaputtes_archiv_entfernt_das_halb_fertige_verzeichnis() {
        backends::clear_release_cache();
        let server = fixture_server().await;
        let garbage = b"das ist kein zip".to_vec();
        let digest = sha256_hex(&garbage);
        let body = release_body(
            &[(zip_name().to_string(), garbage.len() as u64, Some(digest))],
            &server.base,
        );
        server.put("/releases-llama", body);
        server.put(&format!("/files/{}", zip_name()), garbage);

        let root = scratch("brokenzip");
        let ctx = context(&server.base, Platform::Win32, Arch::X64);
        let error = install_backend(&ctx, &root, "win-cpu-x64", |_| {})
            .await
            .expect_err("kaputtes Archiv");

        assert!(matches!(error, InstallError::Archive(_)), "{error:?}");
        assert!(
            !root.join("win-cpu-x64").exists(),
            "halb installiertes Verzeichnis blieb liegen"
        );
        assert!(backends::list_installed(&root).expect("list").is_empty());
    }

    #[tokio::test]
    async fn fremde_plattform_wird_mit_klarem_fehler_abgelehnt() {
        // linux-cpu auf einem Windows-Kontext: gar kein HTTP-Zugriff nötig.
        let ctx = context("http://127.0.0.1:1", Platform::Win32, Arch::X64);
        let root = scratch("platform");
        let error = install_backend(&ctx, &root, "linux-cpu", |_| {})
            .await
            .expect_err("Plattform passt nicht");

        assert_eq!(error.key(), "error.platformMismatch");
        let detail = error.detail();
        assert!(detail.contains(&("label", "CPU (x64)".to_string())));
        assert!(detail.contains(&("platform", "win32".to_string())));
        assert!(detail.contains(&("arch", "x64".to_string())));
        assert!(!root.join("linux-cpu").exists());
    }

    #[tokio::test]
    async fn release_ohne_passendes_asset_ergibt_asset_missing() {
        backends::clear_release_cache();
        let server = fixture_server().await;
        // Fünf Assets, aber keins passt auf ^llama-.*-bin-win-cpu-x64\.zip$
        let body = release_body(&[], &server.base);
        server.put("/releases-llama", body);

        let root = scratch("noasset");
        let ctx = context(&server.base, Platform::Win32, Arch::X64);
        let error = install_backend(&ctx, &root, "win-cpu-x64", |_| {})
            .await
            .expect_err("kein passendes Asset");

        assert_eq!(error.key(), "error.assetMissing");
        assert!(!root.join("win-cpu-x64").exists());
    }

    #[tokio::test]
    async fn unbekanntes_backend_wird_abgelehnt() {
        let ctx = context("http://127.0.0.1:1", Platform::Linux, Arch::X64);
        let root = scratch("unknown");
        let error = install_backend(&ctx, &root, "gibt-es-nicht", |_| {})
            .await
            .expect_err("unbekannte ID");

        assert_eq!(error.key(), "error.backendUnknown");
        assert_eq!(error.detail(), vec![("id", "gibt-es-nicht".to_string())]);
    }

    /// Doppel für den ONNX-Zweig: kein System-Python, und der uv-Download
    /// scheitert (Release-API zeigt ins Leere).
    struct NoPythonRunner;

    impl CommandRunner for NoPythonRunner {
        fn run(&self, _program: &str, _args: &[String]) -> onnx_backend::CapturedOutput {
            onnx_backend::CapturedOutput {
                status: Some(1),
                stdout: String::new(),
                stderr: "kein Python".to_string(),
            }
        }
    }

    #[tokio::test]
    async fn onnx_backend_wird_an_den_python_installer_verdrahtet() {
        let root = scratch("onnx-dispatch");
        let ctx = InstallContext::new(Platform::Linux, Arch::X64)
            .with_uv_release_api("http://127.0.0.1:1/uv/latest")
            .with_runner(std::sync::Arc::new(NoPythonRunner));
        let error = install_backend(&ctx, &root, "onnx", |_| {})
            .await
            .expect_err("weder System-Python noch uv");
        assert_eq!(error.key(), "error.onnxPythonMissing");
        assert!(matches!(error, InstallError::Onnx(_)));
        // Der ONNX-Zweig lief los: der Anker landet vor dem venv.
        assert!(root
            .join("onnx")
            .join(onnx_backend::ONNX_REQUIREMENTS)
            .is_file());
    }

    #[test]
    fn find_server_binary_findet_binary_in_vierter_ebene() {
        let root = scratch("find-server");
        let deep = root.join("a").join("b").join("c").join("d");
        fs::create_dir_all(&deep).unwrap();
        let server = deep.join("llama-server");
        fs::write(&server, b"x").unwrap();

        assert_eq!(
            find_server_binary(&root, Platform::Linux),
            Some(server.clone())
        );
        assert_eq!(
            find_server_binary(&root.join("fehlt"), Platform::Linux),
            None
        );

        // Eine Ebene tiefer als erlaubt wird nicht mehr gefunden.
        let too_deep = deep.join("e");
        fs::create_dir_all(&too_deep).unwrap();
        fs::write(too_deep.join("llama-server"), b"x").unwrap();
        assert_eq!(find_server_binary(&root, Platform::Linux), Some(server));
    }

    #[cfg(unix)]
    #[test]
    fn entpackte_binaries_und_bibliotheken_sind_ausfuehrbar() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("execbit");
        let sub = dir.join("llama-b1234-bin-ubuntu-x64");
        fs::create_dir_all(&sub).unwrap();
        let server_bin = sub.join("llama-server");
        let library = sub.join("libllama.so");
        let versioned = sub.join("bla.so.1");
        let doc = sub.join("README.md");
        for (file, body) in [
            (&server_bin, &b"bin"[..]),
            (&library, b"lib"),
            (&versioned, b"so"),
            (&doc, b"doc"),
        ] {
            fs::write(file, body).unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
        }

        grant_executable(&server_bin);

        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&server_bin), 0o755);
        assert_eq!(mode(&library), 0o755);
        assert_eq!(mode(&versioned), 0o755, "Versionierte Bibliothek");
        assert_eq!(mode(&doc), 0o644, "Doku bleibt unverändert");
    }

    #[test]
    fn remove_backend_entfernt_nur_das_eigene_verzeichnis() {
        let root = scratch("remove");
        let own = root.join("win-cpu-x64");
        let neighbor = root.join("win-vulkan");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(&neighbor).unwrap();
        fs::write(own.join(backends::MANIFEST_FILE), b"{}").unwrap();

        remove_backend(&root, "win-cpu-x64").expect("entfernen");
        assert!(!own.exists());
        assert!(neighbor.exists(), "Nachbarverzeichnis angefasst");
        // Zweites Entfernen ist kein Fehler (wie fs.rm mit force).
        remove_backend(&root, "win-cpu-x64").expect("erneut entfernen");

        let error = remove_backend(&root, "../win-vulkan").expect_err("Traversal");
        assert_eq!(error.key(), "error.backendUnknown");
        assert!(neighbor.exists());
    }

    /// Endungs-Parität mit dem JS-Installer: `installBackend` entpackt dort nur
    /// `*.zip`, `*.tar.gz` und `*.tgz` (die Regex-Zeilen im JS-Pendant), also
    /// genau das, was `is_extractable` durchlässt. `.tar` fehlt hier bewusst —
    /// `archive::extract` kann es (wie `extractArchiveSafe`), aber kein
    /// Release-Asset eines Backends ist ein nacktes tar.
    #[test]
    fn is_extractable_spiegelt_die_js_installer_liste() {
        for name in [
            "llama-b1234-bin-ubuntu-x64.zip",
            "backend.tar.gz",
            "uv.tgz",
            "LLAMA.ZIP",
            "archiv.TAR.GZ",
        ] {
            assert!(is_extractable(name), "{name} muss entpackt werden");
        }
        for name in [
            "backend.tar",
            "backend.tar.xz",
            "backend.7z",
            "llama-server",
            "backend.zip.part",
        ] {
            assert!(!is_extractable(name), "{name} darf nicht entpackt werden");
        }
    }
}
