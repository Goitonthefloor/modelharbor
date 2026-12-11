//! image_service.rs — Einstellungen und deren Prüfung für den Bilder-Tab.
//!
//! Port der zustandsfreien Teile von `electron/image-service.js` (1:1):
//! `imageSettings()`, `saveImageSettings()`, `saveImageOptions()`,
//! `isHttpUrl()` und `normalizeUrl()`. Es gibt hier bewusst keine IO: der
//! Aufrufer speichert das Ergebnis (`saveSettings({ images: … })`) und legt die
//! Ordner an (`ensureDirs()` im JS).
//!
//! Sicherheitsannahme wie im JS-Original: Der Renderer ist unvertrauenswürdig.
//! Pfade müssen absolut und nicht leer sein, ComfyUI-URLs müssen `http:` oder
//! `https:` sein — alles andere wird abgelehnt, nie geraten.
//!
//! Electron-gebunden und deshalb **nicht** portiert: `path.isAbsolute` auf
//! Windows-Sonderfällen (das Modul prüft mit `Path::is_absolute`, also der
//! Plattform des laufenden Prozesses), `nativeImage`, `spawn`, `server.freePort`
//! und alles, was mit Engine-Lebenszyklus zu tun hat.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// Schlüssel der drei Bildordner in `images.paths`.
pub const PATH_KEYS: [&str; 3] = ["modelsDir", "backendsDir", "imagesDir"];

/// Voreinstellung für die ComfyUI-URL, wenn keine gesetzt ist.
pub const DEFAULT_COMFY_URL: &str = "http://127.0.0.1:8188";

/// Fehler bei Einstellungen und URL-Prüfungen. `code()` liefert den
/// i18n-Schlüssel, den die Oberfläche übersetzt — nie einen Anzeigetext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageServiceError {
    /// Pfad ist leer, kein String oder nicht absolut (`error.invalidPath`).
    InvalidPath,
    /// ComfyUI-URL ist kein `http:`/`https:`-Ziel (`img.error.comfyUrl`).
    InvalidComfyUrl,
    /// Ein Download läuft bereits (`img.error.downloadRunning`).
    DownloadRunning,
    /// Die Engine wird gerade verwendet (`img.error.engineInUse`).
    EngineInUse,
    /// Das Modell ist geladen und muss erst entladen werden (`img.error.modelLoaded`).
    ModelLoaded,
}

impl ImageServiceError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            ImageServiceError::InvalidPath => "error.invalidPath",
            ImageServiceError::InvalidComfyUrl => "img.error.comfyUrl",
            ImageServiceError::DownloadRunning => "img.error.downloadRunning",
            ImageServiceError::EngineInUse => "img.error.engineInUse",
            ImageServiceError::ModelLoaded => "img.error.modelLoaded",
        }
    }
}

impl std::fmt::Display for ImageServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageServiceError::InvalidPath => write!(f, "Ungültiger Pfad"),
            ImageServiceError::InvalidComfyUrl => write!(f, "Ungültige ComfyUI-URL"),
            ImageServiceError::DownloadRunning => write!(f, "Es läuft bereits ein Download"),
            ImageServiceError::EngineInUse => write!(f, "Engine wird gerade verwendet"),
            ImageServiceError::ModelLoaded => write!(f, "Modell ist geladen"),
        }
    }
}

impl std::error::Error for ImageServiceError {}

/// Die drei Bildordner, aufgelöst gegen `dataDir`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImagePaths {
    pub models_dir: PathBuf,
    pub backends_dir: PathBuf,
    pub images_dir: PathBuf,
}

impl ImagePaths {
    /// JSON-Form, wie sie in den Einstellungen steht.
    fn to_map(&self) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("modelsDir".into(), path_value(&self.models_dir));
        map.insert("backendsDir".into(), path_value(&self.backends_dir));
        map.insert("imagesDir".into(), path_value(&self.images_dir));
        map
    }
}

/// ComfyUI-Anbindung: Adresse und optionaler Programmordner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageComfy {
    pub url: String,
    pub dir: String,
}

/// Aufgelöste Bild-Einstellungen (`imageSettings()` im JS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageSettings {
    pub paths: ImagePaths,
    pub comfy: ImageComfy,
    pub adult_confirmed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_id: Option<String>,
    pub params: Map<String, Value>,
}

/* --------------------------- JS-Hilfswerte --------------------------- */

/// JavaScript-Truthiness eines JSON-Werts (`!!wert`).
pub fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|v| v != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `String(wert)` aus dem JS-Original.
fn js_text(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(js_text).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn path_value(path: &Path) -> Value {
    Value::String(path.to_string_lossy().into_owned())
}

/* ----------------------------- Einstellungen ---------------------------- */

/// `imageSettings()`: füllt fehlende Felder mit den dokumentierten Defaults.
///
/// Liest den `images`-Teil der Host-Einstellungen. Nicht-String-Werte zählen
/// wie „nicht gesetzt" (fail-closed), im JS käme an dieser Stelle der Rohwert
/// durch und würde erst beim Speichern scheitern.
pub fn image_settings(images: &Value, data_dir: impl AsRef<Path>) -> ImageSettings {
    let data_dir = data_dir.as_ref();
    let empty = Map::new();
    let images = images.as_object().unwrap_or(&empty);
    let paths = images.get("paths").and_then(Value::as_object);
    let comfy = images.get("comfy").and_then(Value::as_object);

    let folder = |key: &str, name: &str| match paths.and_then(|map| map.get(key)) {
        Some(Value::String(text)) if !text.is_empty() => PathBuf::from(text),
        _ => data_dir.join(name),
    };

    let params = match images.get("params") {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };

    ImageSettings {
        paths: ImagePaths {
            models_dir: folder("modelsDir", "image-models"),
            backends_dir: folder("backendsDir", "image-backends"),
            images_dir: folder("imagesDir", "images"),
        },
        comfy: ImageComfy {
            url: comfy
                .and_then(|map| map.get("url"))
                .filter(|value| js_truthy(value))
                .map(js_text)
                .unwrap_or_else(|| DEFAULT_COMFY_URL.to_string()),
            dir: comfy
                .and_then(|map| map.get("dir"))
                .filter(|value| js_truthy(value))
                .map(js_text)
                .unwrap_or_default(),
        },
        adult_confirmed: images.get("adultConfirmed").is_some_and(js_truthy),
        engine_id: option_text(images.get("engineId")),
        model_id: option_text(images.get("modelId")),
        workflow_id: option_text(images.get("workflowId")),
        params,
    }
}

fn option_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// `saveImageSettings(patch)`: prüft den Patch und liefert das `images`-Objekt,
/// das der Aufrufer speichert.
///
/// Die Merge-Reihenfolge ist die des JS-Originals (`{...previous, ...base,
/// ...patch}` mit anschließenden Overrides für `paths`, `comfy`, `params`).
/// Damit bleiben Schlüssel erhalten, die dieses Modul nicht kennt.
pub fn merge_image_settings(
    previous: &Value,
    patch: &Value,
    data_dir: impl AsRef<Path>,
) -> Result<Map<String, Value>, ImageServiceError> {
    let base = image_settings(previous, data_dir);

    let mut next_paths = base.paths.to_map();
    if let Some(map) = patch.get("paths").and_then(Value::as_object) {
        for (key, value) in map {
            next_paths.insert(key.clone(), value.clone());
        }
    }
    for key in PATH_KEYS {
        let valid = matches!(
            next_paths.get(key),
            Some(Value::String(text)) if !text.trim().is_empty() && Path::new(text).is_absolute()
        );
        if !valid {
            return Err(ImageServiceError::InvalidPath);
        }
    }

    let mut next_comfy = Map::new();
    next_comfy.insert("url".into(), Value::String(base.comfy.url.clone()));
    next_comfy.insert("dir".into(), Value::String(base.comfy.dir.clone()));
    if let Some(map) = patch.get("comfy").and_then(Value::as_object) {
        for (key, value) in map {
            next_comfy.insert(key.clone(), value.clone());
        }
    }
    // `if (nextComfy.url && !isHttpUrl(nextComfy.url))` — leere oder fehlende
    // URL bleibt erlaubt, alles andere muss http(s) sein.
    if let Some(url) = next_comfy.get("url").filter(|value| js_truthy(value)) {
        if !is_http_url(&js_text(url)) {
            return Err(ImageServiceError::InvalidComfyUrl);
        }
    }
    if let Some(dir) = next_comfy.get("dir").filter(|value| js_truthy(value)) {
        let text = js_text(dir);
        next_comfy.insert("dir".into(), Value::String(text));
    }

    let mut params = base.params.clone();
    if let Some(map) = patch.get("params").and_then(Value::as_object) {
        for (key, value) in map {
            params.insert(key.clone(), value.clone());
        }
    }

    let mut next = Map::new();
    if let Some(map) = previous.as_object() {
        for (key, value) in map {
            next.insert(key.clone(), value.clone());
        }
    }
    // Der `base`-Spread des JS-Originals: aufgelöste Werte als Zwischenstand.
    next.insert("paths".into(), Value::Object(base.paths.to_map()));
    next.insert(
        "comfy".into(),
        Value::Object({
            let mut map = Map::new();
            map.insert("url".into(), Value::String(base.comfy.url.clone()));
            map.insert("dir".into(), Value::String(base.comfy.dir.clone()));
            map
        }),
    );
    next.insert("adultConfirmed".into(), Value::Bool(base.adult_confirmed));
    next.insert("engineId".into(), option_value(&base.engine_id));
    next.insert("modelId".into(), option_value(&base.model_id));
    next.insert("workflowId".into(), option_value(&base.workflow_id));
    next.insert("params".into(), Value::Object(base.params.clone()));
    if let Some(map) = patch.as_object() {
        for (key, value) in map {
            next.insert(key.clone(), value.clone());
        }
    }
    // Overrides zum Schluss — sie gewinnen gegen `previous`/`base`/`patch`.
    next.insert("paths".into(), Value::Object(next_paths));
    next.insert("comfy".into(), Value::Object(next_comfy));
    next.insert("params".into(), Value::Object(params));
    Ok(next)
}

fn option_value(value: &Option<String>) -> Value {
    match value {
        Some(text) => Value::String(text.clone()),
        None => Value::Null,
    }
}

/// `saveImageOptions(patch)`: lässt nur die Felder durch, die der Bilder-Tab
/// setzen darf, und wandelt sie wie im JS mit `String(...)`.
pub fn save_image_options(patch: &Value) -> Map<String, Value> {
    let mut allowed = Map::new();
    let Some(source) = patch.as_object() else {
        return allowed;
    };

    if let Some(Value::Bool(flag)) = source.get("adultConfirmed") {
        allowed.insert("adultConfirmed".into(), Value::Bool(*flag));
    }
    if let Some(Value::Object(params)) = source.get("params") {
        allowed.insert("params".into(), Value::Object(params.clone()));
    }
    if let Some(Value::Object(comfy)) = source.get("comfy") {
        let mut filtered = Map::new();
        for key in ["url", "dir"] {
            if let Some(value) = comfy.get(key).filter(|value| !value.is_null()) {
                filtered.insert(key.to_string(), Value::String(js_text(value)));
            }
        }
        allowed.insert("comfy".into(), Value::Object(filtered));
    }
    if let Some(Value::Object(paths)) = source.get("paths") {
        let mut filtered = Map::new();
        for key in PATH_KEYS {
            if let Some(value) = paths.get(key).filter(|value| !value.is_null()) {
                filtered.insert(key.to_string(), Value::String(js_text(value)));
            }
        }
        allowed.insert("paths".into(), Value::Object(filtered));
    }
    allowed
}

/* ------------------------------- URL-Guards ------------------------------ */

/// `isHttpUrl(value)`: `true` nur für parsebare `http:`/`https:`-Ziele.
pub fn is_http_url(value: &str) -> bool {
    match reqwest::Url::parse(value) {
        Ok(parsed) => matches!(parsed.scheme(), "http" | "https"),
        Err(_) => false,
    }
}

/// `normalizeUrl(value)`: trimmt, verlangt `http:`/`https:` und Host und
/// entfernt abschließende Schrägstriche.
pub fn normalize_url(value: &str) -> Result<String, ImageServiceError> {
    let parsed =
        reqwest::Url::parse(value.trim()).map_err(|_| ImageServiceError::InvalidComfyUrl)?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ImageServiceError::InvalidComfyUrl);
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(ImageServiceError::InvalidComfyUrl);
    }
    Ok(parsed.to_string().trim_end_matches('/').to_string())
}

/* ------------------------------- Guards ------------------------------- */

/// `currentDownloadGuard()`: Prüft, ob ein Download bereits läuft.
///
/// Portiert die Logik aus `electron/image-service.js` Z. 1235-1239.
/// Gibt `Err(DownloadRunning)` zurück, wenn ein Download aktiv ist.
pub fn current_download_guard(download: Option<&Value>) -> Result<(), ImageServiceError> {
    if let Some(entry) = download {
        let state = entry.get("state").and_then(|v| v.as_str());
        if state == Some("running") {
            return Err(ImageServiceError::DownloadRunning);
        }
    }
    Ok(())
}

/// `removeEngine`-Guard: Prüft, ob die Engine entfernt werden darf.
///
/// Portiert die Logik aus `electron/image-service.js` Z. 1289-1299.
///
/// * `engine_id` — die zu entfernende Engine
/// * `current_engine_id` — die aktuell geladene Engine (falls vorhanden)
/// * `download` — der aktuelle Download-State (falls vorhanden)
///
/// Gibt `Err` zurück, wenn die Engine verwendet wird oder ein Download läuft.
pub fn remove_engine_guard(
    engine_id: &str,
    current_engine_id: Option<&str>,
    download: Option<&Value>,
) -> Result<(), ImageServiceError> {
    // `if (state.engine.engineId === engineId)`
    if current_engine_id == Some(engine_id) {
        return Err(ImageServiceError::EngineInUse);
    }
    // `if (state.download && state.download.state === 'running' && ...)`
    if let Some(entry) = download {
        let state = entry.get("state").and_then(|v| v.as_str());
        let kind = entry.get("kind").and_then(|v| v.as_str());
        let download_engine_id = entry.get("engineId").and_then(|v| v.as_str());
        if state == Some("running") && kind == Some("engine") && download_engine_id == Some(engine_id) {
            return Err(ImageServiceError::DownloadRunning);
        }
    }
    Ok(())
}

/// `deleteModel`-Guard: Prüft, ob das Modell gelöscht werden darf.
///
/// Portiert die Logik aus `electron/image-service.js` Z. 1350-1358.
///
/// * `model_id` — das zu löschende Modell
/// * `current_model_id` — das aktuell geladene Modell (falls vorhanden)
/// * `download` — der aktuelle Download-State (falls vorhanden)
///
/// Gibt `Err` zurück, wenn das Modell geladen ist oder ein Download läuft.
pub fn delete_model_guard(
    model_id: &str,
    current_model_id: Option<&str>,
    download: Option<&Value>,
) -> Result<(), ImageServiceError> {
    // `if (state.engine.modelId === modelId)`
    if current_model_id == Some(model_id) {
        return Err(ImageServiceError::ModelLoaded);
    }
    // `if (state.download && state.download.state === 'running' && ...)`
    if let Some(entry) = download {
        let state = entry.get("state").and_then(|v| v.as_str());
        let kind = entry.get("kind").and_then(|v| v.as_str());
        let model_id_field = entry.get("modelId").and_then(|v| v.as_str());
        if state == Some("running") && kind == Some("model") && model_id_field == Some(model_id) {
            return Err(ImageServiceError::DownloadRunning);
        }
    }
    Ok(())
}

/* --------------------------- Pure-Helper --------------------------- */

/// `normalizeComfyParams(raw)`: Normalisiert ComfyUI-Parameter.
///
/// Portiert die Logik aus `electron/image-service.js` Z. 693-709.
/// Clamp/snap nutzt `image_logic::clamp_number` und `image_logic::snap_size`.
pub fn normalize_comfy_params(raw: &Value) -> Value {
    use crate::image_logic::{clamp_number, snap_size};

    let src = raw.as_object().cloned().unwrap_or_default();
    let ccfg = crate::image_logic::engine("comfyui");

    let steps = clamp_number(
        src.get("steps").and_then(|v| v.as_f64()),
        1.0,
        100.0,
        20.0,
    )
    .round();

    let cfg = (clamp_number(
        src.get("cfg").and_then(|v| v.as_f64()),
        0.0,
        30.0,
        7.0,
    ) * 100.0)
        .round()
        / 100.0;

    let width = snap_size(src.get("width").and_then(|v| v.as_f64()), 1024.0);
    let height = snap_size(src.get("height").and_then(|v| v.as_f64()), 1024.0);

    let batch = clamp_number(
        src.get("batch").and_then(|v| v.as_f64()),
        1.0,
        4.0,
        1.0,
    )
    .round();

    let sampler = {
        let raw_sampler = src.get("sampler").map(js_text).unwrap_or_default();
        let allowed: &[String] = ccfg.map(|e| e.samplers.as_slice()).unwrap_or(&[]);
        if allowed.contains(&raw_sampler) {
            raw_sampler
        } else {
            "euler".to_string()
        }
    };

    let scheduler = {
        let raw_scheduler = src.get("scheduler").map(js_text).unwrap_or_default();
        let allowed: &[String] = ccfg.map(|e| e.schedulers.as_slice()).unwrap_or(&[]);
        if allowed.contains(&raw_scheduler) {
            raw_scheduler
        } else {
            "normal".to_string()
        }
    };

    let negative = src
        .get("negative")
        .filter(|v| js_truthy(v))
        .map(js_text)
        .unwrap_or_default();

    let mut out = Map::new();
    out.insert("steps".into(), Value::from(steps));
    out.insert("cfg".into(), Value::from(cfg));
    out.insert("width".into(), Value::from(width));
    out.insert("height".into(), Value::from(height));
    out.insert("batch".into(), Value::from(batch));
    out.insert("sampler".into(), Value::String(sampler));
    out.insert("scheduler".into(), Value::String(scheduler));
    out.insert("negative".into(), Value::String(negative));
    Value::Object(out)
}

/// `toBudget(value)`: Konvertiert einen Wert in einen positiven Integer oder `null`.
///
/// Portiert die Logik aus `electron/image-service.js` Z. 822-825.
pub fn to_budget(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    if number.is_finite() && number > 0.0 {
        Some(number.round() as i64)
    } else {
        None
    }
}

/// `errorDetail(data, text)`: Extrahiert Fehlerdetails aus HTTP-Antworten.
///
/// Portiert die Logik aus `electron/image-service.js` Z. 75-82.
/// Cappt auf 300 Zeichen. Die `||`-Kette nutzt JS-Truthiness: ein leeres
/// `error`-Feld fällt auf `message`/`detail` zurück, nicht auf „vorhanden".
pub fn error_detail(data: Option<&Value>, text: Option<&str>) -> String {
    // `data && (data.error || data.message || data.detail)` — Truthiness-Kette.
    let value = data.and_then(|d| {
        ["error", "message", "detail"]
            .iter()
            .filter_map(|key| d.get(*key))
            .find(|v| js_truthy(v))
    });

    if let Some(v) = value {
        if let Some(s) = v.as_str() {
            return s.chars().take(300).collect();
        }
        if v.is_object() || v.is_array() {
            return serde_json::to_string(v)
                .map(|s| s.chars().take(300).collect())
                .unwrap_or_default();
        }
    }

    if let Some(t) = text {
        return t.trim().chars().take(300).collect();
    }

    String::new()
}

/// `collectComfyImages(entry)`: Sammelt Bilder aus ComfyUI-Outputs.
///
/// Portiert die Logik aus `electron/image-service.js` Z. 1112-1127.
/// Gibt eine Liste von `{filename, subfolder, type}` zurück.
///
/// Hinweis: Die Reihenfolge folgt der `serde_json::Map`-Sortierung (BTreeMap),
/// nicht der JS-Einfüge-Reihenfolge — bekannte Abweichung des Ports.
pub fn collect_comfy_images(entry: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let outputs = entry.get("outputs").and_then(|v| v.as_object());

    if let Some(map) = outputs {
        for node in map.values() {
            // `if (!node || !Array.isArray(node.images)) continue`
            let images = node.get("images").and_then(|v| v.as_array());
            if let Some(arr) = images {
                for image in arr {
                    // `if (!image || !image.filename) continue` — filename truthy?
                    let filename = image.get("filename").filter(|v| js_truthy(v));
                    if let Some(fname) = filename {
                        let mut item = Map::new();
                        item.insert("filename".into(), Value::String(js_text(fname)));
                        item.insert(
                            "subfolder".into(),
                            Value::String(
                                image
                                    .get("subfolder")
                                    .filter(|v| js_truthy(v))
                                    .map(js_text)
                                    .unwrap_or_default(),
                            ),
                        );
                        item.insert(
                            "type".into(),
                            Value::String(
                                image
                                    .get("type")
                                    .filter(|v| js_truthy(v))
                                    .map(js_text)
                                    .unwrap_or_else(|| "output".to_string()),
                            ),
                        );
                        out.push(Value::Object(item));
                    }
                }
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn data_dir() -> PathBuf {
        PathBuf::from("/srv/modelharbor/data")
    }

    #[test]
    fn bild_einstellungen_fuellen_defaults_aus_data_dir() {
        let settings = image_settings(&json!({}), data_dir());
        assert_eq!(settings.paths.models_dir, data_dir().join("image-models"));
        assert_eq!(
            settings.paths.backends_dir,
            data_dir().join("image-backends")
        );
        assert_eq!(settings.paths.images_dir, data_dir().join("images"));
        assert_eq!(settings.comfy.url, DEFAULT_COMFY_URL);
        assert_eq!(settings.comfy.dir, "");
        assert!(!settings.adult_confirmed);
        assert_eq!(settings.engine_id, None);
        assert!(settings.params.is_empty());
    }

    #[test]
    fn bild_einstellungen_respektieren_eigene_pfade_und_comfy_url() {
        let settings = image_settings(
            &json!({
                "paths": {
                    "modelsDir": "/mnt/models",
                    "backendsDir": "/opt/backends",
                    "imagesDir": "/srv/gallery"
                },
                "comfy": { "url": "http://127.0.0.1:9000", "dir": "/opt/ComfyUI" },
                "adultConfirmed": true,
                "engineId": "sd-cpp",
                "modelId": "sdxl-turbo",
                "params": { "steps": 12 }
            }),
            data_dir(),
        );
        assert_eq!(settings.paths.models_dir, PathBuf::from("/mnt/models"));
        assert_eq!(settings.paths.images_dir, PathBuf::from("/srv/gallery"));
        assert_eq!(settings.comfy.url, "http://127.0.0.1:9000");
        assert_eq!(settings.comfy.dir, "/opt/ComfyUI");
        assert!(settings.adult_confirmed);
        assert_eq!(settings.engine_id.as_deref(), Some("sd-cpp"));
        assert_eq!(settings.params.get("steps"), Some(&json!(12)));
    }

    #[test]
    fn leere_pfadangaben_fallen_auf_default_zurueck() {
        let settings = image_settings(
            &json!({ "paths": { "modelsDir": "", "imagesDir": null } }),
            data_dir(),
        );
        assert_eq!(settings.paths.models_dir, data_dir().join("image-models"));
        assert_eq!(settings.paths.images_dir, data_dir().join("images"));
    }

    #[test]
    fn adult_confirmed_folgt_js_truthiness() {
        for (raw, want) in [
            (json!(null), false),
            (json!(false), false),
            (json!(0), false),
            (json!(""), false),
            (json!(true), true),
            (json!(1), true),
            (json!("ja"), true),
        ] {
            let settings = image_settings(&json!({ "adultConfirmed": raw }), data_dir());
            assert_eq!(settings.adult_confirmed, want, "adultConfirmed {raw}");
        }
    }

    #[test]
    fn merge_lehnt_relativen_oder_leeren_pfad_ab() {
        for patch in [
            json!({ "paths": { "modelsDir": "relativ/models" } }),
            json!({ "paths": { "imagesDir": "   " } }),
            json!({ "paths": { "imagesDir": null } }),
            json!({ "paths": { "backendsDir": 7 } }),
        ] {
            assert_eq!(
                merge_image_settings(&json!({}), &patch, data_dir()),
                Err(ImageServiceError::InvalidPath),
                "patch {patch}"
            );
        }
    }

    #[test]
    fn merge_behaelt_defaults_fuer_nicht_gepatchte_ordner() {
        let next = merge_image_settings(
            &json!({}),
            &json!({ "paths": { "imagesDir": "/srv/gallery" } }),
            data_dir(),
        )
        .expect("gültiger Patch");
        assert_eq!(
            next.get("paths"),
            Some(&json!({
                "modelsDir": "/srv/modelharbor/data/image-models",
                "backendsDir": "/srv/modelharbor/data/image-backends",
                "imagesDir": "/srv/gallery"
            }))
        );
    }

    #[test]
    fn merge_lehnt_nicht_http_comfy_url_ab() {
        for url in [
            json!("ftp://example.com"),
            json!("file:///etc/passwd"),
            json!("beliebig"),
        ] {
            assert_eq!(
                merge_image_settings(&json!({}), &json!({ "comfy": { "url": url } }), data_dir()),
                Err(ImageServiceError::InvalidComfyUrl),
                "url {url}"
            );
        }
    }

    #[test]
    fn merge_erlaubt_leere_comfy_url_wie_das_js() {
        let next = merge_image_settings(
            &json!({}),
            &json!({ "comfy": { "url": "", "dir": "/opt/ComfyUI" } }),
            data_dir(),
        )
        .expect("leere URL ist im JS erlaubt");
        assert_eq!(
            next.get("comfy"),
            Some(&json!({ "url": "", "dir": "/opt/ComfyUI" }))
        );
    }

    #[test]
    fn merge_nimmt_https_url_und_haelt_den_rest() {
        let previous = json!({
            "engineId": "sd-cpp",
            "modelId": "sdxl-turbo",
            "eigenerSchluessel": "bleibt"
        });
        let next = merge_image_settings(
            &previous,
            &json!({ "comfy": { "url": "https://comfy.example" } }),
            data_dir(),
        )
        .expect("https ist erlaubt");
        assert_eq!(
            next.get("comfy"),
            Some(&json!({ "url": "https://comfy.example", "dir": "" }))
        );
        assert_eq!(next.get("engineId"), Some(&json!("sd-cpp")));
        assert_eq!(next.get("modelId"), Some(&json!("sdxl-turbo")));
        assert_eq!(next.get("eigenerSchluessel"), Some(&json!("bleibt")));
    }

    #[test]
    fn merge_schreibt_engine_und_modell_null_wenn_nicht_gesetzt() {
        let next = merge_image_settings(&json!({}), &json!({}), data_dir()).expect("leerer Patch");
        assert_eq!(next.get("engineId"), Some(&Value::Null));
        assert_eq!(next.get("modelId"), Some(&Value::Null));
        assert_eq!(next.get("workflowId"), Some(&Value::Null));
        assert_eq!(next.get("adultConfirmed"), Some(&json!(false)));
    }

    #[test]
    fn merge_verschmelzt_parameter_statt_sie_zu_ersetzen() {
        let next = merge_image_settings(
            &json!({ "params": { "steps": 20, "cfg": 7 } }),
            &json!({ "params": { "cfg": 4.5 } }),
            data_dir(),
        )
        .expect("gültiger Patch");
        assert_eq!(
            next.get("params"),
            Some(&json!({ "steps": 20, "cfg": 4.5 }))
        );
    }

    #[test]
    fn save_image_options_laesst_nur_die_erlaubten_felder_durch() {
        let allowed = save_image_options(&json!({
            "adultConfirmed": true,
            "params": { "steps": 8 },
            "paths": { "modelsDir": "/mnt/models", "imagesDir": null, "boese": "/etc" },
            "comfy": { "url": "http://127.0.0.1:8188", "dir": null },
            "engineId": "sd-cpp",
            "beliebig": 1
        }));
        assert_eq!(
            Value::Object(allowed),
            json!({
                "adultConfirmed": true,
                "params": { "steps": 8 },
                "paths": { "modelsDir": "/mnt/models" },
                "comfy": { "url": "http://127.0.0.1:8188" }
            })
        );
    }

    #[test]
    fn save_image_options_ignoriert_kaputte_patches() {
        assert!(save_image_options(&json!("kein object")).is_empty());
        assert!(save_image_options(&json!(null)).is_empty());
        // Zahlen und Boolesche Werte sind im JS keine Objekte und fallen raus.
        assert!(save_image_options(&json!({ "params": 3, "paths": true })).is_empty());
        // Leere Objekte sind truthy und kommen als leere Objekte durch.
        assert_eq!(
            Value::Object(save_image_options(&json!({ "comfy": {} }))),
            json!({ "comfy": {} })
        );
    }

    #[test]
    fn is_http_url_akzeptiert_nur_http_und_https() {
        assert!(is_http_url("http://127.0.0.1:8188"));
        assert!(is_http_url("https://comfy.example/pfad"));
        assert!(!is_http_url("ftp://example.com"));
        assert!(!is_http_url("file:///etc/passwd"));
        assert!(!is_http_url(""));
        assert!(!is_http_url("127.0.0.1:8188"));
        assert!(!is_http_url("http://exa mple.com"));
    }

    #[test]
    fn normalize_url_trimmt_und_entfernt_schraegstriche() {
        assert_eq!(
            normalize_url("  http://127.0.0.1:8188//  ").expect("gültig"),
            "http://127.0.0.1:8188"
        );
        assert_eq!(
            normalize_url("https://comfy.example/api/").expect("gültig"),
            "https://comfy.example/api"
        );
    }

    #[test]
    fn normalize_url_lehnt_fremde_schemata_und_muell_ab() {
        for value in ["ftp://example.com", "file:///etc/passwd", "beliebig", ""] {
            assert_eq!(
                normalize_url(value),
                Err(ImageServiceError::InvalidComfyUrl),
                "wert {value}"
            );
        }
    }

    #[test]
    fn fehlercodes_sind_i18n_schluessel() {
        assert_eq!(ImageServiceError::InvalidPath.code(), "error.invalidPath");
        assert_eq!(
            ImageServiceError::InvalidComfyUrl.code(),
            "img.error.comfyUrl"
        );
    }

    #[test]
    fn normalize_comfy_params_klemmt_und_füllt_defaults() {
        let raw = json!({
            "steps": 500,
            "cfg": 99,
            "width": 1000,
            "height": 100,
            "batch": 10,
            "sampler": "unbekannt",
            "scheduler": "unbekannt",
            "negative": ""
        });
        let result = normalize_comfy_params(&raw);
        assert_eq!(result["steps"], json!(100.0));
        assert_eq!(result["cfg"], json!(30.0));
        assert_eq!(result["width"], json!(1024.0));
        assert_eq!(result["height"], json!(256.0));
        assert_eq!(result["batch"], json!(4.0));
        assert_eq!(result["sampler"], json!("euler"));
        assert_eq!(result["scheduler"], json!("normal"));
        assert_eq!(result["negative"], json!(""));
    }

    #[test]
    fn normalize_comfy_params_übernimmt_gültige_sampler_und_scheduler() {
        let raw = json!({
            "sampler": "dpmpp_2m",
            "scheduler": "karras"
        });
        let result = normalize_comfy_params(&raw);
        assert_eq!(result["sampler"], json!("dpmpp_2m"));
        assert_eq!(result["scheduler"], json!("karras"));
    }

    #[test]
    fn to_budget_rundet_positive_zahlen() {
        assert_eq!(to_budget(&json!(3.7)), Some(4));
        assert_eq!(to_budget(&json!(0.5)), Some(1));
        assert_eq!(to_budget(&json!(-1)), None);
        assert_eq!(to_budget(&json!(0)), None);
        assert_eq!(to_budget(&json!("text")), None);
        assert_eq!(to_budget(&json!(null)), None);
    }

    #[test]
    fn error_detail_extrahiert_aus_error_message_detail() {
        let data = json!({"error": "Fehler aufgetreten"});
        assert_eq!(error_detail(Some(&data), None), "Fehler aufgetreten");

        let data = json!({"message": "Nachricht"});
        assert_eq!(error_detail(Some(&data), None), "Nachricht");

        let data = json!({"detail": "Details"});
        assert_eq!(error_detail(Some(&data), None), "Details");

        let data = json!({"error": "", "message": "Fallback"});
        assert_eq!(error_detail(Some(&data), None), "Fallback");
    }

    #[test]
    fn error_detail_cappt_auf_300_zeichen() {
        let long = "x".repeat(500);
        let data = json!({"error": long});
        assert_eq!(error_detail(Some(&data), None).len(), 300);
    }

    #[test]
    fn error_detail_fällt_auf_text_zurück() {
        assert_eq!(error_detail(None, Some("  Text  ")), "Text");
        assert_eq!(error_detail(Some(&json!({})), Some("Text")), "Text");
    }

    #[test]
    fn collect_comfy_images_sammelt_bilder_aus_outputs() {
        let entry = json!({
            "outputs": {
                "node1": {
                    "images": [
                        {"filename": "img1.png", "subfolder": "sub", "type": "output"},
                        {"filename": "img2.png"}
                    ]
                },
                "node2": {
                    "images": [
                        {"filename": "img3.png", "type": "temp"}
                    ]
                }
            }
        });
        let result = collect_comfy_images(&entry);
        assert_eq!(result.len(), 3);
        assert_eq!(result[0]["filename"], json!("img1.png"));
        assert_eq!(result[0]["subfolder"], json!("sub"));
        assert_eq!(result[0]["type"], json!("output"));
        assert_eq!(result[1]["filename"], json!("img2.png"));
        assert_eq!(result[1]["subfolder"], json!(""));
        assert_eq!(result[1]["type"], json!("output"));
        assert_eq!(result[2]["filename"], json!("img3.png"));
        assert_eq!(result[2]["type"], json!("temp"));
    }

    #[test]
    fn collect_comfy_images_ignoriert_leere_und_fehlende_filename() {
        let entry = json!({
            "outputs": {
                "node1": {
                    "images": [
                        {"filename": ""},
                        {"filename": null},
                        {"subfolder": "x"},
                        {"filename": "valid.png"}
                    ]
                }
            }
        });
        let result = collect_comfy_images(&entry);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0]["filename"], json!("valid.png"));
    }

    #[test]
    fn collect_comfy_images_gibt_leere_liste_für_leere_outputs() {
        assert!(collect_comfy_images(&json!({})).is_empty());
        assert!(collect_comfy_images(&json!({"outputs": {}})).is_empty());
        assert!(collect_comfy_images(&json!({"outputs": {"node": {}}})).is_empty());
    }

    #[test]
    fn current_download_guard_blockt_nur_bei_aktivem_download() {
        // Kein Download → ok
        assert!(current_download_guard(None).is_ok());
        // Download vorhanden, aber nicht running → ok
        assert!(current_download_guard(Some(&json!({"state": "done"}))).is_ok());
        // Download läuft → Fehler
        assert_eq!(
            current_download_guard(Some(&json!({"state": "running"}))),
            Err(ImageServiceError::DownloadRunning)
        );
    }

    #[test]
    fn remove_engine_guard_blockt_verwendete_engine() {
        // Engine nicht verwendet → ok
        assert!(remove_engine_guard("sd-cpp", Some("comfyui"), None).is_ok());
        // Engine wird verwendet → Fehler
        assert_eq!(
            remove_engine_guard("sd-cpp", Some("sd-cpp"), None),
            Err(ImageServiceError::EngineInUse)
        );
    }

    #[test]
    fn remove_engine_guard_blockt_download_der_engine() {
        let download = json!({"state": "running", "kind": "engine", "engineId": "sd-cpp"});
        assert_eq!(
            remove_engine_guard("sd-cpp", None, Some(&download)),
            Err(ImageServiceError::DownloadRunning)
        );
        // Andere Engine → ok
        assert!(remove_engine_guard("comfyui", None, Some(&download)).is_ok());
    }

    #[test]
    fn delete_model_guard_blockt_geladenes_modell() {
        // Modell nicht geladen → ok
        assert!(delete_model_guard("sdxl", Some("flux"), None).is_ok());
        // Modell geladen → Fehler
        assert_eq!(
            delete_model_guard("sdxl", Some("sdxl"), None),
            Err(ImageServiceError::ModelLoaded)
        );
    }

    #[test]
    fn delete_model_guard_blockt_download_des_modells() {
        let download = json!({"state": "running", "kind": "model", "modelId": "sdxl"});
        assert_eq!(
            delete_model_guard("sdxl", None, Some(&download)),
            Err(ImageServiceError::DownloadRunning)
        );
        // Anderes Modell → ok
        assert!(delete_model_guard("flux", None, Some(&download)).is_ok());
    }
}
