//! Engine-Lebenszyklus des Bilder-Tabs — `electron/image-service.js` ohne
//! Install-/Download-Orchestrierung.
//!
//! Portiert: HTTP-Bausteine (`request`/`httpJson`/`httpBuffer`), ComfyUI-Sonde
//! samt 8-Sekunden-Zwischenspeicher (`comfyProbe`, `refreshComfy`, `checkComfy`,
//! `comfyCheckpointsList`), Prozessstart (`startComfyLocal`, `startSd`),
//! Beenden (`stopEngine`), Log-Ring (`pushEngineLog`, `attachLogs`), `engineEnv`,
//! `waitHttp`, `findPython`, `randomToken` und die Job-Runner (`runJob`,
//! `runSdJob`, `runNcnnJob`, `runTelaJob`, `runComfyJob`).
//!
//! Nicht Teil dieses Slices: die Install-/Download-Orchestrierung (liegt in
//! [`crate::image_service_orchestration`]). Electron-Gebundenes (`nativeImage`,
//! `child.kill` aus Electron-Sicht) bleibt draußen — Prozesse laufen über den
//! injizierbaren [`EngineSpawner`], damit Tests ohne echte Prozesse auskommen.
//!
//! Parität: Uhrzeit (`Date.now()`), Zwischenspeicher-Zeitpunkt, Zufalls-Seeds
//! und das temporäre Verzeichnis kommen von außen (`JobContext`), Fristen
//! stecken in [`JobTimings`]. Abweichungen sind an der jeweiligen Stelle
//! kommentiert.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::time::Instant;

use crate::image_download::{self, is_model_installed};
use crate::image_logic::{self, HwInfo, Verdict};
use crate::image_service::{self, ImageServiceError, ImageSettings};
use crate::image_service_orchestration::{
    refresh_gallery_version, ComfyState, EngineRunState, EngineState, GenerateTarget,
    ImageServiceState, CKPT_PREFIX, COMFY_ENGINE, NCNN_ENGINE, SD_ENGINE, TELA_ENGINE,
};

/* ------------------------------ Konstanten ------------------------------ */

/// `MAX_LOG_LINES` — Ringpuffer der Engine-Logs.
pub const MAX_LOG_LINES: usize = 300;

/// `pushEngineLog` kappt jede Zeile auf 500 Zeichen.
pub const MAX_LOG_CHARS: usize = 500;

/// Rohpuffer der stderr-Ausgabe (`tail.slice(-4000)` im Original).
pub const TAIL_CHARS: usize = 4000;

/// Fehlertext eines Prozesses wird auf die letzten 800 Zeichen gekappt.
pub const TAIL_ERROR_CHARS: usize = 800;

/// Der ComfyUI-Start sammelt nur 120 Zeilen à 300 Zeichen.
pub const COMFY_LOG_LINES: usize = 120;
pub const COMFY_LOG_CHARS: usize = 300;

/// `comfyCache` gilt 8 Sekunden pro URL.
pub const COMFY_CACHE_TTL_MS: f64 = 8_000.0;

/// Voreinstellungen der Fristen (JS: `timeoutMs || 15000` bzw. `|| 60000`).
pub const REQUEST_TIMEOUT: Duration = Duration::from_millis(15_000);
pub const BUFFER_TIMEOUT: Duration = Duration::from_millis(60_000);

/// Einzelabfrage im Warteschleifen-Poll (`AbortSignal.timeout(2500)`).
pub const POLL_TIMEOUT: Duration = Duration::from_millis(2_500);

/// `comfyProbe` liest `/system_stats` mit 2,5 s und `/object_info` mit 5 s.
pub const COMFY_STATS_TIMEOUT: Duration = Duration::from_millis(2_500);
pub const COMFY_INFO_TIMEOUT: Duration = Duration::from_millis(5_000);

/// `waitHttp`-Takt (`await sleep(800)`).
pub const WAIT_POLL: Duration = Duration::from_millis(800);

/// Startfristen: ComfyUI 3 min, stable-diffusion.cpp 15 min.
pub const COMFY_WAIT_TIMEOUT: Duration = Duration::from_secs(180);
pub const SD_WAIT_TIMEOUT: Duration = Duration::from_secs(900);

/// `stopEngine` wartet 3 s auf das Ende nach SIGTERM.
pub const STOP_GRACE: Duration = Duration::from_secs(3);

/// Erste Ports der beiden lokalen Engines (`server.freePort`).
pub const COMFY_PORT: u16 = 10188;
pub const SD_PORT: u16 = 10120;

/// Lokale Binde-Adresse beider Engines.
pub const ENGINE_HOST: &str = "127.0.0.1";

/* -------------------------------- Fehler -------------------------------- */

/// Fehler der HTTP-Bausteine und des Engine-Starts.
///
/// `code()` liefert den i18n-Schlüssel — aber nur, wo das Original einen
/// Schlüssel benutzt. Transport- und Statusfehler sind im JS rohe Texte
/// (`HTTP 500: …`, `fetch`-Exception) und tragen hier deshalb keinen key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// `signal.aborted` bzw. die Engine ist verschwunden (`img.error.aborted`).
    Aborted,
    /// Frist ohne Erfolg; `last` ist der letzte Fehlertext wie im JS-Klammerzusatz.
    Timeout { last: Option<String> },
    /// Nicht-2xx bei [`http_json`] — Text wie im Original: `HTTP 500: detail`.
    Http { status: u16, detail: String },
    /// Nicht-2xx bei [`http_buffer`] — `HTTP 404 <link>`.
    HttpLink { status: u16, link: String },
    /// Transportfehler (DNS, Verbindung, TLS) — im JS die `fetch`-Exception.
    Network { detail: String },
    /// Ordner ohne `main.py` (`img.error.comfyDir`).
    ComfyDir,
    /// Kein Python für ComfyUI gefunden (`img.error.comfyPython`).
    ComfyPython,
    /// ComfyUI ließ sich nicht starten (`img.error.comfyLoad`).
    ComfyLoad { detail: String },
    /// Dateisystemfehler beim Vorbereiten (im JS eine rohe Exception).
    Io { detail: String },
}

impl EngineError {
    /// i18n-Schlüssel für die Oberfläche, `None` wo das Original rohen Text zeigt.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            EngineError::Aborted => Some("img.error.aborted"),
            EngineError::Timeout { .. } => Some("img.error.timeout"),
            EngineError::ComfyDir => Some("img.error.comfyDir"),
            EngineError::ComfyPython => Some("img.error.comfyPython"),
            EngineError::ComfyLoad { .. } => Some("img.error.comfyLoad"),
            EngineError::Http { .. }
            | EngineError::HttpLink { .. }
            | EngineError::Network { .. }
            | EngineError::Io { .. } => None,
        }
    }
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // `i18n.t('img.error.aborted')`
            EngineError::Aborted => f.write_str("Abgebrochen."),
            // `i18n.t('img.error.timeout') + ' (' + lastError.message + ')'`
            EngineError::Timeout { last: None } => f.write_str("Zeitüberschreitung."),
            EngineError::Timeout { last: Some(last) } => write!(f, "Zeitüberschreitung. ({last})"),
            // `'HTTP ' + answer.status + (detail ? ': ' + detail : '')`
            EngineError::Http { status, detail } if detail.is_empty() => write!(f, "HTTP {status}"),
            EngineError::Http { status, detail } => write!(f, "HTTP {status}: {detail}"),
            // `'HTTP ' + answer.status + ' ' + link`
            EngineError::HttpLink { status, link } => write!(f, "HTTP {status} {link}"),
            EngineError::Network { detail } => write!(f, "Verbindung fehlgeschlagen: {detail}"),
            EngineError::ComfyDir => f.write_str("Ungültiger ComfyUI-Ordner (main.py fehlt)."),
            EngineError::ComfyPython => f.write_str("Kein Python für ComfyUI gefunden."),
            EngineError::ComfyLoad { detail } => {
                write!(f, "Checkpoint-Liste nicht lesbar: {detail}")
            }
            EngineError::Io { detail } => write!(f, "Dateizugriff fehlgeschlagen: {detail}"),
        }
    }
}

impl std::error::Error for EngineError {}

/// Fehler vor dem eigentlichen Engine-Start (`startSd` wirft sie im Original).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdStartError {
    /// Unbekannte Modell-ID (`img.error.modelUnknown`).
    ModelUnknown { id: String },
    /// Das Backend `sd-cpp` ist nicht installiert (`img.error.engineMissing`).
    EngineMissing { id: String },
    /// Modelldateien fehlen (`img.error.modelMissing`).
    ModelMissing { id: String },
    /// Modell passt nicht in VRAM/RAM (`img.error.modelTooBig`).
    ModelTooBig { id: String },
    /// Port, Argumente oder Manifest ließen sich nicht bestimmen (roher Text).
    CannotStart { message: String },
}

impl SdStartError {
    /// i18n-Schlüssel für die Oberfläche, `None` für rohe Texte.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            SdStartError::ModelUnknown { .. } => Some("img.error.modelUnknown"),
            SdStartError::EngineMissing { .. } => Some("img.error.engineMissing"),
            SdStartError::ModelMissing { .. } => Some("img.error.modelMissing"),
            SdStartError::ModelTooBig { .. } => Some("img.error.modelTooBig"),
            SdStartError::CannotStart { .. } => None,
        }
    }
}

impl std::fmt::Display for SdStartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SdStartError::ModelUnknown { id } => write!(f, "Unbekanntes Bildmodell: {id}"),
            SdStartError::EngineMissing { id } => write!(f, "Engine fehlt: {id}"),
            SdStartError::ModelMissing { id } => write!(f, "Modell fehlt: {id}"),
            SdStartError::ModelTooBig { id } => {
                write!(f, "Modell zu groß für diese Hardware: {id}")
            }
            SdStartError::CannotStart { message } => f.write_str(message),
        }
    }
}

impl std::error::Error for SdStartError {}

/* -------------------------------- HTTP ---------------------------------- */

/// Optionen eines HTTP-Aufrufs (das `options`-Objekt im Original).
#[derive(Debug, Clone, Default)]
pub struct RequestOptions {
    /// Standard `GET`.
    pub method: Option<String>,
    /// JSON-Koerper; setzt `Content-Type: application/json` (wie im JS).
    pub body: Option<Value>,
    /// Roher Koerper (ohne Content-Type-Zwang).
    pub raw_body: Option<Vec<u8>>,
    pub headers: Vec<(String, String)>,
    /// Frist; Standard [`REQUEST_TIMEOUT`].
    pub timeout: Option<Duration>,
}

/// Ergebnis von [`request`] — `answer` zerlegt in Status und Text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub ok: bool,
    pub text: String,
    /// Im Original das `timedOut`-Flag. Bleibt immer `false`: eine
    /// Zeitüberschreitung bricht ab und wird zu [`EngineError::Timeout`] —
    /// genau wie im JS, wo der Abort vor dem Zurückgeben wirft.
    pub timed_out: bool,
}

/// Antwort von [`http_buffer`]: Bytes plus `content-length` (0, wenn unbekannt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpBuffer {
    pub bytes: Vec<u8>,
    pub length: u64,
}

/// Ein Client für alle Engine-Aufrufe; Weiterleitungen werden verfolgt.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::limited(20))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// `request()`: ein HTTP-Aufruf mit Frist.
///
/// Das JS nimmt dafür `AbortController` + `fetch`; hier begrenzt
/// `timeout_at` Kopf- und Koerperphase gemeinsam auf dieselbe Frist.
pub async fn request(
    client: &reqwest::Client,
    link: &str,
    options: &RequestOptions,
) -> Result<HttpResponse, EngineError> {
    let method = options.method.as_deref().unwrap_or("GET");
    let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut builder = client.request(method, link);

    // `headers: options.body != null ? {'Content-Type': 'application/json', …} : headers`
    match (&options.body, &options.raw_body) {
        (Some(body), _) => {
            builder = builder
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .json(body);
        }
        (None, Some(raw)) => {
            builder = builder.body(raw.clone());
        }
        (None, None) => {}
    }
    for (key, value) in &options.headers {
        builder = builder.header(key.as_str(), value.as_str());
    }

    let deadline = Instant::now() + options.timeout.unwrap_or(REQUEST_TIMEOUT);
    let response = match tokio::time::timeout_at(deadline, builder.send()).await {
        Ok(Ok(response)) => response,
        Ok(Err(err)) => {
            return Err(EngineError::Network {
                detail: err.to_string(),
            })
        }
        Err(_) => return Err(EngineError::Timeout { last: None }),
    };
    let status = response.status();
    let text = match tokio::time::timeout_at(deadline, response.text()).await {
        Ok(Ok(text)) => text,
        Ok(Err(err)) => {
            return Err(EngineError::Network {
                detail: err.to_string(),
            })
        }
        Err(_) => return Err(EngineError::Timeout { last: None }),
    };
    Ok(HttpResponse {
        status: status.as_u16(),
        ok: status.is_success(),
        text,
        timed_out: false,
    })
}

/// `httpJson()`: Antwort als JSON, Nicht-2xx als [`EngineError::Http`].
///
/// Kaputtes JSON ist kein Fehler — das Original lässt `data` dann `null`.
pub async fn http_json(
    client: &reqwest::Client,
    link: &str,
    options: &RequestOptions,
) -> Result<Value, EngineError> {
    let response = request(client, link, options).await?;
    let data = if response.text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&response.text).unwrap_or(Value::Null)
    };
    if !response.ok {
        return Err(EngineError::Http {
            status: response.status,
            detail: image_service::error_detail(Some(&data), Some(&response.text)),
        });
    }
    Ok(data)
}

/// `httpBuffer()`: Binaerantwort samt erwarteter Laenge (Standardfrist 60 s).
pub async fn http_buffer(
    client: &reqwest::Client,
    link: &str,
    options: &RequestOptions,
) -> Result<HttpBuffer, EngineError> {
    let deadline = Instant::now() + options.timeout.unwrap_or(BUFFER_TIMEOUT);
    let response = match tokio::time::timeout_at(deadline, client.get(link).send()).await {
        Ok(Ok(response)) => response,
        Ok(Err(err)) => {
            return Err(EngineError::Network {
                detail: err.to_string(),
            })
        }
        Err(_) => return Err(EngineError::Timeout { last: None }),
    };
    let status = response.status();
    if !status.is_success() {
        return Err(EngineError::HttpLink {
            status: status.as_u16(),
            link: link.to_string(),
        });
    }
    let length = response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let bytes = match tokio::time::timeout_at(deadline, response.bytes()).await {
        Ok(Ok(bytes)) => bytes.to_vec(),
        Ok(Err(err)) => {
            return Err(EngineError::Network {
                detail: err.to_string(),
            })
        }
        Err(_) => return Err(EngineError::Timeout { last: None }),
    };
    Ok(HttpBuffer { bytes, length })
}

/* -------------------------------- Comfy --------------------------------- */

/// `comfyCache` der Service-Closure: eine Antwort je URL, 8 Sekunden gültig.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComfyCache {
    pub at: f64,
    pub url: String,
    pub value: Option<ComfyState>,
}

impl ComfyCache {
    /// `comfyCache = {at: 0, url: '', value: null}` (`stopEngine`).
    pub fn clear(&mut self) {
        *self = ComfyCache::default();
    }

    /// Treffer, solange URL passt und der Eintrag juenger als 8 s ist.
    fn fresh(&self, url: &str, now_ms: f64) -> Option<ComfyState> {
        if self.url != url {
            return None;
        }
        if now_ms - self.at >= COMFY_CACHE_TTL_MS {
            return None;
        }
        self.value.clone()
    }
}

/// `String(wert)` aus dem JS.
fn string_value(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(string_value).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

/// Extrahiert die Checkpoint-Namen aus `/object_info/CheckpointLoaderSimple`.
///
/// `field` ist im Original entweder `[[…]]` oder `[…]`; leere Eintraege und
/// `None` fallen raus.
pub fn checkpoint_names(info: &Value) -> Vec<String> {
    let list = match info.pointer("/CheckpointLoaderSimple/input/required/ckpt_name") {
        Some(Value::Array(items)) => match items.first() {
            Some(Value::Array(inner)) => inner.clone(),
            _ => items.clone(),
        },
        _ => return Vec::new(),
    };
    list.iter()
        .map(string_value)
        .filter(|name| !name.is_empty() && name != "None")
        .collect()
}

/// `comfyCheckpoints(url)`: Namensliste, bei jedem Fehler leer.
pub async fn comfy_checkpoints(client: &reqwest::Client, url: &str) -> Vec<String> {
    let link = format!("{url}/object_info/CheckpointLoaderSimple");
    let options = RequestOptions {
        timeout: Some(COMFY_INFO_TIMEOUT),
        ..RequestOptions::default()
    };
    match http_json(client, &link, &options).await {
        Ok(info) => checkpoint_names(&info),
        Err(_) => Vec::new(),
    }
}

/// `comfyProbe(url, force)`: Erreichbarkeit, Version und Checkpoints.
///
/// Ohne `http(s)`-Ziel bleibt die Sonde offline und traegt — wie im Original —
/// einen leeren Fehlertext (`error: ''`), nicht `null`.
pub async fn comfy_probe(
    client: &reqwest::Client,
    target: &str,
    dir: &str,
    force: bool,
    cache: &mut ComfyCache,
    now_ms: f64,
) -> ComfyState {
    let target = target.trim();
    let offline = |error: Option<String>| ComfyState {
        url: target.to_string(),
        dir: dir.to_string(),
        online: false,
        version: None,
        checkpoints: Vec::new(),
        error,
    };

    if target.is_empty() || !image_service::is_http_url(target) {
        return offline(Some(String::new()));
    }
    if !force {
        if let Some(cached) = cache.fresh(target, now_ms) {
            return cached;
        }
    }

    let options = RequestOptions {
        timeout: Some(COMFY_STATS_TIMEOUT),
        ..RequestOptions::default()
    };
    let value = match http_json(client, &format!("{target}/system_stats"), &options).await {
        Ok(stats) => {
            // `system.comfyui_version ? String(system.comfyui_version) : null`
            let version = stats
                .pointer("/system/comfyui_version")
                .filter(|value| image_service::js_truthy(value))
                .map(string_value);
            let checkpoints = comfy_checkpoints(client, target).await;
            ComfyState {
                url: target.to_string(),
                dir: dir.to_string(),
                online: true,
                version,
                checkpoints,
                error: None,
            }
        }
        Err(error) => offline(Some(error.to_string())),
    };

    cache.at = now_ms;
    cache.url = target.to_string();
    cache.value = Some(value.clone());
    value
}

/// `refreshComfy(url)`: Sonde mit `force` und Uebernahme in `state.comfy`.
///
/// Das Original mergt `{...state.comfy, ...value}`; `value` traegt alle sechs
/// Felder, deshalb ist die Zuweisung dasselbe.
pub async fn refresh_comfy(
    client: &reqwest::Client,
    url: &str,
    dir: &str,
    state: &mut ImageServiceState,
    cache: &mut ComfyCache,
    now_ms: f64,
) -> ComfyState {
    let value = comfy_probe(client, url, dir, true, cache, now_ms).await;
    state.comfy = value.clone();
    value
}

/// Ergebnis von [`check_comfy`]: Sonde plus der Patch fuer `saveImageSettings`.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckComfyOutcome {
    pub comfy: ComfyState,
    /// `{comfy: {url}}` — die normalisierte Adresse.
    pub settings_patch: Value,
}

/// `checkComfy(url)`: Adresse normalisieren, sondieren und merken.
pub async fn check_comfy(
    client: &reqwest::Client,
    state: &mut ImageServiceState,
    settings: &ImageSettings,
    url: Option<&str>,
    cache: &mut ComfyCache,
    now_ms: f64,
) -> Result<CheckComfyOutcome, ImageServiceError> {
    let raw = url.unwrap_or(settings.comfy.url.as_str());
    let target = image_service::normalize_url(raw)?;
    let value = refresh_comfy(client, &target, &settings.comfy.dir, state, cache, now_ms).await;
    Ok(CheckComfyOutcome {
        settings_patch: json!({ "comfy": { "url": target } }),
        comfy: value,
    })
}

/// `comfyCheckpointsList()`: Checkpoints der eingestellten ComfyUI-Adresse.
pub async fn comfy_checkpoints_list(
    client: &reqwest::Client,
    state: &mut ImageServiceState,
    settings: &ImageSettings,
    cache: &mut ComfyCache,
    now_ms: f64,
) -> Vec<String> {
    let url = settings.comfy.url.as_str();
    if url.is_empty() || !image_service::is_http_url(url) {
        return Vec::new();
    }
    let value = refresh_comfy(client, url, &settings.comfy.dir, state, cache, now_ms).await;
    value.checkpoints
}

/* ------------------------------ Logs, Env ------------------------------- */

/// `pushEngineLog`/`attachLogs` in einem: trimmen, kappen, Ring halten.
pub fn push_log(logs: &mut Vec<String>, line: &str, max_lines: usize, max_chars: usize) {
    let text = line.trim();
    if text.is_empty() {
        return;
    }
    logs.push(text.chars().take(max_chars).collect());
    if logs.len() > max_lines {
        let excess = logs.len() - max_lines;
        logs.drain(0..excess);
    }
}

/// `pushEngineLog(line)` — max. 300 Zeilen à 500 Zeichen.
pub fn push_engine_log(logs: &mut Vec<String>, line: &str) {
    push_log(logs, line, MAX_LOG_LINES, MAX_LOG_CHARS);
}

/// Der eigene Ring des ComfyUI-Starts (120 Zeilen à 300 Zeichen).
pub fn push_comfy_log(logs: &mut Vec<String>, line: &str) {
    push_log(logs, line, COMFY_LOG_LINES, COMFY_LOG_CHARS);
}

/// `randomToken(size = 8)`: Hex-Zeichenkette aus `size` Zufallsbytes.
pub fn random_token(size: usize) -> String {
    let mut bytes = vec![0u8; size.max(1)];
    if getrandom::getrandom(&mut bytes).is_err() {
        // Wie die anderen Ports: ohne Zufallsquelle bleibt ein fester Ersatz,
        // statt zu werfen — der Token dient nur der Eindeutigkeit.
        return "0".repeat(size.max(1) * 2);
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `engineEnv(binary)`: Bibliothekspfad des Backend-Ordners voranstellen.
///
/// Linux `LD_LIBRARY_PATH`, macOS `DYLD_LIBRARY_PATH`, Windows `PATH`.
pub fn engine_env(
    platform: &str,
    binary: &Path,
    inherited: &[(String, String)],
) -> Vec<(String, String)> {
    let dir = binary
        .parent()
        .map(|parent| parent.to_string_lossy().to_string())
        .unwrap_or_default();
    let (key, separator) = match platform {
        "win32" => ("PATH", ";"),
        "darwin" => ("DYLD_LIBRARY_PATH", ":"),
        _ => ("LD_LIBRARY_PATH", ":"),
    };
    let current = inherited
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
        .unwrap_or_default();
    let value = format!("{dir}{separator}{current}");

    let mut env = inherited.to_vec();
    match env.iter_mut().find(|(name, _)| name == key) {
        Some(entry) => entry.1 = value,
        None => env.push((key.to_string(), value)),
    }
    env
}

/// Die geerbte Umgebung des App-Prozesses (`{...process.env}`).
pub fn process_env() -> Vec<(String, String)> {
    std::env::vars().collect()
}

/// `findPython(dir, main)`: Python neben `main.py` suchen, sonst System-Python.
///
/// Abweichung zum Original: das JS prueft Windows-Pfade mit
/// `candidate.startsWith(path.sep)` — ein `C:\…`-Pfad besteht das nie und wird
/// ungeprueft zurueckgegeben. Hier entscheidet `is_absolute`, und vorhandene
/// Kandidaten haben Vorrang.
///
/// Der System-Python ist immer ein Kandidat, deshalb liefert die Funktion wie
/// das Original nie `None` — [`EngineError::ComfyPython`] bleibt fuer einen
/// leeren Kandidaten-Satz stehen.
pub fn find_python(platform: &str, dir: &Path, main: &Path) -> Option<String> {
    let base = main.parent().unwrap_or(dir);
    let mut candidates: Vec<PathBuf> = Vec::new();
    let fallback = if platform == "win32" {
        candidates.push(base.join("python_embeded").join("python.exe"));
        candidates.push(base.join("venv").join("Scripts").join("python.exe"));
        candidates.push(base.join(".venv").join("Scripts").join("python.exe"));
        "python"
    } else {
        candidates.push(base.join("venv").join("bin").join("python"));
        candidates.push(base.join(".venv").join("bin").join("python"));
        candidates.push(base.join("venv").join("bin").join("python3"));
        candidates.push(base.join(".venv").join("bin").join("python3"));
        "python3"
    };
    for candidate in candidates {
        if candidate.is_absolute() && candidate.exists() {
            return Some(candidate.to_string_lossy().to_string());
        }
    }
    Some(fallback.to_string())
}

/* ------------------------------- Prozesse ------------------------------- */

/// Beschreibung eines Engine-Starts — Argumente, Arbeitsordner, Umgebung.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnRequest {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Vollstaendige Umgebung des Kindprozesses.
    pub env: Vec<(String, String)>,
}

/// Ein laufender Engine-Prozess (im JS das `ChildProcess`-Handle).
pub trait EngineProcess: Send + Sync {
    /// Griff-Identitaet — das JS vergleicht `state.engine.child === child`.
    fn id(&self) -> u64;
    /// `child.killed`: true, sobald die App ein Signal abgeschickt hat.
    fn killed(&self) -> bool;
    fn is_exited(&self) -> bool;
    /// `child.kill()`; `force` entspricht `SIGKILL` statt `SIGTERM`.
    fn kill(&self, force: bool);
    /// Seit dem letzten Aufruf gelesene Ausgabezeilen.
    fn drain_logs(&self) -> Vec<String>;
    /// Exit-Code, sobald der Prozess beendet ist (im JS das `exit`-Ereignis).
    /// Vorgabe `None`: der Doppel kennt keinen Code.
    fn exit_status(&self) -> Option<i32> {
        None
    }
    /// Rohe stderr-Ausgabe, letzte 4000 Zeichen — im Original der `tail`.
    fn stderr_tail(&self) -> String {
        String::new()
    }
}

/// Startet Engines. Tests setzen einen Doppel ein; die Vorgabe startet echte
/// Kindprozesse ohne Shell.
pub trait EngineSpawner: Send + Sync {
    fn spawn(&self, request: &SpawnRequest) -> Result<Arc<dyn EngineProcess>, String>;
    /// Griff zu einem frueheren Start (`state.engine.child` im Original).
    fn process(&self, id: u64) -> Option<Arc<dyn EngineProcess>>;
}

/// Prozessverwaltung mit `std::process`: Pipes werden in Threads geleert.
#[derive(Debug)]
pub struct SystemEngineSpawner {
    next_id: AtomicU64,
    processes: Mutex<HashMap<u64, Arc<StdEngineProcess>>>,
}

impl SystemEngineSpawner {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            next_id: AtomicU64::new(1),
            processes: Mutex::new(HashMap::new()),
        })
    }
}

impl EngineSpawner for SystemEngineSpawner {
    fn spawn(&self, request: &SpawnRequest) -> Result<Arc<dyn EngineProcess>, String> {
        let mut command = std::process::Command::new(&request.program);
        command
            .args(&request.args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(cwd) = &request.cwd {
            command.current_dir(cwd);
        }
        command.envs(
            request
                .env
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Kein Konsolenfenster (JS: `windowsHide: true`).
            command.creation_flags(0x0800_0000);
        }

        let mut child = command.spawn().map_err(|err| err.to_string())?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let process = Arc::new(StdEngineProcess {
            id,
            pid: child.id(),
            killed: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            exit_code: Mutex::new(None),
            logs: Mutex::new(Vec::new()),
            stderr: Mutex::new(String::new()),
        });

        if let Some(stdout) = child.stdout.take() {
            pump(Arc::clone(&process), stdout, false);
        }
        if let Some(stderr) = child.stderr.take() {
            pump(Arc::clone(&process), stderr, true);
        }
        let exited = Arc::clone(&process);
        std::thread::spawn(move || {
            let status = child.wait();
            if let Ok(mut code) = exited.exit_code.lock() {
                // `exit`-Ereignis im Original: Code, bei Signal `null`.
                *code = status.ok().and_then(|status| status.code());
            }
            exited.exited.store(true, Ordering::SeqCst);
        });

        let mut processes = self
            .processes
            .lock()
            .map_err(|_| "Prozessliste ist gesperrt".to_string())?;
        processes.insert(id, Arc::clone(&process));
        Ok(process)
    }

    fn process(&self, id: u64) -> Option<Arc<dyn EngineProcess>> {
        let processes = self.processes.lock().ok()?;
        let process = processes.get(&id).cloned()?;
        Some(process as Arc<dyn EngineProcess>)
    }
}

/// Liest eine Pipe zeilenweise in den Log-Puffer des Prozesses; stderr landet
/// zusätzlich roh im `tail` (letzte [`TAIL_CHARS`] Zeichen).
fn pump(process: Arc<StdEngineProcess>, pipe: impl Read + Send + 'static, keep_tail: bool) {
    std::thread::spawn(move || {
        for line in BufReader::new(pipe).lines() {
            let Ok(line) = line else { break };
            if keep_tail {
                if let Ok(mut tail) = process.stderr.lock() {
                    tail.push_str(&line);
                    tail.push('\n');
                    if tail.len() > TAIL_CHARS {
                        let cut = tail.len() - TAIL_CHARS;
                        let cut = (cut..tail.len())
                            .find(|index| tail.is_char_boundary(*index))
                            .unwrap_or(cut);
                        tail.drain(..cut);
                    }
                }
            }
            if let Ok(mut logs) = process.logs.lock() {
                push_engine_log(&mut logs, &line);
            }
        }
    });
}

/// Echter Kindprozess (stdin geschlossen, stdout/stderr in Threads geleert).
#[derive(Debug)]
pub struct StdEngineProcess {
    id: u64,
    pid: u32,
    killed: AtomicBool,
    exited: AtomicBool,
    /// Exit-Code, sobald `child.wait()` zurückkommt (im JS `status`).
    exit_code: Mutex<Option<i32>>,
    logs: Mutex<Vec<String>>,
    /// Rohe stderr-Ausgabe der letzten 4000 Zeichen (im JS der `tail`).
    stderr: Mutex<String>,
}

impl EngineProcess for StdEngineProcess {
    fn id(&self) -> u64 {
        self.id
    }

    fn killed(&self) -> bool {
        self.killed.load(Ordering::SeqCst)
    }

    fn is_exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    fn kill(&self, force: bool) {
        self.killed.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        {
            let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
            // Der Prozess kann zwischenzeitlich beendet sein — ESRCH ist egal.
            unsafe {
                libc::kill(self.pid as i32, signal);
            }
        }
        #[cfg(windows)]
        {
            let mut command = std::process::Command::new("taskkill");
            command.args(["/PID", &self.pid.to_string()]);
            if force {
                command.arg("/F");
            }
            let _ = command.status();
        }
    }

    fn drain_logs(&self) -> Vec<String> {
        match self.logs.lock() {
            Ok(mut logs) => std::mem::take(&mut *logs),
            Err(_) => Vec::new(),
        }
    }

    fn exit_status(&self) -> Option<i32> {
        self.exit_code.lock().ok().and_then(|code| *code)
    }

    fn stderr_tail(&self) -> String {
        self.stderr
            .lock()
            .map(|tail| tail.clone())
            .unwrap_or_default()
    }
}

/* ------------------------------- Warten --------------------------------- */

/// `waitHttp(link, timeoutMs, alive)`: pollen bis 2xx, sonst Timeout.
///
/// Bricht sofort mit [`EngineError::Aborted`] ab, wenn `alive` false liefert —
/// im Original der Griff-Vergleich gegen den gestarteten Prozess.
pub async fn wait_http(
    client: &reqwest::Client,
    link: &str,
    timeout: Duration,
    poll: Duration,
    poll_timeout: Duration,
    mut alive: impl FnMut() -> bool,
) -> Result<(), EngineError> {
    let started = Instant::now();
    let mut last_error: Option<String> = None;
    while started.elapsed() < timeout {
        if !alive() {
            return Err(EngineError::Aborted);
        }
        match tokio::time::timeout(poll_timeout, client.get(link).send()).await {
            Ok(Ok(response)) if response.status().is_success() => return Ok(()),
            Ok(Ok(response)) => last_error = Some(format!("HTTP {}", response.status().as_u16())),
            Ok(Err(err)) => last_error = Some(err.to_string()),
            // `AbortSignal.timeout(2500)` im Poll.
            Err(_) => last_error = Some("Zeitüberschreitung.".to_string()),
        }
        tokio::time::sleep(poll).await;
    }
    Err(EngineError::Timeout { last: last_error })
}

/// Fristen des Engine-Starts; Tests nehmen kurze Werte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineTimings {
    /// Gesamtfrist des `waitHttp` (SD 15 min, ComfyUI 3 min).
    pub wait_timeout: Duration,
    /// Takt zwischen zwei Polls.
    pub poll: Duration,
    /// Frist eines einzelnen Polls.
    pub poll_timeout: Duration,
    /// Frist nach SIGTERM in [`stop_engine`].
    pub stop_grace: Duration,
}

impl Default for EngineTimings {
    fn default() -> Self {
        Self {
            wait_timeout: SD_WAIT_TIMEOUT,
            poll: WAIT_POLL,
            poll_timeout: POLL_TIMEOUT,
            stop_grace: STOP_GRACE,
        }
    }
}

impl EngineTimings {
    /// Vorgaben fuer `startSd` (15 min Startfrist).
    pub fn sd() -> Self {
        Self::default()
    }

    /// Vorgaben fuer `startComfyLocal` (3 min Startfrist).
    pub fn comfy() -> Self {
        Self {
            wait_timeout: COMFY_WAIT_TIMEOUT,
            ..Self::default()
        }
    }
}

/* ---------------------------- Pfad-Hilfen ------------------------------- */

/// `path.resolve(...)` ohne Dateisystem: relative Pfade haengen am `cwd`.
pub fn resolve_path(cwd: &Path, candidate: &str) -> PathBuf {
    let path = Path::new(candidate);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    normalize_path(&joined)
}

/// Lexikalisch normalisieren (`.` verwerfen, `..` aufloesen).
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Griff aus `state.startedComfy` (im Port die Spawner-ID).
fn proc_id(value: &Option<Value>) -> Option<u64> {
    value.as_ref().and_then(Value::as_u64)
}

/// `state.startedComfy = child`.
fn set_proc(value: &mut Option<Value>, id: u64) {
    *value = Some(Value::from(id));
}

/// Die letzten `count` Logzeilen, mit `' | '` verbunden (wie im Original).
fn tail(logs: &[String], count: usize) -> String {
    let start = logs.len().saturating_sub(count);
    logs[start..].join(" | ")
}

/// `Option<T>` als JSON (`undefined` ⇒ `null`).
fn option_value<T: serde::Serialize>(value: &Option<T>) -> Value {
    match value {
        Some(inner) => serde_json::to_value(inner).unwrap_or(Value::Null),
        None => Value::Null,
    }
}

/* -------------------------------- Start --------------------------------- */

/// Eingaben fuer [`start_sd`] — alles, was das Original selbst beschafft.
pub struct SdStartRequest<'a> {
    pub model_id: &'a str,
    pub settings: &'a ImageSettings,
    /// Ergebnis von `scanHardware()`.
    pub hardware: Option<&'a HwInfo>,
    /// Ergebnis von `listInstalledEngines(backendsDir)`.
    pub installed: &'a [Value],
    /// `os.cpus().length` — Threads = `max(1, cpus - 1)`.
    pub cpu_count: usize,
    /// `process.platform` fuer [`engine_env`].
    pub platform: &'a str,
    /// `Date.now()` beim Start.
    pub now_ms: f64,
    pub timings: EngineTimings,
}

/// Ergebnis von [`start_sd`]: laeuft die Engine oder steht sie auf `error`?
#[derive(Debug, Clone, PartialEq)]
pub enum SdStartOutcome {
    /// Engine laeuft; der Patch gehoert in `saveImageSettings`.
    Ready { settings_patch: Value },
    /// Start gescheitert, der Grund steht in `state.engine.error`.
    Failed { error: String },
}

/// `startSd(modelId, hw)`: stable-diffusion.cpp starten und auf den Server warten.
///
/// Fehler vor dem Spawn werden geworfen (wie im Original); alles danach landet
/// in `state.engine` und die Funktion endet mit [`SdStartOutcome::Failed`].
pub async fn start_sd(
    state: &mut ImageServiceState,
    request: &SdStartRequest<'_>,
    spawner: &dyn EngineSpawner,
    client: &reqwest::Client,
) -> Result<SdStartOutcome, SdStartError> {
    let cfg = request.settings;
    let Some(entry) = image_logic::model(request.model_id) else {
        return Err(SdStartError::ModelUnknown {
            id: request.model_id.to_string(),
        });
    };
    // `installed.find(item => item.id === 'sd-cpp')`
    let manifest = request
        .installed
        .iter()
        .find(|item| item.get("id").and_then(Value::as_str) == Some(SD_ENGINE));
    let Some(manifest) = manifest else {
        return Err(SdStartError::EngineMissing {
            id: "stable-diffusion.cpp".to_string(),
        });
    };
    let server_path = manifest
        .get("serverPath")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| SdStartError::CannotStart {
            message: "serverPath fehlt im Engine-Manifest".to_string(),
        })?;

    if !is_model_installed(&cfg.paths.models_dir, request.model_id) {
        return Err(SdStartError::ModelMissing {
            id: entry.name.clone(),
        });
    }
    let fit =
        image_logic::evaluate_model_fit(request.model_id, request.hardware, state.free_disk_gb);
    if fit.verdict == Verdict::TooBig {
        return Err(SdStartError::ModelTooBig {
            id: entry.name.clone(),
        });
    }

    let port = crate::runtime::free_port(SD_PORT, ENGINE_HOST)
        .await
        .map_err(|err| SdStartError::CannotStart {
            message: err.to_string(),
        })?;
    let model_dir = cfg.paths.models_dir.join(request.model_id);
    let mut args =
        image_logic::sd_server_model_args(request.model_id, &model_dir).map_err(|err| {
            SdStartError::CannotStart {
                message: err.to_string(),
            }
        })?;
    args.push("--listen-ip".to_string());
    args.push(ENGINE_HOST.to_string());
    args.push("--listen-port".to_string());
    args.push(port.to_string());
    args.push("--threads".to_string());
    args.push(request.cpu_count.saturating_sub(1).max(1).to_string());
    if fit.offload {
        args.push("--offload-to-cpu".to_string());
    }
    if fit.verdict == Verdict::Ram {
        args.push("--vae-on-cpu".to_string());
    }

    let url = format!("http://{ENGINE_HOST}:{port}");
    let spawn_request = SpawnRequest {
        program: server_path.to_string_lossy().to_string(),
        args,
        cwd: server_path.parent().map(Path::to_path_buf),
        env: engine_env(request.platform, &server_path, &process_env()),
    };

    let process = match spawner.spawn(&spawn_request) {
        Ok(process) => process,
        Err(message) => {
            // Im Original setzt das asynchrone `error`-Ereignis den Zustand;
            // hier steht der Startfehler direkt im Engine-Zustand.
            state.engine = EngineState {
                state: EngineRunState::Error,
                engine_id: Some(SD_ENGINE.to_string()),
                model_id: Some(request.model_id.to_string()),
                model_name: Some(entry.name.clone()),
                port: Some(port),
                url: Some(url),
                error: Some(message.clone()),
                ..EngineState::default()
            };
            return Ok(SdStartOutcome::Failed { error: message });
        }
    };

    state.engine = EngineState {
        state: EngineRunState::Loading,
        engine_id: Some(SD_ENGINE.to_string()),
        model_id: Some(request.model_id.to_string()),
        model_name: Some(entry.name.clone()),
        port: Some(port),
        url: Some(url.clone()),
        error: None,
        logs: Vec::new(),
        started_at: Some(request.now_ms),
        phase: Some("start".to_string()),
        child: Some(process.id()),
    };

    let id = process.id();
    let ready = wait_http(
        client,
        &format!("{url}/sdapi/v1/options"),
        request.timings.wait_timeout,
        request.timings.poll,
        request.timings.poll_timeout,
        || state.engine.child == Some(id) && !process.killed(),
    )
    .await;

    // `attachLogs` sammelt waehrend des Wartens; nach dem Ende nachziehen.
    for line in process.drain_logs() {
        push_engine_log(&mut state.engine.logs, &line);
    }

    match ready {
        Ok(()) => {
            // `if (state.engine.child === child && state.engine.state === 'loading')`
            if state.engine.child == Some(id) && state.engine.state == EngineRunState::Loading {
                state.engine.state = EngineRunState::Running;
                state.engine.phase = Some("ready".to_string());
            }
            let workflow = image_logic::recommended_workflow(request.model_id, request.hardware);
            Ok(SdStartOutcome::Ready {
                settings_patch: json!({
                    "engineId": SD_ENGINE,
                    "modelId": request.model_id,
                    "workflowId": option_value(&workflow),
                }),
            })
        }
        Err(error) => {
            if state.engine.child == Some(id) {
                let error_tail = tail(&state.engine.logs, 8);
                let message = if error_tail.is_empty() {
                    error.to_string()
                } else {
                    format!("{error} - {error_tail}")
                };
                state.engine.state = EngineRunState::Error;
                state.engine.error = Some(message.clone());
                state.engine.child = None;
                process.kill(true);
                return Ok(SdStartOutcome::Failed { error: message });
            }
            Ok(SdStartOutcome::Failed {
                error: error.to_string(),
            })
        }
    }
}

/// Eingaben fuer [`start_comfy_local`].
pub struct ComfyStartRequest<'a> {
    pub settings: &'a ImageSettings,
    /// Rohe Nutzereingabe (`dirInput`); leer ⇒ Einstellung.
    pub dir_input: Option<&'a str>,
    /// Basis fuer `path.resolve` (im Original das Arbeitsverzeichnis).
    pub cwd: &'a Path,
    /// `process.platform` fuer [`find_python`].
    pub platform: &'a str,
    pub now_ms: f64,
    pub timings: EngineTimings,
}

/// Ergebnis von [`start_comfy_local`].
#[derive(Debug, Clone, PartialEq)]
pub struct ComfyStartOutcome {
    pub comfy: ComfyState,
    /// `saveImageSettings({comfy: {url, dir}})` — nur nach einem echten Start.
    pub settings_patch: Option<Value>,
}

/// `startComfyLocal(dirInput)`: vorhandenes ComfyUI nutzen oder `main.py` starten.
pub async fn start_comfy_local(
    state: &mut ImageServiceState,
    request: &ComfyStartRequest<'_>,
    spawner: &dyn EngineSpawner,
    client: &reqwest::Client,
    cache: &mut ComfyCache,
) -> Result<ComfyStartOutcome, EngineError> {
    let cfg = request.settings;

    // `path.resolve(String(dirInput || cfg.comfy.dir || ''))`
    let raw = request
        .dir_input
        .filter(|dir| !dir.is_empty())
        .map(str::to_string)
        .or_else(|| Some(cfg.comfy.dir.clone()).filter(|dir| !dir.is_empty()))
        .unwrap_or_default();
    let dir = resolve_path(request.cwd, &raw);
    if raw.is_empty() || dir == normalize_path(request.cwd) {
        return Err(EngineError::ComfyDir);
    }

    let candidates = [dir.join("main.py"), dir.join("ComfyUI").join("main.py")];
    let Some(main) = candidates.iter().find(|file| file.exists()).cloned() else {
        return Err(EngineError::ComfyDir);
    };

    // Laeuft schon ein von der App gestartetes ComfyUI, reicht eine Sonde.
    if let Some(process) = proc_id(&state.started_comfy).and_then(|id| spawner.process(id)) {
        if !process.killed() {
            let value = refresh_comfy(
                client,
                &cfg.comfy.url,
                &cfg.comfy.dir,
                state,
                cache,
                request.now_ms,
            )
            .await;
            if value.online {
                return Ok(ComfyStartOutcome {
                    comfy: value,
                    settings_patch: None,
                });
            }
        }
    }

    let Some(python) = find_python(request.platform, &dir, &main) else {
        return Err(EngineError::ComfyPython);
    };
    let port = crate::runtime::free_port(COMFY_PORT, ENGINE_HOST)
        .await
        .map_err(|err| EngineError::Network {
            detail: err.to_string(),
        })?;
    let output = cfg.paths.images_dir.join("comfy");
    std::fs::create_dir_all(&output).map_err(|err| EngineError::Io {
        detail: err.to_string(),
    })?;

    let spawn_request = SpawnRequest {
        program: python,
        args: vec![
            main.to_string_lossy().to_string(),
            "--listen".to_string(),
            ENGINE_HOST.to_string(),
            "--port".to_string(),
            port.to_string(),
            "--output-directory".to_string(),
            output.to_string_lossy().to_string(),
        ],
        cwd: main.parent().map(Path::to_path_buf),
        // `env: process.env` — ComfyUI bekommt die App-Umgebung unveraendert.
        env: process_env(),
    };
    let process = spawner
        .spawn(&spawn_request)
        // Im Original setzt das `error`-Ereignis den Zustand und `waitHttp`
        // bricht mit `img.error.aborted` ab; hier steht der Grund direkt drin.
        .map_err(|message| EngineError::ComfyLoad { detail: message })?;

    let url = format!("http://{ENGINE_HOST}:{port}");
    let dir_text = dir.to_string_lossy().to_string();
    let id = process.id();
    set_proc(&mut state.started_comfy, id);
    state.comfy = ComfyState {
        url: url.clone(),
        dir: dir_text.clone(),
        online: false,
        version: state.comfy.version.clone(),
        checkpoints: Vec::new(),
        error: state.comfy.error.clone(),
    };

    let mut logs: Vec<String> = Vec::new();
    let ready = wait_http(
        client,
        &format!("{url}/system_stats"),
        request.timings.wait_timeout,
        request.timings.poll,
        request.timings.poll_timeout,
        || proc_id(&state.started_comfy) == Some(id) && !process.killed(),
    )
    .await;

    for line in process.drain_logs() {
        push_comfy_log(&mut logs, &line);
    }

    if let Err(error) = ready {
        process.kill(true);
        state.started_comfy = None;
        let log_tail = tail(&logs, 4);
        let detail = if log_tail.is_empty() {
            error.to_string()
        } else {
            format!("{error} - {log_tail}")
        };
        return Err(EngineError::ComfyLoad { detail });
    }

    let value = refresh_comfy(client, &url, &dir_text, state, cache, request.now_ms).await;
    Ok(ComfyStartOutcome {
        settings_patch: Some(json!({ "comfy": { "url": url, "dir": dir_text } })),
        comfy: value,
    })
}

/// `stopEngine()`: erst SIGTERM und bis zu 3 s warten, dann SIGKILL.
///
/// Der gestartete ComfyUI-Prozess bekommt kein Warten — im Original setzt ein
/// Timer nach 3 s das SIGKILL.
pub async fn stop_engine(
    state: &mut ImageServiceState,
    spawner: &dyn EngineSpawner,
    cache: &mut ComfyCache,
    grace: Duration,
) -> bool {
    let engine = state.engine.child.take();
    state.engine.state = EngineRunState::Stopped;

    if let Some(process) = engine.and_then(|id| spawner.process(id)) {
        if !process.killed() {
            process.kill(false);
            let started = Instant::now();
            while !process.is_exited() && started.elapsed() < grace {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if !process.is_exited() {
                process.kill(true);
            }
        }
    }

    if let Some(process) = proc_id(&state.started_comfy).and_then(|id| spawner.process(id)) {
        if !process.killed() {
            process.kill(false);
            let process = Arc::clone(&process);
            tokio::spawn(async move {
                tokio::time::sleep(grace).await;
                if !process.killed() {
                    process.kill(true);
                }
            });
        }
    }

    state.started_comfy = None;
    state.engine = EngineState::default();
    cache.clear();
    true
}

/* --------------------------------- Jobs --------------------------------- */

/// Gesamtfrist eines CLI-Jobs (`120 * 60 * 1000` im Original).
pub const JOB_TIMEOUT: Duration = Duration::from_secs(120 * 60);
/// Takt der Prozess-Prüfung.
pub const PROCESS_POLL: Duration = Duration::from_millis(50);
/// Takt der Abbruch-Prüfung während einer laufenden Anfrage.
pub const CANCEL_POLL: Duration = Duration::from_millis(100);
/// `await sleep(900)` zwischen zwei SD-Fortschrittsabfragen.
pub const SD_PROGRESS_POLL: Duration = Duration::from_millis(900);
/// Frist des `txt2img`-Aufrufs (`30 * 60 * 1000`).
pub const SD_JOB_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Gesamtfrist des ComfyUI-Wartens (`30 * 60 * 1000`).
pub const COMFY_JOB_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// `await sleep(1500)` zwischen zwei `/history`-Abfragen.
pub const COMFY_HISTORY_POLL: Duration = Duration::from_millis(1_500);
/// Frist einer `/history`-Abfrage (`timeoutMs: 5000`).
pub const HISTORY_TIMEOUT: Duration = Duration::from_millis(5_000);
/// Frist von `/interrupt` und `/queue` (`timeoutMs: 3000`).
pub const INTERRUPT_TIMEOUT: Duration = Duration::from_millis(3_000);
/// Frist des `/prompt`-Aufrufs (`timeoutMs: 15000`).
pub const PROMPT_TIMEOUT: Duration = Duration::from_millis(15_000);
/// Frist eines `/view`-Downloads (`timeoutMs: 60000`).
pub const VIEW_TIMEOUT: Duration = Duration::from_millis(60_000);

/// Obergrenze des Zufalls-Seeds (`crypto.randomInt(1, 2147483646)`).
pub const SEED_LIMIT: i64 = 2_147_483_646;

/// Abbruchsignal eines Jobs — im JS `job.cancelRequested` plus `job.abort`.
///
/// Das Flag ist geteilt, damit `cancelJob` es setzen kann, während ein Runner
/// darauf wartet (im Original ein Objekt an derselben Referenz).
#[derive(Debug, Default)]
pub struct JobCancel {
    flag: Arc<AtomicBool>,
}

impl JobCancel {
    pub fn new() -> Self {
        Self {
            flag: Arc::new(AtomicBool::new(false)),
        }
    }

    /// `job.cancelRequested = true` plus `controller.abort()`.
    pub fn request(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Das rohe Flag — `image_download::download_model` erwartet `&AtomicBool`.
    pub fn flag(&self) -> &AtomicBool {
        &self.flag
    }

    /// Führt `future` aus und bricht mit [`EngineError::Aborted`] ab, sobald das
    /// Signal gesetzt wird — im Original das Abbrechen des `fetch`.
    ///
    /// Geprüft wird im Takt von `poll`; das fallengelassene Future beendet die
    /// laufende Anfrage (reqwest bricht beim Drop ab).
    pub async fn abortable<F>(&self, poll: Duration, future: F) -> Result<F::Output, EngineError>
    where
        F: std::future::Future,
    {
        let mut future = std::pin::pin!(future);
        loop {
            tokio::select! {
                output = &mut future => return Ok(output),
                _ = tokio::time::sleep(poll) => {
                    if self.is_cancelled() {
                        return Err(EngineError::Aborted);
                    }
                }
            }
        }
    }
}

impl Clone for JobCancel {
    fn clone(&self) -> Self {
        Self {
            flag: Arc::clone(&self.flag),
        }
    }
}

/// Zwei Signale sind gleich, wenn sie dasselbe Flag teilen (Objektidentität im
/// Original).
impl PartialEq for JobCancel {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.flag, &other.flag)
    }
}

impl Eq for JobCancel {}

/// Ein Job während der Ausführung: der Eintrag aus `jobs` plus Abbruchsignal.
#[derive(Debug, Clone, PartialEq)]
pub struct JobRun {
    pub cancel: JobCancel,
    /// Der Job-Eintrag; die Runner schreiben Phase, Prozent und Dateien zurück.
    pub entry: Value,
}

impl JobRun {
    pub fn new(entry: Value, cancel: JobCancel) -> Self {
        Self { cancel, entry }
    }

    /// Textfeld des Jobs (`''` wenn es fehlt).
    pub fn text(&self, key: &str) -> String {
        self.entry
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }

    /// `job.params` als Objekt (leer, wenn es fehlt).
    pub fn params(&self) -> Map<String, Value> {
        self.entry
            .get("params")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    /// Schreibt ein Feld in den Eintrag.
    pub fn set(&mut self, key: &str, value: Value) {
        if let Some(map) = self.entry.as_object_mut() {
            map.insert(key.to_string(), value);
        }
    }

    /// `job.cancelRequested` beziehungsweise das geteilte Signal.
    pub fn cancel_requested(&self) -> bool {
        self.cancel.is_cancelled()
            || self
                .entry
                .get("cancelRequested")
                .map(image_service::js_truthy)
                .unwrap_or(false)
    }

    fn number_field(&self, key: &str) -> f64 {
        self.entry.get(key).and_then(Value::as_f64).unwrap_or(0.0)
    }
}

/// Fristen und Takte der Job-Runner; Tests nehmen kurze Werte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobTimings {
    /// Gesamtfrist eines CLI-Jobs (ncnn/tela).
    pub job_timeout: Duration,
    /// Takt der Prozess-Prüfung.
    pub process_poll: Duration,
    /// Takt der Abbruch-Prüfung.
    pub cancel_poll: Duration,
    /// Frist nach SIGTERM, bevor der Prozess hart beendet wird.
    pub exit_grace: Duration,
    /// Takt der SD-Fortschrittsabfrage.
    pub sd_progress_poll: Duration,
    /// Frist einer SD-Fortschrittsabfrage.
    pub sd_progress_timeout: Duration,
    /// Frist des `txt2img`-Aufrufs.
    pub sd_timeout: Duration,
    /// Gesamtfrist des ComfyUI-Wartens.
    pub comfy_timeout: Duration,
    /// Takt der `/history`-Abfrage.
    pub comfy_history_poll: Duration,
    /// Frist einer `/history`-Abfrage.
    pub history_timeout: Duration,
    /// Frist von `/interrupt` und `/queue`.
    pub interrupt_timeout: Duration,
    /// Frist des `/prompt`-Aufrufs.
    pub prompt_timeout: Duration,
    /// Frist eines `/view`-Downloads.
    pub view_timeout: Duration,
}

impl Default for JobTimings {
    fn default() -> Self {
        Self {
            job_timeout: JOB_TIMEOUT,
            process_poll: PROCESS_POLL,
            cancel_poll: CANCEL_POLL,
            exit_grace: STOP_GRACE,
            sd_progress_poll: SD_PROGRESS_POLL,
            sd_progress_timeout: POLL_TIMEOUT,
            sd_timeout: SD_JOB_TIMEOUT,
            comfy_timeout: COMFY_JOB_TIMEOUT,
            comfy_history_poll: COMFY_HISTORY_POLL,
            history_timeout: HISTORY_TIMEOUT,
            interrupt_timeout: INTERRUPT_TIMEOUT,
            prompt_timeout: PROMPT_TIMEOUT,
            view_timeout: VIEW_TIMEOUT,
        }
    }
}

/// Fehler eines Job-Runners. `code()` liefert den i18n-Schlüssel nur dort, wo
/// das Original einen benutzt; Prozess- und Transportfehler tragen rohen Text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobError {
    /// Kein Modell/keine Engine-URL (`img.error.notReady`).
    NotReady,
    /// Backend nicht installiert (`img.error.engineMissing`).
    EngineMissing { id: String },
    /// Abgebrochen (`img.error.aborted`).
    Aborted,
    /// Frist ohne Ergebnis (`img.error.timeout`).
    Timeout,
    /// Engine lieferte nichts (`img.error.emptyResponse`).
    EmptyResponse,
    /// ComfyUI meldet fehlende Nodes (`img.error.comfyNodes`).
    ComfyNodes { detail: String },
    /// ComfyUI lieferte keine Prompt-ID (`img.error.comfyNoPrompt`).
    ComfyNoPrompt,
    /// ComfyUI lieferte kein Bild (`img.error.comfyNoImage`).
    ComfyNoImage,
    /// Engine ohne Runner — im Original roher Text.
    UnknownEngine { id: String },
    /// Prozess endete mit Fehler; `detail` ist der stderr-Tail.
    Process { detail: String },
    /// Argumente ließen sich nicht bilden (roher Text).
    Arguments { detail: String },
    /// Speichern in der Galerie (roher Text).
    Gallery { detail: String },
    /// Transport-/Statusfehler der HTTP-Bausteine.
    Http(EngineError),
}

impl JobError {
    /// i18n-Schlüssel für die Oberfläche, `None` für rohe Texte.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            JobError::NotReady => Some("img.error.notReady"),
            JobError::EngineMissing { .. } => Some("img.error.engineMissing"),
            JobError::Aborted => Some("img.error.aborted"),
            JobError::Timeout => Some("img.error.timeout"),
            JobError::EmptyResponse => Some("img.error.emptyResponse"),
            JobError::ComfyNodes { .. } => Some("img.error.comfyNodes"),
            JobError::ComfyNoPrompt => Some("img.error.comfyNoPrompt"),
            JobError::ComfyNoImage => Some("img.error.comfyNoImage"),
            JobError::UnknownEngine { .. }
            | JobError::Process { .. }
            | JobError::Arguments { .. }
            | JobError::Gallery { .. } => None,
            JobError::Http(err) => err.code(),
        }
    }
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // `i18n.t('img.error.notReady')`
            JobError::NotReady => f.write_str("Zuerst ein Modell laden."),
            // `img.error.engineMissing` trägt keinen Platzhalter.
            JobError::EngineMissing { .. } => {
                f.write_str("Das Engine-Backend ist nicht installiert.")
            }
            JobError::Aborted => f.write_str("Abgebrochen."),
            JobError::Timeout => f.write_str("Zeitüberschreitung."),
            JobError::EmptyResponse => f.write_str("Leere Antwort von der Engine."),
            JobError::ComfyNodes { detail } => {
                write!(f, "ComfyUI meldet fehlende Nodes: {detail}")
            }
            // Im Original bleibt `{detail}` mangels Interpolation stehen.
            JobError::ComfyNoPrompt => f.write_str("ComfyUI meldet einen Prompt-Fehler."),
            JobError::ComfyNoImage => f.write_str("ComfyUI lieferte kein Bild."),
            // `new Error('Unbekannte Engine: ' + job.engineId)`
            JobError::UnknownEngine { id } => write!(f, "Unbekannte Engine: {id}"),
            JobError::Process { detail } => f.write_str(detail),
            JobError::Arguments { detail } => f.write_str(detail),
            JobError::Gallery { detail } => f.write_str(detail),
            JobError::Http(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for JobError {}

impl From<EngineError> for JobError {
    fn from(err: EngineError) -> Self {
        match err {
            EngineError::Aborted => JobError::Aborted,
            EngineError::Timeout { .. } => JobError::Timeout,
            other => JobError::Http(other),
        }
    }
}

/// Was die Runner aus der Außenwelt brauchen.
///
/// Uhr, Zufall und das temporäre Verzeichnis sind injiziert — nur so bleiben
/// die Runner ohne echte Prozesse und ohne Netz testbar.
pub struct JobContext<'a> {
    pub settings: &'a ImageSettings,
    pub client: &'a reqwest::Client,
    pub spawner: &'a dyn EngineSpawner,
    /// `state.engine.url` (SD-Server beziehungsweise gestartetes ComfyUI).
    pub engine_url: Option<&'a str>,
    pub platform: &'a str,
    /// Geerbte Umgebung des App-Prozesses (`{...process.env}`).
    pub env: &'a [(String, String)],
    /// `Date.now()` in Millisekunden.
    pub clock: &'a dyn Fn() -> f64,
    /// `crypto.randomInt(min, max)`.
    pub random: &'a dyn Fn(i64, i64) -> i64,
    /// `os.tmpdir()`.
    pub temp_dir: &'a Path,
    pub timings: JobTimings,
}

/// Zahlen wie `JSON.stringify`: ganze Werte ohne `.0`.
fn job_number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9.007e15 {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

fn params_number(params: &Map<String, Value>, key: &str, fallback: f64) -> f64 {
    params
        .get(key)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .unwrap_or(fallback)
}

fn params_text(params: &Map<String, Value>, key: &str, fallback: &str) -> String {
    match params.get(key) {
        Some(Value::String(text)) => text.clone(),
        _ => fallback.to_string(),
    }
}

/// `job.params` in der Form, die `image_logic` erwartet (SD und ComfyUI).
///
/// Abweichung zum Original: das JS reicht das rohe Objekt weiter, hier werden
/// fehlende Felder mit den Vorgaben der jeweiligen Engine gefüllt. Die Jobs
/// entstehen aus [`crate::image_service_orchestration::generate`], das alle
/// Felder setzt — die Vorgaben greifen nur bei von Hand gebauten Jobs.
pub fn image_params_from_job(params: &Map<String, Value>) -> image_logic::ImageParams {
    image_logic::ImageParams {
        steps: params_number(params, "steps", 20.0),
        cfg: params_number(params, "cfg", 7.0),
        sampler: params_text(params, "sampler", ""),
        scheduler: params_text(params, "scheduler", ""),
        width: params_number(params, "width", 1024.0),
        height: params_number(params, "height", 1024.0),
        seed: params.get("seed").and_then(Value::as_i64).unwrap_or(-1),
        batch: params_number(params, "batch", 1.0),
        negative: params_text(params, "negative", ""),
        frames: params.get("frames").and_then(Value::as_f64),
        audio: params
            .get("audio")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

/// Parameter der CLI-Engines (ncnn, tela) aus dem Job-Eintrag.
pub fn gen_params_from_job(
    params: &Map<String, Value>,
    prompt: &str,
    seed: i64,
) -> image_logic::GenParams {
    let number_or_text = |key: &str| -> Option<f64> {
        match params.get(key) {
            Some(Value::Number(number)) => number.as_f64(),
            Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
            _ => None,
        }
    };
    image_logic::GenParams {
        prompt: prompt.to_string(),
        width: params_number(params, "width", 1024.0),
        height: params_number(params, "height", 1024.0),
        steps: params_number(params, "steps", 20.0),
        seed,
        cfg: params_number(params, "cfg", 1.0),
        negative: params_text(params, "negative", ""),
        frames: params.get("frames").and_then(Value::as_f64),
        audio: params
            .get("audio")
            .and_then(Value::as_str)
            .map(str::to_string),
        ram_budget: number_or_text("ramBudget"),
        vram_budget: number_or_text("vramBudget"),
        rough_mode: params
            .get("roughMode")
            .and_then(Value::as_str)
            .map(str::to_string),
        gpu_id: number_or_text("gpuId"),
    }
}

/// `base64`-Daten aus einer Engine-Antwort; `data:`-Präfixe und fehlende
/// Auffüllzeichen sind erlaubt (wie `Buffer.from(raw, 'base64')`).
fn decode_base64(value: &str) -> Vec<u8> {
    use base64::Engine as _;
    let mut raw = value.trim().to_string();
    if let Some(index) = raw.find(";base64,") {
        raw = raw[index + ";base64,".len()..].to_string();
    }
    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let padded = match cleaned.len() % 4 {
        0 => cleaned.clone(),
        rest => format!("{cleaned}{}", "=".repeat(4 - rest)),
    };
    base64::engine::general_purpose::STANDARD
        .decode(padded.trim_end_matches('='))
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(padded.as_bytes()))
        .unwrap_or_default()
}

/// `encodeURIComponent` für Query-Werte.
fn encode_uri_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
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
    out
}

/// `String(x).slice(-n)` auf Zeichenketten.
fn tail_chars(value: &str, count: usize) -> String {
    let count = count.min(value.len());
    let start = value.len() - count;
    let start = (start..value.len())
        .find(|index| value.is_char_boundary(*index))
        .unwrap_or(value.len());
    value[start..].to_string()
}

/// Kürzt `info`, wenn es als String kommt (`JSON.parse` im Original).
fn parse_info(value: Option<&Value>) -> Option<Value> {
    match value {
        Some(Value::String(text)) => serde_json::from_str(text).ok(),
        Some(Value::Object(_)) => value.cloned(),
        _ => None,
    }
}

/// Hängt ein gespeichertes Medium an `job.files`.
fn push_file(run: &mut JobRun, saved: &image_download::SavedMedia) {
    let value = serde_json::to_value(saved).unwrap_or(Value::Null);
    if let Some(Value::Array(files)) = run.entry.get_mut("files") {
        files.push(value);
    }
}

/// Kopfteil der Sidecar-Metadaten, den alle Engines teilen.
fn base_meta(run: &JobRun, engine_id: &str) -> Map<String, Value> {
    let mut meta = Map::new();
    meta.insert("engineId".into(), json!(engine_id));
    meta.insert(
        "modelId".into(),
        run.entry.get("modelId").cloned().unwrap_or(Value::Null),
    );
    meta.insert(
        "modelName".into(),
        run.entry.get("modelName").cloned().unwrap_or(Value::Null),
    );
    meta.insert(
        "prompt".into(),
        run.entry.get("prompt").cloned().unwrap_or(Value::Null),
    );
    meta.insert("params".into(), Value::Object(run.params()));
    meta
}

fn elapsed_meta(run: &JobRun, clock: &dyn Fn() -> f64) -> Value {
    job_number(clock() - run.number_field("startedAt"))
}

/// Fortschritt aus `GET /sdapi/v1/progress` übernehmen.
fn apply_sd_progress(run: &mut JobRun, progress: &Value) {
    if let Some(value) = progress.get("progress").and_then(Value::as_f64) {
        let percent = (value * 100.0).round().clamp(0.0, 100.0);
        if percent > run.number_field("percent") {
            run.set("percent", job_number(percent));
        }
    }
    let state = progress.get("state");
    let steps = state
        .and_then(|value| value.get("sampling_steps"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    if steps > 0.0 {
        run.set("phase", json!("sampling"));
        let step = state
            .and_then(|value| value.get("sampling_step"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        run.set("step", job_number(step));
        run.set("total", job_number(steps));
    } else if run.number_field("percent") <= 3.0 {
        run.set("phase", json!("loading"));
    }
}

/// Ergebnis des Wartens auf einen Job-Prozess.
enum WaitOutcome {
    Exited(Option<i32>),
    Aborted,
    Timeout,
}

/// Wartet auf das Ende eines Job-Prozesses, auf Abbruch und auf die Frist.
///
/// Im Original löst `cancelJob` ein SIGTERM aus und der `exit`-Handler
/// entscheidet über `cancelRequested`; bleibt der Prozess trotz SIGTERM
/// stehen, setzt der Port nach `exit_grace` ein SIGKILL (Abweichung: das JS
/// wartet dort unbegrenzt).
async fn wait_process(
    process: &Arc<dyn EngineProcess>,
    timings: &JobTimings,
    cancel: &JobCancel,
) -> WaitOutcome {
    let started = Instant::now();
    let mut term_sent: Option<Instant> = None;
    loop {
        if process.is_exited() {
            return WaitOutcome::Exited(process.exit_status());
        }
        if cancel.is_cancelled() {
            match term_sent {
                None => {
                    process.kill(false);
                    term_sent = Some(Instant::now());
                }
                Some(at) if at.elapsed() >= timings.exit_grace => {
                    process.kill(true);
                    return WaitOutcome::Aborted;
                }
                Some(_) => {}
            }
        }
        if started.elapsed() >= timings.job_timeout {
            process.kill(true);
            return WaitOutcome::Timeout;
        }
        tokio::time::sleep(timings.process_poll).await;
    }
}

/// Führt den Prozess eines CLI-Jobs aus und übersetzt sein Ende in ein
/// Ergebnis (`resolve(0)`/`reject(...)` im Original).
async fn run_job_process(
    run: &mut JobRun,
    ctx: &JobContext<'_>,
    program: &str,
    args: Vec<String>,
    label: &str,
) -> Result<(), JobError> {
    let binary = PathBuf::from(program);
    let request = SpawnRequest {
        program: program.to_string(),
        args,
        cwd: binary.parent().map(Path::to_path_buf),
        env: engine_env(ctx.platform, &binary, ctx.env),
    };
    let process = ctx
        .spawner
        .spawn(&request)
        .map_err(|detail| JobError::Process { detail })?;

    let outcome = wait_process(&process, &ctx.timings, &run.cancel).await;
    match outcome {
        WaitOutcome::Aborted => Err(JobError::Aborted),
        WaitOutcome::Timeout => Err(JobError::Timeout),
        WaitOutcome::Exited(Some(0)) => Ok(()),
        WaitOutcome::Exited(code) => {
            if run.cancel_requested() {
                return Err(JobError::Aborted);
            }
            let tail = process.stderr_tail();
            let detail = if tail.trim().is_empty() {
                let code = code
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "null".to_string());
                format!("{label} beendet mit Code {code}")
            } else {
                tail
            };
            Err(JobError::Process {
                detail: tail_chars(&detail, TAIL_ERROR_CHARS),
            })
        }
    }
}

/// `runJob(job)`: Runner wählen, Zustandsübergänge schreiben, Fehler einsammeln.
///
/// `on_change` bekommt den Service-Zustand und den aktuellen Job nach jedem
/// Schritt — so schreibt die Laufzeit den Fortschritt zurück (im JS lesen
/// Renderer und `status()` dasselbe Objekt).
pub async fn run_job(
    state: &mut ImageServiceState,
    run: &mut JobRun,
    ctx: &JobContext<'_>,
    on_change: &mut dyn FnMut(&mut ImageServiceState, &Value),
) {
    let engine_id = run.text("engineId");
    let result = match GenerateTarget::from_engine_id(&engine_id) {
        Some(GenerateTarget::Sd) => run_sd_job(state, run, ctx, on_change).await,
        Some(GenerateTarget::Ncnn) => run_ncnn_job(state, run, ctx, on_change).await,
        Some(GenerateTarget::Tela) => run_tela_job(state, run, ctx, on_change).await,
        Some(GenerateTarget::Comfy) => run_comfy_job(state, run, ctx, on_change).await,
        None => Err(JobError::UnknownEngine { id: engine_id }),
    };
    match result {
        Ok(()) => {
            if run.cancel_requested() {
                run.set("state", json!("cancelled"));
                run.set("error", json!(JobError::Aborted.to_string()));
            } else {
                run.set("state", json!("done"));
                run.set("phase", json!("done"));
                run.set("percent", json!(100));
            }
        }
        Err(error) => {
            if run.cancel_requested() {
                run.set("state", json!("cancelled"));
                run.set("error", json!(JobError::Aborted.to_string()));
            } else {
                run.set("state", json!("error"));
                run.set("error", json!(error.to_string()));
            }
        }
    }
    run.set("finishedAt", job_number((ctx.clock)()));
    run.set("child", Value::Null);
    run.set("abort", Value::Null);
    on_change(state, &run.entry);
}

/// [`run_job`] mit Rückgabe in die Job-Historie.
pub async fn run_job_into_state(
    state: &mut ImageServiceState,
    run: &mut JobRun,
    ctx: &JobContext<'_>,
) {
    run_job(state, run, ctx, &mut |state, entry| {
        state.update_job(entry.clone())
    })
    .await;
}

/// `runSdJob(job)`: `txt2img` gegen den laufenden stable-diffusion.cpp-Server,
/// Fortschritt parallel aus `/sdapi/v1/progress`.
pub async fn run_sd_job(
    state: &mut ImageServiceState,
    run: &mut JobRun,
    ctx: &JobContext<'_>,
    on_change: &mut dyn FnMut(&mut ImageServiceState, &Value),
) -> Result<(), JobError> {
    let Some(base) = ctx
        .engine_url
        .filter(|url| !url.is_empty())
        .map(str::to_string)
    else {
        return Err(JobError::NotReady);
    };
    let model_id = run.text("modelId");
    let prompt = run.text("prompt");
    let params_map = run.params();
    let params = image_params_from_job(&params_map);
    let body = image_logic::sd_api_body(&model_id, &params, &prompt);
    run.set("seed", body.get("seed").cloned().unwrap_or(Value::Null));
    run.set("phase", json!("loading"));
    on_change(state, &run.entry);

    let options = RequestOptions {
        method: Some("POST".to_string()),
        body: Some(body),
        timeout: Some(ctx.timings.sd_timeout),
        ..RequestOptions::default()
    };
    let link = format!("{base}/sdapi/v1/txt2img");
    let request = http_json(ctx.client, &link, &options);
    let progress_options = RequestOptions {
        timeout: Some(ctx.timings.sd_progress_timeout),
        ..RequestOptions::default()
    };
    let progress_link = format!("{base}/sdapi/v1/progress?skip_current_image=true");

    let mut request = std::pin::pin!(request);
    let answer = loop {
        tokio::select! {
            answer = &mut request => break answer?,
            _ = tokio::time::sleep(ctx.timings.sd_progress_poll) => {
                if run.cancel_requested() {
                    return Err(JobError::Aborted);
                }
                if let Ok(progress) = http_json(ctx.client, &progress_link, &progress_options).await {
                    apply_sd_progress(run, &progress);
                    on_change(state, &run.entry);
                }
            }
        }
    };
    if run.cancel_requested() {
        return Err(JobError::Aborted);
    }

    let images = match answer.get("images") {
        Some(Value::Array(items)) => items.clone(),
        Some(value) if !value.is_null() => vec![value.clone()],
        _ => Vec::new(),
    };
    if images.is_empty() {
        return Err(JobError::EmptyResponse);
    }
    let info = parse_info(answer.get("info"));
    let all_seeds = info
        .as_ref()
        .and_then(|value| value.get("all_seeds"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    run.set("phase", json!("saving"));
    run.set("percent", json!(99));
    run.set("count", json!(images.len()));
    let job_seed = run.entry.get("seed").and_then(Value::as_i64).unwrap_or(-1);
    let images_dir = ctx.settings.paths.images_dir.clone();
    for (index, image) in images.iter().enumerate() {
        run.set("index", json!(index + 1));
        let bytes = decode_base64(image.as_str().unwrap_or(""));
        if bytes.is_empty() {
            continue;
        }
        let seed = all_seeds
            .get(index)
            .and_then(Value::as_f64)
            .map(job_number)
            .unwrap_or_else(|| {
                if job_seed >= 0 {
                    Value::from(job_seed + index as i64)
                } else {
                    Value::from(job_seed)
                }
            });
        let mut meta = base_meta(run, SD_ENGINE);
        meta.insert(
            "negative".into(),
            json!(params_text(&params_map, "negative", "")),
        );
        meta.insert("seed".into(), seed);
        meta.insert("steps".into(), job_number(params.steps));
        meta.insert("cfg".into(), job_number(params.cfg));
        meta.insert("sampler".into(), json!(params.sampler));
        meta.insert("scheduler".into(), json!(params.scheduler));
        meta.insert("width".into(), job_number(params.width));
        meta.insert("height".into(), job_number(params.height));
        meta.insert("elapsedMs".into(), elapsed_meta(run, ctx.clock));

        let saved = image_download::save_image(&images_dir, &bytes, &meta).map_err(|error| {
            JobError::Gallery {
                detail: error.to_string(),
            }
        })?;
        push_file(run, &saved);
        refresh_gallery_version(state, ctx.settings);
        on_change(state, &run.entry);
    }
    run.set("percent", json!(100));
    Ok(())
}

/// `runNcnnJob(job)`: ein Prozess pro Bild, Ergebnisdatei aus dem Temp-Ordner.
pub async fn run_ncnn_job(
    state: &mut ImageServiceState,
    run: &mut JobRun,
    ctx: &JobContext<'_>,
    on_change: &mut dyn FnMut(&mut ImageServiceState, &Value),
) -> Result<(), JobError> {
    let installed = image_download::list_installed_engines(&ctx.settings.paths.backends_dir);
    let manifest = installed
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(NCNN_ENGINE))
        .ok_or_else(|| JobError::EngineMissing {
            id: NCNN_ENGINE.to_string(),
        })?;
    let server_path = manifest
        .get("serverPath")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let model_id = run.text("modelId");
    let model_dir = ctx
        .settings
        .paths
        .models_dir
        .join(&model_id)
        .join("h3image");
    let params_map = run.params();
    let count = params_number(&params_map, "batch", 1.0).max(1.0) as usize;
    run.set("count", json!(count));
    let job_id = run.text("id");

    for index in 0..count {
        if run.cancel_requested() {
            return Err(JobError::Aborted);
        }
        run.set("phase", json!("ncnn"));
        run.set("index", json!(index + 1));
        run.set(
            "percent",
            job_number(((index as f64 / count as f64) * 100.0).round()),
        );
        on_change(state, &run.entry);

        let seed = match params_map.get("seed").and_then(Value::as_i64) {
            Some(value) if value >= 0 => value + index as i64,
            _ => (ctx.random)(1, SEED_LIMIT),
        };
        let out = ctx.temp_dir.join(format!("mh-{job_id}-{index}.png"));
        let gen_params = gen_params_from_job(&params_map, &run.text("prompt"), seed);
        let args =
            image_logic::ncnn_args(&model_id, &model_dir, &gen_params, &out).map_err(|error| {
                JobError::Arguments {
                    detail: error.to_string(),
                }
            })?;
        run_job_process(run, ctx, &server_path, args, "ncnn").await?;
        if run.cancel_requested() {
            return Err(JobError::Aborted);
        }

        let bytes = std::fs::read(&out).unwrap_or_default();
        let _ = std::fs::remove_file(&out);
        if bytes.is_empty() {
            return Err(JobError::EmptyResponse);
        }
        let mut meta = base_meta(run, NCNN_ENGINE);
        meta.insert("negative".into(), json!(""));
        meta.insert("seed".into(), Value::from(seed));
        meta.insert(
            "steps".into(),
            job_number(params_number(&params_map, "steps", 20.0)),
        );
        meta.insert("cfg".into(), json!(1));
        meta.insert("sampler".into(), json!("pdd"));
        meta.insert("scheduler".into(), json!("default"));
        meta.insert(
            "width".into(),
            job_number(params_number(&params_map, "width", 1024.0)),
        );
        meta.insert(
            "height".into(),
            job_number(params_number(&params_map, "height", 1024.0)),
        );
        meta.insert("elapsedMs".into(), elapsed_meta(run, ctx.clock));

        let saved = image_download::save_image(&ctx.settings.paths.images_dir, &bytes, &meta)
            .map_err(|error| JobError::Gallery {
                detail: error.to_string(),
            })?;
        push_file(run, &saved);
        refresh_gallery_version(state, ctx.settings);
        run.set(
            "percent",
            job_number((((index + 1) as f64 / count as f64) * 100.0).round()),
        );
        on_change(state, &run.entry);
    }
    Ok(())
}

/// `runTelaJob(job)`: ein Videolauf, Ergebnis `.mp4` aus dem Temp-Ordner.
pub async fn run_tela_job(
    state: &mut ImageServiceState,
    run: &mut JobRun,
    ctx: &JobContext<'_>,
    on_change: &mut dyn FnMut(&mut ImageServiceState, &Value),
) -> Result<(), JobError> {
    let installed = image_download::list_installed_engines(&ctx.settings.paths.backends_dir);
    let manifest = installed
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(TELA_ENGINE))
        .ok_or_else(|| JobError::EngineMissing {
            id: TELA_ENGINE.to_string(),
        })?;
    let server_path = manifest
        .get("serverPath")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let model_id = run.text("modelId");
    let model_dir = ctx.settings.paths.models_dir.join(&model_id);
    let params_map = run.params();
    run.set("count", json!(1));
    if run.cancel_requested() {
        return Err(JobError::Aborted);
    }
    run.set("phase", json!("tela"));
    run.set("percent", json!(2));
    on_change(state, &run.entry);

    let seed = params_map.get("seed").and_then(Value::as_i64).unwrap_or(-1);
    let out = ctx.temp_dir.join(format!("mh-{}.mp4", run.text("id")));
    let gen_params = gen_params_from_job(&params_map, &run.text("prompt"), seed);
    let args =
        image_logic::tela_args(&model_id, &model_dir, &gen_params, &out).map_err(|error| {
            JobError::Arguments {
                detail: error.to_string(),
            }
        })?;
    run_job_process(run, ctx, &server_path, args, "tela").await?;
    if run.cancel_requested() {
        return Err(JobError::Aborted);
    }

    let bytes = std::fs::read(&out).unwrap_or_default();
    let _ = std::fs::remove_file(&out);
    if bytes.is_empty() {
        return Err(JobError::EmptyResponse);
    }
    let mut meta = base_meta(run, TELA_ENGINE);
    meta.insert("negative".into(), json!(""));
    meta.insert("seed".into(), Value::from(seed));
    meta.insert(
        "steps".into(),
        job_number(params_number(&params_map, "steps", 20.0)),
    );
    meta.insert(
        "cfg".into(),
        job_number(params_number(&params_map, "cfg", 1.0)),
    );
    meta.insert("sampler".into(), json!("euler"));
    meta.insert("scheduler".into(), json!("discrete"));
    meta.insert(
        "width".into(),
        job_number(params_number(&params_map, "width", 1024.0)),
    );
    meta.insert(
        "height".into(),
        job_number(params_number(&params_map, "height", 1024.0)),
    );
    meta.insert(
        "frames".into(),
        job_number(
            params_map
                .get("frames")
                .and_then(Value::as_f64)
                .unwrap_or(73.0),
        ),
    );
    meta.insert(
        "audio".into(),
        json!(params_map
            .get("audio")
            .and_then(Value::as_str)
            .unwrap_or("generate")),
    );
    meta.insert("kind".into(), json!("video"));
    meta.insert("elapsedMs".into(), elapsed_meta(run, ctx.clock));

    let saved =
        image_download::save_media(&ctx.settings.paths.images_dir, &bytes, Some(".mp4"), &meta)
            .map_err(|error| JobError::Gallery {
                detail: error.to_string(),
            })?;
    push_file(run, &saved);
    refresh_gallery_version(state, ctx.settings);
    run.set("percent", json!(100));
    on_change(state, &run.entry);
    Ok(())
}

/// `runComfyJob(job)`: Prompt abgeben, auf `/history` warten, Bilder über
/// `/view` holen.
pub async fn run_comfy_job(
    state: &mut ImageServiceState,
    run: &mut JobRun,
    ctx: &JobContext<'_>,
    on_change: &mut dyn FnMut(&mut ImageServiceState, &Value),
) -> Result<(), JobError> {
    let base = ctx
        .engine_url
        .filter(|url| !url.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| ctx.settings.comfy.url.clone());
    if base.is_empty() {
        return Err(JobError::NotReady);
    }
    let model_id = run.text("modelId");
    let checkpoint = model_id
        .strip_prefix(CKPT_PREFIX)
        .unwrap_or(&model_id)
        .to_string();
    let params_map = run.params();
    let params = image_params_from_job(&params_map);
    let prompt = run.text("prompt");
    let graph = image_logic::comfy_graph(&checkpoint, &params, &prompt, params.seed);

    run.set("phase", json!("comfy"));
    run.set("percent", json!(5));
    on_change(state, &run.entry);

    let prompt_link = format!("{base}/prompt");
    let prompt_options = RequestOptions {
        method: Some("POST".to_string()),
        body: Some(json!({ "prompt": graph, "client_id": run.text("id") })),
        timeout: Some(ctx.timings.prompt_timeout),
        ..RequestOptions::default()
    };
    let submit = http_json(ctx.client, &prompt_link, &prompt_options);
    let submitted = run
        .cancel
        .abortable(ctx.timings.cancel_poll, submit)
        .await??;

    if let Some(errors) = submitted
        .get("node_errors")
        .and_then(Value::as_object)
        .filter(|errors| !errors.is_empty())
    {
        let detail = serde_json::to_string(&Value::Object(errors.clone())).unwrap_or_default();
        return Err(JobError::ComfyNodes {
            detail: tail_chars(&detail, 300),
        });
    }
    let prompt_id = submitted
        .get("prompt_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or(JobError::ComfyNoPrompt)?;
    run.set("percent", json!(15));
    on_change(state, &run.entry);

    let started = (ctx.clock)();
    let timeout_ms = ctx.timings.comfy_timeout.as_millis() as f64;
    let mut entry: Option<Value> = None;
    while (ctx.clock)() - started < timeout_ms {
        if run.cancel_requested() {
            // `POST /interrupt` + `POST /queue {clear: true}`, Fehler egal.
            let _ = http_json(
                ctx.client,
                &format!("{base}/interrupt"),
                &RequestOptions {
                    method: Some("POST".to_string()),
                    timeout: Some(ctx.timings.interrupt_timeout),
                    ..RequestOptions::default()
                },
            )
            .await;
            let _ = http_json(
                ctx.client,
                &format!("{base}/queue"),
                &RequestOptions {
                    method: Some("POST".to_string()),
                    body: Some(json!({ "clear": true })),
                    timeout: Some(ctx.timings.interrupt_timeout),
                    ..RequestOptions::default()
                },
            )
            .await;
            return Err(JobError::Aborted);
        }
        let history = http_json(
            ctx.client,
            &format!("{base}/history/{}", encode_uri_component(&prompt_id)),
            &RequestOptions {
                timeout: Some(ctx.timings.history_timeout),
                ..RequestOptions::default()
            },
        )
        .await;
        if let Ok(history) = history {
            if let Some(found) = history.get(&prompt_id) {
                entry = Some(found.clone());
            }
        }
        if entry.is_some() {
            break;
        }
        let percent = (15.0 + ((ctx.clock)() - started) / 3000.0).min(90.0);
        run.set("percent", job_number(percent.round()));
        on_change(state, &run.entry);
        tokio::time::sleep(ctx.timings.comfy_history_poll).await;
    }
    let Some(entry) = entry else {
        return Err(JobError::Timeout);
    };

    let images = image_service::collect_comfy_images(&entry);
    if images.is_empty() {
        return Err(JobError::ComfyNoImage);
    }
    run.set("phase", json!("saving"));
    run.set("count", json!(images.len()));
    for (index, image) in images.iter().enumerate() {
        if run.cancel_requested() {
            return Err(JobError::Aborted);
        }
        run.set("index", json!(index + 1));
        let filename = image.get("filename").and_then(Value::as_str).unwrap_or("");
        let subfolder = image.get("subfolder").and_then(Value::as_str).unwrap_or("");
        let kind = image.get("type").and_then(Value::as_str).unwrap_or("");
        let link = format!(
            "{base}/view?filename={}&subfolder={}&type={}",
            encode_uri_component(filename),
            encode_uri_component(subfolder),
            encode_uri_component(kind)
        );
        let buffer = http_buffer(
            ctx.client,
            &link,
            &RequestOptions {
                timeout: Some(ctx.timings.view_timeout),
                ..RequestOptions::default()
            },
        )
        .await?;
        if buffer.bytes.is_empty() {
            continue;
        }
        let mut meta = base_meta(run, COMFY_ENGINE);
        meta.insert(
            "negative".into(),
            json!(params_text(&params_map, "negative", "")),
        );
        meta.insert("seed".into(), job_number(params.seed as f64));
        meta.insert("steps".into(), job_number(params.steps));
        meta.insert("cfg".into(), job_number(params.cfg));
        meta.insert("sampler".into(), json!(params.sampler));
        meta.insert("scheduler".into(), json!(params.scheduler));
        meta.insert("width".into(), job_number(params.width));
        meta.insert("height".into(), job_number(params.height));
        meta.insert("elapsedMs".into(), elapsed_meta(run, ctx.clock));

        let saved =
            image_download::save_image(&ctx.settings.paths.images_dir, &buffer.bytes, &meta)
                .map_err(|error| JobError::Gallery {
                    detail: error.to_string(),
                })?;
        push_file(run, &saved);
        refresh_gallery_version(state, ctx.settings);
        run.set(
            "percent",
            job_number((((index + 1) as f64 / images.len() as f64) * 100.0).round()),
        );
        on_change(state, &run.entry);
    }
    run.set("percent", json!(100));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_logic::GpuInfo;
    use std::io::Write;
    use std::net::TcpListener as StdTcpListener;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    /* ------------------------------ Hilfen ------------------------------ */

    /// Frisches Arbeitsverzeichnis je Test.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mh-image-engine-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("Arbeitsverzeichnis");
        dir
    }

    /// Bild-Einstellungen mit Ordnern unter `root`.
    fn settings_for(root: &Path) -> ImageSettings {
        image_service::image_settings(
            &json!({
                "images": {
                    "paths": {
                        "modelsDir": root.join("models").to_string_lossy(),
                        "backendsDir": root.join("backends").to_string_lossy(),
                        "imagesDir": root.join("images").to_string_lossy(),
                    },
                    "comfy": { "url": "http://127.0.0.1:8188", "dir": "" },
                }
            }),
            root,
        )
    }

    fn hardware() -> HwInfo {
        HwInfo {
            gpus: vec![GpuInfo {
                name: Some("RTX 4090".to_string()),
                vendor: Some("NVIDIA".to_string()),
                vram_gb: Some(24.0),
            }],
            total_mem_gb: Some(32.0),
            platform: Some("linux".to_string()),
            arch: Some("x64".to_string()),
        }
    }

    /// Kurze Fristen, damit Zeitueberschreitungen nicht real 15 Minuten dauern.
    fn fast_timings() -> EngineTimings {
        EngineTimings {
            wait_timeout: Duration::from_millis(250),
            poll: Duration::from_millis(20),
            poll_timeout: Duration::from_millis(200),
            stop_grace: Duration::from_millis(50),
        }
    }

    /// Tests, die einen freien Port belegen, laufen nacheinander.
    ///
    /// `free_port` bindet und schliesst den Port sofort; ohne diese Sperre
    /// koennten zwei parallele Tests denselben Port erhalten.
    async fn port_guard() -> tokio::sync::MutexGuard<'static, ()> {
        static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        LOCK.lock().await
    }

    /* --------------------------- Testserver ----------------------------- */

    struct TestServer {
        base: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl TestServer {
        fn url(&self, path: &str) -> String {
            format!("{}{path}", self.base)
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    fn response(status: &str, body: &[u8]) -> Vec<u8> {
        let mut head = format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(body);
        bytes
    }

    /// Liest Kopf und Koerper einer Anfrage (Content-Length beachtet).
    async fn read_request(socket: &mut TcpStream) -> String {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        loop {
            match socket.read(&mut chunk).await {
                Ok(0) => break,
                Ok(read) => {
                    buf.extend_from_slice(&chunk[..read]);
                    if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let head = String::from_utf8_lossy(&buf).to_string();
        let lower = head.to_ascii_lowercase();
        if let Some(pos) = lower.find("content-length:") {
            let value = lower[pos + "content-length:".len()..]
                .split("\r\n")
                .next()
                .unwrap_or("0")
                .trim()
                .to_string();
            let length: usize = value.parse().unwrap_or(0);
            let header_end = head.find("\r\n\r\n").map(|index| index + 4).unwrap_or(0);
            let mut have = buf.len().saturating_sub(header_end);
            while have < length {
                match socket.read(&mut chunk).await {
                    Ok(0) => break,
                    Ok(read) => {
                        buf.extend_from_slice(&chunk[..read]);
                        have += read;
                    }
                    Err(_) => break,
                }
            }
        }
        String::from_utf8_lossy(&buf).to_string()
    }

    async fn spawn_server<H>(handler: H) -> TestServer
    where
        H: Fn(&str) -> Vec<u8> + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            for _ in 0..16 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let head = read_request(&mut socket).await;
                seen.lock().unwrap().push(head.clone());
                let _ = socket.write_all(&handler(&head)).await;
                let _ = socket.shutdown().await;
            }
        });
        TestServer {
            base: format!("http://{addr}"),
            requests,
        }
    }

    /// Server, der jede Anfrage mit 2xx und `{}` beantwortet (auf festem Port).
    fn serve_forever(port: u16) {
        let listener = StdTcpListener::bind(("127.0.0.1", port)).expect("Engine-Port");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let body = b"{}";
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        });
    }

    /* -------------------------- Fake-Prozesse --------------------------- */

    struct FakeProcess {
        id: u64,
        /// Reihenfolge der Kill-Aufrufe: `false` = SIGTERM, `true` = SIGKILL.
        orders: Mutex<Vec<bool>>,
        exited: AtomicBool,
        logs: Mutex<Vec<String>>,
        exit_on_term: bool,
    }

    impl FakeProcess {
        fn orders(&self) -> Vec<bool> {
            self.orders.lock().unwrap().clone()
        }
    }

    impl EngineProcess for FakeProcess {
        fn id(&self) -> u64 {
            self.id
        }

        fn killed(&self) -> bool {
            !self.orders.lock().unwrap().is_empty()
        }

        fn is_exited(&self) -> bool {
            self.exited.load(Ordering::SeqCst)
        }

        fn kill(&self, force: bool) {
            self.orders.lock().unwrap().push(force);
            if force || self.exit_on_term {
                self.exited.store(true, Ordering::SeqCst);
            }
        }

        fn drain_logs(&self) -> Vec<String> {
            std::mem::take(&mut *self.logs.lock().unwrap())
        }
    }

    struct FakeSpawner {
        requests: Mutex<Vec<SpawnRequest>>,
        processes: Mutex<HashMap<u64, Arc<FakeProcess>>>,
        next_id: AtomicU64,
        serve: bool,
        exit_on_term: bool,
        initial_logs: Vec<String>,
        spawn_error: Option<String>,
    }

    impl FakeSpawner {
        fn new() -> Arc<Self> {
            Arc::new(Self::empty())
        }

        /// Startet zusaetzlich einen echten HTTP-Server auf dem Engine-Port.
        fn serving(logs: Vec<String>) -> Arc<Self> {
            Arc::new(Self {
                serve: true,
                initial_logs: logs,
                ..Self::empty()
            })
        }

        fn empty() -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                processes: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(1),
                serve: false,
                exit_on_term: true,
                initial_logs: Vec::new(),
                spawn_error: None,
            }
        }

        fn requests(&self) -> Vec<SpawnRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    /// Port aus den Argumenten (`--listen-port`/`--port`).
    fn port_from_args(args: &[String]) -> Option<u16> {
        for (index, arg) in args.iter().enumerate() {
            if arg == "--listen-port" || arg == "--port" {
                return args.get(index + 1).and_then(|value| value.parse().ok());
            }
        }
        None
    }

    impl EngineSpawner for FakeSpawner {
        fn spawn(&self, request: &SpawnRequest) -> Result<Arc<dyn EngineProcess>, String> {
            if let Some(message) = &self.spawn_error {
                return Err(message.clone());
            }
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            let process = Arc::new(FakeProcess {
                id,
                orders: Mutex::new(Vec::new()),
                exited: AtomicBool::new(false),
                logs: Mutex::new(self.initial_logs.clone()),
                exit_on_term: self.exit_on_term,
            });
            self.requests.lock().unwrap().push(request.clone());
            self.processes
                .lock()
                .unwrap()
                .insert(id, Arc::clone(&process));
            if self.serve {
                if let Some(port) = port_from_args(&request.args) {
                    serve_forever(port);
                }
            }
            Ok(process)
        }

        fn process(&self, id: u64) -> Option<Arc<dyn EngineProcess>> {
            let processes = self.processes.lock().unwrap();
            let process = processes.get(&id).cloned()?;
            Some(process as Arc<dyn EngineProcess>)
        }
    }

    /* ------------------------------ HTTP -------------------------------- */

    #[tokio::test]
    async fn http_json_liefert_geparste_antwort() {
        let server =
            spawn_server(|_| response("200 OK", br#"{"system":{"comfyui_version":3001}}"#)).await;
        let value = http_json(
            &http_client(),
            &server.url("/system_stats"),
            &RequestOptions::default(),
        )
        .await
        .expect("JSON");
        assert_eq!(value.pointer("/system/comfyui_version"), Some(&json!(3001)));
    }

    #[tokio::test]
    async fn http_json_meldet_status_und_fehlerdetail() {
        let server =
            spawn_server(|_| response("500 Internal Server Error", br#"{"error":"kaputt"}"#)).await;
        let error = http_json(
            &http_client(),
            &server.url("/x"),
            &RequestOptions::default(),
        )
        .await
        .expect_err("500 ist ein Fehler");
        assert_eq!(
            error,
            EngineError::Http {
                status: 500,
                detail: "kaputt".to_string()
            }
        );
        assert_eq!(error.to_string(), "HTTP 500: kaputt");
        assert_eq!(error.code(), None);
    }

    #[tokio::test]
    async fn http_json_liefert_null_bei_kaputtem_json() {
        let server = spawn_server(|_| response("200 OK", b"kein json")).await;
        let value = http_json(
            &http_client(),
            &server.url("/x"),
            &RequestOptions::default(),
        )
        .await
        .expect("JSON");
        assert_eq!(value, Value::Null);
    }

    #[tokio::test]
    async fn request_endet_mit_zeitueberschreitung() {
        // Server nimmt an, antwortet aber nie.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((socket, _)) = listener.accept().await {
                tokio::time::sleep(Duration::from_secs(5)).await;
                drop(socket);
            }
        });
        let options = RequestOptions {
            timeout: Some(Duration::from_millis(120)),
            ..RequestOptions::default()
        };
        let error = request(&http_client(), &format!("http://{addr}/langsam"), &options)
            .await
            .expect_err("Frist muss greifen");
        assert_eq!(error, EngineError::Timeout { last: None });
        assert_eq!(error.code(), Some("img.error.timeout"));
    }

    #[tokio::test]
    async fn request_schickt_json_koerper_und_header() {
        let server = spawn_server(|_| response("200 OK", b"{}")).await;
        let options = RequestOptions {
            method: Some("POST".to_string()),
            body: Some(json!({ "prompt": "hallo" })),
            ..RequestOptions::default()
        };
        request(&http_client(), &server.url("/prompt"), &options)
            .await
            .expect("POST");
        let head = server.requests().remove(0);
        let lower = head.to_ascii_lowercase();
        assert!(lower.starts_with("post /prompt"));
        assert!(lower.contains("content-type: application/json"));
        assert!(head.contains(r#"{"prompt":"hallo"}"#));
    }

    #[tokio::test]
    async fn http_buffer_liefert_bytes_und_laenge() {
        let server = spawn_server(|_| response("200 OK", b"\x89PNG")).await;
        let buffer = http_buffer(
            &http_client(),
            &server.url("/img"),
            &RequestOptions::default(),
        )
        .await
        .expect("Bytes");
        assert_eq!(buffer.bytes, b"\x89PNG");
        assert_eq!(buffer.length, 4);
    }

    #[tokio::test]
    async fn http_buffer_meldet_status_mit_link() {
        let server = spawn_server(|_| response("404 Not Found", b"")).await;
        let link = server.url("/fehlt");
        let error = http_buffer(&http_client(), &link, &RequestOptions::default())
            .await
            .expect_err("404 ist ein Fehler");
        assert_eq!(
            error,
            EngineError::HttpLink {
                status: 404,
                link: link.clone()
            }
        );
        assert_eq!(error.to_string(), format!("HTTP 404 {link}"));
    }

    /* ------------------------------ Comfy ------------------------------- */

    #[test]
    fn checkpoint_namen_lesen_verschachtelte_liste() {
        let info = json!({
            "CheckpointLoaderSimple": {
                "input": { "required": { "ckpt_name": [["a.safetensors", "unter/b.ckpt"]] } }
            }
        });
        assert_eq!(
            checkpoint_names(&info),
            vec!["a.safetensors".to_string(), "unter/b.ckpt".to_string()]
        );
    }

    #[test]
    fn checkpoint_namen_verwerfen_leere_und_none() {
        let info = json!({
            "CheckpointLoaderSimple": {
                "input": { "required": { "ckpt_name": [["", "None", "echt.ckpt"]] } }
            }
        });
        assert_eq!(checkpoint_names(&info), vec!["echt.ckpt".to_string()]);
        // Fremde Form (kein Feld) ⇒ leere Liste.
        assert!(checkpoint_names(&json!({"CheckpointLoaderSimple": {}})).is_empty());
    }

    #[tokio::test]
    async fn comfy_probe_liefert_online_version_und_checkpoints() {
        let server = spawn_server(|head| {
            if head.starts_with("GET /object_info/CheckpointLoaderSimple") {
                response(
                    "200 OK",
                    br#"{"CheckpointLoaderSimple":{"input":{"required":{"ckpt_name":[["sdxl.safetensors"]]}}}}"#,
                )
            } else {
                response("200 OK", br#"{"system":{"comfyui_version":3001}}"#)
            }
        })
        .await;
        let mut cache = ComfyCache::default();
        let value = comfy_probe(
            &http_client(),
            &server.base,
            "/opt/comfy",
            false,
            &mut cache,
            1_000.0,
        )
        .await;
        assert!(value.online);
        assert_eq!(value.version.as_deref(), Some("3001"));
        assert_eq!(value.checkpoints, vec!["sdxl.safetensors".to_string()]);
        assert_eq!(value.dir, "/opt/comfy");
        assert_eq!(value.error, None);
        assert_eq!(cache.url, server.base);
        assert_eq!(cache.at, 1_000.0);
    }

    #[tokio::test]
    async fn comfy_probe_nutzt_zwischenspeicher_bis_acht_sekunden() {
        let server = spawn_server(|_| response("200 OK", br#"{"system":{}}"#)).await;
        let mut cache = ComfyCache::default();
        let client = http_client();
        comfy_probe(&client, &server.base, "", false, &mut cache, 1_000.0).await;
        let after_first = server.requests().len();
        assert_eq!(after_first, 2, "system_stats und object_info");
        // Innerhalb der 8 s: kein neuer Aufruf.
        comfy_probe(&client, &server.base, "", false, &mut cache, 5_000.0).await;
        assert_eq!(server.requests().len(), after_first);
        // Nach 8 s: wieder sondieren.
        comfy_probe(&client, &server.base, "", false, &mut cache, 9_001.0).await;
        assert_eq!(server.requests().len(), after_first + 2);
        // `force` ignoriert den Zwischenspeicher sofort.
        comfy_probe(&client, &server.base, "", true, &mut cache, 9_002.0).await;
        assert_eq!(server.requests().len(), after_first + 4);
    }

    #[tokio::test]
    async fn comfy_probe_meldet_offline_mit_fehlertext() {
        // Port 1 ist lokal geschlossen: Verbindung scheitert sofort.
        let mut cache = ComfyCache::default();
        let value = comfy_probe(
            &http_client(),
            "http://127.0.0.1:1",
            "",
            false,
            &mut cache,
            1.0,
        )
        .await;
        assert!(!value.online);
        assert!(value.checkpoints.is_empty());
        assert!(value.error.as_deref().is_some_and(|text| !text.is_empty()));
    }

    #[tokio::test]
    async fn comfy_probe_ohne_url_bleibt_offline_ohne_fehler() {
        let mut cache = ComfyCache::default();
        let value = comfy_probe(&http_client(), "  ", "/opt/comfy", false, &mut cache, 1.0).await;
        assert!(!value.online);
        assert_eq!(value.error, Some(String::new()));
        assert_eq!(value.url, "");
        assert_eq!(value.dir, "/opt/comfy");
    }

    #[tokio::test]
    async fn comfy_checkpoints_liefert_leere_liste_bei_fehler() {
        let server = spawn_server(|_| response("500 Internal Server Error", b"{}")).await;
        assert!(comfy_checkpoints(&http_client(), &server.base)
            .await
            .is_empty());
    }

    #[tokio::test]
    async fn check_comfy_normalisiert_url_und_liefert_patch() {
        let server =
            spawn_server(|_| response("200 OK", br#"{"system":{"comfyui_version":3001}}"#)).await;
        let root = scratch("check-comfy");
        let settings = settings_for(&root);
        let mut state = ImageServiceState::default();
        let mut cache = ComfyCache::default();
        let raw = format!("{}/", server.base);
        let outcome = check_comfy(
            &http_client(),
            &mut state,
            &settings,
            Some(&raw),
            &mut cache,
            1_000.0,
        )
        .await
        .expect("gültige URL");
        assert_eq!(outcome.comfy.url, server.base);
        assert!(outcome.comfy.online);
        assert_eq!(
            outcome.settings_patch,
            json!({ "comfy": { "url": server.base } })
        );
        assert_eq!(state.comfy, outcome.comfy);
    }

    #[tokio::test]
    async fn comfy_checkpoints_list_ignoriert_nicht_http_url() {
        let root = scratch("comfy-list");
        let mut settings = settings_for(&root);
        settings.comfy.url = "ftp://beispiel".to_string();
        let mut state = ImageServiceState::default();
        let mut cache = ComfyCache::default();
        let list =
            comfy_checkpoints_list(&http_client(), &mut state, &settings, &mut cache, 1.0).await;
        assert!(list.is_empty());
    }

    /* ------------------------- Logs, Token, Env ------------------------- */

    #[test]
    fn push_engine_log_kappt_leere_zeilen_und_laenge() {
        let mut logs = Vec::new();
        push_engine_log(&mut logs, "   ");
        assert!(logs.is_empty());
        push_engine_log(&mut logs, &"x".repeat(900));
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].chars().count(), MAX_LOG_CHARS);
        push_engine_log(&mut logs, "  Modell geladen  ");
        assert_eq!(logs[1], "Modell geladen");
    }

    #[test]
    fn push_engine_log_haelt_den_ring_bei_300_zeilen() {
        let mut logs = Vec::new();
        for index in 0..320 {
            push_engine_log(&mut logs, &format!("Zeile {index}"));
        }
        assert_eq!(logs.len(), MAX_LOG_LINES);
        assert_eq!(logs.first().map(String::as_str), Some("Zeile 20"));
        assert_eq!(logs.last().map(String::as_str), Some("Zeile 319"));
    }

    #[test]
    fn push_comfy_log_haelt_120_zeilen() {
        let mut logs = Vec::new();
        for index in 0..130 {
            push_comfy_log(&mut logs, &format!("Comfy {index} {}", "y".repeat(400)));
        }
        assert_eq!(logs.len(), COMFY_LOG_LINES);
        assert_eq!(logs[0].chars().count(), COMFY_LOG_CHARS);
        assert!(logs[0].starts_with("Comfy 10 "));
    }

    #[test]
    fn random_token_liefert_hex_der_geforderten_laenge() {
        let token = random_token(8);
        assert_eq!(token.len(), 16);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(random_token(3).len(), 6);
        assert_ne!(random_token(8), random_token(8));
    }

    #[test]
    fn engine_env_setzt_den_bibliothekspfad_je_plattform() {
        let inherited = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("LD_LIBRARY_PATH".to_string(), "/alt".to_string()),
            ("DYLD_LIBRARY_PATH".to_string(), "/alt-mac".to_string()),
        ];
        let binary = Path::new("/opt/backend/sd-server");

        let linux = engine_env("linux", binary, &inherited);
        assert_eq!(
            linux
                .iter()
                .find(|(key, _)| key == "LD_LIBRARY_PATH")
                .map(|(_, value)| value.as_str()),
            Some("/opt/backend:/alt")
        );

        let mac = engine_env("darwin", binary, &inherited);
        assert_eq!(
            mac.iter()
                .find(|(key, _)| key == "DYLD_LIBRARY_PATH")
                .map(|(_, value)| value.as_str()),
            Some("/opt/backend:/alt-mac")
        );

        let windows = engine_env("win32", binary, &inherited);
        assert_eq!(
            windows
                .iter()
                .find(|(key, _)| key == "PATH")
                .map(|(_, value)| value.as_str()),
            Some("/opt/backend;/usr/bin")
        );
    }

    #[test]
    fn find_python_bevorzugt_die_venv_im_ordner() {
        let root = scratch("find-python");
        let venv = root.join("venv").join("bin");
        std::fs::create_dir_all(&venv).expect("venv");
        let python = venv.join("python");
        std::fs::write(&python, "").expect("python");
        let main = root.join("main.py");
        std::fs::write(&main, "").expect("main");

        assert_eq!(
            find_python("linux", &root, &main),
            Some(python.to_string_lossy().to_string())
        );
    }

    #[test]
    fn find_python_faellt_auf_den_system_python_zurueck() {
        let root = scratch("find-python-leer");
        let main = root.join("main.py");
        std::fs::write(&main, "").expect("main");
        assert_eq!(
            find_python("linux", &root, &main),
            Some("python3".to_string())
        );
        assert_eq!(
            find_python("win32", &root, &main),
            Some("python".to_string())
        );
    }

    /* ----------------------------- wait_http ---------------------------- */

    #[tokio::test]
    async fn wait_http_bricht_ab_wenn_die_engine_verschwindet() {
        let error = wait_http(
            &http_client(),
            "http://127.0.0.1:1/x",
            Duration::from_millis(500),
            Duration::from_millis(20),
            Duration::from_millis(100),
            || false,
        )
        .await
        .expect_err("abgebrochen");
        assert_eq!(error, EngineError::Aborted);
        assert_eq!(error.code(), Some("img.error.aborted"));
    }

    #[tokio::test]
    async fn wait_http_meldet_zeitueberschreitung_mit_letztem_fehler() {
        let error = wait_http(
            &http_client(),
            "http://127.0.0.1:1/x",
            Duration::from_millis(120),
            Duration::from_millis(20),
            Duration::from_millis(80),
            || true,
        )
        .await
        .expect_err("kein Server");
        match error {
            EngineError::Timeout { last: Some(last) } => assert!(!last.is_empty()),
            other => panic!("erwartet Timeout mit letztem Fehler, war {other:?}"),
        }
    }

    #[tokio::test]
    async fn wait_http_wartet_bis_der_server_antwortet() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let server = spawn_server(move |_| {
            let seen = counter.fetch_add(1, Ordering::SeqCst);
            if seen < 2 {
                response("503 Service Unavailable", b"")
            } else {
                response("200 OK", b"{}")
            }
        })
        .await;
        wait_http(
            &http_client(),
            &server.url("/system_stats"),
            Duration::from_millis(2_000),
            Duration::from_millis(10),
            Duration::from_millis(200),
            || true,
        )
        .await
        .expect("Server antwortet irgendwann");
        assert_eq!(calls.load(Ordering::SeqCst), 3, "zwei 503, dann 200");
    }

    /* ------------------------------ start_sd ---------------------------- */

    fn sd_fixture(root: &Path) -> (ImageSettings, Vec<Value>) {
        let settings = settings_for(root);
        let model_dir = settings.paths.models_dir.join("sd-1.5");
        std::fs::create_dir_all(&model_dir).expect("Modellordner");
        std::fs::write(model_dir.join("v1-5-pruned-emaonly.safetensors"), "x").expect("Modell");
        let server_path = root.join("backends").join("sd-cpp").join("sd-server");
        let installed = vec![json!({
            "id": "sd-cpp",
            "serverPath": server_path.to_string_lossy(),
        })];
        (settings, installed)
    }

    #[tokio::test]
    async fn start_sd_meldet_fehlende_engine() {
        let root = scratch("sd-ohne-engine");
        let (settings, _) = sd_fixture(&root);
        let spawner = FakeSpawner::new();
        let mut state = ImageServiceState::default();
        let request = SdStartRequest {
            model_id: "sd-1.5",
            settings: &settings,
            hardware: Some(&hardware()),
            installed: &[],
            cpu_count: 8,
            platform: "linux",
            now_ms: 1.0,
            timings: fast_timings(),
        };
        let error = start_sd(&mut state, &request, spawner.as_ref(), &http_client())
            .await
            .expect_err("Engine fehlt");
        assert_eq!(
            error,
            SdStartError::EngineMissing {
                id: "stable-diffusion.cpp".to_string()
            }
        );
        assert_eq!(error.code(), Some("img.error.engineMissing"));
        assert_eq!(error.to_string(), "Engine fehlt: stable-diffusion.cpp");
    }

    #[tokio::test]
    async fn start_sd_meldet_fehlendes_modell() {
        let root = scratch("sd-ohne-modell");
        let (settings, installed) = sd_fixture(&root);
        std::fs::remove_file(
            settings
                .paths
                .models_dir
                .join("sd-1.5")
                .join("v1-5-pruned-emaonly.safetensors"),
        )
        .expect("Modell entfernen");
        let spawner = FakeSpawner::new();
        let mut state = ImageServiceState::default();
        let request = SdStartRequest {
            model_id: "sd-1.5",
            settings: &settings,
            hardware: Some(&hardware()),
            installed: &installed,
            cpu_count: 8,
            platform: "linux",
            now_ms: 1.0,
            timings: fast_timings(),
        };
        let error = start_sd(&mut state, &request, spawner.as_ref(), &http_client())
            .await
            .expect_err("Modell fehlt");
        assert_eq!(error.code(), Some("img.error.modelMissing"));
    }

    #[tokio::test]
    async fn start_sd_spawnt_mit_argumenten_und_env() {
        let _guard = port_guard().await;
        let root = scratch("sd-start");
        let (settings, installed) = sd_fixture(&root);
        let spawner = FakeSpawner::serving(vec!["Modell wird geladen".to_string()]);
        let mut state = ImageServiceState::default();
        let request = SdStartRequest {
            model_id: "sd-1.5",
            settings: &settings,
            hardware: Some(&hardware()),
            installed: &installed,
            cpu_count: 8,
            platform: "linux",
            now_ms: 1_700_000_000_000.0,
            timings: fast_timings(),
        };
        let outcome = start_sd(&mut state, &request, spawner.as_ref(), &http_client())
            .await
            .expect("Start");
        let SdStartOutcome::Ready { settings_patch } = outcome else {
            panic!("Engine sollte laufen, Zustand: {:?}", state.engine);
        };

        let spawn_request = spawner.requests().remove(0);
        let server_path = root.join("backends").join("sd-cpp").join("sd-server");
        assert_eq!(spawn_request.program, server_path.to_string_lossy());
        assert_eq!(
            spawn_request.cwd,
            server_path.parent().map(Path::to_path_buf)
        );
        assert_eq!(spawn_request.args[0], "-m");
        assert_eq!(
            spawn_request.args[1],
            settings
                .paths
                .models_dir
                .join("sd-1.5")
                .join("v1-5-pruned-emaonly.safetensors")
                .to_string_lossy()
        );
        assert!(spawn_request
            .args
            .windows(2)
            .any(|pair| pair == ["--listen-ip", "127.0.0.1"]));
        assert!(spawn_request
            .args
            .windows(2)
            .any(|pair| pair == ["--threads", "7"]));
        let port = port_from_args(&spawn_request.args).expect("Port");
        assert_eq!(state.engine.port, Some(port));
        assert_eq!(state.engine.url, Some(format!("http://127.0.0.1:{port}")));
        assert_eq!(state.engine.state, EngineRunState::Running);
        assert_eq!(state.engine.phase.as_deref(), Some("ready"));
        assert_eq!(state.engine.engine_id.as_deref(), Some("sd-cpp"));
        assert_eq!(state.engine.model_id.as_deref(), Some("sd-1.5"));
        assert_eq!(state.engine.started_at, Some(1_700_000_000_000.0));
        assert!(state.engine.child.is_some());
        assert_eq!(state.engine.logs, vec!["Modell wird geladen".to_string()]);
        // Bibliothekspfad des Backends steht vorne.
        let ld = spawn_request
            .env
            .iter()
            .find(|(key, _)| key == "LD_LIBRARY_PATH")
            .map(|(_, value)| value.clone())
            .expect("LD_LIBRARY_PATH");
        assert!(ld.starts_with(&format!("{}:", root.join("backends/sd-cpp").display())));
        // Patch für saveImageSettings.
        assert_eq!(settings_patch["engineId"], json!("sd-cpp"));
        assert_eq!(settings_patch["modelId"], json!("sd-1.5"));
        assert!(settings_patch.get("workflowId").is_some());
    }

    #[tokio::test]
    async fn start_sd_setzt_fehlerzustand_bei_zeitueberschreitung() {
        let _guard = port_guard().await;
        let root = scratch("sd-timeout");
        let (settings, installed) = sd_fixture(&root);
        let spawner = FakeSpawner::new();
        let mut state = ImageServiceState::default();
        let request = SdStartRequest {
            model_id: "sd-1.5",
            settings: &settings,
            hardware: Some(&hardware()),
            installed: &installed,
            cpu_count: 4,
            platform: "linux",
            now_ms: 1.0,
            timings: fast_timings(),
        };
        let outcome = start_sd(&mut state, &request, spawner.as_ref(), &http_client())
            .await
            .expect("Start endet im Zustand");
        let SdStartOutcome::Failed { error } = outcome else {
            panic!("Engine sollte scheitern");
        };
        assert!(error.starts_with("Zeitüberschreitung."));
        assert_eq!(state.engine.state, EngineRunState::Error);
        assert_eq!(state.engine.error.as_deref(), Some(error.as_str()));
        assert_eq!(state.engine.child, None);
        let process = spawner
            .processes
            .lock()
            .unwrap()
            .values()
            .next()
            .cloned()
            .expect("Prozess");
        assert_eq!(process.orders(), vec![true], "SIGKILL nach der Frist");
    }

    /* -------------------------- start_comfy_local ----------------------- */

    fn comfy_dir(root: &Path) -> PathBuf {
        let dir = root.join("ComfyUI-portable");
        std::fs::create_dir_all(dir.join("venv").join("bin")).expect("venv");
        std::fs::write(dir.join("main.py"), "").expect("main.py");
        std::fs::write(dir.join("venv").join("bin").join("python"), "").expect("python");
        dir
    }

    #[tokio::test]
    async fn start_comfy_local_meldet_ungueltigen_ordner() {
        let root = scratch("comfy-ordner");
        let settings = settings_for(&root);
        let mut state = ImageServiceState::default();
        let mut cache = ComfyCache::default();
        let request = ComfyStartRequest {
            settings: &settings,
            dir_input: Some(""),
            cwd: &root,
            platform: "linux",
            now_ms: 1.0,
            timings: fast_timings(),
        };
        let error = start_comfy_local(
            &mut state,
            &request,
            FakeSpawner::new().as_ref(),
            &http_client(),
            &mut cache,
        )
        .await
        .expect_err("leerer Ordner");
        assert_eq!(error, EngineError::ComfyDir);
        assert_eq!(error.code(), Some("img.error.comfyDir"));
    }

    #[tokio::test]
    async fn start_comfy_local_meldet_ordner_ohne_main_py() {
        let root = scratch("comfy-ohne-main");
        let dir = root.join("leer");
        std::fs::create_dir_all(&dir).expect("Ordner");
        let settings = settings_for(&root);
        let mut state = ImageServiceState::default();
        let mut cache = ComfyCache::default();
        let request = ComfyStartRequest {
            settings: &settings,
            dir_input: Some(&dir.to_string_lossy()),
            cwd: &root,
            platform: "linux",
            now_ms: 1.0,
            timings: fast_timings(),
        };
        let error = start_comfy_local(
            &mut state,
            &request,
            FakeSpawner::new().as_ref(),
            &http_client(),
            &mut cache,
        )
        .await
        .expect_err("main.py fehlt");
        assert_eq!(error, EngineError::ComfyDir);
    }

    #[tokio::test]
    async fn start_comfy_local_spawnt_mit_port_und_output() {
        let _guard = port_guard().await;
        let root = scratch("comfy-start");
        let dir = comfy_dir(&root);
        let settings = settings_for(&root);
        let spawner = FakeSpawner::serving(vec!["Comfy startet".to_string()]);
        let mut state = ImageServiceState::default();
        let mut cache = ComfyCache::default();
        let request = ComfyStartRequest {
            settings: &settings,
            dir_input: Some(&dir.to_string_lossy()),
            cwd: &root,
            platform: "linux",
            now_ms: 1_700_000_000_000.0,
            timings: fast_timings(),
        };
        let outcome = start_comfy_local(
            &mut state,
            &request,
            spawner.as_ref(),
            &http_client(),
            &mut cache,
        )
        .await
        .expect("Start");

        let spawn_request = spawner.requests().remove(0);
        assert_eq!(
            spawn_request.program,
            dir.join("venv")
                .join("bin")
                .join("python")
                .to_string_lossy()
        );
        assert_eq!(spawn_request.args[0], dir.join("main.py").to_string_lossy());
        assert!(spawn_request
            .args
            .windows(2)
            .any(|pair| pair == ["--listen", "127.0.0.1"]));
        let port = port_from_args(&spawn_request.args).expect("Port");
        assert_eq!(
            spawn_request
                .args
                .windows(2)
                .find(|pair| pair[0] == "--output-directory")
                .map(|pair| pair[1].clone()),
            Some(
                settings
                    .paths
                    .images_dir
                    .join("comfy")
                    .to_string_lossy()
                    .to_string()
            )
        );
        assert_eq!(spawn_request.cwd, Some(dir.clone()));

        let url = format!("http://127.0.0.1:{port}");
        assert_eq!(outcome.comfy.url, url);
        assert!(outcome.comfy.online);
        assert_eq!(state.comfy.url, url);
        assert_eq!(state.comfy.dir, dir.to_string_lossy());
        assert!(state.started_comfy.is_some());
        let patch = outcome.settings_patch.expect("Patch nach Start");
        assert_eq!(
            patch,
            json!({ "comfy": { "url": url, "dir": dir.to_string_lossy() } })
        );
    }

    #[tokio::test]
    async fn start_comfy_local_meldet_comfyload_bei_zeitueberschreitung() {
        let _guard = port_guard().await;
        let root = scratch("comfy-timeout");
        let dir = comfy_dir(&root);
        let settings = settings_for(&root);
        // Kein Server auf dem Port, aber eine Logzeile fuer den Fehlerauszug.
        let spawner = Arc::new(FakeSpawner {
            initial_logs: vec!["RuntimeError: kein CUDA".to_string()],
            ..FakeSpawner::empty()
        });
        let mut state = ImageServiceState::default();
        let mut cache = ComfyCache::default();
        let request = ComfyStartRequest {
            settings: &settings,
            dir_input: Some(&dir.to_string_lossy()),
            cwd: &root,
            platform: "linux",
            now_ms: 1.0,
            timings: fast_timings(),
        };
        let error = start_comfy_local(
            &mut state,
            &request,
            spawner.as_ref(),
            &http_client(),
            &mut cache,
        )
        .await
        .expect_err("ComfyUI antwortet nicht");
        match error {
            EngineError::ComfyLoad { detail } => {
                assert!(detail.starts_with("Zeitüberschreitung."));
                assert!(detail.contains("RuntimeError: kein CUDA"));
            }
            other => panic!("erwartet ComfyLoad, war {other:?}"),
        }
        assert!(state.started_comfy.is_none());
        let process = spawner
            .processes
            .lock()
            .unwrap()
            .values()
            .next()
            .cloned()
            .expect("Prozess");
        assert_eq!(process.orders(), vec![true], "SIGKILL nach der Frist");
    }

    /* ----------------------------- stopEngine --------------------------- */

    #[tokio::test]
    async fn stop_engine_beendet_engine_und_raeumt_zustand() {
        let spawner = FakeSpawner::new();
        spawner
            .spawn(&SpawnRequest {
                program: "sd-server".to_string(),
                args: Vec::new(),
                cwd: None,
                env: Vec::new(),
            })
            .expect("Spawn");
        let process = spawner
            .processes
            .lock()
            .unwrap()
            .values()
            .next()
            .cloned()
            .expect("Prozess");
        let mut state = ImageServiceState::default();
        state.engine = EngineState {
            state: EngineRunState::Running,
            engine_id: Some("sd-cpp".to_string()),
            child: Some(process.id()),
            ..EngineState::default()
        };
        let mut cache = ComfyCache {
            at: 1.0,
            url: "http://127.0.0.1:8188".to_string(),
            value: Some(ComfyState::default()),
        };
        assert!(
            stop_engine(
                &mut state,
                spawner.as_ref(),
                &mut cache,
                Duration::from_millis(50)
            )
            .await
        );
        assert_eq!(state.engine, EngineState::default());
        assert!(state.started_comfy.is_none());
        assert_eq!(cache, ComfyCache::default());
        assert_eq!(process.orders(), vec![false], "nur SIGTERM, Prozess endet");
    }

    #[tokio::test]
    async fn stop_engine_erzwingt_sigkill_nach_der_frist() {
        let spawner = Arc::new(FakeSpawner {
            exit_on_term: false,
            ..FakeSpawner::empty()
        });
        spawner
            .spawn(&SpawnRequest {
                program: "sd-server".to_string(),
                args: Vec::new(),
                cwd: None,
                env: Vec::new(),
            })
            .expect("Spawn");
        let process = spawner
            .processes
            .lock()
            .unwrap()
            .values()
            .next()
            .cloned()
            .expect("Prozess");
        let mut state = ImageServiceState::default();
        state.engine = EngineState {
            state: EngineRunState::Running,
            child: Some(process.id()),
            ..EngineState::default()
        };
        let mut cache = ComfyCache::default();
        stop_engine(
            &mut state,
            spawner.as_ref(),
            &mut cache,
            Duration::from_millis(40),
        )
        .await;
        assert_eq!(process.orders(), vec![false, true]);
        assert!(process.is_exited());
    }

    /* --------------------------- Job-Runner --------------------------- */

    /// Prozess-Doppel für Jobs: Exit-Code, stderr-Tail und Kill-Reihenfolge.
    struct JobFakeProcess {
        id: u64,
        exited: AtomicBool,
        exit_code: Mutex<Option<i32>>,
        stderr: Mutex<String>,
        orders: Mutex<Vec<bool>>,
    }

    impl JobFakeProcess {
        fn orders(&self) -> Vec<bool> {
            self.orders.lock().unwrap().clone()
        }
    }

    impl EngineProcess for JobFakeProcess {
        fn id(&self) -> u64 {
            self.id
        }

        fn killed(&self) -> bool {
            !self.orders.lock().unwrap().is_empty()
        }

        fn is_exited(&self) -> bool {
            self.exited.load(Ordering::SeqCst)
        }

        fn kill(&self, force: bool) {
            self.orders.lock().unwrap().push(force);
            if force {
                self.exited.store(true, Ordering::SeqCst);
            }
        }

        fn drain_logs(&self) -> Vec<String> {
            Vec::new()
        }

        fn exit_status(&self) -> Option<i32> {
            *self.exit_code.lock().unwrap()
        }

        fn stderr_tail(&self) -> String {
            self.stderr.lock().unwrap().clone()
        }
    }

    /// Spawner-Doppel: schreibt wahlweise die Ergebnisdatei und beendet sofort.
    struct JobFakeSpawner {
        requests: Mutex<Vec<SpawnRequest>>,
        processes: Mutex<Vec<Arc<JobFakeProcess>>>,
        next_id: AtomicU64,
        output: Option<Vec<u8>>,
        code: i32,
        stderr: String,
        immediate: bool,
        cancel_on_spawn: Option<JobCancel>,
    }

    impl JobFakeSpawner {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                requests: Mutex::new(Vec::new()),
                processes: Mutex::new(Vec::new()),
                next_id: AtomicU64::new(1),
                output: None,
                code: 0,
                stderr: String::new(),
                immediate: true,
                cancel_on_spawn: None,
            })
        }

        /// Schreibt `payload` an den `-o`-Pfad und beendet mit `code`.
        fn writing(payload: &[u8], code: i32) -> Arc<Self> {
            Arc::new(Self {
                output: Some(payload.to_vec()),
                code,
                ..Self::empty()
            })
        }

        fn empty() -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                processes: Mutex::new(Vec::new()),
                next_id: AtomicU64::new(1),
                output: None,
                code: 0,
                stderr: String::new(),
                immediate: true,
                cancel_on_spawn: None,
            }
        }

        fn requests(&self) -> Vec<SpawnRequest> {
            self.requests.lock().unwrap().clone()
        }

        fn last_process(&self) -> Option<Arc<JobFakeProcess>> {
            self.processes.lock().unwrap().last().cloned()
        }
    }

    /// Wert hinter `flag` in einer Argumentliste.
    fn arg_value(args: &[String], flag: &str) -> Option<String> {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|index| args.get(index + 1).cloned())
    }

    impl EngineSpawner for JobFakeSpawner {
        fn spawn(&self, request: &SpawnRequest) -> Result<Arc<dyn EngineProcess>, String> {
            self.requests.lock().unwrap().push(request.clone());
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            let process = Arc::new(JobFakeProcess {
                id,
                exited: AtomicBool::new(false),
                exit_code: Mutex::new(None),
                stderr: Mutex::new(self.stderr.clone()),
                orders: Mutex::new(Vec::new()),
            });
            if self.immediate {
                if let (Some(payload), Some(out)) = (&self.output, arg_value(&request.args, "-o")) {
                    let _ = std::fs::write(out, payload);
                }
                *process.exit_code.lock().unwrap() = Some(self.code);
                process.exited.store(true, Ordering::SeqCst);
            }
            if let Some(cancel) = &self.cancel_on_spawn {
                cancel.request();
            }
            self.processes.lock().unwrap().push(Arc::clone(&process));
            Ok(process)
        }

        fn process(&self, id: u64) -> Option<Arc<dyn EngineProcess>> {
            self.processes
                .lock()
                .unwrap()
                .iter()
                .find(|process| process.id() == id)
                .cloned()
                .map(|process| process as Arc<dyn EngineProcess>)
        }
    }

    /// Schnelle Fristen für Job-Tests.
    fn fast_job_timings() -> JobTimings {
        JobTimings {
            job_timeout: Duration::from_millis(2_000),
            process_poll: Duration::from_millis(5),
            cancel_poll: Duration::from_millis(5),
            exit_grace: Duration::from_millis(20),
            sd_progress_poll: Duration::from_millis(5),
            sd_progress_timeout: Duration::from_millis(200),
            sd_timeout: Duration::from_secs(5),
            comfy_timeout: Duration::from_millis(400),
            comfy_history_poll: Duration::from_millis(5),
            history_timeout: Duration::from_millis(200),
            interrupt_timeout: Duration::from_millis(200),
            prompt_timeout: Duration::from_millis(500),
            view_timeout: Duration::from_millis(500),
        }
    }

    fn image_job(engine_id: &str, model_id: &str, params: Value) -> Value {
        json!({
            "id": "img-1-ab",
            "state": "running",
            "phase": "queued",
            "percent": 0,
            "engineId": engine_id,
            "modelId": model_id,
            "modelName": "Test",
            "prompt": "katze",
            "params": params,
            "files": [],
            "error": Value::Null,
            "cancelRequested": false,
            "startedAt": 1000,
            "finishedAt": Value::Null,
        })
    }

    fn sd_params() -> Value {
        json!({
            "steps": 2, "cfg": 1, "sampler": "euler_a", "scheduler": "discrete",
            "width": 768, "height": 768, "seed": 42, "batch": 1, "negative": "blurry",
        })
    }

    /// Legt ein installiertes Engine-Manifest samt Binary an.
    fn install_manifest(settings: &ImageSettings, engine_id: &str) -> PathBuf {
        let dir = settings.paths.backends_dir.join(engine_id);
        std::fs::create_dir_all(&dir).expect("Backend-Ordner");
        let binary = dir.join(format!("{engine_id}-binary"));
        std::fs::write(&binary, b"bin").expect("Binary");
        std::fs::write(
            dir.join("modelharbor-image-engine.json"),
            json!({
                "id": engine_id,
                "label": engine_id,
                "release": "v1",
                "serverPath": binary.to_string_lossy(),
            })
            .to_string(),
        )
        .expect("Manifest");
        binary
    }

    /// Zählt die Anfragen mit einer bestimmten Methode und Pfad.
    fn count_requests(requests: &[String], needle: &str) -> usize {
        requests
            .iter()
            .filter(|request| request.starts_with(needle))
            .count()
    }

    /// Ende des Kopfblocks (`\r\n\r\n`).
    fn header_end(request: &str) -> usize {
        request
            .find("\r\n\r\n")
            .map(|index| index + 4)
            .unwrap_or(request.len())
    }

    /// JSON-Körper einer Anfrage.
    fn request_json(request: &str) -> Value {
        let start = header_end(request);
        serde_json::from_str(request[start..].trim()).unwrap_or(Value::Null)
    }

    #[tokio::test]
    async fn apply_sd_progress_setzt_prozent_und_sampling() {
        let mut run = JobRun::new(
            image_job("sd-cpp", "sdxl-turbo", sd_params()),
            JobCancel::new(),
        );
        apply_sd_progress(
            &mut run,
            &json!({"progress": 0.42, "state": {"sampling_steps": 4, "sampling_step": 2}}),
        );
        assert_eq!(run.entry["percent"], json!(42));
        assert_eq!(run.entry["phase"], json!("sampling"));
        assert_eq!(run.entry["step"], json!(2));
        assert_eq!(run.entry["total"], json!(4));

        // Rückschritt wird nicht übernommen, ohne Schritte bleibt der Prozentwert.
        apply_sd_progress(&mut run, &json!({"progress": 0.1}));
        assert_eq!(run.entry["percent"], json!(42));
    }

    #[tokio::test]
    async fn run_sd_job_speichert_bilder_und_antwortet_mit_seed() {
        use base64::Engine as _;
        let root = scratch("sdjob");
        let settings = settings_for(&root);
        let png = base64::engine::general_purpose::STANDARD.encode(b"PNGDATA");
        let body = format!(r#"{{"images":["{png}"],"info":{{"all_seeds":[7]}}}}"#);
        let server = spawn_server(move |request: &str| {
            if request.starts_with("POST /sdapi/v1/txt2img") {
                std::thread::sleep(std::time::Duration::from_millis(60));
                return response("200 OK", body.as_bytes());
            }
            if request.starts_with("GET /sdapi/v1/progress") {
                return response(
                    "200 OK",
                    br#"{"progress":0.5,"state":{"sampling_steps":4,"sampling_step":2}}"#,
                );
            }
            response("404 Not Found", b"{}")
        })
        .await;

        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(
            image_job("sd-cpp", "sdxl-turbo", sd_params()),
            JobCancel::new(),
        );
        let spawner = JobFakeSpawner::new();
        let seen: std::cell::RefCell<Vec<Value>> = std::cell::RefCell::new(Vec::new());
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: Some(&server.base),
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job(&mut state, &mut run, &ctx, &mut |_state, entry| {
            seen.borrow_mut().push(entry["percent"].clone());
        })
        .await;

        assert_eq!(run.entry["state"], json!("done"));
        assert_eq!(run.entry["phase"], json!("done"));
        assert_eq!(run.entry["percent"], json!(100));
        let files = run.entry["files"].as_array().expect("Dateien");
        assert_eq!(files.len(), 1);
        // Fortschritt aus `/progress` ist während des Laufs angekommen.
        assert!(seen.borrow().iter().any(|value| value == &json!(50)));

        let posted = server
            .requests()
            .into_iter()
            .find(|request| request.starts_with("POST /sdapi/v1/txt2img"))
            .expect("txt2img");
        let payload = request_json(&posted);
        assert!(payload["prompt"].as_str().unwrap_or("").ends_with("katze"));
        assert_eq!(payload["seed"], json!(42));

        let id = files[0]["id"].as_str().expect("ID").to_string();
        let sidecar = std::fs::read_to_string(settings.paths.images_dir.join(format!("{id}.json")))
            .expect("Sidecar");
        let meta: Value = serde_json::from_str(&sidecar).expect("JSON");
        assert_eq!(meta["engineId"], json!("sd-cpp"));
        assert_eq!(meta["seed"], json!(7));
        assert_eq!(meta["negative"], json!("blurry"));
        assert_eq!(meta["prompt"], json!("katze"));
        assert_ne!(state.gallery_version, "0");
    }

    #[tokio::test]
    async fn run_sd_job_ohne_engine_url_meldet_not_ready() {
        let root = scratch("sdjob-none");
        let settings = settings_for(&root);
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(
            image_job("sd-cpp", "sdxl-turbo", sd_params()),
            JobCancel::new(),
        );
        let spawner = JobFakeSpawner::new();
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;
        assert_eq!(run.entry["state"], json!("error"));
        assert_eq!(run.entry["error"], json!("Zuerst ein Modell laden."));
        assert_eq!(
            state.job_by_id("img-1-ab").unwrap()["state"],
            json!("error")
        );
    }

    #[tokio::test]
    async fn run_sd_job_ohne_bilder_meldet_leere_antwort() {
        let root = scratch("sdjob-empty");
        let settings = settings_for(&root);
        let server = spawn_server(|request: &str| {
            if request.starts_with("POST /sdapi/v1/txt2img") {
                return response("200 OK", br#"{"images":[]}"#);
            }
            response("200 OK", br#"{"progress":0}"#)
        })
        .await;
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(
            image_job("sd-cpp", "sdxl-turbo", sd_params()),
            JobCancel::new(),
        );
        let spawner = JobFakeSpawner::new();
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: Some(&server.base),
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;
        assert_eq!(run.entry["state"], json!("error"));
        assert_eq!(run.entry["error"], json!("Leere Antwort von der Engine."));
    }

    #[tokio::test]
    async fn run_job_meldet_unbekannte_engine() {
        let root = scratch("job-unknown");
        let settings = settings_for(&root);
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(
            image_job("wat", "sdxl-turbo", sd_params()),
            JobCancel::new(),
        );
        let spawner = JobFakeSpawner::new();
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;
        assert_eq!(run.entry["state"], json!("error"));
        assert_eq!(run.entry["error"], json!("Unbekannte Engine: wat"));
    }

    #[tokio::test]
    async fn run_ncnn_job_uebergibt_argumente_und_speichert_bilder() {
        let root = scratch("ncnnjob");
        let settings = settings_for(&root);
        install_manifest(&settings, "ncnn-h3");
        let spawner = JobFakeSpawner::writing(b"PNGDATA", 0);
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(
            image_job(
                "ncnn-h3",
                "minimax-h3-ncnn",
                json!({
                    "steps": 6, "cfg": 1, "sampler": "pdd", "scheduler": "default",
                    "width": 768, "height": 768, "seed": 11, "batch": 2, "negative": "",
                    "ramBudget": 2048, "roughMode": "fast",
                }),
            ),
            JobCancel::new(),
        );
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 99,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;

        assert_eq!(run.entry["state"], json!("done"), "{:?}", run.entry);
        assert_eq!(run.entry["percent"], json!(100));
        assert_eq!(run.entry["count"], json!(2));
        assert_eq!(run.entry["files"].as_array().unwrap().len(), 2);
        let requests = spawner.requests();
        assert_eq!(requests.len(), 2);
        let args = &requests[0].args;
        assert_eq!(arg_value(args, "-p").as_deref(), Some("katze"));
        assert_eq!(arg_value(args, "-r").as_deref(), Some("11"));
        assert_eq!(arg_value(args, "-s").as_deref(), Some("768,768"));
        assert_eq!(arg_value(args, "--ram-budget").as_deref(), Some("2048"));
        assert_eq!(arg_value(args, "--rough-mode").as_deref(), Some("fast"));
        assert_eq!(
            arg_value(&requests[1].args, "-r").as_deref(),
            Some("12"),
            "Seed steigt je Bild um eins"
        );

        let id = run.entry["files"][0]["id"].as_str().unwrap().to_string();
        let sidecar =
            std::fs::read_to_string(settings.paths.images_dir.join(format!("{id}.json"))).unwrap();
        let meta: Value = serde_json::from_str(&sidecar).unwrap();
        assert_eq!(meta["engineId"], json!("ncnn-h3"));
        assert_eq!(meta["sampler"], json!("pdd"));
        assert_eq!(meta["seed"], json!(11));
    }

    #[tokio::test]
    async fn run_ncnn_job_meldet_prozessfehler_mit_stderr() {
        let root = scratch("ncnnjob-fail");
        let settings = settings_for(&root);
        install_manifest(&settings, "ncnn-h3");
        let spawner = Arc::new(JobFakeSpawner {
            output: Some(b"PNGDATA".to_vec()),
            code: 3,
            stderr: "kaputt im Modell".to_string(),
            ..JobFakeSpawner::empty()
        });
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(
            image_job("ncnn-h3", "minimax-h3-ncnn", json!({"batch": 1, "seed": 1})),
            JobCancel::new(),
        );
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;
        assert_eq!(run.entry["state"], json!("error"));
        assert_eq!(run.entry["error"], json!("kaputt im Modell"));
    }

    #[tokio::test]
    async fn run_ncnn_job_ohne_manifest_meldet_engine_missing() {
        let root = scratch("ncnnjob-missing");
        let settings = settings_for(&root);
        let spawner = JobFakeSpawner::new();
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(
            image_job("ncnn-h3", "minimax-h3-ncnn", json!({"batch": 1})),
            JobCancel::new(),
        );
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;
        assert_eq!(run.entry["state"], json!("error"));
        assert_eq!(
            run.entry["error"],
            json!("Das Engine-Backend ist nicht installiert.")
        );
        assert_eq!(spawner.requests().len(), 0);
    }

    #[tokio::test]
    async fn run_ncnn_job_abbruch_beendet_den_prozess() {
        let root = scratch("ncnnjob-cancel");
        let settings = settings_for(&root);
        install_manifest(&settings, "ncnn-h3");
        let cancel = JobCancel::new();
        let spawner = Arc::new(JobFakeSpawner {
            immediate: false,
            cancel_on_spawn: Some(cancel.clone()),
            ..JobFakeSpawner::empty()
        });
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(
            image_job("ncnn-h3", "minimax-h3-ncnn", json!({"batch": 1, "seed": 1})),
            cancel,
        );
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;
        assert_eq!(run.entry["state"], json!("cancelled"));
        assert_eq!(run.entry["error"], json!("Abgebrochen."));
        let process = spawner.last_process().expect("Prozess");
        assert_eq!(process.orders(), vec![false, true]);
    }

    #[tokio::test]
    async fn run_tela_job_speichert_video_aus_dem_temp_ordner() {
        let root = scratch("telajob");
        let settings = settings_for(&root);
        install_manifest(&settings, "tela");
        let spawner = JobFakeSpawner::writing(b"MP4DATA", 0);
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(
            image_job(
                "tela",
                "tela-fl2va",
                json!({
                    "steps": 20, "cfg": 1, "sampler": "euler", "scheduler": "discrete",
                    "width": 1280, "height": 704, "seed": 5, "batch": 1, "negative": "",
                    "frames": 73, "audio": "generate",
                }),
            ),
            JobCancel::new(),
        );
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;

        assert_eq!(run.entry["state"], json!("done"), "{:?}", run.entry);
        let files = run.entry["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["ext"], json!(".mp4"));
        let args = &spawner.requests()[0].args;
        assert_eq!(args.first().map(String::as_str), Some("render"));
        assert_eq!(arg_value(args, "--frames").as_deref(), Some("73"));
        assert_eq!(arg_value(args, "--seed").as_deref(), Some("5"));

        let id = files[0]["id"].as_str().unwrap().to_string();
        let sidecar =
            std::fs::read_to_string(settings.paths.images_dir.join(format!("{id}.json"))).unwrap();
        let meta: Value = serde_json::from_str(&sidecar).unwrap();
        assert_eq!(meta["kind"], json!("video"));
        assert_eq!(meta["engineId"], json!("tela"));
    }

    /// ComfyUI-Server: Prompt, History und Bild-Abruf.
    async fn comfy_server(history_body: &'static [u8], prompt_body: &'static [u8]) -> TestServer {
        spawn_server(move |request: &str| {
            if request.starts_with("POST /prompt") {
                return response("200 OK", prompt_body);
            }
            if request.starts_with("GET /history/") {
                return response("200 OK", history_body);
            }
            if request.starts_with("GET /view?") {
                return response("200 OK", b"PNGDATA");
            }
            if request.starts_with("POST /interrupt") || request.starts_with("POST /queue") {
                return response("200 OK", b"{}");
            }
            response("404 Not Found", b"{}")
        })
        .await
    }

    fn comfy_job() -> Value {
        image_job(
            "comfyui",
            "ckpt:foo",
            json!({
                "steps": 20, "cfg": 7, "sampler": "euler_a", "scheduler": "discrete",
                "width": 1024, "height": 1024, "seed": 3, "batch": 1, "negative": "schlecht",
            }),
        )
    }

    #[tokio::test]
    async fn run_comfy_job_speichert_bild_aus_history() {
        let root = scratch("comfyjob");
        let mut settings = settings_for(&root);
        let server = comfy_server(
            br#"{"p1":{"outputs":{"9":{"images":[{"filename":"a.png","subfolder":"","type":"output"}]}}}}"#,
            br#"{"prompt_id":"p1"}"#,
        )
        .await;
        settings.comfy.url = server.base.clone();
        let spawner = JobFakeSpawner::new();
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(comfy_job(), JobCancel::new());
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;

        assert_eq!(run.entry["state"], json!("done"), "{:?}", run.entry);
        let files = run.entry["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        let requests = server.requests();
        assert_eq!(count_requests(&requests, "GET /history/p1"), 1);
        assert_eq!(count_requests(&requests, "GET /view?"), 1);
        let submitted = requests
            .into_iter()
            .find(|request| request.starts_with("POST /prompt"))
            .expect("Prompt");
        let payload = request_json(&submitted);
        assert_eq!(payload["client_id"], json!("img-1-ab"));
        assert_eq!(
            payload["prompt"]["1"]["inputs"]["ckpt_name"],
            json!("foo"),
            "ckpt:-Präfix wird entfernt"
        );
        assert_eq!(payload["prompt"]["5"]["inputs"]["seed"], json!(3));

        let id = files[0]["id"].as_str().unwrap().to_string();
        let sidecar =
            std::fs::read_to_string(settings.paths.images_dir.join(format!("{id}.json"))).unwrap();
        let meta: Value = serde_json::from_str(&sidecar).unwrap();
        assert_eq!(meta["engineId"], json!("comfyui"));
        assert_eq!(meta["negative"], json!("schlecht"));
    }

    #[tokio::test]
    async fn run_comfy_job_meldet_node_errors() {
        let root = scratch("comfyjob-nodes");
        let mut settings = settings_for(&root);
        let server = comfy_server(b"{}", br#"{"node_errors":{"9":{"message":"fehlt"}}}"#).await;
        settings.comfy.url = server.base.clone();
        let spawner = JobFakeSpawner::new();
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(comfy_job(), JobCancel::new());
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;
        assert_eq!(run.entry["state"], json!("error"));
        let error = run.entry["error"].as_str().unwrap_or("");
        assert!(
            error.starts_with("ComfyUI meldet fehlende Nodes:"),
            "{error}"
        );
        assert!(error.contains("fehlt"));
    }

    #[tokio::test]
    async fn run_comfy_job_ohne_prompt_id_meldet_promptfehler() {
        let root = scratch("comfyjob-noid");
        let mut settings = settings_for(&root);
        let server = comfy_server(b"{}", br#"{"prompt_id":""}"#).await;
        settings.comfy.url = server.base.clone();
        let spawner = JobFakeSpawner::new();
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(comfy_job(), JobCancel::new());
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;
        assert_eq!(run.entry["state"], json!("error"));
        assert_eq!(
            run.entry["error"],
            json!("ComfyUI meldet einen Prompt-Fehler.")
        );
    }

    #[tokio::test]
    async fn run_comfy_job_abbruch_schickt_interrupt() {
        let root = scratch("comfyjob-cancel");
        let mut settings = settings_for(&root);
        let server = comfy_server(b"{}", br#"{"prompt_id":"p1"}"#).await;
        settings.comfy.url = server.base.clone();
        let spawner = JobFakeSpawner::new();
        let mut state = ImageServiceState::default();
        let mut job = comfy_job();
        job["cancelRequested"] = json!(true);
        let mut run = JobRun::new(job, JobCancel::new());
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 5000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        let outcome = run_comfy_job(&mut state, &mut run, &ctx, &mut |_, _| {}).await;
        assert_eq!(outcome, Err(JobError::Aborted));
        let requests = server.requests();
        assert_eq!(count_requests(&requests, "POST /interrupt"), 1);
        assert_eq!(count_requests(&requests, "POST /queue"), 1);
    }

    #[tokio::test]
    async fn run_comfy_job_ohne_history_eintrag_laeuft_in_die_frist() {
        let root = scratch("comfyjob-timeout");
        let mut settings = settings_for(&root);
        let server = comfy_server(b"{}", br#"{"prompt_id":"p1"}"#).await;
        settings.comfy.url = server.base.clone();
        let spawner = JobFakeSpawner::new();
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(comfy_job(), JobCancel::new());
        let ticks = std::sync::atomic::AtomicI64::new(0);
        let clock = move || (ticks.fetch_add(1, Ordering::SeqCst) * 1000) as f64;
        let mut timings = fast_job_timings();
        timings.comfy_timeout = Duration::from_millis(50);
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &clock,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings,
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;
        assert_eq!(run.entry["state"], json!("error"));
        assert_eq!(run.entry["error"], json!("Zeitüberschreitung."));
    }

    #[tokio::test]
    async fn run_job_setzt_nach_erfolg_finished_at_und_phase() {
        let root = scratch("job-finish");
        let settings = settings_for(&root);
        install_manifest(&settings, "ncnn-h3");
        let spawner = JobFakeSpawner::writing(b"PNGDATA", 0);
        let mut state = ImageServiceState::default();
        let mut run = JobRun::new(
            image_job("ncnn-h3", "minimax-h3-ncnn", json!({"batch": 1, "seed": 1})),
            JobCancel::new(),
        );
        let ctx = JobContext {
            settings: &settings,
            client: &http_client(),
            spawner: spawner.as_ref(),
            engine_url: None,
            platform: "linux",
            env: &[],
            clock: &|| 7000.0,
            random: &|_min, _max| 1,
            temp_dir: &root,
            timings: fast_job_timings(),
        };
        run_job_into_state(&mut state, &mut run, &ctx).await;
        assert_eq!(run.entry["finishedAt"], json!(7000));
        assert_eq!(run.entry["phase"], json!("done"));
        assert_eq!(run.entry["child"], Value::Null);
        assert_eq!(run.entry["abort"], Value::Null);
        assert_eq!(state.job_by_id("img-1-ab").unwrap()["state"], json!("done"));
    }
}
