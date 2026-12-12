//! Server channels — port of the `server:*` handlers of `electron/main.js`.
//!
//! Covered here: `serverInfo()` (47), `serverFlags()` (57),
//! `isOnnxModelDir()` (284), `server:start` (485–534), `server:stop|state|logs`
//! (536–538) and `server:config|setConfig|generateKey` (542–550).
//!
//! `server:start` is the orchestration of the app, so its steps are spelled out
//! in the same order as the JS original and live in one place: [`prepare_start`]
//! is the pure part (path guard, ONNX detection, backend precedence, settings
//! resolve), [`server_start`] adds loading the installed backends, the process
//! start and the persisted `lastPreset`/`lastModelId`.
//!
//! **Not ported, on purpose** — everything that needs the Electron/process layer:
//!
//! * `server.startServer(…)` / `server.stopServer()` / `server.getState()` are
//!   process work; they sit behind [`ServerLauncher`] and the caller's
//!   [`crate::runtime::Runtime`]. That seam also keeps the orchestration testable
//!   without a real backend binary.
//! * `send('server:log'|'server:state', …)` — event delivery. The runtime emits
//!   [`crate::runtime::RuntimeEvent`]s; pushing them into a window is the shell's job.
//! * `app.getVersion()`, `process.platform`, `app.getPath('userData')` arrive via
//!   [`crate::ipc::session::Session`]; the ONNX helper script
//!   (`__dirname/onnx-server.py`) is a shell path parameter of [`server_start`].
//!
//! Two JS details that look simplifiable but must not be:
//!
//! * `'auto'` is a real value in `settings.backendPreference` and in a model's
//!   `backend` override, and it means "no choice" — it never reaches
//!   [`crate::model_backend::pick`] as a primary.
//! * `opts.ctx`/`opts.gpuLayers` from the renderer are the *global* base, not
//!   call overrides; treating them as overrides would beat every per-model
//!   setting (`server:start` says so explicitly).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use serde_json::{json, Map, Value};

use crate::backends::{self, InstalledBackend};
use crate::model_backend::{self, PickOptions};
use crate::model_settings::{self, Resolved};
use crate::paths;
use crate::runtime::{Runtime, RuntimeError, StartOptions, StartOutcome};
use crate::server_config::{self, ServerConfig};

use super::session::{self, Session};
use super::ErrorEnvelope;

/// State key the runtime keeps its log ring under (`server.getState().logs`).
const LOG_KEY: &str = "logs";

/* --------------------------- API-Server --------------------------- */

/// `serverInfo()`: effective configuration plus everything an agent needs to
/// connect. `runtime_state` is [`Runtime::get_state`] — the addresses follow the
/// running process, not the stored config.
#[must_use]
pub fn server_info(state: &Session, runtime_state: &Value) -> Value {
    let cfg = server_flags(state);
    let ips = server_config::lan_addresses();
    let info = server_config::runtime_info(&cfg, runtime_state, &ips);
    json!({ "config": cfg, "info": info })
}

/// `serverFlags()`: the resolved access settings — host/port/key/CORS/slots.
///
/// The host is derived from `lan` (see [`server_config::bind_host`]) and is not
/// part of [`ServerConfig`]; [`StartPlan::start_options`] passes it separately.
#[must_use]
pub fn server_flags(state: &Session) -> ServerConfig {
    let stored = state.settings.get("server").cloned().unwrap_or(Value::Null);
    server_config::resolve(&stored)
}

/// `server:setConfig` — normalise the patch, persist it, answer with the new
/// view. A partial patch (only `cors`) keeps port, key and slots.
pub fn server_set_config(
    state: &mut Session,
    patch: &Value,
    runtime_state: &Value,
) -> Result<Value, ErrorEnvelope> {
    let clean = server_config::normalize(patch);
    session::save_settings(state, &json!({ "server": clean }))?;
    Ok(server_info(state, runtime_state))
}

/// `server:generateKey` — a fresh key for the agent configuration.
#[must_use]
pub fn server_generate_key() -> Value {
    json!({ "key": server_config::generate_key() })
}

/// `server:stop`.
pub async fn server_stop(runtime: &Runtime) -> Value {
    serde_json::to_value(runtime.stop_server().await).unwrap_or(Value::Null)
}

/// `server:state`.
pub async fn server_state(runtime: &Runtime) -> Value {
    runtime.get_state().await
}

/// `server:logs` — `server.getState().logs`, i.e. the tail without the rest of
/// the state.
pub async fn server_logs(runtime: &Runtime) -> Value {
    let state = runtime.get_state().await;
    state.get(LOG_KEY).cloned().unwrap_or_else(|| json!([]))
}

/* ---------------------------- ONNX-Erkennung ---------------------------- */

/// `isOnnxModelDir(dir)`: ONNX/OGA model folders carry a `genai_config.json`
/// (same check as `server.js`). Missing paths and permission errors are `false`,
/// exactly like the JS `try/catch`.
#[must_use]
pub fn is_onnx_model_dir(dir: &Path) -> bool {
    dir.is_dir() && dir.join("genai_config.json").exists()
}

/// `modelRoots()`: main model folder plus the extra folders, empty entries
/// dropped (`filter(Boolean)`).
#[must_use]
pub fn model_roots(state: &Session) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(dir) = state
        .settings
        .get("modelsDir")
        .and_then(Value::as_str)
        .filter(|dir| !dir.is_empty())
    {
        roots.push(PathBuf::from(dir));
    }
    if let Some(list) = state
        .settings
        .get("extraModelDirs")
        .and_then(Value::as_array)
    {
        for entry in list {
            if let Some(dir) = entry.as_str().filter(|dir| !dir.is_empty()) {
                roots.push(PathBuf::from(dir));
            }
        }
    }
    roots
}

/* ------------------------------ server:start ----------------------------- */

/// The `opts` object of `server:start`, as the renderer sends it.
///
/// `model_path` is the untrusted path from the renderer; it is checked against
/// the model roots before anything else happens. `ctx`/`gpu_layers` are the
/// *global* base of the settings resolve (see the module docs), `overrides` are
/// the call overrides that beat per-model values.
#[derive(Debug, Clone, Default)]
pub struct StartRequest {
    pub model_path: Option<String>,
    pub model_id: Option<String>,
    pub is_onnx: bool,
    pub backend_id: Option<String>,
    pub preset: Option<String>,
    pub ctx: Option<Value>,
    pub gpu_layers: Option<Value>,
    pub overrides: Value,
}

/// Everything `server:start` decided before the process is spawned.
#[derive(Debug, Clone)]
pub struct StartPlan {
    /// Guarded model path (inside one of the model roots).
    pub model_path: PathBuf,
    /// `opts.modelId` — what gets persisted as `lastModelId`.
    pub model_id: Option<String>,
    /// Key of the per-model override store (`ms.modelKey(modelId || modelPath)`).
    pub settings_key: String,
    pub backend_id: String,
    pub server_path: PathBuf,
    /// ONNX/OGA folder or `opts.isOnnx` — decides the backend family.
    pub onnx: bool,
    pub preset: String,
    pub resolved: Resolved,
    pub server_config: ServerConfig,
    pub overrides: Value,
}

impl StartPlan {
    /// The `server.startServer({…})` argument object.
    #[must_use]
    pub fn start_options(&self, onnx_server_script: Option<PathBuf>) -> StartOptions {
        let onnx = self.backend_id == model_backend::ONNX_ID;
        StartOptions {
            server_path: self.server_path.clone(),
            model_path: self.model_path.clone(),
            preset_id: Some(self.preset.clone()),
            overrides: self.overrides.clone(),
            server_config: Some(self.server_config.clone()),
            host: Some(server_config::bind_host(&self.server_config).to_string()),
            // The fixed port travels inside `server_config` (the JS `flags.port`
            // did the same); `StartOptions::port` would only duplicate it.
            port: None,
            resolved: Some(self.resolved.clone()),
            onnx_python: onnx.then(|| self.server_path.clone()),
            onnx_server_script,
        }
    }
}

/// The pure half of `server:start`: path guard → ONNX detection → backend
/// precedence → settings resolve.
///
/// `installed` comes from [`backends::list_installed`]; the order of the checks
/// is exactly the JS one, because each step feeds the next (an ONNX folder must
/// not fall back to a llama.cpp backend, a PrismML model must not fall back to
/// the regular fork — both live inside [`model_backend::pick`]).
pub fn prepare_start(
    state: &Session,
    installed: &[InstalledBackend],
    request: &StartRequest,
) -> Result<StartPlan, ErrorEnvelope> {
    // The renderer supplies the model path, so it has to come from one of the
    // configured model folders (main or extra).
    let model_path = paths::within_any_root(model_roots(state), request.model_path.as_deref())
        .map_err(|_| ErrorEnvelope::i18n(lang(state), "error.modelPathOutside", &[]))?;

    // ONNX folders need the ONNX backend, GGUF models must never get it —
    // `model_backend::pick` decides, so the UI badges say the same.
    let onnx = request.is_onnx || is_onnx_model_dir(&model_path);

    let model_id = request
        .model_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let settings_key = model_settings::model_key(&match &model_id {
        Some(id) => json!(id),
        None => json!(model_path.to_string_lossy()),
    });

    // Precedence: explicit call choice → per-model override → stored preference
    // (server tab) → hardware recommendation. 'auto' never counts as a choice.
    let model_backend = state
        .model_settings
        .get(&settings_key)
        .and_then(|entry| entry.backend.clone());
    let pref = request
        .backend_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .or_else(|| model_backend.filter(|id| id != "auto"))
        .or_else(|| {
            state
                .settings
                .get("backendPreference")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty() && *id != "auto")
                .map(str::to_string)
        });
    let primary: Option<&str> = pref.as_deref().or_else(|| {
        state
            .hw_cache
            .as_ref()
            .map(|(hardware, _)| hardware.recommendation.primary)
    });

    let model_path_text = model_path.to_string_lossy().to_string();
    let picked = model_backend::pick(
        installed,
        PickOptions {
            primary,
            is_onnx: onnx,
            model_path: Some(&model_path_text),
        },
    );
    let Some(backend) = picked else {
        let key = if onnx {
            "error.onnxBackendMissing"
        } else {
            "error.noBackend"
        };
        return Err(ErrorEnvelope::i18n(lang(state), key, &[]));
    };

    // ctx/gpuLayers of the call are the GLOBAL base; per-model values beat them,
    // explicit call overrides beat both.
    let global_ctx = request
        .ctx
        .as_ref()
        .filter(|value| truthy(value))
        .cloned()
        .or_else(|| state.settings.get("ctx").cloned())
        .unwrap_or_else(|| json!(8192));
    let global_gpu = match request.gpu_layers.as_ref() {
        Some(value) if !value.is_null() => value.clone(),
        _ => state
            .settings
            .get("gpuLayers")
            .cloned()
            .unwrap_or_else(|| json!(999)),
    };
    let model_overrides = state
        .model_settings
        .get(&settings_key)
        .cloned()
        .unwrap_or_default();
    let resolved = model_settings::resolve(
        &json!({ "ctx": global_ctx, "gpuLayers": global_gpu }),
        &json!(model_overrides),
        &request.overrides,
    );

    let preset = request
        .preset
        .as_deref()
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .or_else(|| {
            state
                .settings
                .get("lastPreset")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "balanced".to_string());

    Ok(StartPlan {
        model_path,
        model_id,
        settings_key,
        backend_id: backend.id.clone(),
        server_path: PathBuf::from(&backend.server_path),
        onnx,
        preset,
        resolved,
        server_config: server_flags(state),
        overrides: request.overrides.clone(),
    })
}

/// Starts a server process — the seam that keeps the orchestration testable.
///
/// The real implementation is `Arc<Runtime>`; tests use a recorder that returns
/// a canned [`StartOutcome`].
pub trait ServerLauncher {
    /// Spawn the backend described by `opts` and wait for `/health`.
    fn start(&self, opts: StartOptions) -> StartFuture<'_>;
}

/// Future type of [`ServerLauncher::start`].
pub type StartFuture<'a> =
    Pin<Box<dyn Future<Output = Result<StartOutcome, RuntimeError>> + Send + 'a>>;

impl ServerLauncher for std::sync::Arc<Runtime> {
    fn start(&self, opts: StartOptions) -> StartFuture<'_> {
        // `Runtime::start_server` takes `self: &Arc<Self>` — the shell owns the
        // runtime as an `Arc`, so the impl lives on `Arc<Runtime>`.
        let runtime = std::sync::Arc::clone(self);
        Box::pin(async move { runtime.start_server(opts).await })
    }
}

/// `server:start`: the whole orchestration.
///
/// Order, exactly like the JS handler: installed backends → path guard → ONNX
/// detection → backend precedence → missing-backend error → settings resolve →
/// start via `launcher` → persist `lastPreset`/`lastModelId` → answer with the
/// backend id and the resolved settings.
pub async fn server_start<L>(
    state: &mut Session,
    request: &StartRequest,
    onnx_server_script: Option<PathBuf>,
    launcher: &L,
) -> Result<Value, ErrorEnvelope>
where
    L: ServerLauncher + ?Sized,
{
    let installed = installed_backends(state)?;
    let plan = prepare_start(state, &installed, request)?;
    let outcome = launcher
        .start(plan.start_options(onnx_server_script))
        .await
        .map_err(|err| runtime_error(lang(state), err))?;

    // `saveSettings({ lastPreset: result.preset, lastModelId: opts.modelId || null })`
    session::save_settings(
        state,
        &json!({
            "lastPreset": outcome.preset,
            "lastModelId": match &plan.model_id {
                Some(id) => json!(id),
                None => Value::Null,
            },
        }),
    )?;

    let mut out = match serde_json::to_value(&outcome) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    out.insert(
        "backend".to_string(),
        Value::String(plan.backend_id.clone()),
    );
    out.insert(
        "settings".to_string(),
        session::resolved_value(&plan.resolved),
    );
    Ok(Value::Object(out))
}

/// `backends.listInstalled(settings.backendsDir)`.
pub fn installed_backends(state: &Session) -> Result<Vec<InstalledBackend>, ErrorEnvelope> {
    let dir = state
        .settings
        .get("backendsDir")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // A missing folder means "nothing installed" and comes back as an empty list;
    // only an unreadable root is an error.
    backends::list_installed(dir)
        .map_err(|err| ErrorEnvelope::new("error.backendList", err.to_string()))
}

/* -------------------------------- Helfer -------------------------------- */

/// Language of the session, like `i18n.setLang(settings.language)` did.
fn lang(state: &Session) -> &str {
    state
        .settings
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or(crate::i18n::DEFAULT_LANG)
}

/// `!!value` — only a truthy `ctx` of the call replaces the global setting.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// [`RuntimeError`] → [`ErrorEnvelope`]: an i18n key stays a key, a plain-text
/// process error keeps its message (as the JS `Error` did).
fn runtime_error(lang: &str, err: RuntimeError) -> ErrorEnvelope {
    if err.code.is_empty() {
        return ErrorEnvelope::new("error.serverStart", err.message);
    }
    let pairs: Vec<(&str, &str)> = err
        .params
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let message = crate::i18n::t(lang, err.code, &pairs, None);
    let params = if err.params.is_empty() {
        None
    } else {
        let mut map = Map::new();
        for (key, value) in &err.params {
            map.insert(key.clone(), Value::String(value.clone()));
        }
        Some(Value::Object(map))
    };
    ErrorEnvelope {
        code: err.code.to_string(),
        message,
        params,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::{scan_hardware_on_this_host, BackendRecommendation};
    use std::fs;
    use std::sync::Mutex;
    use std::time::Instant;

    fn tmp_dir(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mh-ipc-server-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Session on a temp data dir with a usable server key and both folders.
    fn fresh(name: &str) -> (PathBuf, Session) {
        let dir = tmp_dir(name);
        fs::create_dir_all(dir.join("models")).unwrap();
        fs::create_dir_all(dir.join("backends")).unwrap();
        let state = session::load_settings(&dir, &session::server_defaults());
        (dir, state)
    }

    /// Installs a fake backend: manifest plus an existing `serverPath`.
    fn install_backend(backends_dir: &Path, id: &str) -> InstalledBackend {
        let root = backends_dir.join(id);
        fs::create_dir_all(&root).unwrap();
        let server = root.join(if id == model_backend::ONNX_ID {
            "python"
        } else {
            "llama-server"
        });
        fs::write(&server, b"#!/bin/sh\nexit 0\n").unwrap();
        let entry = InstalledBackend {
            id: id.to_string(),
            label: format!("{id} (Test)"),
            release: String::new(),
            release_url: String::new(),
            installed_at: String::new(),
            dir: root.to_string_lossy().to_string(),
            server_path: server.to_string_lossy().to_string(),
            assets: Vec::new(),
            experimental: false,
            npu: false,
            onnx: id == model_backend::ONNX_ID,
        };
        fs::write(
            root.join(backends::MANIFEST_FILE),
            serde_json::to_string(&entry).unwrap(),
        )
        .unwrap();
        entry
    }

    fn gguf(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, b"GGUF").unwrap();
        path
    }

    fn onnx_dir(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("genai_config.json"), b"{}").unwrap();
        path
    }

    fn request(model: &Path) -> StartRequest {
        StartRequest {
            model_path: Some(model.to_string_lossy().to_string()),
            ..StartRequest::default()
        }
    }

    /// Cached hardware scan whose recommendation is `linux-cpu`, so the fourth
    /// precedence step is deterministic.
    fn with_recommendation(mut state: Session, primary: &'static str) -> Session {
        let mut hardware = scan_hardware_on_this_host();
        hardware.recommendation = BackendRecommendation {
            primary,
            candidates: Vec::new(),
        };
        state.hw_cache = Some((hardware, Instant::now()));
        state
    }

    /// Records what the orchestration handed to the process layer.
    struct Recorder {
        seen: Mutex<Vec<StartOptions>>,
        outcome: StartOutcome,
    }

    impl Recorder {
        fn new() -> Self {
            Self {
                seen: Mutex::new(Vec::new()),
                outcome: StartOutcome {
                    port: 1234,
                    pid: Some(4711),
                    model: "test.gguf".to_string(),
                    preset: "balanced".to_string(),
                    host: "127.0.0.1".to_string(),
                    api_key: "mh-test".to_string(),
                    lan: false,
                    vision: false,
                },
            }
        }

        fn taken(&self) -> StartOptions {
            self.seen
                .lock()
                .unwrap()
                .first()
                .cloned()
                .expect("kein Start aufgerufen")
        }
    }

    impl ServerLauncher for Recorder {
        fn start(&self, opts: StartOptions) -> StartFuture<'_> {
            self.seen.lock().unwrap().push(opts);
            let outcome = self.outcome.clone();
            Box::pin(async move { Ok(outcome) })
        }
    }

    /* --------------------------- Pfad-Guard --------------------------- */

    #[test]
    fn modellpfad_ausserhalb_der_roots_wird_abgelehnt() {
        let (_dir, state) = fresh("outside");
        let stranger = gguf(&tmp_dir("elsewhere"), "fremd.gguf");
        let err = prepare_start(&state, &[], &request(&stranger)).unwrap_err();
        assert_eq!(err.code, "error.modelPathOutside");
        assert_eq!(
            err.message,
            crate::i18n::t_plain("de", "error.modelPathOutside")
        );
    }

    #[test]
    fn guard_laeuft_vor_der_backend_wahl() {
        let (dir, state) = fresh("guard-first");
        let stranger = gguf(&tmp_dir("guard-backends"), "fremd.gguf");
        let entry = install_backend(&dir.join("backends"), "linux-vulkan");
        let err = prepare_start(&state, &[entry], &request(&stranger)).unwrap_err();
        assert_eq!(
            err.code, "error.modelPathOutside",
            "installiertes Backend darf den Pfad-Guard nicht überspringen"
        );
    }

    #[test]
    fn zusatzordner_ist_erlaubt_und_wird_aufgeloest() {
        let (dir, mut state) = fresh("extra-root");
        let extra = dir.join("extra-models");
        fs::create_dir_all(&extra).unwrap();
        session::save_settings(
            &mut state,
            &json!({ "extraModelDirs": [extra.to_string_lossy()] }),
        )
        .unwrap();
        let model = gguf(&extra, "qwen.gguf");
        let entry = install_backend(&dir.join("backends"), "linux-vulkan");
        let plan = prepare_start(&state, &[entry], &request(&model)).unwrap();
        assert_eq!(plan.model_path, paths::resolve(&model).unwrap());
        assert_eq!(plan.backend_id, "linux-vulkan");
    }

    #[test]
    fn model_roots_enthaelt_haupt_und_zusatzordner() {
        let (dir, mut state) = fresh("roots");
        let extra = dir.join("extra");
        fs::create_dir_all(&extra).unwrap();
        session::save_settings(
            &mut state,
            &json!({ "extraModelDirs": [extra.to_string_lossy(), ""] }),
        )
        .unwrap();
        let roots = model_roots(&state);
        assert_eq!(roots.len(), 2, "leerer Zusatzordner muss wegfallen");
        assert_eq!(roots[0], dir.join("models"));
        assert_eq!(roots[1], extra);
    }

    /* --------------------------- ONNX-Erkennung --------------------------- */

    #[test]
    fn onnx_ordner_bekommt_das_onnx_backend() {
        let (dir, state) = fresh("onnx-dir");
        let model = onnx_dir(&dir.join("models"), "qwen-onnx");
        let installed = [
            install_backend(&dir.join("backends"), "onnx"),
            install_backend(&dir.join("backends"), "linux-vulkan"),
        ];
        let plan = prepare_start(&state, &installed, &request(&model)).unwrap();
        assert!(plan.onnx, "genai_config.json nicht erkannt");
        assert_eq!(plan.backend_id, "onnx");
    }

    #[test]
    fn gguf_modell_bekommt_nie_das_onnx_backend() {
        let (dir, state) = fresh("gguf-not-onnx");
        let model = gguf(&dir.join("models"), "qwen.gguf");
        let only_onnx = [install_backend(&dir.join("backends"), "onnx")];
        let err = prepare_start(&state, &only_onnx, &request(&model)).unwrap_err();
        assert_eq!(err.code, "error.noBackend");

        let with_llama = [
            install_backend(&dir.join("backends"), "onnx"),
            install_backend(&dir.join("backends"), "linux-vulkan"),
        ];
        let plan = prepare_start(&state, &with_llama, &request(&model)).unwrap();
        assert!(!plan.onnx);
        assert_eq!(plan.backend_id, "linux-vulkan");
    }

    #[test]
    fn is_onnx_flag_des_aufrufs_genuegt_fuer_onnx_pfad() {
        let (dir, state) = fresh("onnx-flag");
        // A plain folder without genai_config.json still counts when the renderer
        // flags it (JS `opts.isOnnx || isOnnxModelDir(...)`).
        let folder = dir.join("models").join("onnx-plain");
        fs::create_dir_all(&folder).unwrap();
        let mut req = request(&folder);
        req.is_onnx = true;
        let installed = [install_backend(&dir.join("backends"), "onnx")];
        let plan = prepare_start(&state, &installed, &req).unwrap();
        assert!(plan.onnx);
        assert_eq!(plan.backend_id, "onnx");
    }

    #[test]
    fn is_onnx_model_dir_ohne_ordner_ist_false() {
        let dir = tmp_dir("onnx-probe");
        assert!(!is_onnx_model_dir(&dir.join("fehlt")));
        let plain = dir.join("plain");
        fs::create_dir_all(&plain).unwrap();
        assert!(!is_onnx_model_dir(&plain));
        assert!(is_onnx_model_dir(&onnx_dir(&dir, "echt")));
    }

    /* -------------------------- Backend-Präzedenz -------------------------- */

    /// Three llama.cpp backends installed, recommendation `linux-cpu`.
    fn precedence_fixture(name: &str) -> (PathBuf, Session, Vec<InstalledBackend>, PathBuf) {
        let (dir, state) = fresh(name);
        let installed = vec![
            install_backend(&dir.join("backends"), "linux-vulkan"),
            install_backend(&dir.join("backends"), "linux-cpu"),
            install_backend(&dir.join("backends"), "linux-rocm"),
        ];
        let state = with_recommendation(state, "linux-cpu");
        let model = gguf(&dir.join("models"), "qwen.gguf");
        (dir, state, installed, model)
    }

    #[test]
    fn empfohlenes_backend_gilt_ohne_jede_wahl() {
        let (_dir, state, installed, model) = precedence_fixture("prec-rec");
        let plan = prepare_start(&state, &installed, &request(&model)).unwrap();
        assert_eq!(plan.backend_id, "linux-cpu");
    }

    #[test]
    fn gespeicherte_praeferenz_schlaegt_die_empfehlung() {
        let (_dir, mut state, installed, model) = precedence_fixture("prec-pref");
        session::save_settings(&mut state, &json!({ "backendPreference": "linux-rocm" })).unwrap();
        let plan = prepare_start(&state, &installed, &request(&model)).unwrap();
        assert_eq!(plan.backend_id, "linux-rocm");
    }

    #[test]
    fn modell_override_schlaegt_die_gespeicherte_praeferenz() {
        let (dir, mut state, installed, model) = precedence_fixture("prec-model");
        session::save_settings(&mut state, &json!({ "backendPreference": "linux-rocm" })).unwrap();
        session::save_model_settings(
            &mut state,
            &model_settings::model_key(&json!(model.to_string_lossy())),
            &json!({ "backend": "linux-vulkan" }),
        )
        .unwrap();
        let plan = prepare_start(&state, &installed, &request(&model)).unwrap();
        assert_eq!(plan.backend_id, "linux-vulkan");
        let _ = dir;
    }

    #[test]
    fn explizite_wahl_schlaegt_alles() {
        let (_dir, mut state, installed, model) = precedence_fixture("prec-explicit");
        session::save_settings(&mut state, &json!({ "backendPreference": "linux-rocm" })).unwrap();
        session::save_model_settings(
            &mut state,
            &model_settings::model_key(&json!(model.to_string_lossy())),
            &json!({ "backend": "linux-vulkan" }),
        )
        .unwrap();
        let mut req = request(&model);
        req.backend_id = Some("linux-cpu".to_string());
        let plan = prepare_start(&state, &installed, &req).unwrap();
        assert_eq!(plan.backend_id, "linux-cpu");
    }

    #[test]
    fn auto_zaehlt_nie_als_wahl() {
        let (_dir, mut state, installed, model) = precedence_fixture("prec-auto");
        // Both 'auto' slots are set explicitly — the recommendation must win,
        // otherwise a user who never picked a backend would start an arbitrary one.
        session::save_settings(&mut state, &json!({ "backendPreference": "auto" })).unwrap();
        session::save_model_settings(
            &mut state,
            &model_settings::model_key(&json!(model.to_string_lossy())),
            &json!({ "backend": "auto" }),
        )
        .unwrap();
        let plan = prepare_start(&state, &installed, &request(&model)).unwrap();
        assert_eq!(plan.backend_id, "linux-cpu");
    }

    #[test]
    fn fehlendes_backend_meldet_onnx_backend_missing() {
        let (dir, state) = fresh("missing-onnx");
        let model = onnx_dir(&dir.join("models"), "qwen-onnx");
        let llama_only = [install_backend(&dir.join("backends"), "linux-vulkan")];
        let err = prepare_start(&state, &llama_only, &request(&model)).unwrap_err();
        assert_eq!(err.code, "error.onnxBackendMissing");
    }

    #[test]
    fn fehlendes_backend_meldet_no_backend() {
        let (dir, state) = fresh("missing-llama");
        let model = gguf(&dir.join("models"), "qwen.gguf");
        let err = prepare_start(&state, &[], &request(&model)).unwrap_err();
        assert_eq!(err.code, "error.noBackend");
    }

    /* --------------------------- Settings-Resolve --------------------------- */

    /// One installed backend is enough; the resolve order is what is under test.
    fn resolve_fixture(name: &str) -> (Session, Vec<InstalledBackend>, PathBuf) {
        let (dir, mut state) = fresh(name);
        let installed = vec![install_backend(&dir.join("backends"), "linux-vulkan")];
        let model = gguf(&dir.join("models"), "qwen.gguf");
        // Make the global values unmistakable.
        session::save_settings(&mut state, &json!({ "ctx": 8192, "gpuLayers": 999 })).unwrap();
        (state, installed, model)
    }

    #[test]
    fn resolve_nutzt_globale_werte_ohne_ueberschreibungen() {
        let (state, installed, model) = resolve_fixture("resolve-global");
        let plan = prepare_start(&state, &installed, &request(&model)).unwrap();
        assert_eq!(plan.resolved.ctx, 8192);
        assert_eq!(plan.resolved.gpu_layers, 999);
        assert!(!plan.resolved.customized);
    }

    #[test]
    fn resolve_modellspezifisch_schlaegt_global() {
        let (mut state, installed, model) = resolve_fixture("resolve-model");
        session::save_model_settings(
            &mut state,
            &model_settings::model_key(&json!(model.to_string_lossy())),
            &json!({ "ctx": 4096, "gpuLayers": 20 }),
        )
        .unwrap();
        let plan = prepare_start(&state, &installed, &request(&model)).unwrap();
        assert_eq!(plan.resolved.ctx, 4096);
        assert_eq!(plan.resolved.gpu_layers, 20);
        assert!(plan.resolved.customized);
    }

    #[test]
    fn resolve_aufruf_override_schlaegt_modellspezifisch() {
        let (mut state, installed, model) = resolve_fixture("resolve-call");
        session::save_model_settings(
            &mut state,
            &model_settings::model_key(&json!(model.to_string_lossy())),
            &json!({ "ctx": 4096, "gpuLayers": 20 }),
        )
        .unwrap();
        let mut req = request(&model);
        req.overrides = json!({ "ctx": 2048 });
        let plan = prepare_start(&state, &installed, &req).unwrap();
        assert_eq!(plan.resolved.ctx, 2048);
        assert_eq!(
            plan.resolved.gpu_layers, 20,
            "nicht überschriebenes Feld bleibt"
        );
    }

    #[test]
    fn ctx_des_renderers_ist_die_globale_basis_nicht_ein_override() {
        let (state, installed, model) = resolve_fixture("resolve-base");
        let ctx = json!(16384);
        let gpu = json!(64);
        let mut req = request(&model);
        req.ctx = Some(ctx);
        req.gpu_layers = Some(gpu);
        let plan = prepare_start(&state, &installed, &req).unwrap();
        assert_eq!(plan.resolved.ctx, 16384, "ctx des Aufrufs ist die Basis");
        assert_eq!(plan.resolved.gpu_layers, 64);
        assert!(
            !plan.resolved.customized,
            "Basiswerte sind keine Modell-Abweichung"
        );
    }

    #[test]
    fn preset_kommt_aus_aufruf_dann_settings_dann_balanced() {
        let (mut state, installed, model) = resolve_fixture("preset");
        let plan = prepare_start(&state, &installed, &request(&model)).unwrap();
        assert_eq!(plan.preset, "balanced", "Default der Einstellungen");

        session::save_settings(&mut state, &json!({ "lastPreset": "quality" })).unwrap();
        let plan = prepare_start(&state, &installed, &request(&model)).unwrap();
        assert_eq!(plan.preset, "quality", "gespeichertes Preset nicht genutzt");

        let mut req = request(&model);
        req.preset = Some("fast".to_string());
        let plan = prepare_start(&state, &installed, &req).unwrap();
        assert_eq!(plan.preset, "fast", "Preset des Aufrufs nicht bevozugt");
    }

    /* ------------------------------ server_start ------------------------------ */

    #[tokio::test]
    async fn server_start_liefert_backend_und_settings_und_persistiert_das_preset() {
        let (dir, mut state) = fresh("start-ok");
        let installed = install_backend(&dir.join("backends"), "linux-vulkan");
        let model = gguf(&dir.join("models"), "qwen.gguf");
        let mut recorder = Recorder::new();
        outcome_with_preset(&mut recorder, "quality");

        let mut req = request(&model);
        req.model_id = Some("qwen.gguf".to_string());
        req.preset = Some("quality".to_string());
        let answer = server_start(&mut state, &req, None, &recorder)
            .await
            .unwrap();

        assert_eq!(answer["backend"], json!("linux-vulkan"));
        assert_eq!(answer["port"], json!(1234));
        assert_eq!(answer["preset"], json!("quality"));
        assert_eq!(answer["settings"]["ctx"], json!(8192));
        assert_eq!(answer["settings"]["customized"], json!(false));

        let taken = recorder.taken();
        assert_eq!(taken.server_path, PathBuf::from(&installed.server_path));
        assert_eq!(taken.model_path, paths::resolve(&model).unwrap());
        assert_eq!(taken.preset_id.as_deref(), Some("quality"));
        assert_eq!(taken.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(taken.port, None, "Port reist in der Server-Config");
        assert!(taken
            .server_config
            .as_ref()
            .is_some_and(|cfg| !cfg.api_key.is_empty()));
        assert!(
            taken.onnx_python.is_none(),
            "GGUF darf kein Python bekommen"
        );

        // lastPreset/lastModelId landen in settings.json.
        let stored = read_json(&session::settings_file(&dir));
        assert_eq!(stored["lastPreset"], json!("quality"));
        assert_eq!(stored["lastModelId"], json!("qwen.gguf"));
    }

    fn outcome_with_preset(recorder: &mut Recorder, preset: &str) {
        recorder.outcome.preset = preset.to_string();
    }

    #[tokio::test]
    async fn server_start_gibt_onnx_backend_den_python_pfad() {
        let (dir, mut state) = fresh("start-onnx");
        let installed = install_backend(&dir.join("backends"), "onnx");
        let model = onnx_dir(&dir.join("models"), "qwen-onnx");
        let recorder = Recorder::new();
        let answer = server_start(&mut state, &request(&model), None, &recorder)
            .await
            .unwrap();
        assert_eq!(answer["backend"], json!("onnx"));
        let taken = recorder.taken();
        assert_eq!(
            taken.onnx_python,
            Some(PathBuf::from(&installed.server_path))
        );
    }

    #[tokio::test]
    async fn server_start_meldet_fehlendes_backend_ohne_start() {
        let (dir, mut state) = fresh("start-missing");
        let model = gguf(&dir.join("models"), "qwen.gguf");
        let recorder = Recorder::new();
        let err = server_start(&mut state, &request(&model), None, &recorder)
            .await
            .unwrap_err();
        assert_eq!(err.code, "error.noBackend");
        assert!(
            recorder.seen.lock().unwrap().is_empty(),
            "Start trotz Fehler"
        );

        // Nothing persisted either.
        let stored = read_json(&session::settings_file(&dir));
        assert_eq!(stored["lastModelId"], json!(null));
    }

    /* ------------------------------ server:config ------------------------------ */

    #[test]
    fn server_set_config_teil_patch_ohne_verlust() {
        let (_dir, mut state) = fresh("set-config");
        let key = server_flags(&state).api_key.clone();
        let running = json!({
            "running": true,
            "starting": false,
            "port": 1234,
            "host": "127.0.0.1",
            "lan": false,
            "apiKey": key,
        });

        let out = server_set_config(&mut state, &json!({ "cors": false }), &running).unwrap();
        assert_eq!(out["config"]["cors"], json!(false));
        assert_eq!(out["config"]["port"], json!(1234), "Port verloren");
        assert_eq!(out["config"]["parallel"], json!(4), "Slots verloren");
        assert_eq!(out["config"]["apiKey"], json!(key), "API-Key verloren");
        assert_eq!(
            out["info"]["restartRequired"],
            json!(false),
            "nur CORS geändert → kein Neustart nötig"
        );

        // A second partial patch must not drop the first one.
        let out = server_set_config(&mut state, &json!({ "port": 1300 }), &running).unwrap();
        assert_eq!(out["config"]["port"], json!(1300));
        assert_eq!(
            out["config"]["cors"],
            json!(false),
            "voriger Patch verloren"
        );
        assert_eq!(out["info"]["restartRequired"], json!(true));
        assert_eq!(out["info"]["activePort"], json!(1234));

        // And the file holds it too.
        let stored = read_json(&session::settings_file(&state.data_dir));
        assert_eq!(stored["server"]["port"], json!(1300));
        assert_eq!(stored["server"]["apiKey"], json!(key));
    }

    #[test]
    fn server_info_liefert_config_und_runtime_info() {
        let (dir, state) = fresh("info");
        let runtime = json!({ "running": false, "model": Value::Null });
        let info = server_info(&state, &runtime);
        assert_eq!(info["config"]["port"], json!(1234));
        assert_eq!(info["info"]["running"], json!(false));
        assert_eq!(info["info"]["port"], json!(1234));
        assert_eq!(info["info"]["localUrl"], json!("http://127.0.0.1:1234/v1"));
        assert_eq!(info["info"]["restartRequired"], json!(false));
        assert!(info["config"]["apiKey"]
            .as_str()
            .is_some_and(|key| key.starts_with("mh-")));
        let _ = dir;
    }

    #[test]
    fn server_generate_key_liefert_neuen_schluessel() {
        let first = server_generate_key();
        let second = server_generate_key();
        assert!(first["key"]
            .as_str()
            .is_some_and(|key| key.starts_with("mh-")));
        assert_ne!(first["key"], second["key"]);
    }

    #[test]
    fn installed_backends_liest_manifeste_aus_dem_backend_ordner() {
        let (dir, mut state) = fresh("installed");
        install_backend(&dir.join("backends"), "linux-cpu");
        install_backend(&dir.join("backends"), "linux-vulkan");
        let list = installed_backends(&state).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "linux-cpu");
        assert_eq!(list[1].id, "linux-vulkan");

        // A broken manifest is skipped, not fatal.
        let broken = dir.join("backends").join("kaputt");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join(backends::MANIFEST_FILE), "{").unwrap();
        assert_eq!(installed_backends(&state).unwrap().len(), 2);

        // Unknown folder as backendsDir → empty list, not an error.
        session::save_settings(
            &mut state,
            &json!({ "backendsDir": dir.join("nirgends").to_string_lossy() }),
        )
        .unwrap();
        assert!(installed_backends(&state).unwrap().is_empty());
    }

    fn read_json(path: &Path) -> Value {
        let raw = fs::read_to_string(path).unwrap();
        serde_json::from_str(&raw).unwrap()
    }
}
