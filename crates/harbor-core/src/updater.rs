//! Port von `electron/updater.js` — GitHub-Releases prüfen, Versionen vergleichen,
//! Update-Pakete laden und gegen ihren SHA-256-Digest prüfen.
//!
//! Die Versions- und Asset-Logik ist rein und synchron; nur die beiden
//! Netzwerkfunktionen (`fetch_latest_release`, `download_file`) brauchen tokio.
//! Digest-Prüfung ist fail closed: ohne Digest wird kein Download als fertig
//! gemeldet (gleiche Regel wie in `integrity`).

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::Serialize;
use serde_json::Value;
use tokio::io::AsyncWriteExt;

use crate::integrity::{verify_download, Expected, IntegrityError};

pub const DEFAULT_REPO: &str = "Goitonthefloor/modelharbor";
pub const API: &str = "https://api.github.com";

/// Fehler der Update-Prüfung. `code()` liefert den i18n-Schlüssel.
#[derive(Debug)]
pub enum UpdaterError {
    /// Download-URL ist kein http(s)-Ziel.
    InvalidUrl,
    /// Server antwortete mit einem Fehlerstatus.
    DownloadFailed(u16),
    /// Netzwerk-/Protokollfehler (auch: GitHub-Antwort unbrauchbar).
    Http(String),
    /// Inaktivitäts-Timeout oder Anfrage-Timeout.
    Timeout,
    /// Dateisystemfehler.
    Io(io::Error),
    /// Prüfsummen-Abgleich fehlgeschlagen.
    Integrity(IntegrityError),
}

impl UpdaterError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            UpdaterError::InvalidUrl => "error.invalidDownloadUrl",
            UpdaterError::DownloadFailed(_) => "error.updateDownloadFailed",
            UpdaterError::Http(_) => "error.updateHttp",
            UpdaterError::Timeout => "error.updateTimeout",
            UpdaterError::Io(_) => "error.updateIo",
            UpdaterError::Integrity(err) => err.code(),
        }
    }
}

impl std::fmt::Display for UpdaterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdaterError::InvalidUrl => write!(f, "Download-Adresse ist keine http(s)-URL"),
            UpdaterError::DownloadFailed(status) => {
                write!(f, "Update-Download fehlgeschlagen (HTTP {status})")
            }
            UpdaterError::Http(msg) => write!(f, "GitHub-Antwort fehlerhaft: {msg}"),
            UpdaterError::Timeout => write!(f, "Zeitüberschreitung beim Update-Download"),
            UpdaterError::Io(err) => write!(f, "Dateifehler beim Update: {err}"),
            UpdaterError::Integrity(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for UpdaterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            UpdaterError::Io(err) => Some(err),
            UpdaterError::Integrity(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for UpdaterError {
    fn from(err: io::Error) -> Self {
        UpdaterError::Io(err)
    }
}

impl From<IntegrityError> for UpdaterError {
    fn from(err: IntegrityError) -> Self {
        UpdaterError::Integrity(err)
    }
}

impl From<reqwest::Error> for UpdaterError {
    fn from(err: reqwest::Error) -> Self {
        if err.is_timeout() {
            UpdaterError::Timeout
        } else {
            UpdaterError::Http(err.to_string())
        }
    }
}

/* --------------------------- Versionen --------------------------- */

/// Zerlegte Version: `1.7.4-beta.1` → major 1, minor 7, patch 4, build 0,
/// prerelease "beta.1". Fehlende Segmente sind 0, damit ein Release-Tag "2.0"
/// als echtes Major-Update erkannt wird und nicht als „up-to-date“ durchfällt.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub build: u32,
    pub prerelease: String,
}

fn digits_at(s: &str, pos: usize) -> Option<(u32, usize)> {
    let bytes = s.as_bytes();
    let mut end = pos;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == pos {
        return None;
    }
    let n = s[pos..end].parse::<u32>().ok()?;
    Some((n, end))
}

/// Erster Ziffernblock zählt; Präfixe wie `v` oder `release-` fallen dadurch weg.
/// Alles ohne Zahl ergibt `None`.
pub fn parse_version(raw: Option<&str>) -> Option<Version> {
    let s = raw.unwrap_or("").trim();
    let start = s.as_bytes().iter().position(u8::is_ascii_digit)?;
    let (major, mut pos) = digits_at(s, start)?;
    let segment = |pos: &mut usize| -> u32 {
        if s.as_bytes().get(*pos) == Some(&b'.') {
            if let Some((n, end)) = digits_at(s, *pos + 1) {
                *pos = end;
                return n;
            }
        }
        0
    };
    let minor = segment(&mut pos);
    let patch = segment(&mut pos);
    let build = segment(&mut pos);
    let mut prerelease = String::new();
    if s.as_bytes().get(pos) == Some(&b'-') {
        let mut end = pos + 1;
        while end < s.len()
            && (s.as_bytes()[end].is_ascii_alphanumeric() || s.as_bytes()[end] == b'.')
        {
            end += 1;
        }
        if end > pos + 1 {
            prerelease = s[pos + 1..end].to_string();
        }
    }
    Some(Version {
        major,
        minor,
        patch,
        build,
        prerelease,
    })
}

/// Vergleich zweier geparster Versionen: -1, 0 oder 1.
pub fn compare_versions(a: &Version, b: &Version) -> i32 {
    for (x, y) in [
        (a.major, b.major),
        (a.minor, b.minor),
        (a.patch, b.patch),
        (a.build, b.build),
    ] {
        if x != y {
            return if x < y { -1 } else { 1 };
        }
    }
    // '1.7.4-beta.1' ist älter als '1.7.4'; zwei Vorabversionen vergleichen wir als Text.
    if a.prerelease == b.prerelease {
        return 0;
    }
    if a.prerelease.is_empty() {
        return 1;
    }
    if b.prerelease.is_empty() {
        return -1;
    }
    if a.prerelease.as_bytes() < b.prerelease.as_bytes() {
        -1
    } else {
        1
    }
}

pub fn is_newer_version(latest: Option<&str>, current: Option<&str>) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(a), Some(b)) => compare_versions(&a, &b) > 0,
        _ => false,
    }
}

/* --------------------------- Asset-Auswahl --------------------------- */

/// Ein Release-Asset. `sha256` ist bereits ohne `sha256:`-Präfix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

/// Bestes Update-Asset je Plattform. Nur bekannte Plattformen werden bedient:
/// ein unbekanntes System (z. B. freebsd) darf nicht stillschweigend das
/// Linux-AppImage bekommen. Windows akzeptiert nur NSIS-Installer
/// (`…Setup….exe`); beliebige .exe (Helfer, Uninstaller) sind es nicht.
pub fn pick_asset<'a>(assets: &'a [Asset], platform: &str) -> Option<&'a Asset> {
    let matches = |a: &&Asset| -> bool {
        let name = a.name.to_ascii_lowercase();
        match platform {
            "linux" => name.ends_with(".appimage"),
            "win32" => name.ends_with(".exe") && name.contains("setup"),
            "darwin" => name.ends_with(".dmg"),
            _ => false,
        }
    };
    match platform {
        "linux" | "win32" | "darwin" => assets.iter().find(matches),
        _ => None,
    }
}

/* --------------------------- GitHub-Release --------------------------- */

/// Konfiguration der GitHub-Abfrage. `api_base` ist ein Parameter, damit Tests
/// gegen einen lokalen Server laufen (kein Netzwerk nach außen).
#[derive(Debug, Clone, Copy)]
pub struct UpdaterConfig<'a> {
    pub api_base: &'a str,
    pub repo: &'a str,
    pub timeout: Duration,
}

impl Default for UpdaterConfig<'_> {
    fn default() -> Self {
        UpdaterConfig {
            api_base: API,
            repo: DEFAULT_REPO,
            timeout: Duration::from_secs(15),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub name: String,
    pub body: String,
    pub published_at: Option<String>,
    pub html_url: String,
    pub assets: Vec<Asset>,
}

/// Digest der zuletzt geholten Release-Assets (Download-URL → sha256). Damit
/// prüft `download_file` auch dann, wenn der Aufrufer keinen Digest mitschickt.
fn release_digests() -> &'static Mutex<HashMap<String, String>> {
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_digests() -> std::sync::MutexGuard<'static, HashMap<String, String>> {
    release_digests()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// GitHub liefert `sha256:<hex>`; ohne Digest bleibt das Feld `None`.
pub(crate) fn digest_of(asset: &Value) -> Option<String> {
    let raw = asset["digest"].as_str().unwrap_or("");
    let hex = match raw.get(..7) {
        Some(prefix) if prefix.eq_ignore_ascii_case("sha256:") => &raw[7..],
        _ => raw,
    };
    if hex.is_empty() {
        None
    } else {
        Some(hex.to_string())
    }
}

/// Baut ein `Release` aus der JSON-Antwort der GitHub-API.
pub fn parse_release(data: &Value) -> Release {
    let text = |key: &str| data[key].as_str().unwrap_or("").to_string();
    let tag = text("tag_name");
    let name = match data["name"].as_str() {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => tag.clone(),
    };
    let assets = data["assets"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|a| Asset {
                    name: a["name"].as_str().unwrap_or("").to_string(),
                    url: a["browser_download_url"].as_str().unwrap_or("").to_string(),
                    size: a["size"].as_u64().unwrap_or(0),
                    sha256: digest_of(a),
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Release {
        tag,
        name,
        // Notizen sind nur Beiwerk für die Oberfläche; 2000 Zeichen genügen.
        body: text("body").chars().take(2000).collect(),
        published_at: data["published_at"].as_str().map(str::to_string),
        html_url: text("html_url"),
        assets,
    }
}

/// Holt das jüngste Release. `Ok(None)` heißt: es gibt noch kein Release (404).
pub async fn fetch_latest_release(cfg: UpdaterConfig<'_>) -> Result<Option<Release>, UpdaterError> {
    let client = Client::builder().timeout(cfg.timeout).build()?;
    let url = format!("{}/repos/{}/releases/latest", cfg.api_base, cfg.repo);
    let res = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "ModelHarbor")
        .send()
        .await?;
    if res.status().as_u16() == 404 {
        return Ok(None);
    }
    if !res.status().is_success() {
        return Err(UpdaterError::Http(format!(
            "GitHub-Antwort {}",
            res.status().as_u16()
        )));
    }
    let data: Value = res.json().await?;
    let release = parse_release(&data);
    let mut digests = lock_digests();
    digests.clear();
    for asset in &release.assets {
        if !asset.url.is_empty() {
            if let Some(sha) = &asset.sha256 {
                digests.insert(asset.url.clone(), sha.clone());
            }
        }
    }
    Ok(Some(release))
}

/* --------------------------- Check --------------------------- */

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckResult {
    pub update_available: bool,
    /// `newer`, `up-to-date` oder `no-release`.
    pub reason: &'static str,
    pub latest: Option<Release>,
    pub asset: Option<Asset>,
}

pub async fn check_for_update(
    cfg: UpdaterConfig<'_>,
    current_version: &str,
    platform: &str,
) -> Result<CheckResult, UpdaterError> {
    let Some(latest) = fetch_latest_release(cfg).await? else {
        return Ok(CheckResult {
            update_available: false,
            reason: "no-release",
            latest: None,
            asset: None,
        });
    };
    let available = is_newer_version(Some(&latest.tag), Some(current_version));
    let asset = if available {
        pick_asset(&latest.assets, platform).cloned()
    } else {
        None
    };
    Ok(CheckResult {
        update_available: available,
        reason: if available { "newer" } else { "up-to-date" },
        latest: Some(latest),
        asset,
    })
}

/* --------------------------- Download mit Fortschritt --------------------------- */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Download,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub phase: Phase,
    pub percent: f64,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    /// Inaktivitäts-Timeout: bricht nur ab, wenn keine Daten mehr fließen
    /// (ein Gesamt-Timeout würde große Installer mitten im Download abbrechen).
    pub inactivity: Duration,
    /// Erwarteter SHA-256; ohne Angabe zählt der Digest aus der Release-API.
    pub sha256: Option<String>,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        DownloadOptions {
            inactivity: Duration::from_secs(60),
            sha256: None,
        }
    }
}

#[derive(Debug)]
pub struct Download {
    pub dest: PathBuf,
    pub size: u64,
}

/// Lädt ein Update-Paket und prüft es gegen den SHA-256-Digest. Ohne Digest
/// schlägt der Download fehl (fail closed) — eine ungeprüfte Datei wird nie als
/// fertig gemeldet, und eine manipulierte Datei bleibt nicht liegen.
pub async fn download_file(
    url: &str,
    dest: impl AsRef<Path>,
    options: DownloadOptions,
    on_progress: impl Fn(Progress),
) -> Result<Download, UpdaterError> {
    let client = Client::builder().user_agent("ModelHarbor").build()?;
    download_file_with(&client, url, dest, options, on_progress).await
}

/// Dieselbe Funktion mit vorgegebenem Client. Der Client wird hereingereicht,
/// damit Tests gegen den TLS-Testserver fahren können: nur mit dem
/// Fixture-Zertifikat als Root bleibt die Kettenprüfung aktiv, statt sie per
/// `danger_accept_invalid_certs` abzuschalten.
pub(crate) async fn download_file_with(
    client: &Client,
    url: &str,
    dest: impl AsRef<Path>,
    options: DownloadOptions,
    on_progress: impl Fn(Progress),
) -> Result<Download, UpdaterError> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(UpdaterError::InvalidUrl);
    }
    let dest = dest.as_ref().to_path_buf();
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }

    let res = client.get(url).send().await?;
    if !res.status().is_success() {
        return Err(UpdaterError::DownloadFailed(res.status().as_u16()));
    }
    let total = res.content_length().unwrap_or(0);

    let mut file = tokio::fs::File::create(&dest).await?;
    let mut res = res;
    let mut done: u64 = 0;
    let mut last_emit: Option<Instant> = None;
    let result = async {
        loop {
            let next = tokio::time::timeout(options.inactivity, res.chunk()).await;
            let chunk = match next {
                Ok(chunk) => chunk?,
                Err(_) => return Err(UpdaterError::Timeout),
            };
            let Some(chunk) = chunk else { break };
            file.write_all(&chunk).await?;
            done += chunk.len() as u64;
            let now = Instant::now();
            let due = match last_emit {
                None => true,
                Some(at) => now.duration_since(at) > Duration::from_millis(150),
            };
            if due || (total > 0 && done == total) {
                last_emit = Some(now);
                on_progress(Progress {
                    phase: Phase::Download,
                    percent: if total > 0 {
                        (done as f64 / total as f64 * 100.0).min(100.0)
                    } else {
                        0.0
                    },
                    done_bytes: done,
                    total_bytes: total,
                });
            }
        }
        file.flush().await?;
        Ok::<(), UpdaterError>(())
    }
    .await;

    if let Err(err) = result {
        drop(file);
        let _ = tokio::fs::remove_file(&dest).await;
        return Err(err);
    }
    drop(file);

    // Erst prüfen, dann „fertig“ melden: `verify_download` wirft bei fehlendem
    // oder abweichendem Digest und entfernt die Datei wieder.
    let label = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let expected = options
        .sha256
        .clone()
        .or_else(|| lock_digests().get(url).cloned());
    let check_path = dest.clone();
    let verified = tokio::task::spawn_blocking(move || {
        verify_download(
            &check_path,
            &Expected {
                sha256: expected.as_deref(),
                blob_id: None,
            },
            &label,
        )
    })
    .await
    .map_err(|err| UpdaterError::Http(err.to_string()))?;
    if let Err(err) = verified {
        let _ = tokio::fs::remove_file(&dest).await;
        return Err(UpdaterError::Integrity(err));
    }

    on_progress(Progress {
        phase: Phase::Done,
        percent: 100.0,
        done_bytes: done,
        total_bytes: total,
    });
    Ok(Download { dest, size: done })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_https;
    use crate::test_https::response;
    use sha2::{Digest as _, Sha256};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sha256_hex(body: &[u8]) -> String {
        Sha256::digest(body)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Lokaler HTTP-Server: beantwortet jeden Request über `handler(pfad)`.
    /// Es geht kein Netzwerkaufruf nach außen.
    async fn serve(handler: impl Fn(&str) -> (u16, Vec<u8>) + Send + Sync + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = sock.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let path = req
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/")
                        .split('?')
                        .next()
                        .unwrap_or("/")
                        .to_string();
                    let (status, body) = handler(&path);
                    let head = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }

    fn github_json(tag: &str, assets: &[(&str, &str, u64, Option<String>)]) -> Vec<u8> {
        let assets: Vec<Value> = assets
            .iter()
            .map(|(name, url, size, digest)| {
                serde_json::json!({
                    "name": name,
                    "browser_download_url": url,
                    "size": size,
                    "digest": digest,
                })
            })
            .collect();
        serde_json::json!({
            "tag_name": tag,
            "name": tag,
            "body": "Notizen",
            "published_at": "2026-01-01T00:00:00Z",
            "html_url": "https://example.invalid/release",
            "assets": assets,
        })
        .to_string()
        .into_bytes()
    }

    fn cfg(api_base: &str) -> UpdaterConfig<'_> {
        UpdaterConfig {
            api_base,
            repo: "test/repo",
            timeout: Duration::from_secs(10),
        }
    }

    /// Der Digest-Cache ist prozessweit (jede Release-Abfrage ersetzt ihn).
    /// Tests, die ihn füllen oder daraus lesen, laufen deshalb seriell — sonst
    /// leert ein parallel laufender Test den Cache mitten im Download.
    /// Der Guard lebt bewusst über `await`-Punkte hinweg; der Wrapper macht
    /// das für den Linter sichtbar zu einer Resource statt zu einem Lock.
    struct DigestCacheGate {
        _gate: std::sync::MutexGuard<'static, ()>,
    }

    fn digest_cache_guard() -> DigestCacheGate {
        static GATE: Mutex<()> = Mutex::new(());
        DigestCacheGate {
            _gate: GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()),
        }
    }

    /* --------------------------- Versionsmatrix --------------------------- */

    #[test]
    fn parse_version_fills_missing_segments_and_drops_prefixes() {
        let matrix = [
            ("2.0", (2, 0, 0, 0, "")),
            ("1.8", (1, 8, 0, 0, "")),
            ("v2.0", (2, 0, 0, 0, "")),
            ("1.7.4", (1, 7, 4, 0, "")),
            ("1.7.4.1", (1, 7, 4, 1, "")),
            ("1.7.4-beta.1", (1, 7, 4, 0, "beta.1")),
            ("release-2.0.0", (2, 0, 0, 0, "")),
            ("release-2.1", (2, 1, 0, 0, "")),
        ];
        for (input, (major, minor, patch, build, prerelease)) in matrix {
            let got = parse_version(Some(input)).unwrap_or_else(|| panic!("parse({input:?})"));
            assert_eq!(
                got,
                Version {
                    major,
                    minor,
                    patch,
                    build,
                    prerelease: prerelease.to_string(),
                },
                "parse_version({input:?})"
            );
        }
        // Nichts Parsebares bleibt null
        for input in ["", "abc", "latest"] {
            assert_eq!(parse_version(Some(input)), None, "parse_version({input:?})");
        }
        assert_eq!(parse_version(None), None);
    }

    #[test]
    fn is_newer_version_recognizes_two_digit_major_updates() {
        let wahr = [
            ("2.0", "1.7.4"),
            ("2.0", "1.8"),
            ("1.8", "1.7.4"),
            ("release-2.0.0", "1.8.0"),
            ("v2.0.0", "1.8.0"),
            ("1.7.4.1", "1.7.4"),
            ("1.7.4", "1.7.4-beta.1"),
            ("1.7.4-beta.2", "1.7.4-beta.1"),
        ];
        for (latest, current) in wahr {
            assert!(
                is_newer_version(Some(latest), Some(current)),
                "{latest} > {current}"
            );
        }
        let falsch = [
            ("1.8", "2.0"),
            ("1.7.4", "1.7.4"),
            ("1.7.4-beta.1", "1.7.4"),
            ("1.8.0", "release-2.0.0"),
            ("1.7.4", "1.7.4.1"),
            ("garbage", "1.8.0"),
        ];
        for (latest, current) in falsch {
            assert!(
                !is_newer_version(Some(latest), Some(current)),
                "{latest} <= {current}"
            );
        }
    }

    /* --------------------------- Asset-Matrix --------------------------- */

    fn asset(name: &str) -> Asset {
        Asset {
            name: name.to_string(),
            url: format!("https://example.invalid/{name}"),
            size: 0,
            sha256: None,
        }
    }

    #[test]
    fn asset_matrix_6_assets_times_3_platforms() {
        let assets = vec![
            asset("ModelHarbor-Setup-2.0.0.exe"),
            asset("ModelHarbor-2.0.0.AppImage"),
            asset("ModelHarbor-2.0.0-arm64.dmg"),
            asset("helper.exe"),
            asset("ModelHarbor-2.0.0.deb"),
            asset("latest.yml"),
        ];
        let matrix = [
            ("linux", "ModelHarbor-2.0.0.AppImage"),
            ("win32", "ModelHarbor-Setup-2.0.0.exe"),
            ("darwin", "ModelHarbor-2.0.0-arm64.dmg"),
        ];
        for (platform, want) in matrix {
            let hit = pick_asset(&assets, platform)
                .unwrap_or_else(|| panic!("{platform} hat kein Asset"));
            assert_eq!(hit.name, want, "{platform} -> {want}");
        }
    }

    #[test]
    fn only_the_nsis_installer_counts_as_windows_package() {
        let nur_helfer = vec![asset("helper.exe")];
        assert!(
            pick_asset(&nur_helfer, "win32").is_none(),
            "helper.exe ist kein Installer"
        );
        let mit_beidem = vec![asset("helper.exe"), asset("ModelHarbor-Setup-2.0.0.exe")];
        assert_eq!(
            pick_asset(&mit_beidem, "win32").map(|a| a.name.as_str()),
            Some("ModelHarbor-Setup-2.0.0.exe")
        );
    }

    #[test]
    fn unknown_platforms_get_no_appimage_slipped_in() {
        let assets = vec![asset("ModelHarbor-2.0.0.AppImage")];
        for platform in ["freebsd", "openbsd", "android"] {
            assert!(pick_asset(&assets, platform).is_none(), "{platform}");
        }
    }

    #[test]
    fn macos_without_dmg_is_rejected_cleanly() {
        let ohne_dmg = vec![asset("ModelHarbor-2.0.0.AppImage"), asset("setup.exe")];
        assert!(pick_asset(&ohne_dmg, "darwin").is_none());
        // Ein .zip wird nicht als macOS-Paket akzeptiert
        let zip = vec![asset("ModelHarbor-2.0.0-mac.zip")];
        assert!(pick_asset(&zip, "darwin").is_none());
    }

    #[test]
    fn empty_or_broken_asset_lists_yield_none() {
        assert!(pick_asset(&[], "linux").is_none());
        let blank = vec![Asset {
            name: String::new(),
            url: String::new(),
            size: 0,
            sha256: None,
        }];
        assert!(pick_asset(&blank, "linux").is_none());
    }

    /* --------------------------- Netzwerk --------------------------- */

    #[tokio::test]
    async fn check_for_update_reports_tag_2_0_as_available() {
        let _gate = digest_cache_guard();
        let digest = format!("sha256:{}", "a".repeat(64));
        let json = github_json(
            "2.0",
            &[(
                "ModelHarbor-2.0.0.AppImage",
                "https://example.invalid/a.AppImage",
                1,
                Some(digest),
            )],
        );
        let base = serve(move |_| (200, json.clone())).await;
        let r = check_for_update(cfg(&base), "1.8.0", "linux")
            .await
            .unwrap();
        assert!(r.update_available);
        assert_eq!(r.reason, "newer");
        assert_eq!(r.latest.unwrap().tag, "2.0");
    }

    #[tokio::test]
    async fn fetch_latest_release_takes_sha256_digest_from_assets() {
        let _gate = digest_cache_guard();
        let digest = "b".repeat(64);
        let json = github_json(
            "2.0.0",
            &[(
                "ModelHarbor-2.0.0.AppImage",
                "https://example.invalid/a.AppImage",
                7,
                Some(format!("sha256:{digest}")),
            )],
        );
        let base = serve(move |_| (200, json.clone())).await;
        let rel = fetch_latest_release(cfg(&base)).await.unwrap().unwrap();
        assert_eq!(
            rel.assets[0].sha256.as_deref(),
            Some(digest.as_str()),
            "Präfix \"sha256:\" wird entfernt"
        );
    }

    #[tokio::test]
    async fn missing_release_is_none() {
        let _gate = digest_cache_guard();
        let base = serve(|_| (404, b"{}".to_vec())).await;
        assert!(fetch_latest_release(cfg(&base)).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn download_checks_explicit_digest_and_deletes_on_mismatch() {
        let body = b"update-paket".to_vec();
        let served = body.clone();
        let server = test_https::spawn_server(move |_| response("200 OK", &[], &served)).await;
        let client = test_https::client();
        let dir = tempdir();

        // passender Digest (auch mit 'sha256:'-Präfix) wird akzeptiert
        let ok_dest = dir.join("ok.exe");
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let res = download_file_with(
            &client,
            &server.url("/ok.exe"),
            &ok_dest,
            DownloadOptions {
                sha256: Some(format!("sha256:{}", sha256_hex(&body))),
                ..Default::default()
            },
            move |p| sink.lock().unwrap().push(p),
        )
        .await
        .unwrap();
        assert_eq!(res.size, body.len() as u64);
        assert_eq!(res.dest, ok_dest);
        assert_eq!(std::fs::read(&ok_dest).unwrap(), body);
        // Parität zu hardening.test.js: das letzte Event ist 'done' mit 100 %,
        // davor gab es echte Download-Fortschritte.
        let seen = events.lock().unwrap().clone();
        let last = seen.last().expect("mindestens ein Fortschritts-Event");
        assert_eq!(last.phase, Phase::Done);
        assert_eq!(last.percent, 100.0);
        assert_eq!(last.done_bytes, body.len() as u64);
        assert_eq!(last.total_bytes, body.len() as u64);
        assert!(
            seen.iter().any(|p| p.phase == Phase::Download),
            "ein Download-Event fehlt: {seen:?}"
        );

        // falscher Digest: Abbruch, Datei wird entfernt, kein 'done'-Event
        let bad_dest = dir.join("bad.exe");
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let err = download_file_with(
            &client,
            &server.url("/bad.exe"),
            &bad_dest,
            DownloadOptions {
                sha256: Some("c".repeat(64)),
                ..Default::default()
            },
            move |p| sink.lock().unwrap().push(p),
        )
        .await
        .unwrap_err();
        let text = format!("{err} {}", err.code()).to_lowercase();
        assert!(
            text.contains("prüfsumme") || text.contains("checksum"),
            "{text}"
        );
        assert!(!bad_dest.exists(), "manipulierte Datei bleibt nicht liegen");
        assert!(
            !events
                .lock()
                .unwrap()
                .iter()
                .any(|e| e.phase == Phase::Done),
            "kein Erfolgsevent"
        );
    }

    #[tokio::test]
    async fn download_without_digest_is_rejected_fail_closed() {
        let served = b"ohne-digest".to_vec();
        let server = test_https::spawn_server(move |_| response("200 OK", &[], &served)).await;
        let dest = tempdir().join("ohne.exe");
        let err = download_file_with(
            &test_https::client(),
            &server.url("/ohne.exe"),
            &dest,
            DownloadOptions::default(),
            |_| {},
        )
        .await
        .unwrap_err();
        let text = format!("{err} {}", err.code()).to_lowercase();
        assert!(
            text.contains("prüfsumme") || text.contains("checksum"),
            "{text}"
        );
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn download_uses_release_api_digest_when_none_is_given() {
        let _gate = digest_cache_guard();
        let body = b"release-paket".to_vec();
        let served = body.clone();
        let asset_server =
            test_https::spawn_server(move |_| response("200 OK", &[], &served)).await;
        let url = asset_server.url("/ModelHarbor-2.0.0.AppImage");
        let digest = format!("sha256:{}", sha256_hex(&body));
        let json = github_json(
            "2.0.0",
            &[(
                "ModelHarbor-2.0.0.AppImage",
                url.as_str(),
                body.len() as u64,
                Some(digest),
            )],
        );
        // Die Release-API bleibt auf dem Klartext-Server: `fetch_latest_release`
        // baut seinen eigenen Client. Geprüft wird der Paketdownload — und der
        // läuft über TLS mit Zertifikatskette.
        let api = serve(move |_| (200, json.clone())).await;

        // Die Release-API füllt den Digest-Cache …
        let release = fetch_latest_release(cfg(&api)).await.unwrap().unwrap();
        assert_eq!(release.assets[0].url, url);

        // … ein Download ohne expliziten Digest wird trotzdem geprüft und besteht.
        let dest = tempdir().join("cached.AppImage");
        let res = download_file_with(
            &test_https::client(),
            &url,
            &dest,
            DownloadOptions::default(),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(res.size, body.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), body);
    }

    /// F4-Kern: der Digest stammt aus der Release-API, das ausgelieferte Paket
    /// passt nicht dazu → Download wird verworfen, keine Datei bleibt liegen.
    /// Genau dieser Fall ist der Grund, warum ohne Digest fail closed gilt.
    #[tokio::test]
    async fn release_api_digest_catches_tampered_download() {
        let _gate = digest_cache_guard();
        let real = b"echtes-paket".to_vec();
        let tampered = b"manipuliertes-paket".to_vec();
        let served = tampered.clone();
        let asset_server = test_https::spawn_server(move |_| response("200 OK", &[], &served)).await;
        let url = asset_server.url("/ModelHarbor-2.0.0.AppImage");
        let json = github_json(
            "2.0.0",
            &[(
                "ModelHarbor-2.0.0.AppImage",
                url.as_str(),
                real.len() as u64,
                Some(format!("sha256:{}", sha256_hex(&real))),
            )],
        );
        let api = serve(move |_| (200, json.clone())).await;

        let release = fetch_latest_release(cfg(&api)).await.unwrap().unwrap();
        assert_eq!(release.assets[0].url, url);

        let dest = tempdir().join("tampered.AppImage");
        let err = download_file_with(
            &test_https::client(),
            &url,
            &dest,
            DownloadOptions::default(),
            |_| {},
        )
        .await
        .unwrap_err();
        let text = format!("{err} {}", err.code()).to_lowercase();
        assert!(
            text.contains("prüfsumme") || text.contains("checksum"),
            "{text}"
        );
        assert!(!dest.exists(), "manipulierte Datei bleibt nicht liegen");
    }

    /// `hardening.test.js`: das Ziel ist ein Verzeichnis → Fehler statt Panik,
    /// und das Verzeichnis bleibt bestehen (kein Aufräumen am falschen Pfad).
    #[tokio::test]
    async fn download_into_a_directory_fails_without_touching_it() {
        let served = vec![0x41u8; 100];
        let server = test_https::spawn_server(move |_| response("200 OK", &[], &served)).await;
        let dir = tempdir();
        let dest = dir.join("ist-ein-verzeichnis");
        std::fs::create_dir_all(&dest).unwrap();

        let err = download_file_with(
            &test_https::client(),
            &server.url("/update.exe"),
            &dest,
            DownloadOptions {
                sha256: Some("a".repeat(64)),
                ..Default::default()
            },
            |_| {},
        )
        .await
        .unwrap_err();

        assert!(
            matches!(err, UpdaterError::Io(_)),
            "Schreibfehler muss als Io gemeldet werden, war: {err}"
        );
        assert!(dest.is_dir(), "das Verzeichnis bleibt bestehen");
    }

    /// `hardening.test.js`: ein Dienst, der den Rumpf nie fertig schreibt, muss
    /// über den Inaktivitäts-Timeout abbrechen — und die Teildatei entfernen.
    #[tokio::test]
    async fn inactivity_timeout_aborts_a_stalled_download() {
        // Angekündigt ist 1 MB, geliefert werden 10 Bytes; danach bleibt die
        // Verbindung offen (kein EOF, kein Verbindungsabbau).
        let mut partial =
            b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\nConnection: close\r\n\r\n".to_vec();
        partial.extend_from_slice(&[0x41u8; 10]);
        let server =
            test_https::spawn_stalling_server(move |_| partial.clone(), Duration::from_secs(10))
                .await;
        let dest = tempdir().join("haengt.exe");

        let err = download_file_with(
            &test_https::client(),
            &server.url("/x"),
            &dest,
            DownloadOptions {
                inactivity: Duration::from_millis(250),
                sha256: Some("b".repeat(64)),
            },
            |_| {},
        )
        .await
        .unwrap_err();

        assert!(matches!(err, UpdaterError::Timeout), "{err}");
        assert!(!dest.exists(), "unvollstaendige Datei bleibt nicht liegen");
    }

    fn tempdir() -> PathBuf {
        let name = format!(
            "mh-upd-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn invalid_url_is_rejected_before_any_io() {
        let dir = tempdir();
        for url in ["file:///etc/passwd", "ftp://example.invalid/x.exe", ""] {
            let dest = dir.join("nicht/angelegt/x.exe");
            let res = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(download_file(
                    url,
                    &dest,
                    DownloadOptions::default(),
                    |_| {},
                ));
            assert!(
                matches!(res, Err(UpdaterError::InvalidUrl)),
                "{url:?} muss vor jedem Netzzugriff abgelehnt werden"
            );
            // Auch das Elternverzeichnis darf nicht entstehen: die Prüfung
            // läuft vor `create_dir_all` und vor dem Schreiben.
            assert!(!dir.join("nicht").exists(), "{url:?} hat IO ausgelöst");
        }
    }
}
