//! runtime — Prozessverwaltung des lokalen API-Servers.
//!
//! 1:1-Port von `electron/server.js` (378 Zeilen): llama-server bzw. der
//! app-eigene ONNX-Server als Kindprozess, Health-Check, Stopp mit Frist,
//! Log-Ring und State-Snapshots für die UI.
//!
//! Bewusst übernommene Eigenheiten des Originals:
//! - Der Zustand ist ein flaches Objekt, das per Spread gepatcht wird
//!   (`state = {...state, ...patch}`) — deshalb `Map<String, Value>` und kein
//!   Struct: `GET_STATE` liefert damit exakt dasselbe JSON wie vorher.
//! - Der API-Key wandert nie in die Kommandozeile, nur in die Env des
//!   Kindprozesses (`LLAMA_API_KEY` bzw. `MH_ONNX_API_KEY`).
//! - Stopp: SIGTERM, 8 s Frist, dann hart (SIGKILL / `taskkill /T /F`).
//! - Fehlercodes sind i18n-Keys (`RuntimeError::code()`); die UI-Schicht
//!   übersetzt sie. Nur Prozess-/IO-Fehler tragen Klartext.
//!
//! Nicht portiert: die `logger.*`-Zeilen aus `server.js` — dieselben Ereignisse
//! gehen als `push_log` in den Log-Ring und von dort in die UI.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{broadcast, Mutex, Notify};

use crate::catalog;
use crate::model_settings::{self, LlamaArgsOptions, Resolved};
use crate::presets::{self, Sampling};
use crate::server_config::{self, ServerConfig};

/// Ringgröße des Logs (`MAX_LOGS` im Original).
pub const MAX_LOGS: usize = 500;
/// Wie viele Logzeilen `get_state()` mitliefert.
pub const STATE_LOG_TAIL: usize = 200;
/// Erster Port, den `free_port` probiert.
pub const DEFAULT_PORT: u16 = 9931;
/// `attempts++ > 60` im Original ⇒ 61 Versuche ab dem Startport.
pub const FREE_PORT_ATTEMPTS: u16 = 60;
/// Frist zwischen SIGTERM und hartem Abbruch.
pub const STOP_GRACE: Duration = Duration::from_secs(8);
/// Wartezeit nach dem harten Abbruch, bevor aufgegeben wird.
pub const STOP_KILL_WAIT: Duration = Duration::from_secs(5);
/// Health-Check-Timeout beim Start (Modelle dürfen lange laden).
pub const START_HEALTH_TIMEOUT: Duration = Duration::from_secs(240);
/// Pause zwischen zwei Health-Polls.
pub const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(700);
/// HTTP-Timeout eines einzelnen Health-Polls.
pub const HEALTH_HTTP_TIMEOUT: Duration = Duration::from_secs(2);
/// Puffergröße des Event-Broadcasts.
const EVENT_BUFFER: usize = 256;

/* ------------------------------- Fehler ------------------------------- */

/// Fehler mit i18n-Key (die UI übersetzt) oder Klartext (Prozess/IO).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeError {
    /// i18n-Key; leer bei Klartext-Fehlern.
    pub code: &'static str,
    /// Klartext — bei Key-Fehlern nur ein Notnagel für Logs.
    pub message: String,
    /// Platzhalter für die Übersetzung, z. B. `port` → `"1234"`.
    pub params: Vec<(String, String)>,
}

impl RuntimeError {
    /// Fehler, den die UI über `code` übersetzen kann.
    pub fn coded(code: &'static str) -> Self {
        Self {
            code,
            message: code.to_string(),
            params: Vec::new(),
        }
    }

    /// Klartext-Fehler (Spawn-, Env- oder IO-Meldung).
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            code: "",
            message: message.into(),
            params: Vec::new(),
        }
    }

    /// Platzhalter für die Übersetzung anhängen.
    pub fn with_param(mut self, key: &str, value: impl Into<String>) -> Self {
        self.params.push((key.to_string(), value.into()));
        self
    }

    /// i18n-Key; leer, wenn der Fehler nur Klartext ist.
    pub fn code(&self) -> &'static str {
        self.code
    }
}

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RuntimeError {}

/* -------------------------------- State -------------------------------- */

/// Eine Zeile des Log-Rings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    /// `Date.now()` in Millisekunden.
    pub t: i64,
    /// `"out"`, `"err"` oder `"info"`.
    pub stream: String,
    pub line: String,
}

/// Ereignis für Abonnenten — entspricht `on('log'|'state')` im Original.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", content = "payload", rename_all = "camelCase")]
pub enum RuntimeEvent {
    Log(LogEntry),
    State(Map<String, Value>),
}

/// Ein Health-Poll, wie ihn `onTick` im Original sieht.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthTick {
    pub elapsed_ms: u64,
    pub status: u16,
}

/// Wie der Server zu Ende ging.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StopHow {
    /// Der Prozess hat auf SIGTERM hin beendet.
    Sigterm,
    /// Frist abgelaufen, hart abgebrochen.
    Kill,
    /// Signal ließ sich nicht setzen.
    Error,
}

/// Ergebnis von [`Runtime::stop_server`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopOutcome {
    pub stopped: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub already_stopped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub how: Option<StopHow>,
}

/// `skip_serializing_if` für Flags, die nur im Ausnahmefall im JSON stehen.
fn is_false(value: &bool) -> bool {
    !*value
}

/// Ergebnis von [`Runtime::start_server`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartOutcome {
    pub port: u16,
    pub pid: Option<u32>,
    pub model: String,
    pub preset: String,
    pub host: String,
    pub api_key: String,
    pub lan: bool,
    pub vision: bool,
}

/* -------------------------------- Start -------------------------------- */

/// Eingaben für [`Runtime::start_server`] (das `opts`-Objekt im Original).
#[derive(Debug, Clone)]
pub struct StartOptions {
    /// Ausführbare Datei des Backends.
    pub server_path: PathBuf,
    /// Modell-Datei (GGUF) oder ONNX-Modellordner.
    pub model_path: PathBuf,
    /// Preset-Id; leer/`None` ⇒ `"balanced"`.
    pub preset_id: Option<String>,
    /// Aufrufspezifische Überschreibungen (`overrides`).
    pub overrides: Value,
    /// Gespeicherte Server-Zugangsdaten. `None` entspricht `{}` im Original.
    pub server_config: Option<ServerConfig>,
    /// Binde-Adresse; `None`/leer ⇒ `127.0.0.1`. (Im Original `sc.host`.)
    pub host: Option<String>,
    /// Fester Port; hat Vorrang vor `server_config.port`.
    pub port: Option<u16>,
    /// Vorab berechnete effektive Werte (`resolved`).
    pub resolved: Option<Resolved>,
    /// Python für den ONNX-Server (`onnxPython`).
    pub onnx_python: Option<PathBuf>,
    /// Pfad zu `onnx_server.py` (im Original `__dirname/onnx_server.py`).
    pub onnx_server_script: Option<PathBuf>,
}

impl Default for StartOptions {
    fn default() -> Self {
        Self {
            server_path: PathBuf::new(),
            model_path: PathBuf::new(),
            preset_id: None,
            overrides: Value::Object(Map::new()),
            server_config: None,
            host: None,
            port: None,
            resolved: None,
            onnx_python: None,
            onnx_server_script: None,
        }
    }
}

/// Eingaben für [`build_args`] (das Objekt-Argument im Original).
#[derive(Debug, Clone)]
pub struct BuildArgsInput<'a> {
    pub server_path: &'a Path,
    pub model_path: &'a Path,
    pub preset_id: &'a str,
    pub overrides: &'a Value,
    /// `ctx` des Aufrufs (`undefined` ⇒ `None`).
    pub ctx: Option<i64>,
    /// `gpuLayers` des Aufrufs (`undefined` ⇒ `Value::Null`).
    pub gpu_layers: Value,
    /// `threads` des Aufrufs (`undefined` ⇒ `Value::Null`).
    pub threads: Value,
    pub port: u16,
    /// Binde-Adresse; `None` ⇒ `127.0.0.1`.
    pub host: Option<&'a str>,
    pub resolved: Option<&'a Resolved>,
    /// `None` entspricht `{}` im Original — dann gilt CORS `localhost`.
    pub server_config: Option<&'a ServerConfig>,
}

/// Ergebnis von [`build_args`].
#[derive(Debug, Clone, PartialEq)]
pub struct BuildArgsOutput {
    pub args: Vec<String>,
    pub sampling: Sampling,
    pub vision: bool,
}

/* ------------------------------- Helfer -------------------------------- */

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `Number(value)` wie in JS; `None` für `NaN`.
fn js_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Some(0.0)
            } else {
                trimmed.parse::<f64>().ok().filter(|n| n.is_finite())
            }
        }
        Value::Null => Some(0.0),
        _ => None,
    }
}

/// `Number(value) || fallback`: 0 und NaN zählen als „nicht gesetzt“.
fn truthy_number(value: &Value) -> Option<f64> {
    js_number(value).filter(|n| *n != 0.0)
}

/// `String(value)` für die argv-Bildung.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

/// `Math.max(2, cpuCount - 1)` — Rückfall auf 4 Kerne bei unklarer Antwort.
fn default_threads() -> i64 {
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get() as i64)
        .unwrap_or(4);
    std::cmp::max(2, cpus - 1)
}

/// Name eines Signals, wie Node ihn meldet (`SIGTERM`, `SIGKILL`, …).
fn signal_name(signal: i32) -> String {
    let known = match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        6 => "SIGABRT",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        other => return format!("SIG{other}"),
    };
    known.to_string()
}

/// `(code, signal)` eines beendeten Prozesses — `code` ist `None`, wenn ein
/// Signal beendet hat (`status.code()` gibt dann nichts her).
#[cfg(unix)]
fn describe_exit(status: &std::process::ExitStatus) -> (Option<i64>, Option<String>) {
    use std::os::unix::process::ExitStatusExt;
    (
        status.code().map(i64::from),
        status.signal().map(signal_name),
    )
}

#[cfg(not(unix))]
fn describe_exit(status: &std::process::ExitStatus) -> (Option<i64>, Option<String>) {
    (status.code().map(i64::from), None)
}

/// SIGTERM / SIGKILL (bzw. `taskkill`) — Fehler werden wie im Original
/// verschluckt: ein bereits beendeter Prozess ist kein Fehlerfall.
#[cfg(unix)]
fn signal_process(pid: u32, hard: bool) {
    let signal = if hard { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: kill(2) mit einer plain pid; ESRCH (Prozess weg) ist genau der
    // Fall, den das Original stillschweigend ignoriert.
    unsafe {
        libc::kill(pid as libc::pid_t, signal);
    }
}

#[cfg(windows)]
fn signal_process(pid: u32, hard: bool) {
    use std::os::windows::process::CommandExt;
    let mut args = vec!["/pid".to_string(), pid.to_string(), "/T".to_string()];
    if hard {
        args.push("/F".to_string());
    }
    let _ = std::process::Command::new("taskkill")
        .args(&args)
        .creation_flags(0x0800_0000)
        .status();
}

/// Findet den Vision-Projektor neben dem Modell (still, wie im Original).
fn find_mmproj(dir: &Path) -> Option<String> {
    let files: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .collect();
    catalog::find_vision_projector(&files).cloned()
}

/* ------------------------------ freePort ------------------------------- */

/// Erster freier Port ab `start`; 61 Versuche, dann Fehler.
pub async fn free_port(start: u16, host: &str) -> Result<u16, RuntimeError> {
    for offset in 0..=FREE_PORT_ATTEMPTS {
        let Some(port) = start.checked_add(offset) else {
            break;
        };
        if std::net::TcpListener::bind((host, port)).is_ok() {
            return Ok(port);
        }
    }
    Err(RuntimeError::coded("error.noFreePort"))
}

/// Meldet, wenn ein fixierter Port nicht frei ist (`error.portInUse`).
pub async fn assert_port_free(port: u16, host: &str) -> Result<(), RuntimeError> {
    match std::net::TcpListener::bind((host, port)) {
        Ok(listener) => {
            drop(listener);
            Ok(())
        }
        Err(_) => Err(RuntimeError::coded("error.portInUse").with_param("port", port.to_string())),
    }
}

/* ------------------------------ buildArgs ------------------------------ */

/// Baut das argv für llama-server.
///
/// Die Reihenfolge der Flags ist die des Originals — sie entscheidet über den
/// Golden-Diff gegen die Node-Ausgabe.
pub fn build_args(input: BuildArgsInput<'_>) -> BuildArgsOutput {
    let preset = presets::get_preset(input.preset_id);
    let sampling = merged_sampling(&preset.sampling, input.overrides);

    let overrides = if input.overrides.is_object() {
        input.overrides
    } else {
        &Value::Null
    };

    // Effektive Werte: global < modellspezifisch < expliziter Aufruf.
    let computed = if input.resolved.is_none() {
        let mut global = Map::new();
        global.insert("ctx".into(), json!(input.ctx));
        if !input.gpu_layers.is_null() {
            global.insert("gpuLayers".into(), input.gpu_layers.clone());
        }
        if !input.threads.is_null() {
            global.insert("threads".into(), input.threads.clone());
        }
        Some(model_settings::resolve(
            &Value::Object(global),
            &Value::Null,
            overrides,
        ))
    } else {
        None
    };
    let resolved: &Resolved = match input.resolved.or(computed.as_ref()) {
        Some(resolved) => resolved,
        // Unerreichbar: entweder kam `resolved` mit oder `computed` ist gesetzt.
        None => {
            return BuildArgsOutput {
                args: Vec::new(),
                sampling,
                vision: false,
            }
        }
    };

    let host = input.host.filter(|h| !h.is_empty()).unwrap_or("127.0.0.1");

    let mut args: Vec<String> = vec![
        "--model".to_string(),
        input.model_path.display().to_string(),
        // Stabiler Alias: Agenten konfigurieren einmal „ModelHarbor“ und können
        // das Modell wechseln, ohne ihre Konfiguration anzufassen.
        "--alias".to_string(),
        override_string(overrides.get("alias"))
            .unwrap_or_else(|| server_config::MODEL_ALIAS.to_string()),
        "--host".to_string(),
        host.to_string(),
        "--port".to_string(),
        input.port.to_string(),
        "--ctx-size".to_string(),
        resolved.ctx.to_string(),
        // `r.gpuLayers === undefined ? 'all' : r.gpuLayers` — `Resolved` hat
        // immer einen Wert, der `all`-Zweig ist hier also nicht erreichbar.
        "--n-gpu-layers".to_string(),
        resolved.gpu_layers.to_string(),
        "--fit".to_string(),
        "on".to_string(),
        "--jinja".to_string(),
        "--no-perf".to_string(),
        // Ohne dieses Flag liefert llama-server unter GET / seine eigene Web-UI
        // aus — auch bei --host 0.0.0.0 und ohne API-Key.
        "--no-webui".to_string(),
    ];

    // CORS: eigene Origin-Liste vor Schalter, `{}` ⇒ localhost (wie im Original).
    let cors_origins = match input.server_config {
        Some(config) => server_config::effective_cors_origins(config),
        None => "localhost".to_string(),
    };
    if !cors_origins.is_empty() {
        args.push("--cors-origins".to_string());
        args.push(cors_origins);
    }
    if let Some(config) = input.server_config {
        if config.parallel != 0 {
            args.push("--parallel".to_string());
            args.push(config.parallel.to_string());
        }
    }

    let threads = resolved
        .threads
        .filter(|t| *t != 0)
        .unwrap_or_else(default_threads);
    args.push("--threads".to_string());
    args.push(threads.to_string());

    // PrismML-Fork: `--mlock`/`--no-mmap` sind dort durch `--load-mode` ersetzt.
    let prism = regex_like_prism(&input.server_path.display().to_string());
    args.extend(model_settings::llama_args(
        resolved,
        LlamaArgsOptions { prism },
    ));

    // mmproj automatisch, wenn neben dem Modell vorhanden — nur damit kann das
    // Modell Bilder sehen.
    let mut vision = false;
    if let Some(dir) = input.model_path.parent() {
        if let Some(mmproj) = find_mmproj(dir) {
            args.push("--mmproj".to_string());
            args.push(dir.join(mmproj).display().to_string());
            vision = true;
        }
    }

    args.extend(presets::sampling_args(&sampling));

    BuildArgsOutput {
        args,
        sampling,
        vision,
    }
}

/// `overrides.alias || 'ModelHarbor'` — nur nicht-leere Strings zählen.
fn override_string(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// `/-prism-|prism/i.test(serverPath || '')`.
fn regex_like_prism(path: &str) -> bool {
    path.to_lowercase().contains("prism")
}

/// `{...preset.sampling, ...(overrides.sampling || {})}`.
fn merged_sampling(base: &Sampling, overrides: &Value) -> Sampling {
    let Some(Value::Object(patch)) = overrides.get("sampling") else {
        return base.clone();
    };
    let mut merged = match serde_json::to_value(base) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    for (key, value) in patch {
        merged.insert(key.clone(), value.clone());
    }
    serde_json::from_value(Value::Object(merged)).unwrap_or_else(|_| base.clone())
}

/* ------------------------------- Runtime ------------------------------- */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcHandle {
    pid: u32,
}

/// Prozessverwaltung des lokalen Servers (das Modul `server.js`).
pub struct Runtime {
    /// Flacher Zustand, per Patch gemergt.
    state: Mutex<Map<String, Value>>,
    logs: Mutex<Vec<LogEntry>>,
    /// Nur gesetzt, solange ein Kindprozess läuft.
    proc: Mutex<Option<ProcHandle>>,
    /// Wird gesetzt, sobald ein Prozess beendet ist — Grundlage für `stop`.
    exited: AtomicBool,
    /// Weckt `stop_server`, ohne den `proc`-Guard über ein `await` zu halten.
    exited_notify: Notify,
    events: broadcast::Sender<RuntimeEvent>,
    http: reqwest::Client,
}

impl Runtime {
    /// Neuer Zustand: nichts läuft, Log leer.
    pub fn new() -> Arc<Self> {
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let http = reqwest::Client::builder()
            .timeout(HEALTH_HTTP_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Arc::new(Self {
            state: Mutex::new(initial_state()),
            logs: Mutex::new(Vec::new()),
            proc: Mutex::new(None),
            exited: AtomicBool::new(false),
            exited_notify: Notify::new(),
            events,
            http,
        })
    }

    /// Abonniert `log`- und `state`-Ereignisse (entspricht `on()`).
    pub fn subscribe(&self) -> broadcast::Receiver<RuntimeEvent> {
        self.events.subscribe()
    }

    /// Aktueller Zustand inklusive der letzten [`STATE_LOG_TAIL`] Logzeilen.
    pub async fn get_state(&self) -> Value {
        let mut snapshot = self.state.lock().await.clone();
        let logs = self.log_tail(STATE_LOG_TAIL).await;
        snapshot.insert(
            "logs".to_string(),
            serde_json::to_value(&logs).unwrap_or_else(|_| Value::Array(Vec::new())),
        );
        Value::Object(snapshot)
    }

    /// Hängt eine Zeile an den Ring und meldet sie.
    pub async fn push_log(&self, line: &str, stream: &str) {
        let entry = LogEntry {
            t: now_ms(),
            stream: stream.to_string(),
            line: line.to_string(),
        };
        {
            let mut logs = self.logs.lock().await;
            logs.push(entry.clone());
            if logs.len() > MAX_LOGS {
                let excess = logs.len() - MAX_LOGS;
                logs.drain(0..excess);
            }
        }
        let _ = self.events.send(RuntimeEvent::Log(entry));
    }

    /// Merkt sich, dass ein Prozess läuft.
    async fn set_proc(&self, pid: u32) {
        *self.proc.lock().await = Some(ProcHandle { pid });
        self.exited.store(false, Ordering::SeqCst);
    }

    /// Räumt den Handle ab — aber nur, wenn er noch zu `pid` gehört.
    async fn clear_proc(&self, pid: u32) {
        let mut handle = self.proc.lock().await;
        if handle.is_some_and(|h| h.pid == pid) {
            *handle = None;
        }
    }

    async fn current_pid(&self) -> Option<u32> {
        self.proc.lock().await.map(|h| h.pid)
    }

    async fn is_running_process(&self) -> bool {
        self.proc.lock().await.is_some()
    }

    async fn state_flag(&self, key: &str) -> bool {
        self.state
            .lock()
            .await
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    async fn log_tail(&self, count: usize) -> Vec<LogEntry> {
        let logs = self.logs.lock().await;
        let start = logs.len().saturating_sub(count);
        logs[start..].to_vec()
    }

    /// Die letzten `count` Logzeilen als Text (für Fehlermeldungen).
    async fn log_tail_text(&self, count: usize) -> String {
        self.log_tail(count)
            .await
            .into_iter()
            .map(|entry| entry.line)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `setState(patch)` — mergen und melden.
    async fn set_state(&self, patch: Value) {
        let snapshot = {
            let mut state = self.state.lock().await;
            if let Value::Object(patch) = patch {
                for (key, value) in patch {
                    state.insert(key, value);
                }
            }
            state.clone()
        };
        let _ = self.events.send(RuntimeEvent::State(snapshot));
    }

    /// Ein einzelner Health-Poll; `0` heißt „keine Antwort“.
    async fn health_status(&self, port: u16) -> u16 {
        let url = format!("http://127.0.0.1:{port}/health");
        match self.http.get(&url).send().await {
            Ok(response) => response.status().as_u16(),
            Err(_) => 0,
        }
    }

    /// Wartet, bis `/health` mit 200 antwortet.
    ///
    /// Bricht sofort ab, wenn kein Prozess mehr läuft (`error.serverExited`).
    pub async fn wait_for_health(
        &self,
        port: u16,
        timeout: Duration,
        on_tick: Option<Box<dyn Fn(HealthTick) + Send + Sync>>,
    ) -> Result<bool, RuntimeError> {
        let started = Instant::now();
        let mut last_status = 0u16;
        while started.elapsed() < timeout {
            if !self.is_running_process().await {
                return Err(RuntimeError::coded("error.serverExited"));
            }
            let status = self.health_status(port).await;
            last_status = status;
            if status == 200 {
                return Ok(true);
            }
            if let Some(on_tick) = on_tick.as_ref() {
                on_tick(HealthTick {
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    status,
                });
            }
            tokio::time::sleep(HEALTH_POLL_INTERVAL).await;
        }
        let tail = self.log_tail_text(12).await;
        Err(RuntimeError::coded("error.modelLoadFailed")
            .with_param("status", last_status.to_string())
            .with_param("tail", tail))
    }

    /// Wartet, bis der laufende Prozess beendet ist.
    async fn wait_exited(&self) {
        loop {
            if self.exited.load(Ordering::SeqCst) {
                return;
            }
            self.exited_notify.notified().await;
        }
    }

    /// Startet llama-server bzw. den ONNX-Server und wartet auf `/health`.
    pub async fn start_server(
        self: &Arc<Self>,
        opts: StartOptions,
    ) -> Result<StartOutcome, RuntimeError> {
        if self.state_flag("running").await || self.state_flag("starting").await {
            return Err(RuntimeError::coded("error.modelAlreadyRunning"));
        }
        if !opts.server_path.exists() {
            return Err(RuntimeError::coded("error.backendMissing")
                .with_param("path", opts.server_path.display().to_string()));
        }
        if !opts.model_path.exists() {
            return Err(RuntimeError::coded("error.modelFileMissing")
                .with_param("path", opts.model_path.display().to_string()));
        }

        let api_key = opts
            .server_config
            .as_ref()
            .map(|config| config.api_key.trim().to_string())
            .unwrap_or_default();
        // Nie ohne Key starten: der Server wäre sonst für jeden lokalen Prozess
        // und jede Webseite offen, die 127.0.0.1 anfragt. Gilt für llama UND ONNX.
        if api_key.is_empty() {
            return Err(RuntimeError::coded("error.serverKeyRequired"));
        }

        let host = opts
            .host
            .clone()
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "127.0.0.1".to_string());

        // Fester Port (Server-Tab): nicht still ausweichen, sondern klar melden.
        let config_port = opts
            .server_config
            .as_ref()
            .map(|config| config.port)
            .filter(|port| *port != 0)
            .and_then(|port| u16::try_from(port).ok());
        let fixed_port = opts.port.or(config_port);
        if let Some(port) = fixed_port {
            assert_port_free(port, &host).await?;
        }
        let port = match fixed_port {
            Some(port) => port,
            None => free_port(DEFAULT_PORT, &host).await?,
        };

        let overrides = if opts.overrides.is_object() {
            opts.overrides.clone()
        } else {
            Value::Object(Map::new())
        };

        // `(opts.resolved && opts.resolved.ctx) || overrides.ctx || 8192`
        let ctx: i64 = match opts.resolved.as_ref() {
            Some(resolved) if resolved.ctx != 0 => resolved.ctx,
            _ => truthy_number(overrides.get("ctx").unwrap_or(&Value::Null))
                .map(|n| n.trunc() as i64)
                .unwrap_or(8192),
        };
        // `opts.resolved ? r.gpuLayers : (overrides.gpuLayers !== undefined ? … : 999)`
        let gpu_layers: Value = match opts.resolved.as_ref() {
            Some(resolved) => json!(resolved.gpu_layers),
            None => match overrides.get("gpuLayers") {
                Some(value) if !value.is_null() => value.clone(),
                _ => json!(999),
            },
        };
        let threads = overrides.get("threads").cloned().unwrap_or(Value::Null);

        let preset_id = opts
            .preset_id
            .clone()
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| "balanced".to_string());

        let built = build_args(BuildArgsInput {
            server_path: &opts.server_path,
            model_path: &opts.model_path,
            preset_id: &preset_id,
            overrides: &overrides,
            ctx: Some(ctx),
            gpu_layers,
            threads,
            port,
            host: Some(&host),
            resolved: opts.resolved.as_ref(),
            server_config: opts.server_config.as_ref(),
        });

        // ONNX-Modellordner (GenAI): statt llama-server den OGA-Chat-Server.
        let is_onnx =
            opts.model_path.is_dir() && opts.model_path.join("genai_config.json").exists();

        let mut executable = opts.server_path.clone();
        let mut args = built.args.clone();
        let mut child_env: Vec<(String, String)> = Vec::new();

        // LD_LIBRARY_PATH: Backend-Ordner vor den bestehenden Pfad.
        let existing_ld = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();
        let mut ld_parts: Vec<String> = Vec::new();
        if let Some(dir) = opts.server_path.parent() {
            let dir = dir.display().to_string();
            if !dir.is_empty() {
                ld_parts.push(dir);
            }
        }
        if !existing_ld.is_empty() {
            ld_parts.push(existing_ld.clone());
        }
        child_env.push(("LD_LIBRARY_PATH".to_string(), ld_parts.join(":")));

        if is_onnx {
            let python = opts
                .onnx_python
                .as_ref()
                .filter(|path| path.exists())
                .cloned();
            let script = opts.onnx_server_script.clone();
            let (Some(python), Some(script)) = (python, script) else {
                return Err(RuntimeError::coded("error.onnxBackendMissing"));
            };
            executable = python;
            // Key über Env statt argv — der app-eigene ONNX-Server liest MH_ONNX_API_KEY.
            child_env.push(("MH_ONNX_API_KEY".to_string(), api_key.clone()));
            let max_tokens = truthy_number(overrides.get("maxTokens").unwrap_or(&Value::Null))
                .or_else(|| {
                    let ctx = ctx as f64;
                    if ctx != 0.0 {
                        Some(ctx)
                    } else {
                        None
                    }
                })
                .unwrap_or(8192.0)
                .max(256.0);
            args = vec![
                script.display().to_string(),
                "--model-dir".to_string(),
                opts.model_path.display().to_string(),
                "--host".to_string(),
                host.clone(),
                "--port".to_string(),
                port.to_string(),
                // Gleiche Zugangsregeln wie beim llama-Server: Key-Pflicht (Env) und CORS.
                "--cors-origins".to_string(),
                if matches!(opts.server_config, Some(ref config) if !config.cors) {
                    "localhost".to_string()
                } else {
                    "*".to_string()
                },
                "--ep".to_string(),
                js_string(
                    overrides
                        .get("ep")
                        .unwrap_or(&Value::String("cpu".to_string())),
                ),
                "--max-tokens".to_string(),
                if max_tokens.fract() == 0.0 {
                    (max_tokens as i64).to_string()
                } else {
                    max_tokens.to_string()
                },
            ];
            child_env.retain(|(key, _)| key != "LD_LIBRARY_PATH");
            child_env.push(("LD_LIBRARY_PATH".to_string(), existing_ld.clone()));
        } else {
            // Nur der Kindprozess bekommt den Key; die Env der App bleibt sauber.
            child_env.push(("LLAMA_API_KEY".to_string(), api_key.clone()));
        }

        *self.logs.lock().await = Vec::new();

        // Merken, womit der Prozess wirklich läuft: Bindung, Port, Key, CORS und
        // parallele Slots stecken in argv/Env und ändern sich nicht im Betrieb.
        let effective_cors = if is_onnx {
            if matches!(opts.server_config, Some(ref config) if !config.cors) {
                "localhost".to_string()
            } else {
                "*".to_string()
            }
        } else {
            match opts.server_config.as_ref() {
                Some(config) => server_config::effective_cors_origins(config),
                None => "localhost".to_string(),
            }
        };
        let effective_parallel = opts
            .server_config
            .as_ref()
            .map(|config| config.parallel)
            .filter(|parallel| *parallel != 0);

        self.set_state(json!({
            "running": false,
            "starting": true,
            "pid": Value::Null,
            "port": port,
            "host": host,
            "corsOrigins": effective_cors,
            "parallel": effective_parallel,
            "apiKey": api_key,
            "lan": host != "127.0.0.1",
            "model": opts.model_path.display().to_string(),
            "preset": preset_id,
            "startedAt": Value::Null,
            // ONNX-Server kann keine Bilder; llama.cpp nur mit mmproj-Projektor.
            "vision": if is_onnx { false } else { built.vision },
            "error": Value::Null,
        }))
        .await;

        let program = executable
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| executable.display().to_string());
        self.push_log(&format!("Starte: {} {}", program, args.join(" ")), "info")
            .await;

        let mut command = Command::new(&executable);
        command
            .args(&args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if let Some(dir) = executable.parent() {
            if !dir.as_os_str().is_empty() {
                command.current_dir(dir);
            }
        }
        for (key, value) in &child_env {
            command.env(key, value);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.as_std_mut().creation_flags(0x0800_0000);
        }

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                self.push_log(&format!("Prozessfehler: {error}"), "err")
                    .await;
                self.set_state(json!({
                    "starting": false,
                    "running": false,
                    "error": error.to_string(),
                }))
                .await;
                *self.proc.lock().await = None;
                return Err(RuntimeError::message(error.to_string()));
            }
        };

        let Some(pid) = child.id() else {
            let message = "Prozess ohne pid".to_string();
            self.push_log(&format!("Prozessfehler: {message}"), "err")
                .await;
            self.set_state(json!({
                "starting": false,
                "running": false,
                "error": message,
            }))
            .await;
            return Err(RuntimeError::message(message));
        };

        for (stream, pipe) in [
            ("out", child.stdout.take().map(Pipe::Out)),
            ("err", child.stderr.take().map(Pipe::Err)),
        ] {
            if let Some(pipe) = pipe {
                self.spawn_pump(stream, pipe).await;
            }
        }
        self.spawn_exit_watch(pid, child).await;

        self.set_proc(pid).await;
        self.set_state(json!({ "pid": pid })).await;

        let ticker = {
            let runtime = Arc::clone(self);
            move |tick: HealthTick| {
                if tick.elapsed_ms % 5000 < 800 {
                    let runtime = Arc::clone(&runtime);
                    tokio::spawn(async move {
                        runtime
                            .push_log(
                                &format!(
                                    "Warte auf Modell-Ladevorgang … {}s (HTTP {})",
                                    tick.elapsed_ms / 1000,
                                    tick.status
                                ),
                                "info",
                            )
                            .await;
                    });
                }
            }
        };

        if let Err(error) = self
            .wait_for_health(port, START_HEALTH_TIMEOUT, Some(Box::new(ticker)))
            .await
        {
            self.stop_server().await;
            self.set_state(json!({ "error": error.message })).await;
            return Err(error);
        }

        self.set_state(json!({
            "running": true,
            "starting": false,
            "startedAt": now_ms(),
            "preset": preset_id,
            "sampling": serde_json::to_value(&built.sampling).unwrap_or(Value::Null),
        }))
        .await;
        self.push_log("Modell geladen — Chat ist bereit.", "info")
            .await;

        let lan = host != "127.0.0.1";
        Ok(StartOutcome {
            port,
            pid: Some(pid),
            model: opts.model_path.display().to_string(),
            preset: preset_id,
            host,
            api_key,
            lan,
            vision: if is_onnx { false } else { built.vision },
        })
    }

    /// Startet den Reader für einen Pipe.
    async fn spawn_pump(self: &Arc<Self>, stream: &'static str, pipe: Pipe) {
        let runtime = Arc::clone(self);
        tokio::spawn(async move {
            match pipe {
                Pipe::Out(reader) => runtime.pump(stream, reader).await,
                Pipe::Err(reader) => runtime.pump(stream, reader).await,
            }
        });
    }

    /// Liest einen Pipe zeilenweise in den Log-Ring.
    async fn pump<R: AsyncRead + Unpin>(&self, stream: &str, reader: R) {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if !line.trim().is_empty() {
                self.push_log(line.trim_end(), stream).await;
            }
        }
    }

    /// Beobachtet das Prozessende (Log, State, `exited`-Flag).
    async fn spawn_exit_watch(self: &Arc<Self>, pid: u32, mut child: Child) {
        let runtime = Arc::clone(self);
        tokio::spawn(async move {
            let status = child.wait().await;
            runtime.on_exit(pid, status).await;
        });
    }

    async fn on_exit(&self, pid: u32, status: std::io::Result<std::process::ExitStatus>) {
        let (code, signal) = match status.as_ref() {
            Ok(status) => describe_exit(status),
            Err(_) => (None, None),
        };
        let code_text = match code {
            Some(code) => code.to_string(),
            None => "null".to_string(),
        };
        let mut line = format!("Prozess beendet (Code {code_text}");
        if let Some(signal) = signal.as_ref() {
            line.push_str(&format!(", Signal {signal}"));
        }
        line.push(')');
        self.push_log(&line, "info").await;

        let error = match code {
            Some(code) if code != 0 => Some(format!("Server beendet mit Code {code}")),
            _ => None,
        };
        self.clear_proc(pid).await;
        self.set_state(json!({
            "running": false,
            "starting": false,
            "pid": Value::Null,
            "vision": false,
            "error": error,
        }))
        .await;
        self.exited.store(true, Ordering::SeqCst);
        self.exited_notify.notify_one();
    }

    /// Stoppt den Server: SIGTERM, 8 s Frist, dann hart.
    pub async fn stop_server(&self) -> StopOutcome {
        let Some(pid) = self.current_pid().await else {
            self.set_state(json!({
                "running": false,
                "starting": false,
                "pid": Value::Null,
                "vision": false,
            }))
            .await;
            return StopOutcome {
                stopped: true,
                already_stopped: true,
                how: None,
            };
        };

        self.push_log("Stoppe Server …", "info").await;
        self.exited.store(false, Ordering::SeqCst);
        signal_process(pid, false);

        let how = match tokio::time::timeout(STOP_GRACE, self.wait_exited()).await {
            Ok(()) => StopHow::Sigterm,
            Err(_) => {
                signal_process(pid, true);
                let _ = tokio::time::timeout(STOP_KILL_WAIT, self.wait_exited()).await;
                StopHow::Kill
            }
        };

        self.clear_proc(pid).await;
        self.set_state(json!({
            "running": false,
            "starting": false,
            "pid": Value::Null,
            "vision": false,
        }))
        .await;

        StopOutcome {
            stopped: true,
            already_stopped: false,
            how: Some(how),
        }
    }
}

/// Welcher der beiden Pipes gelesen wird (`out`/`err`).
enum Pipe {
    Out(tokio::process::ChildStdout),
    Err(tokio::process::ChildStderr),
}

/// Anfangszustand — dieselben Felder wie im Original, alle „nichts läuft“.
fn initial_state() -> Map<String, Value> {
    let mut state = Map::new();
    state.insert("running".to_string(), Value::Bool(false));
    state.insert("starting".to_string(), Value::Bool(false));
    state.insert("pid".to_string(), Value::Null);
    state.insert("port".to_string(), Value::Null);
    state.insert("host".to_string(), Value::Null);
    state.insert("corsOrigins".to_string(), Value::String(String::new()));
    state.insert("parallel".to_string(), Value::Null);
    state.insert("apiKey".to_string(), Value::String(String::new()));
    state.insert("lan".to_string(), Value::Bool(false));
    state.insert("model".to_string(), Value::Null);
    state.insert("preset".to_string(), Value::Null);
    state.insert("startedAt".to_string(), Value::Null);
    // Bilder (Vision) kann der Server nur anbieten, wenn neben dem Modell ein
    // mmproj-Projektor liegt — das UI sperrt den Bild-Anhang sonst.
    state.insert("vision".to_string(), Value::Bool(false));
    state.insert("error".to_string(), Value::Null);
    state
}

/* --------------------------- Orphan-Cleanup ---------------------------- */

/// Beendet liegengebliebene `llama-server`-Prozesse aus `backends_dir`.
///
/// Best effort wie im Original: Fehler beim Auflisten oder Killen werden
/// verschluckt, zurück kommen die tatsächlich signalisierten PIDs.
pub async fn cleanup_orphans(backends_dir: &Path) -> Vec<u32> {
    let mut killed: Vec<u32> = Vec::new();
    let dir = backends_dir.to_string_lossy().to_string();

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let output = tokio::time::timeout(
            Duration::from_secs(10),
            Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-Command",
                    "Get-CimInstance Win32_Process -Filter \"Name='llama-server.exe'\" | Select-Object ProcessId,ExecutablePath | ConvertTo-Json -Compress",
                ])
                .creation_flags(0x0800_0000)
                .output(),
        )
        .await;
        let Ok(Ok(output)) = output else {
            return killed;
        };
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if text.is_empty() {
            return killed;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
            return killed;
        };
        let entries = match parsed {
            Value::Array(items) => items,
            other => vec![other],
        };
        let dir_lower = dir.to_lowercase();
        for entry in entries {
            let Some(pid) = entry.get("ProcessId").and_then(Value::as_u64) else {
                continue;
            };
            let path = entry
                .get("ExecutablePath")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_lowercase();
            if !path.is_empty() && path.starts_with(&dir_lower) {
                signal_process(pid as u32, true);
                killed.push(pid as u32);
            }
        }
    }

    #[cfg(not(windows))]
    {
        let output = tokio::time::timeout(
            Duration::from_secs(8),
            Command::new("ps").args(["-eo", "pid=,args="]).output(),
        )
        .await;
        let Ok(Ok(output)) = output else {
            return killed;
        };
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        let self_pid = std::process::id();
        for line in text.lines() {
            let trimmed = line.trim();
            let Some((pid_text, command)) = trimmed.split_once(char::is_whitespace) else {
                continue;
            };
            let Ok(pid) = pid_text.parse::<u32>() else {
                continue;
            };
            let command = command.trim_start();
            if !command.contains("llama-server") || !command.contains(&dir) || pid == self_pid {
                continue;
            }
            signal_process(pid, true);
            killed.push(pid);
        }
    }

    killed
}

/* -------------------------------- Tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(model: &'a Path, overrides: &'a Value) -> BuildArgsInput<'a> {
        BuildArgsInput {
            server_path: Path::new("/opt/mh/backends/llama-server"),
            model_path: model,
            preset_id: "balanced",
            overrides,
            ctx: None,
            gpu_layers: Value::Null,
            threads: Value::Null,
            port: 9931,
            host: None,
            resolved: None,
            server_config: None,
        }
    }

    #[test]
    fn build_args_keeps_the_original_flag_order() {
        let overrides = Value::Object(Map::new());
        let out = build_args(input(Path::new("/models/qwen.gguf"), &overrides));
        let head: Vec<&str> = out.args.iter().take(19).map(String::as_str).collect();
        assert_eq!(
            head,
            vec![
                "--model",
                "/models/qwen.gguf",
                "--alias",
                "ModelHarbor",
                "--host",
                "127.0.0.1",
                "--port",
                "9931",
                "--ctx-size",
                "8192",
                "--n-gpu-layers",
                "999",
                "--fit",
                "on",
                "--jinja",
                "--no-perf",
                "--no-webui",
                "--cors-origins",
                "localhost",
            ]
        );
        // `serverConfig = null` ⇒ kein --parallel.
        assert!(!out.args.iter().any(|arg| arg == "--parallel"));
        // Kein mmproj neben dem Modell ⇒ keine Vision.
        assert!(!out.vision);
        assert!(!out.args.iter().any(|arg| arg == "--mmproj"));
    }

    #[test]
    fn build_args_takes_alias_cors_and_parallel_from_overrides_and_config() {
        let overrides = json!({ "alias": "Local", "ctx": 4096, "threads": 3 });
        let config = ServerConfig {
            cors_origins: "http://a.local".to_string(),
            parallel: 2,
            ..Default::default()
        };
        let out = build_args(BuildArgsInput {
            server_config: Some(&config),
            ..input(Path::new("/models/qwen.gguf"), &overrides)
        });
        assert_eq!(out.args[3], "Local");
        assert!(out.args.windows(2).any(|w| w == ["--ctx-size", "4096"]));
        assert!(out
            .args
            .windows(2)
            .any(|w| w == ["--cors-origins", "http://a.local"]));
        assert!(out.args.windows(2).any(|w| w == ["--parallel", "2"]));
        assert!(out.args.windows(2).any(|w| w == ["--threads", "3"]));
    }

    #[test]
    fn build_args_merges_sampling_overrides_over_the_preset() {
        let overrides = json!({ "sampling": { "temp": 0.1, "topK": 7 } });
        let out = build_args(input(Path::new("/models/qwen.gguf"), &overrides));
        let preset = presets::get_preset("balanced");
        assert_eq!(out.sampling.temp, Some(0.1));
        assert_eq!(out.sampling.top_k, Some(7));
        // Nicht überschriebene Felder bleiben beim Preset.
        assert_eq!(out.sampling.top_p, preset.sampling.top_p);
        // Und die Sampling-Args stehen hinter den Kern-Flags.
        assert!(out.args.len() > 19);
    }

    #[test]
    fn initial_state_matches_the_original_field_set() {
        let state = initial_state();
        let mut keys: Vec<&str> = state.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "apiKey",
                "corsOrigins",
                "error",
                "host",
                "lan",
                "model",
                "parallel",
                "pid",
                "port",
                "preset",
                "running",
                "startedAt",
                "starting",
                "vision",
            ]
        );
        assert_eq!(state.get("apiKey"), Some(&Value::String(String::new())));
        assert_eq!(state.get("parallel"), Some(&Value::Null));
    }

    #[tokio::test]
    async fn push_log_keeps_only_the_last_max_logs_entries() {
        let runtime = Runtime::new();
        for index in 0..(MAX_LOGS + 25) {
            runtime.push_log(&format!("line {index}"), "out").await;
        }
        let state = runtime.get_state().await;
        let logs = state
            .get("logs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(logs.len(), STATE_LOG_TAIL);
        let newest = format!("line {}", MAX_LOGS + 24);
        assert_eq!(
            logs.last()
                .and_then(|entry| entry.get("line"))
                .and_then(Value::as_str),
            Some(newest.as_str())
        );
        let all = runtime.log_tail(MAX_LOGS).await;
        assert_eq!(all.len(), MAX_LOGS);
        assert_eq!(
            all.first().map(|entry| entry.line.as_str()),
            Some("line 25")
        );
    }

    #[tokio::test]
    async fn stop_without_process_reports_already_stopped() {
        let runtime = Runtime::new();
        let outcome = runtime.stop_server().await;
        assert!(outcome.stopped);
        assert!(outcome.already_stopped);
        assert_eq!(outcome.how, None);
    }

    #[tokio::test]
    async fn start_requires_an_api_key() {
        let runtime = Runtime::new();
        let dir = std::env::temp_dir();
        let opts = StartOptions {
            server_path: dir.clone(),
            model_path: dir.clone(),
            ..Default::default()
        };
        let error = runtime.start_server(opts).await.expect_err("key missing");
        assert_eq!(error.code(), "error.serverKeyRequired");
    }

    #[tokio::test]
    async fn start_reports_a_missing_backend() {
        let runtime = Runtime::new();
        let opts = StartOptions {
            server_path: PathBuf::from("/nonexistent/llama-server"),
            model_path: PathBuf::from("/nonexistent/model.gguf"),
            server_config: Some(ServerConfig {
                api_key: "sk-test".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let error = runtime
            .start_server(opts)
            .await
            .expect_err("backend missing");
        assert_eq!(error.code(), "error.backendMissing");
        assert_eq!(
            error.params,
            vec![("path".to_string(), "/nonexistent/llama-server".to_string())]
        );
    }

    #[tokio::test]
    async fn wait_for_health_gives_up_when_no_process_runs() {
        let runtime = Runtime::new();
        let error = runtime
            .wait_for_health(9931, Duration::from_millis(50), None)
            .await
            .expect_err("no process");
        assert_eq!(error.code(), "error.serverExited");
    }

    #[tokio::test]
    async fn free_port_skips_a_port_that_is_already_bound() {
        let first = free_port(20000, "127.0.0.1").await.expect("free port");
        let listener = std::net::TcpListener::bind(("127.0.0.1", first)).expect("bind");
        let next = free_port(first, "127.0.0.1").await.expect("next port");
        assert!(next > first);
        let error = assert_port_free(first, "127.0.0.1")
            .await
            .expect_err("port is taken");
        assert_eq!(error.code(), "error.portInUse");
        assert_eq!(error.params, vec![("port".to_string(), first.to_string())]);
        drop(listener);
    }
}
