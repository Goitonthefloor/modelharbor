//! App settings, the per-model override store and the app-level IPC channels.
//!
//! Port of the stateful part of `electron/main.js`: `defaultSettings`,
//! `loadSettings`, `saveSettings`, `saveModelSettings` and the handlers
//! `app:info`, `settings:get|set`, `hw:scan` and
//! `modelSettings:schema|get|set|reset`.
//!
//! The state the JS kept in module-level variables (`settings`,
//! `modelSettingsStore`, `hwCache`, `hwCacheTime`) lives in [`Session`] and is
//! passed in by the caller. That keeps the handlers pure enough to test with a
//! temp directory and an injected clock.
//!
//! Two side effects of the JS originals deliberately stay with the caller:
//!
//! * `i18n.setLang(settings.language)` — this port takes the language from the
//!   session wherever it needs a translated string instead of mutating global
//!   state.
//! * `logger.configure({ debug, dir })` — log setup belongs to the shell; the
//!   values it needs (`debugLog`, `dataDir`) are in the returned settings.
//!
//! Not ported because it belongs to the process layer (`app`, `fs`, Electron):
//! the native file dialog and every `app.*` call. `app.getPath('userData')`
//! arrives as [`Session::data_dir`], `app.getVersion()`/`process.*` as
//! [`AppMeta`].
//!
//! Not referenced on purpose: the MoE/LoRA fields of `model-settings.js` are
//! still uncommitted work in `model_settings.rs`. This module only touches the
//! committed surface, so the commit builds on its own; `resolved_value` and
//! `model_settings_schema` grow the extra keys (`nCpuMoe`, `loraAdapters`)
//! together with that work.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::hardware::HardwareScan;
use crate::i18n;
use crate::image_service::DEFAULT_COMFY_URL;
use crate::model_settings::{self, Overrides, Resolved};
use crate::server_config::{self, ServerConfig};

use super::ErrorEnvelope;

/// How long a hardware scan is reused before `hw:scan` probes again.
///
/// Same 30 s as `scanHardwareCached()`: the probes shell out (`lspci`,
/// `nvidia-smi`, WMI), and the settings dialog asks on every open.
pub const HW_CACHE_TTL: Duration = Duration::from_secs(30);

/// Keys the override dialog may send, in the order of the JS `ALL_KEYS`
/// (`[...NUM_KEYS, ...CACHE_KEYS, ...BACKEND_KEYS]`).
///
/// The LoRA and MoE fields live in the in-flight `model_settings` work and are
/// not referenced here yet: this module must compile against the committed
/// tree, so `resolved_value` and `model_settings_schema` grow `nCpuMoe` and
/// `loraAdapters` together with that commit.
const OVERRIDE_KEYS: [&str; 13] = [
    "ctx",
    "gpuLayers",
    "batchSize",
    "ubatchSize",
    "threads",
    "ropeFreqBase",
    "ropeFreqScale",
    "flashAttn",
    "mlock",
    "noMmap",
    "cacheTypeK",
    "cacheTypeV",
    "backend",
];

/// Adapter limit and strength range as `model-settings.js` exports them
/// (`LORA_MAX`/`LORA_SCALE`): llama.cpp takes one `--lora` flag per file, and
/// the strength is clamped like every other override. Duplicated until the LoRA
/// port in `model_settings.rs` is committed and can be re-exported.
const LORA_MAX: usize = 8;
const LORA_SCALE: (f64, f64) = (0.0, 8.0);

/// Everything the app keeps in memory for one window/process.
///
/// `settings` is the whole `settings.json` document (defaults merged with the
/// stored file), `model_settings` the override store keyed by
/// [`model_settings::model_key`].
#[derive(Debug)]
pub struct Session {
    /// `app.getPath('userData')` — base for `settings.json`,
    /// `model-settings.json`, models and backends.
    pub data_dir: PathBuf,
    /// Effective app settings, `server` already carrying an API key.
    pub settings: Value,
    /// Per-model overrides minus the defaults; empty = model uses the globals.
    pub model_settings: BTreeMap<String, Overrides>,
    /// Last hardware scan plus the instant it was taken (30 s TTL).
    pub hw_cache: Option<(HardwareScan, Instant)>,
}

/// Where `loadSettings()`/`saveSettings()` keep the settings document.
#[must_use]
pub fn settings_file(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.json")
}

/// Where the per-model overrides live (`modelSettingsFile()`).
#[must_use]
pub fn model_settings_file(data_dir: &Path) -> PathBuf {
    data_dir.join("model-settings.json")
}

/// Default `server` block (`server-config.js` `DEFAULTS`).
#[must_use]
pub fn server_defaults() -> Value {
    json!(ServerConfig::default())
}

/// `defaultSettings()`: every key the app expects, with the data-dir-derived
/// paths already resolved.
///
/// `server_defaults` is the block a fresh install starts from — normally
/// [`server_defaults`]. It is a parameter because phase 5 may ship a different
/// first-run configuration (port, CORS) without touching this function.
#[must_use]
pub fn default_settings(data_dir: &Path, server_defaults: &Value) -> Value {
    json!({
        "modelsDir": data_dir.join("models").to_string_lossy(),
        "backendsDir": data_dir.join("backends").to_string_lossy(),
        "ctx": 8192,
        "gpuLayers": 999,
        "lastPreset": "balanced",
        "lastModelId": null,
        "onboardingDone": false,
        "language": i18n::DEFAULT_LANG,
        "debugLog": false,
        "extraModelDirs": [],
        // Backend choice in the server tab: 'auto' = hardware recommendation,
        // otherwise the id of an installed backend (e.g. 'linux-vulkan').
        "backendPreference": "auto",
        "server": server_defaults.clone(),
        // Image tab: own folders, ComfyUI target and the age confirmation. The
        // paths stay empty so image-service derives them from the data dir.
        "images": {
            "paths": {},
            "comfy": { "url": DEFAULT_COMFY_URL, "dir": "" },
            "adultConfirmed": false,
            "engineId": null,
            "modelId": null,
            "workflowId": null,
            "params": {},
        },
    })
}

/// `loadSettings()`: defaults ← `settings.json`, normalised folders, ensured API
/// key, plus the override store that `main.js` reads right after it.
///
/// A missing or broken file is not an error — a fresh install starts on the
/// defaults, exactly like the JS `try/catch`.
#[must_use]
pub fn load_settings(data_dir: &Path, server_defaults: &Value) -> Session {
    let file = settings_file(data_dir);
    let mut settings = map_of(defaults_or_load(&file, data_dir, server_defaults));
    normalize_extra_dirs(&mut settings);

    // `hadKey`: was a usable key stored? Only a non-empty string is usable —
    // anything else gets replaced by a fresh key below.
    let stored_server = settings.get("server").cloned().unwrap_or(Value::Null);
    let had_key = stored_server
        .get("apiKey")
        .and_then(Value::as_str)
        .is_some_and(|key| !key.is_empty());
    let server = server_config::ensure_key(&stored_server);
    settings.insert("server".to_string(), json!(server));
    let settings = Value::Object(settings);

    if !had_key {
        // Persist the generated key immediately: otherwise every app start would
        // mint a new one and the configuration an agent already holds would stop
        // working. (Original comment from electron/main.js.)
        let _ = write_settings(&file, &settings);
    }

    for key in ["modelsDir", "backendsDir"] {
        ensure_dir(&settings, key);
    }

    Session {
        data_dir: data_dir.to_path_buf(),
        settings,
        model_settings: model_settings::read_store(model_settings_file(data_dir)),
        hw_cache: None,
    }
}

/// `settings:get`.
#[must_use]
pub fn settings_get(state: &Session) -> Value {
    state.settings.clone()
}

/// `saveSettings()` without the folder work of the handler: merge the patch,
/// rebuild the `server` block from the previous values, write the file.
///
/// Returns the new settings and leaves them in the session, so the caller can
/// answer `settings:set` with them directly.
pub fn save_settings(state: &mut Session, patch: &Value) -> Result<Value, ErrorEnvelope> {
    let mut next = map_of(state.settings.clone());
    let previous_server = next.get("server").cloned().unwrap_or(json!({}));
    if let Value::Object(fields) = patch {
        merge(&mut next, fields);
    }
    normalize_extra_dirs(&mut next);

    // The merge above replaces `server` with whatever the caller sent. Keeping
    // the previous values first means a patch that flips one switch
    // (`{cors:false}`) does not drop port, key or slots back to defaults — the
    // bug the JS original comments on.
    let mut merged_server = map_of(previous_server);
    if let Some(Value::Object(fields)) = patch.get("server") {
        merge(&mut merged_server, fields);
    }
    let server = server_config::ensure_key(&Value::Object(merged_server));
    next.insert("server".to_string(), json!(server));

    let settings = Value::Object(next);
    write_settings(&settings_file(&state.data_dir), &settings)
        .map_err(|e| ErrorEnvelope::io(&e))?;
    state.settings = settings.clone();
    Ok(settings)
}

/// `settings:set`: [`save_settings`] plus the two model folders the handler
/// creates afterwards (missing folders are ignored, as in the JS `try/catch`).
pub fn settings_set(state: &mut Session, patch: &Value) -> Result<Value, ErrorEnvelope> {
    let next = save_settings(state, patch)?;
    for key in ["modelsDir", "backendsDir"] {
        ensure_dir(&next, key);
    }
    Ok(next)
}

/// Shell-supplied process facts for `app:info`.
///
/// These are exactly the values the renderer cannot know from the payload and
/// that the port must not read itself: `app.getVersion()`, `process.platform`,
/// `process.arch`, `process.versions.electron`, `app.getPath('userData')` and
/// `!app.isPackaged`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppMeta {
    pub version: String,
    pub platform: String,
    pub arch: String,
    pub electron: String,
    pub data_dir: PathBuf,
    pub is_dev: bool,
}

/// `app:info` — version, runtime identity, data dir and the two model folders.
#[must_use]
pub fn app_info(state: &Session, meta: &AppMeta) -> Value {
    json!({
        "version": meta.version,
        "platform": meta.platform,
        "arch": meta.arch,
        "electron": meta.electron,
        "userData": meta.data_dir.to_string_lossy(),
        "modelsDir": state.settings.get("modelsDir"),
        "backendsDir": state.settings.get("backendsDir"),
        "isDev": meta.is_dev,
    })
}

/// `hw:scan` with the 30 s TTL of `scanHardwareCached()`.
///
/// `now` is injected so the TTL is testable without sleeping; `scan` runs only
/// when the cache is empty, older than [`HW_CACHE_TTL`] or `force` is set — the
/// same order of checks as the JS original.
pub fn hw_scan<F>(state: &mut Session, force: bool, now: Instant, scan: F) -> Value
where
    F: FnOnce() -> HardwareScan,
{
    if !force {
        if let Some((cached, taken_at)) = &state.hw_cache {
            if now.saturating_duration_since(*taken_at) < HW_CACHE_TTL {
                return json!(cached);
            }
        }
    }
    let hardware = scan();
    let payload = json!(&hardware);
    state.hw_cache = Some((hardware, now));
    payload
}

/* ------------------- Per-model settings (modelSettings:*) ------------------ */

/// `modelSettings:schema` — everything the override dialog needs to build its
/// fields, so no limit is hard-coded twice in the UI.
#[must_use]
pub fn model_settings_schema() -> Value {
    let limits = model_settings::LIMITS;
    json!({
        "cacheTypes": model_settings::CACHE_TYPES,
        "defaultCache": model_settings::DEFAULT_CACHE,
        "limits": {
            "ctx": limit(limits.ctx),
            "gpuLayers": limit(limits.gpu_layers),
            "batchSize": limit(limits.batch_size),
            "ubatchSize": limit(limits.ubatch_size),
            "threads": limit(limits.threads),
            "ropeFreqBase": limit(limits.rope_freq_base),
            "ropeFreqScale": limit(limits.rope_freq_scale),
        },
        "keys": OVERRIDE_KEYS,
        "lora": {
            "max": LORA_MAX,
            "scale": limit(LORA_SCALE),
        },
    })
}

/// Effective values for one model: global < per-model < call overrides.
#[must_use]
pub fn resolve_model_settings(state: &Session, model_id: &Value, call: &Value) -> Resolved {
    let key = model_settings::model_key(model_id);
    let mut global = Map::new();
    for field in ["ctx", "gpuLayers"] {
        if let Some(value) = state.settings.get(field) {
            global.insert(field.to_string(), value.clone());
        }
    }
    let model = state.model_settings.get(&key).cloned().unwrap_or_default();
    model_settings::resolve(&Value::Object(global), &json!(model), call)
}

/// The resolved override set as the renderer object `model-settings.js`
/// `resolve()` returns. `model_settings::Resolved` has no `Serialize` impl (it
/// is internal), so the shape is spelled out here — one place that changes
/// when fields are added.
#[must_use]
pub fn resolved_value(resolved: &Resolved) -> Value {
    json!({
        "ctx": resolved.ctx,
        "gpuLayers": resolved.gpu_layers,
        "threads": resolved.threads,
        "flashAttn": resolved.flash_attn,
        "cacheTypeK": resolved.cache_type_k,
        "cacheTypeV": resolved.cache_type_v,
        "batchSize": resolved.batch_size,
        "ubatchSize": resolved.ubatch_size,
        "mlock": resolved.mlock,
        "noMmap": resolved.no_mmap,
        "ropeFreqBase": resolved.rope_freq_base,
        "ropeFreqScale": resolved.rope_freq_scale,
        "backend": resolved.backend,
        "notes": resolved.notes,
        "customized": resolved.customized,
    })
}

/// `modelSettings:get` — stored overrides, effective values and the badge text.
#[must_use]
pub fn model_settings_get(state: &Session, model_id: &Value) -> Value {
    let key = model_settings::model_key(model_id);
    let stored = state.model_settings.get(&key).cloned().unwrap_or_default();
    let resolved = resolve_model_settings(state, model_id, &Value::Null);
    json!({
        "key": key,
        "stored": stored,
        "resolved": resolved_value(&resolved),
        "summary": model_settings::summary(&resolved),
    })
}

/// `saveModelSettings()` — normalise, store, write the store file.
///
/// An empty patch is not a no-op: it removes the entry, because storing an
/// empty object would mean the same as "no deviations" but keep the model in
/// the file forever.
pub fn save_model_settings(
    state: &mut Session,
    key: &str,
    patch: &Value,
) -> Result<Value, ErrorEnvelope> {
    let clean = model_settings::normalize(patch);
    if clean == Overrides::default() {
        state.model_settings.remove(key);
    } else {
        state.model_settings.insert(key.to_string(), clean);
    }
    model_settings::write_store(model_settings_file(&state.data_dir), &state.model_settings)
        .map_err(|e| ErrorEnvelope::io(&e))?;
    let stored = state.model_settings.get(key).cloned().unwrap_or_default();
    Ok(json!(stored))
}

/// `modelSettings:set` — an empty model id would key the whole store under `""`.
pub fn model_settings_set(
    state: &mut Session,
    model_id: &Value,
    patch: &Value,
) -> Result<Value, ErrorEnvelope> {
    let key = model_settings::model_key(model_id);
    if key.is_empty() {
        return Err(ErrorEnvelope::i18n(lang(state), "error.invalidPath", &[]));
    }
    let stored = save_model_settings(state, &key, patch)?;
    let resolved = resolve_model_settings(state, model_id, &Value::Null);
    Ok(json!({
        "key": key,
        "stored": stored,
        "resolved": resolved_value(&resolved),
        "summary": model_settings::summary(&resolved),
    }))
}

/// `modelSettings:reset` — drop the entry and repersist. Unknown ids are fine:
/// the result is the same empty set the dialog started from.
pub fn model_settings_reset(state: &mut Session, model_id: &Value) -> Result<Value, ErrorEnvelope> {
    let key = model_settings::model_key(model_id);
    state.model_settings.remove(&key);
    model_settings::write_store(model_settings_file(&state.data_dir), &state.model_settings)
        .map_err(|e| ErrorEnvelope::io(&e))?;
    let resolved = resolve_model_settings(state, model_id, &Value::Null);
    Ok(json!({
        "key": key,
        "stored": {},
        "resolved": resolved_value(&resolved),
    }))
}

/* ------------------------------ Helpers ------------------------------ */

/// Language the error messages are translated in — the session's setting, like
/// `i18n.setLang(settings.language)` did at load time.
fn lang(state: &Session) -> &str {
    state
        .settings
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or(i18n::DEFAULT_LANG)
}

/// `[min, max]` as integers where they are integral, so the JSON matches
/// `JSON.stringify` (`512`, not `512.0`).
fn limit(bounds: (f64, f64)) -> Value {
    json!([number(bounds.0), number(bounds.1)])
}

fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn map_of(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// `{ ...base, ...patch }` at the top level — the JS spread semantics the
/// handler relies on (unknown keys from a newer version survive a save).
fn merge(base: &mut Map<String, Value>, patch: &Map<String, Value>) {
    for (key, value) in patch {
        base.insert(key.clone(), value.clone());
    }
}

/// `JSON.parse` of a stored object, or `None` when the file is missing, broken
/// or holds something that is not an object (a spread of an array or scalar
/// would only add junk keys).
fn read_settings_object(file: &Path) -> Option<Map<String, Value>> {
    let raw = fs::read_to_string(file).ok()?;
    match serde_json::from_str::<Value>(&raw).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn defaults_or_load(file: &Path, data_dir: &Path, server_defaults: &Value) -> Value {
    let defaults = map_of(default_settings(data_dir, server_defaults));
    match read_settings_object(file) {
        Some(stored) => {
            let mut merged = defaults;
            merge(&mut merged, &stored);
            Value::Object(merged)
        }
        None => Value::Object(defaults),
    }
}

/// `if (!Array.isArray(settings.extraModelDirs)) settings.extraModelDirs = []`
fn normalize_extra_dirs(settings: &mut Map<String, Value>) {
    if !settings.get("extraModelDirs").is_some_and(Value::is_array) {
        settings.insert("extraModelDirs".to_string(), Value::Array(Vec::new()));
    }
}

/// `mkdirSync(dir, { recursive: true })` with the JS `try/catch` swallow — a
/// folder that cannot be created must not block the settings load.
fn ensure_dir(settings: &Value, key: &str) {
    if let Some(dir) = settings.get(key).and_then(Value::as_str) {
        if !dir.is_empty() {
            let _ = fs::create_dir_all(dir);
        }
    }
}

/// `fsp.mkdir(dirname, {recursive:true})` + `JSON.stringify(settings, null, 2)`.
fn write_settings(file: &Path, settings: &Value) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(io::Error::other)?;
    fs::write(file, json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mh-ipc-session-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fresh(name: &str) -> (PathBuf, Session) {
        let dir = tmp_dir(name);
        let session = load_settings(&dir, &server_defaults());
        (dir, session)
    }

    fn read_json(path: &Path) -> Value {
        let raw = fs::read_to_string(path).unwrap();
        serde_json::from_str(&raw).unwrap()
    }

    /* --------------------------- Laden --------------------------- */

    #[test]
    fn laden_ohne_datei_liefert_defaults() {
        let (dir, state) = fresh("defaults");
        let settings = &state.settings;
        assert_eq!(settings["ctx"], json!(8192));
        assert_eq!(settings["gpuLayers"], json!(999));
        assert_eq!(settings["lastPreset"], json!("balanced"));
        assert_eq!(settings["language"], json!("de"));
        assert_eq!(settings["backendPreference"], json!("auto"));
        assert_eq!(settings["extraModelDirs"], json!([]));
        assert_eq!(settings["server"]["port"], json!(1234));
        assert_eq!(settings["images"]["comfy"]["url"], json!(DEFAULT_COMFY_URL));
        assert_eq!(
            settings["modelsDir"],
            json!(dir.join("models").to_string_lossy())
        );
        assert!(dir.join("models").is_dir(), "Modellordner fehlt");
        assert!(dir.join("backends").is_dir(), "Backend-Ordner fehlt");
        assert!(
            settings["server"]["apiKey"]
                .as_str()
                .is_some_and(|key| key.starts_with("mh-")),
            "kein API-Key erzeugt: {}",
            settings["server"]["apiKey"]
        );
    }

    #[test]
    fn teil_einstellungen_ueberschreiben_nur_ihre_schluessel() {
        let dir = tmp_dir("partial");
        fs::write(
            settings_file(&dir),
            r#"{"ctx":4096,"language":"en","onboardingDone":true}"#,
        )
        .unwrap();
        let state = load_settings(&dir, &server_defaults());
        assert_eq!(state.settings["ctx"], json!(4096));
        assert_eq!(state.settings["language"], json!("en"));
        assert_eq!(state.settings["onboardingDone"], json!(true));
        assert_eq!(state.settings["gpuLayers"], json!(999), "Default verloren");
        assert_eq!(
            state.settings["server"]["port"],
            json!(1234),
            "Server-Block kommt nicht aus den Defaults"
        );
    }

    #[test]
    fn kaputte_datei_faellt_auf_defaults_zurueck() {
        let dir = tmp_dir("broken");
        fs::write(settings_file(&dir), "{ das ist kein JSON").unwrap();
        let state = load_settings(&dir, &server_defaults());
        assert_eq!(state.settings["ctx"], json!(8192));
        // Der neu erzeugte Key repariert die Datei beim nächsten Start.
        assert!(read_json(&settings_file(&dir))["server"]["apiKey"].is_string());
    }

    #[test]
    fn extra_model_dirs_ohne_array_wird_leer() {
        let dir = tmp_dir("extra-dirs");
        fs::write(settings_file(&dir), r#"{"extraModelDirs":"LM Studio"}"#).unwrap();
        let mut state = load_settings(&dir, &server_defaults());
        assert_eq!(state.settings["extraModelDirs"], json!([]));

        settings_set(
            &mut state,
            &json!({ "extraModelDirs": "/tmp/gibt-es-nicht" }),
        )
        .unwrap();
        assert_eq!(state.settings["extraModelDirs"], json!([]));
        assert_eq!(read_json(&settings_file(&dir))["extraModelDirs"], json!([]));
    }

    /* --------------------------- API-Key --------------------------- */

    #[test]
    fn neu_erzeugter_key_wird_sofort_persistiert() {
        let (dir, first) = fresh("key-persist");
        let key = first.settings["server"]["apiKey"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            read_json(&settings_file(&dir))["server"]["apiKey"],
            json!(key),
            "der erzeugte Key steht nicht in settings.json"
        );
        let second = load_settings(&dir, &server_defaults());
        assert_eq!(
            second.settings["server"]["apiKey"],
            json!(key),
            "zweiter Start hat einen neuen Key erzeugt"
        );
    }

    #[test]
    fn vorhandener_schluessel_bleibt_und_datei_wird_nicht_geschrieben() {
        let dir = tmp_dir("key-keep");
        let raw = r#"{"server":{"apiKey":"schluessel-aus-datei","lan":true}}"#;
        fs::write(settings_file(&dir), raw).unwrap();
        let state = load_settings(&dir, &server_defaults());
        assert_eq!(
            state.settings["server"]["apiKey"],
            json!("schluessel-aus-datei")
        );
        assert_eq!(state.settings["server"]["lan"], json!(true));
        assert_eq!(
            fs::read_to_string(settings_file(&dir)).unwrap(),
            raw,
            "die Datei wurde trotz vorhandenem Key neu geschrieben"
        );
    }

    /* --------------------------- Speichern --------------------------- */

    #[test]
    fn server_patch_verliert_keine_anderen_werte() {
        let (_dir, mut state) = fresh("server-patch");
        let key = state.settings["server"]["apiKey"]
            .as_str()
            .unwrap()
            .to_string();
        let next = settings_set(
            &mut state,
            &json!({ "server": { "cors": false }, "language": "en" }),
        )
        .unwrap();
        assert_eq!(next["server"]["cors"], json!(false));
        assert_eq!(next["server"]["port"], json!(1234));
        assert_eq!(next["server"]["parallel"], json!(4));
        assert_eq!(next["server"]["apiKey"], json!(key));
        assert_eq!(next["language"], json!("en"));
    }

    #[test]
    fn speichern_schreibt_datei_und_legt_ordner_an() {
        let (dir, mut state) = fresh("save");
        let models = dir.join("models-neu");
        settings_set(
            &mut state,
            &json!({ "ctx": 2048, "modelsDir": models.to_string_lossy() }),
        )
        .unwrap();
        assert!(
            models.is_dir(),
            "der neue Modellordner wurde nicht angelegt"
        );
        assert_eq!(read_json(&settings_file(&dir))["ctx"], json!(2048));
    }

    /* --------------------------- Hardware-Cache --------------------------- */

    #[test]
    fn hardware_scan_nutzt_cache_innerhalb_30_s() {
        let (_dir, mut state) = fresh("hw-cache");
        let hardware = crate::hardware::scan_hardware_on_this_host();
        let calls = Cell::new(0usize);
        let now = Instant::now();

        let first = hw_scan(&mut state, false, now, || {
            calls.set(calls.get() + 1);
            hardware.clone()
        });
        assert_eq!(calls.get(), 1);

        let cached = hw_scan(&mut state, false, now + Duration::from_secs(29), || {
            calls.set(calls.get() + 1);
            hardware.clone()
        });
        assert_eq!(calls.get(), 1, "Cache innerhalb der TTL nicht genutzt");
        assert_eq!(cached, first);

        hw_scan(&mut state, false, now + HW_CACHE_TTL, || {
            calls.set(calls.get() + 1);
            hardware.clone()
        });
        assert_eq!(calls.get(), 2, "Cache nach 30 s nicht erneuert");

        hw_scan(&mut state, true, now, || {
            calls.set(calls.get() + 1);
            hardware.clone()
        });
        assert_eq!(calls.get(), 3, "force umgeht den Cache nicht");
    }

    /* ------------------- Modellspezifische Einstellungen ------------------- */

    #[test]
    fn modell_einstellungen_setzen_lesen_zuruecksetzen() {
        let (dir, mut state) = fresh("ms-roundtrip");
        let model = json!("models/Qwen3-8B-Q4_K_M.gguf");

        let set = model_settings_set(
            &mut state,
            &model,
            &json!({ "ctx": 4096, "cacheTypeV": "q8_0" }),
        )
        .unwrap();
        assert_eq!(set["key"], json!("models/Qwen3-8B-Q4_K_M.gguf"));
        assert_eq!(set["stored"]["ctx"], json!(4096));
        assert_eq!(set["resolved"]["ctx"], json!(4096));
        assert_eq!(set["resolved"]["cacheTypeV"], json!("q8_0"));
        assert_eq!(
            set["resolved"]["flashAttn"],
            json!(true),
            "quantisierter V-Cache braucht Flash-Attention"
        );
        assert_eq!(set["resolved"]["customized"], json!(true));
        assert!(
            set["summary"].as_str().unwrap().contains("ctx 4096"),
            "Summary ohne ctx: {}",
            set["summary"]
        );

        let got = model_settings_get(&state, &model);
        assert_eq!(got["stored"], set["stored"]);
        assert_eq!(got["summary"], set["summary"]);

        let reset = model_settings_reset(&mut state, &model).unwrap();
        assert_eq!(reset["stored"], json!({}));
        assert_eq!(
            reset["resolved"]["ctx"],
            json!(8192),
            "Reset fällt nicht auf die globalen Werte zurück"
        );
        assert!(model_settings::read_store(model_settings_file(&dir)).is_empty());
    }

    #[test]
    fn leerer_patch_loescht_den_eintrag() {
        let (dir, mut state) = fresh("ms-empty");
        let model = json!("qwen.gguf");
        model_settings_set(&mut state, &model, &json!({ "threads": 8 })).unwrap();
        assert!(!state.model_settings.is_empty());

        let out = model_settings_set(&mut state, &model, &json!({})).unwrap();
        assert_eq!(out["stored"], json!({}));
        assert!(
            state.model_settings.is_empty(),
            "leerer Patch hat den Eintrag stehen gelassen"
        );
        assert!(model_settings::read_store(model_settings_file(&dir)).is_empty());
    }

    #[test]
    fn leere_modell_id_wird_abgelehnt() {
        let (_dir, mut state) = fresh("ms-invalid");
        let err = model_settings_set(&mut state, &json!(""), &json!({ "ctx": 4096 })).unwrap_err();
        assert_eq!(err.code, "error.invalidPath");
        assert_eq!(err.message, "Ungültiger Pfad");
        assert!(state.model_settings.is_empty());
    }

    #[test]
    fn modell_einstellungen_ueberleben_neu_laden() {
        let (dir, mut state) = fresh("ms-reload");
        model_settings_set(
            &mut state,
            &json!("ext3:models/qwen.gguf"),
            &json!({ "ctx": 2048 }),
        )
        .unwrap();
        let reloaded = load_settings(&dir, &server_defaults());
        assert_eq!(
            reloaded
                .model_settings
                .get("models/qwen.gguf")
                .and_then(|entry| entry.ctx),
            Some(2048),
            "Store-Schlüssel ohne ext-Präfix erwartet"
        );
    }

    #[test]
    fn schema_hat_die_form_der_js_ausgabe() {
        let schema = model_settings_schema();
        assert_eq!(schema["cacheTypes"][0], json!("f16"));
        assert_eq!(schema["defaultCache"], json!("f16"));
        assert_eq!(schema["limits"]["ctx"], json!([512, 1_048_576]));
        assert_eq!(schema["limits"]["ropeFreqScale"], json!([0, 128]));
        assert_eq!(schema["lora"]["max"], json!(8));
        assert_eq!(schema["lora"]["scale"], json!([0, 8]));
        let keys = schema["keys"].as_array().unwrap();
        assert_eq!(keys.len(), 13);
        assert_eq!(keys[0], json!("ctx"));
        assert!(keys.contains(&json!("backend")));
    }

    /* --------------------------- app:info --------------------------- */

    #[test]
    fn app_info_liefert_version_und_ordner() {
        let (dir, state) = fresh("app-info");
        let meta = AppMeta {
            version: "3.0.0-dev".to_string(),
            platform: "linux".to_string(),
            arch: "x86_64".to_string(),
            electron: "33.4.11".to_string(),
            data_dir: dir.clone(),
            is_dev: true,
        };
        let info = app_info(&state, &meta);
        assert_eq!(info["version"], json!("3.0.0-dev"));
        assert_eq!(info["platform"], json!("linux"));
        assert_eq!(info["arch"], json!("x86_64"));
        assert_eq!(info["electron"], json!("33.4.11"));
        assert_eq!(info["userData"], json!(dir.to_string_lossy()));
        assert_eq!(
            info["modelsDir"],
            json!(dir.join("models").to_string_lossy())
        );
        assert_eq!(info["isDev"], json!(true));
    }

    /* --------------------------- Fehler-Umschlag --------------------------- */

    #[test]
    fn fehler_umschlag_traegt_schluessel_und_parameter() {
        let err = ErrorEnvelope::i18n("de", "error.loraMissing", &[("path", "/tmp/adapter.gguf")]);
        assert_eq!(err.code, "error.loraMissing");
        assert!(
            err.message.contains("/tmp/adapter.gguf"),
            "Platzhalter nicht ersetzt: {}",
            err.message
        );
        assert_eq!(err.params, Some(json!({ "path": "/tmp/adapter.gguf" })));
        let wire = serde_json::to_value(&err).unwrap();
        assert_eq!(wire["code"], json!("error.loraMissing"));
        assert_eq!(wire["params"]["path"], json!("/tmp/adapter.gguf"));
    }
}
