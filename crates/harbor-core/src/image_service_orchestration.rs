//! Bild-Service-Orchestrierung — Port der zustandsbehafteten Abläufe aus
//! `electron/image-service.js`: `status()`, `catalog()`, `loadModel()`,
//! `unload()`, `ensureDirs()` und `saveImageSettings()`.
//!
//! Der Zustand, den das JS in der Closure hält (`state`, `comfyCache`), wird
//! hier explizit als [`ImageServiceState`] hereingereicht und — wie im Original
//! — von [`catalog`] und [`unload`] fortgeschrieben.
//!
//! Was hier bewusst **nicht** passiert:
//!
//! * **Kein Engine-Spawn und kein Prozess-Management** (`startSd`,
//!   `startComfyLocal`, `stopEngine`). [`load_model`] liefert den *Plan* —
//!   den neuen Engine-Zustand plus Einstellungs-Patch —, den die Laufzeit
//!   anwendet und für den sie den Prozess startet.
//! * **Kein HTTP** (`comfyProbe`/`refreshComfy`/`httpJson`). Der ComfyUI-Stand
//!   kommt als [`ComfyState`] herein; [`catalog`] schreibt ihn nur in den
//!   Zustand zurück, wie das JS nach `comfyProbe` tut.
//! * **Kein Speichern der Einstellungen.** [`save_image_settings`] liefert das
//!   fertige `images`-Objekt; der Aufrufer schreibt es (`saveSettings`).
//!
//! Was hier IO ist und bleibt: `mkdir -p` der drei Bildordner (`ensureDirs`),
//! das `stat` der Modellordner (`loadModel`) und die Installiert-Prüfung
//! (`isModelInstalled`) — genau wie im Original.
//!
//! Abweichung, die aus dem fehlenden Spawn folgt: die Vorbedingungen von
//! `startSd` (Engine-Manifest, installiertes Modell, Fit) prüft [`load_model`]
//! **synchron**. Im JS liefen sie asynchron und landeten im Fehlerzustand der
//! Engine; hier bekommt der Aufrufer denselben i18n-Schlüssel als `Err`.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::image_download::{self, GalleryItem};
use crate::image_logic::{self, HwInfo, RecommendOptions};
use crate::image_service::{
    engine_logs, image_settings, job_activity, merge_image_settings, public_download, public_job,
    ImagePaths, ImageServiceError, ImageSettings,
};

/// Engine-ID von ComfyUI. Sie wird nie lokal gestartet, nur geprobt.
pub const COMFY_ENGINE: &str = "comfyui";
/// Engine-ID des stable-diffusion.cpp-Servers (Long-Running-Prozess).
pub const SD_ENGINE: &str = "sd-cpp";
/// Engine-ID des tela-Backends (läuft im Electron-Prozess, kein Server).
pub const TELA_ENGINE: &str = "tela";
/// Engine-ID des ncnn-Backends (läuft im Electron-Prozess, kein Server).
pub const NCNN_ENGINE: &str = "ncnn-h3";
/// Präfix einer ComfyUI-Checkpoint-Modell-ID (`ckpt:<name>`).
pub const CKPT_PREFIX: &str = "ckpt:";

/* ------------------------------- Zustand ------------------------------- */

/// Laufzustand der Engine — die Strings aus `state.engine.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineRunState {
    Stopped,
    Loading,
    Running,
    Error,
}

/// `state.engine` im JS-Original.
///
/// Die Felder entsprechen dem Objektliteral 1:1; `phase` führt nur das JS ab
/// dem Engine-Start (`'start'`/`'ready'`). `child` (Prozess-Handle) fehlt
/// absichtlich — Prozess-Management ist nicht Teil des Ports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EngineState {
    pub state: EngineRunState,
    pub engine_id: Option<String>,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub port: Option<u16>,
    pub url: Option<String>,
    pub error: Option<String>,
    pub logs: Vec<String>,
    pub started_at: Option<f64>,
    pub phase: Option<String>,
}

impl Default for EngineState {
    fn default() -> Self {
        Self {
            state: EngineRunState::Stopped,
            engine_id: None,
            model_id: None,
            model_name: None,
            port: None,
            url: None,
            error: None,
            logs: Vec::new(),
            started_at: None,
            phase: None,
        }
    }
}

/// `state.comfy` und das Ergebnis von `comfyProbe()` — dieselbe Form.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ComfyState {
    pub url: String,
    pub dir: String,
    pub online: bool,
    pub version: Option<String>,
    pub checkpoints: Vec<String>,
    pub error: Option<String>,
}

/// Der Service-Zustand aus der JS-Closure, soweit er den Port betrifft.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageServiceState {
    pub engine: EngineState,
    pub job: Option<Value>,
    pub download: Option<Value>,
    pub comfy: ComfyState,
    pub free_disk_gb: Option<f64>,
    /// `state.galleryVersion` — im JS startet sie mit `'0'`.
    pub gallery_version: String,
}

impl Default for ImageServiceState {
    fn default() -> Self {
        Self {
            engine: EngineState::default(),
            job: None,
            download: None,
            comfy: ComfyState::default(),
            free_disk_gb: None,
            gallery_version: "0".to_string(),
        }
    }
}

/* ------------------------------- Fehler -------------------------------- */

/// Fehler der Bild-Orchestrierung.
///
/// Die Varianten tragen die Interpolationswerte der i18n-Texte; `Display`
/// bleibt deutsch wie im Rest des Moduls, `code()` ist der Schlüssel für die
/// Oberfläche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadModelError {
    /// Unbekanntes oder leeres Modell (`img.error.modelUnknown`).
    ModelUnknown { id: String },
    /// Es läuft bereits ein Job (`img.error.busy`).
    Busy,
    /// Die Engine lädt noch (`img.error.engineBusy`).
    EngineBusy,
    /// ComfyUI kennt den Checkpoint nicht (`img.error.comfyCheckpoint`).
    ComfyCheckpoint { name: String },
    /// ComfyUI ist nicht erreichbar (`img.error.comfyOffline`).
    ComfyOffline,
    /// Die Engine ist nicht installiert (`img.error.engineMissing`).
    EngineMissing { id: String },
    /// Das Modell fehlt im Modellordner (`img.error.modelMissing`).
    ModelMissing { id: String },
    /// Das Modell passt nicht in VRAM/RAM (`img.error.modelTooBig`).
    ModelTooBig { id: String },
}

impl LoadModelError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            LoadModelError::ModelUnknown { .. } => "img.error.modelUnknown",
            LoadModelError::Busy => "img.error.busy",
            LoadModelError::EngineBusy => "img.error.engineBusy",
            LoadModelError::ComfyCheckpoint { .. } => "img.error.comfyCheckpoint",
            LoadModelError::ComfyOffline => "img.error.comfyOffline",
            LoadModelError::EngineMissing { .. } => "img.error.engineMissing",
            LoadModelError::ModelMissing { .. } => "img.error.modelMissing",
            LoadModelError::ModelTooBig { .. } => "img.error.modelTooBig",
        }
    }
}

impl std::fmt::Display for LoadModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadModelError::ModelUnknown { id } => write!(f, "Unbekanntes Bildmodell: {id}"),
            LoadModelError::Busy => write!(f, "Es läuft bereits ein Bild-Job"),
            LoadModelError::EngineBusy => write!(f, "Die Engine lädt noch"),
            LoadModelError::ComfyCheckpoint { name } => {
                write!(f, "Unbekannter ComfyUI-Checkpoint: {name}")
            }
            LoadModelError::ComfyOffline => write!(f, "ComfyUI ist nicht erreichbar"),
            LoadModelError::EngineMissing { id } => write!(f, "Engine fehlt: {id}"),
            LoadModelError::ModelMissing { id } => write!(f, "Modell fehlt: {id}"),
            LoadModelError::ModelTooBig { id } => write!(f, "Modell zu groß: {id}"),
        }
    }
}

impl std::error::Error for LoadModelError {}

/// Fehler von [`ensure_dirs`] und [`save_image_settings`]: entweder die
/// Prüfung der Einstellungen oder das Dateisystem.
#[derive(Debug)]
pub enum OrchestrationError {
    /// Guard aus [`crate::image_service`] (Pfad/URL).
    Settings(ImageServiceError),
    /// `mkdir -p` der Bildordner.
    Io(io::Error),
}

impl std::fmt::Display for OrchestrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OrchestrationError::Settings(err) => err.fmt(f),
            OrchestrationError::Io(err) => write!(f, "Ordner anlegen fehlgeschlagen: {err}"),
        }
    }
}

impl std::error::Error for OrchestrationError {}

impl From<ImageServiceError> for OrchestrationError {
    fn from(err: ImageServiceError) -> Self {
        OrchestrationError::Settings(err)
    }
}

impl From<io::Error> for OrchestrationError {
    fn from(err: io::Error) -> Self {
        OrchestrationError::Io(err)
    }
}

/* ------------------------------- Helfer -------------------------------- */

/// Serialisiert eigene Typen; für `Serialize`-Typen dieses Moduls und die
/// Katalogtypen kann das nicht scheitern.
fn to_json<T: Serialize + ?Sized>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn option_json<T: Serialize>(value: &Option<T>) -> Value {
    match value {
        Some(inner) => to_json(inner),
        None => Value::Null,
    }
}

/// Log-Zeilen als JSON-Array — Eingabeform für `engine_logs`/`job_activity`.
fn logs_value(logs: &[String]) -> Value {
    Value::Array(logs.iter().cloned().map(Value::String).collect())
}

/// Eintrag aus `listInstalledEngines()` per Engine-ID.
fn installed_engine<'a>(installed: &'a [Value], engine_id: &str) -> Option<&'a Value> {
    installed
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(engine_id))
}

/// Ist `path` ein Ordner? (JS: `fsp.stat(...).isDirectory()`)
fn is_dir(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.is_dir())
        .unwrap_or(false)
}

/* -------------------------------- status ------------------------------- */

/// `status()`: reiner Zustands-Snapshot für die Oberfläche.
///
/// `settings` ersetzt den `imageSettings()`-Aufruf im Original (die ComfyUI-URL
/// fällt auf die Einstellung zurück, wenn der Zustand keine kennt) und liefert
/// die drei Ordnerpfade.
pub fn status(state: &ImageServiceState, settings: &ImageSettings) -> Value {
    let logs = logs_value(&state.engine.logs);

    // `engine: { …, logs: engineLogs(state.engine) }`
    let mut engine = state.engine.clone();
    engine.logs = engine_logs(Some(&logs));

    // `job: publicJob(state.job)` — Aktivität kommt aus den Engine-Logs.
    let activity = job_activity(Some(&logs));

    let mut comfy = Map::new();
    comfy.insert(
        "url".into(),
        Value::String(if state.comfy.url.is_empty() {
            settings.comfy.url.clone()
        } else {
            state.comfy.url.clone()
        }),
    );
    comfy.insert("dir".into(), Value::String(state.comfy.dir.clone()));
    comfy.insert("online".into(), Value::Bool(state.comfy.online));
    comfy.insert("version".into(), option_json(&state.comfy.version));
    comfy.insert("checkpoints".into(), to_json(&state.comfy.checkpoints));
    comfy.insert("error".into(), option_json(&state.comfy.error));

    let mut paths = settings.paths.to_map();
    paths.insert("freeDiskGB".into(), option_json(&state.free_disk_gb));

    let mut out = Map::new();
    out.insert("engine".into(), to_json(&engine));
    out.insert(
        "job".into(),
        public_job(state.job.as_ref(), activity).unwrap_or(Value::Null),
    );
    out.insert(
        "download".into(),
        public_download(state.download.as_ref()).unwrap_or(Value::Null),
    );
    out.insert("comfy".into(), Value::Object(comfy));
    out.insert("paths".into(), Value::Object(paths));
    out.insert(
        "galleryVersion".into(),
        Value::String(state.gallery_version.clone()),
    );
    Value::Object(out)
}

/* -------------------------------- catalog ------------------------------ */

/// Die von außen beschafften Fakten für [`catalog`].
///
/// Im JS holt `catalog()` sie selbst (`scanHardware`, `listInstalledEngines`,
/// `diskFreeGB`, `comfyProbe`, `galleryList`); hier sind es Parameter, damit
/// der Aufrufer Hardware-Scan und HTTP unter seiner Kontrolle behält.
pub struct CatalogInput<'a> {
    pub settings: &'a ImageSettings,
    /// Ergebnis von `scanHardware()`.
    pub hardware: Option<&'a HwInfo>,
    /// Ergebnis von `listInstalledEngines(backendsDir)`.
    pub installed_engines: &'a [Value],
    /// Ergebnis von `diskFreeGB(imagesDir)`.
    pub free_disk_gb: Option<f64>,
    /// Ergebnis von `comfyProbe(comfy.url)`.
    pub comfy: &'a ComfyState,
    /// Ergebnis von `galleryList(imagesDir, 24)`.
    pub gallery: &'a [GalleryItem],
}

/// `catalog()`: Engines, Modelle, ComfyUI-Stand, Hardware, Galerie und Status
/// in einem Objekt — und die Zustandsfelder, die das JS dabei mitschreibt.
pub fn catalog(state: &mut ImageServiceState, input: CatalogInput<'_>) -> Value {
    let settings = input.settings;
    let hardware = input.hardware;

    // `state.freeDiskGB = freeDiskGB; state.comfy = {...state.comfy, ...comfy}`
    state.free_disk_gb = input.free_disk_gb;
    state.comfy = input.comfy.clone();
    state.gallery_version = image_download::gallery_version(input.gallery);

    let recommendation = image_logic::recommend_engine(hardware);
    let mut engines = Vec::new();
    for entry in image_logic::engines() {
        let is_comfy = entry.id == COMFY_ENGINE;
        let manifest = installed_engine(input.installed_engines, &entry.id);
        let mut out = Map::new();
        out.insert("id".into(), Value::String(entry.id.clone()));
        out.insert("name".into(), Value::String(entry.name.clone()));
        out.insert("kind".into(), Value::String(entry.kind.clone()));
        out.insert(
            "runtimeKey".into(),
            Value::String(entry.runtime_key.clone()),
        );
        out.insert("approxMB".into(), option_json(&entry.approx_mb));
        out.insert("descKey".into(), option_json(&entry.desc_key));
        out.insert("useKey".into(), option_json(&entry.use_key));
        out.insert("whyKey".into(), option_json(&entry.why_key));
        out.insert("noteKey".into(), option_json(&entry.note_key));
        out.insert(
            "recommended".into(),
            Value::Bool(entry.id == recommendation.primary),
        );
        // `available: entry.id === 'comfyui' ? true : !!assetPattern(entry.id)`
        out.insert(
            "available".into(),
            Value::Bool(is_comfy || image_logic::asset_pattern(&entry.id, None, None).is_some()),
        );
        // `installed: entry.id === 'comfyui' ? comfy.online : manifestById.has(...)`
        out.insert(
            "installed".into(),
            Value::Bool(if is_comfy {
                input.comfy.online
            } else {
                manifest.is_some()
            }),
        );
        out.insert("manifest".into(), manifest.cloned().unwrap_or(Value::Null));
        engines.push(Value::Object(out));
    }

    // `recommendModels(hw, {includeUncensored, freeDiskGB}).slice(0, 3)`
    let recommended: Vec<String> = image_logic::recommend_models(
        hardware,
        RecommendOptions {
            include_uncensored: settings.adult_confirmed,
            free_disk_gb: input.free_disk_gb,
        },
    )
    .into_iter()
    .take(3)
    .map(|item| item.id)
    .collect();

    let mut models = Vec::new();
    for raw in image_logic::models_json() {
        let Some(id) = raw.get("id").and_then(Value::as_str) else {
            continue;
        };
        // `{...entry, fit, installed, recommended, recommendedWorkflow, workflows}`
        let mut out = raw.as_object().cloned().unwrap_or_default();
        out.insert(
            "fit".into(),
            to_json(&image_logic::evaluate_model_fit(
                id,
                hardware,
                input.free_disk_gb,
            )),
        );
        out.insert(
            "installed".into(),
            Value::Bool(image_download::is_model_installed(
                &settings.paths.models_dir,
                id,
            )),
        );
        out.insert(
            "recommended".into(),
            Value::Bool(recommended.iter().any(|entry| entry == id)),
        );
        out.insert(
            "recommendedWorkflow".into(),
            option_json(&image_logic::recommended_workflow(id, hardware)),
        );
        out.insert("workflows".into(), to_json(&image_logic::workflows_for(id)));
        models.push(Value::Object(out));
    }

    let mut paths = settings.paths.to_map();
    paths.insert("freeDiskGB".into(), option_json(&input.free_disk_gb));

    let mut image_settings_out = Map::new();
    image_settings_out.insert(
        "adultConfirmed".into(),
        Value::Bool(settings.adult_confirmed),
    );
    image_settings_out.insert("engineId".into(), option_json(&settings.engine_id));
    image_settings_out.insert("modelId".into(), option_json(&settings.model_id));
    image_settings_out.insert("workflowId".into(), option_json(&settings.workflow_id));
    image_settings_out.insert("params".into(), Value::Object(settings.params.clone()));

    let mut out = Map::new();
    out.insert("engines".into(), Value::Array(engines));
    out.insert("models".into(), Value::Array(models));
    out.insert("comfy".into(), to_json(input.comfy));
    out.insert("paths".into(), Value::Object(paths));
    out.insert("settings".into(), Value::Object(image_settings_out));
    out.insert(
        "hardware".into(),
        to_json(&image_logic::hardware_budget(hardware)),
    );
    out.insert(
        "recommendedEngine".into(),
        Value::String(recommendation.primary),
    );
    out.insert(
        "recommendedReason".into(),
        Value::String(recommendation.reason_key),
    );
    out.insert(
        "recommendedModelIds".into(),
        Value::Array(recommended.into_iter().map(Value::String).collect()),
    );
    out.insert("status".into(), status(state, settings));
    out.insert("gallery".into(), to_json(input.gallery));
    out.insert(
        "galleryVersion".into(),
        Value::String(state.gallery_version.clone()),
    );
    Value::Object(out)
}

/* ------------------------------- loadModel ----------------------------- */

/// Die Fakten, die `loadModel(modelId)` im JS selbst beschafft.
pub struct LoadModelRequest<'a> {
    pub model_id: &'a str,
    /// `state.engine` — für den `engineBusy`-Guard.
    pub engine: &'a EngineState,
    /// `state.job` — für den `busy`-Guard.
    pub job: Option<&'a Value>,
    pub settings: &'a ImageSettings,
    /// Ergebnis von `scanHardware()`.
    pub hardware: Option<&'a HwInfo>,
    /// `state.freeDiskGB` (frisch bestimmt vor dem Laden).
    pub free_disk_gb: Option<f64>,
    /// Ergebnis von `listInstalledEngines(backendsDir)`.
    pub installed_engines: &'a [Value],
    /// Ergebnis von `refreshComfy(cfg.comfy.url)`.
    pub comfy: &'a ComfyState,
    /// `Date.now()` in Millisekunden — die Uhr gibt der Aufrufer vor.
    pub now_ms: f64,
}

/// Ergebnis von [`load_model`]: der anzuwendende Zustand plus der
/// Einstellungs-Patch für `saveImageSettings(...)`.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadOutcome {
    /// `true`, wenn die Laufzeit die Engine noch starten muss (`sd-cpp`).
    pub starting: bool,
    pub engine_id: String,
    pub model_id: String,
    /// Neuer Wert für `state.engine`.
    pub engine: EngineState,
    /// `saveImageSettings(...)`-Patch des jeweiligen Zweigs.
    pub settings_patch: Map<String, Value>,
}

impl LoadOutcome {
    /// Die Antwort, die der IPC-Handler zurückgibt (`{starting, engineId, modelId}`).
    pub fn result(&self) -> Value {
        let mut out = Map::new();
        out.insert("starting".into(), Value::Bool(self.starting));
        out.insert("engineId".into(), Value::String(self.engine_id.clone()));
        out.insert("modelId".into(), Value::String(self.model_id.clone()));
        Value::Object(out)
    }
}

/// Baut den Engine-Zustand eines laufenden In-Process-Backends (`tela`,
/// `ncnn-h3`) beziehungsweise eines geprüften ComfyUI-Checkpoints.
fn running_engine(
    engine_id: &str,
    model_id: &str,
    model_name: &str,
    url: Option<String>,
    phase: Option<&str>,
    now_ms: f64,
) -> EngineState {
    EngineState {
        state: EngineRunState::Running,
        engine_id: Some(engine_id.to_string()),
        model_id: Some(model_id.to_string()),
        model_name: Some(model_name.to_string()),
        port: None,
        url,
        error: None,
        logs: Vec::new(),
        started_at: Some(now_ms),
        phase: phase.map(str::to_string),
    }
}

/// Form des `workflowId` im Einstellungs-Patch — das JS setzt den Schlüssel
/// je Zweig unterschiedlich (gar nicht, `null` oder mit Wert).
#[derive(Debug, Clone, Copy)]
enum WorkflowPatch<'a> {
    Absent,
    Null,
    Named(&'a str),
}

/// `recommendedWorkflow(...)` in Patch-Form: `undefined` fällt im JS beim
/// Serialisieren weg, deshalb `Absent` statt `null`.
fn workflow_patch(workflow: Option<&str>) -> WorkflowPatch<'_> {
    match workflow {
        Some(id) => WorkflowPatch::Named(id),
        None => WorkflowPatch::Absent,
    }
}

fn settings_patch(
    engine_id: &str,
    model_id: &str,
    workflow: WorkflowPatch<'_>,
) -> Map<String, Value> {
    let mut patch = Map::new();
    patch.insert("engineId".into(), Value::String(engine_id.to_string()));
    patch.insert("modelId".into(), Value::String(model_id.to_string()));
    match workflow {
        // `saveImageSettings({engineId, modelId})` — kein `workflowId`-Schlüssel.
        WorkflowPatch::Absent => {}
        // `workflowId: null` (Checkpoint ohne Workflow).
        WorkflowPatch::Null => {
            patch.insert("workflowId".into(), Value::Null);
        }
        WorkflowPatch::Named(workflow_id) => {
            patch.insert("workflowId".into(), Value::String(workflow_id.to_string()));
        }
    }
    patch
}

/// `loadModel(modelId)`: Guards, Engine-Wahl nach Modelltyp und Plan für den
/// Start — **ohne** Prozess-Start.
///
/// Der Aufrufer stoppt vorher die laufende Engine (`stopEngine()` im Original)
/// und wendet danach [`LoadOutcome::engine`] sowie
/// [`LoadOutcome::settings_patch`] an. Bei `starting == true` startet er den
/// `sd-server` selbst; Port, URL und `phase` setzt dabei sein Spawn-Code.
pub fn load_model(request: &LoadModelRequest<'_>) -> Result<LoadOutcome, LoadModelError> {
    let model_id = request.model_id.trim();
    if model_id.is_empty() {
        return Err(LoadModelError::ModelUnknown {
            id: model_id.to_string(),
        });
    }
    if request
        .job
        .is_some_and(|job| job.get("state").and_then(Value::as_str) == Some("running"))
    {
        return Err(LoadModelError::Busy);
    }
    if request.engine.state == EngineRunState::Loading {
        return Err(LoadModelError::EngineBusy);
    }

    // `ckpt:<name>` — ComfyUI muss laufen und den Checkpoint kennen.
    if let Some(rest) = model_id.strip_prefix(CKPT_PREFIX) {
        let name = rest.trim();
        if name.is_empty() {
            return Err(LoadModelError::ComfyCheckpoint {
                name: model_id.to_string(),
            });
        }
        let comfy = request.comfy;
        if !comfy.online {
            return Err(LoadModelError::ComfyOffline);
        }
        if !comfy.checkpoints.is_empty() && !comfy.checkpoints.iter().any(|item| item == name) {
            return Err(LoadModelError::ComfyCheckpoint {
                name: name.to_string(),
            });
        }
        let full_id = format!("{CKPT_PREFIX}{name}");
        return Ok(LoadOutcome {
            starting: false,
            engine_id: COMFY_ENGINE.to_string(),
            model_id: full_id.clone(),
            engine: running_engine(
                COMFY_ENGINE,
                &full_id,
                name,
                Some(comfy.url.clone()),
                None,
                request.now_ms,
            ),
            settings_patch: settings_patch(COMFY_ENGINE, &full_id, WorkflowPatch::Null),
        });
    }

    let Some(entry) = image_logic::model(model_id) else {
        return Err(LoadModelError::ModelUnknown {
            id: model_id.to_string(),
        });
    };
    let models_dir = &request.settings.paths.models_dir;

    // tela: eigenes Backend, läuft im Electron-Prozess, braucht nur den Ordner.
    if entry.engine == TELA_ENGINE {
        if installed_engine(request.installed_engines, TELA_ENGINE).is_none() {
            return Err(LoadModelError::EngineMissing {
                id: TELA_ENGINE.to_string(),
            });
        }
        if !is_dir(&models_dir.join(model_id)) {
            return Err(LoadModelError::ModelMissing {
                id: entry.name.clone(),
            });
        }
        let workflow = image_logic::recommended_workflow(model_id, request.hardware);
        return Ok(LoadOutcome {
            starting: false,
            engine_id: TELA_ENGINE.to_string(),
            model_id: model_id.to_string(),
            engine: running_engine(
                TELA_ENGINE,
                model_id,
                &entry.name,
                None,
                Some("ready"),
                request.now_ms,
            ),
            settings_patch: settings_patch(
                TELA_ENGINE,
                model_id,
                workflow_patch(workflow.as_deref()),
            ),
        });
    }

    // ncnn-h3: dasselbe, nur mit dem `h3image`-Unterordner.
    if entry.engine == NCNN_ENGINE {
        if installed_engine(request.installed_engines, NCNN_ENGINE).is_none() {
            return Err(LoadModelError::EngineMissing {
                id: entry.engine.clone(),
            });
        }
        if !is_dir(&models_dir.join(model_id).join("h3image")) {
            return Err(LoadModelError::ModelMissing {
                id: entry.name.clone(),
            });
        }
        let workflow = image_logic::recommended_workflow(model_id, request.hardware);
        return Ok(LoadOutcome {
            starting: false,
            engine_id: NCNN_ENGINE.to_string(),
            model_id: model_id.to_string(),
            engine: running_engine(
                NCNN_ENGINE,
                model_id,
                &entry.name,
                None,
                None,
                request.now_ms,
            ),
            settings_patch: settings_patch(
                NCNN_ENGINE,
                model_id,
                workflow_patch(workflow.as_deref()),
            ),
        });
    }

    if entry.engine != SD_ENGINE {
        return Err(LoadModelError::ModelUnknown {
            id: model_id.to_string(),
        });
    }

    // `startSd`-Vorbedingungen — hier synchron geprüft, siehe Modul-Doku.
    if installed_engine(request.installed_engines, SD_ENGINE).is_none() {
        return Err(LoadModelError::EngineMissing {
            id: "stable-diffusion.cpp".to_string(),
        });
    }
    if !image_download::is_model_installed(models_dir, model_id) {
        return Err(LoadModelError::ModelMissing {
            id: entry.name.clone(),
        });
    }
    let fit = image_logic::evaluate_model_fit(model_id, request.hardware, request.free_disk_gb);
    if fit.verdict == image_logic::Verdict::TooBig {
        return Err(LoadModelError::ModelTooBig {
            id: entry.name.clone(),
        });
    }

    Ok(LoadOutcome {
        starting: true,
        engine_id: SD_ENGINE.to_string(),
        model_id: model_id.to_string(),
        engine: EngineState {
            state: EngineRunState::Loading,
            engine_id: Some(SD_ENGINE.to_string()),
            model_id: Some(model_id.to_string()),
            model_name: Some(entry.name.clone()),
            started_at: Some(request.now_ms),
            ..EngineState::default()
        },
        // `saveImageSettings({engineId, modelId})` — den Workflow setzt erst
        // `startSd` nach erfolgreichem Hochfahren.
        settings_patch: settings_patch(SD_ENGINE, model_id, WorkflowPatch::Absent),
    })
}

/* --------------------------------- unload ------------------------------ */

/// Ergebnis von [`unload`]: Antwort für den IPC-Handler und der
/// Einstellungs-Patch, den der Aufrufer speichert.
#[derive(Debug, Clone, PartialEq)]
pub struct UnloadOutcome {
    pub unloaded: bool,
    pub settings_patch: Map<String, Value>,
}

impl UnloadOutcome {
    /// Die Antwort, die der IPC-Handler zurückgibt (`{unloaded: true}`).
    pub fn result(&self) -> Value {
        let mut out = Map::new();
        out.insert("unloaded".into(), Value::Bool(self.unloaded));
        Value::Object(out)
    }
}

/// `unload()`: Engine-Zustand zurücksetzen und das Modell aus den
/// Einstellungen nehmen. Das Stoppen des Prozesses macht der Aufrufer
/// (`stopEngine()` im Original).
pub fn unload(state: &mut ImageServiceState) -> UnloadOutcome {
    state.engine = EngineState::default();
    let mut patch = Map::new();
    patch.insert("engineId".into(), Value::Null);
    patch.insert("modelId".into(), Value::Null);
    patch.insert("workflowId".into(), Value::Null);
    UnloadOutcome {
        unloaded: true,
        settings_patch: patch,
    }
}

/* ----------------------- Ordner und Einstellungen ---------------------- */

/// `ensureDirs()`: legt die drei Bildordner an und gibt sie zurück.
pub fn ensure_dirs(settings: &ImageSettings) -> Result<ImagePaths, OrchestrationError> {
    let paths = &settings.paths;
    for dir in [&paths.models_dir, &paths.backends_dir, &paths.images_dir] {
        std::fs::create_dir_all(dir)?;
    }
    Ok(paths.clone())
}

/// `saveImageSettings(patch)`: Merge samt Guards, Ordner anlegen, aufgelöste
/// Einstellungen zurückgeben. Das Schreiben übernimmt der Aufrufer.
pub fn save_image_settings(
    previous: &Value,
    patch: &Value,
    data_dir: impl AsRef<Path>,
) -> Result<ImageSettings, OrchestrationError> {
    let data_dir = data_dir.as_ref();
    let next = merge_image_settings(previous, patch, data_dir)?;
    let resolved = image_settings(&Value::Object(next), data_dir);
    ensure_dirs(&resolved)?;
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_logic::GpuInfo;
    use serde_json::json;
    use std::path::PathBuf;

    fn data_dir() -> PathBuf {
        PathBuf::from("/srv/modelharbor/data")
    }

    /// Eindeutiger Testordner unter `TMPDIR`.
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "harbor-img-svc4-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|delta| delta.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("Testordner");
        dir
    }

    fn settings_at(root: &Path) -> ImageSettings {
        image_settings(&json!({}), root)
    }

    fn clean_hw() -> HwInfo {
        HwInfo::default()
    }

    fn strong_hw() -> HwInfo {
        HwInfo {
            gpus: vec![GpuInfo {
                name: Some("RTX 4090".to_string()),
                vendor: Some("nvidia".to_string()),
                vram_gb: Some(24.0),
            }],
            total_mem_gb: Some(64.0),
            platform: Some("linux".to_string()),
            arch: Some("x64".to_string()),
        }
    }

    fn manifest(engine_id: &str) -> Value {
        json!({ "id": engine_id, "serverPath": "/opt/modelharbor/bin/server" })
    }

    /// Legt die Gewichte eines sd-cpp-Modells als leere Dateien an, damit
    /// `is_model_installed` sie findet.
    fn install_model(models_dir: &Path, model_id: &str) {
        let entry = image_logic::model(model_id).expect("Modell im Katalog");
        let dir = models_dir.join(model_id);
        std::fs::create_dir_all(&dir).expect("Modellordner");
        for component in &entry.components {
            let base = component.base.clone().unwrap_or_default();
            let file = if base.contains('/') {
                base.rsplit('/').next().unwrap_or(&base).to_string()
            } else {
                base.clone()
            };
            std::fs::write(dir.join(file), b"x").expect("Gewichte");
        }
    }

    fn loading_engine() -> EngineState {
        EngineState {
            state: EngineRunState::Loading,
            engine_id: Some(SD_ENGINE.to_string()),
            ..EngineState::default()
        }
    }

    /* -------------------------------- status ------------------------------- */

    #[test]
    fn status_liefert_engine_job_download_und_pfade() {
        let settings = image_settings(
            &json!({ "paths": { "imagesDir": "/srv/gallery" } }),
            data_dir(),
        );
        let state = ImageServiceState {
            engine: EngineState {
                state: EngineRunState::Running,
                engine_id: Some("sd-cpp".to_string()),
                model_id: Some("sdxl-turbo".to_string()),
                model_name: Some("SDXL Turbo".to_string()),
                port: Some(10120),
                url: Some("http://127.0.0.1:10120".to_string()),
                logs: vec!["ready".to_string()],
                started_at: Some(1_700_000_000_000.0),
                ..EngineState::default()
            },
            free_disk_gb: Some(120.5),
            gallery_version: "3:1700000000000".to_string(),
            ..ImageServiceState::default()
        };

        let value = status(&state, &settings);
        assert_eq!(value["engine"]["state"], json!("running"));
        assert_eq!(value["engine"]["engineId"], json!("sd-cpp"));
        assert_eq!(value["engine"]["modelName"], json!("SDXL Turbo"));
        assert_eq!(value["engine"]["port"], json!(10120));
        assert_eq!(value["engine"]["phase"], Value::Null);
        assert_eq!(value["engine"]["logs"], json!(["ready"]));
        assert_eq!(value["job"], Value::Null);
        assert_eq!(value["download"], Value::Null);
        assert_eq!(value["paths"]["imagesDir"], json!("/srv/gallery"));
        assert_eq!(value["paths"]["freeDiskGB"], json!(120.5));
        assert_eq!(value["galleryVersion"], json!("3:1700000000000"));
    }

    #[test]
    fn status_kappt_engine_logs_auf_vierzig_zeilen() {
        let settings = settings_at(&data_dir());
        let logs: Vec<String> = (0..50).map(|index| format!("zeile-{index}")).collect();
        let state = ImageServiceState {
            engine: EngineState {
                logs,
                state: EngineRunState::Running,
                ..EngineState::default()
            },
            ..ImageServiceState::default()
        };

        let value = status(&state, &settings);
        let lines = value["engine"]["logs"].as_array().expect("Log-Array");
        assert_eq!(lines.len(), 40);
        assert_eq!(lines[0], json!("zeile-10"));
        assert_eq!(lines[39], json!("zeile-49"));
    }

    #[test]
    fn status_comfy_url_faellt_auf_die_einstellung_zurueck() {
        let settings = image_settings(
            &json!({ "comfy": { "url": "http://127.0.0.1:9999" } }),
            data_dir(),
        );
        let state = ImageServiceState::default();

        let value = status(&state, &settings);
        assert_eq!(value["comfy"]["url"], json!("http://127.0.0.1:9999"));
        assert_eq!(value["comfy"]["online"], json!(false));
        assert_eq!(value["comfy"]["checkpoints"], json!([]));
        assert_eq!(value["comfy"]["version"], Value::Null);
    }

    #[test]
    fn status_uebernimmt_job_aktivitaet_und_download() {
        let settings = settings_at(&data_dir());
        let state = ImageServiceState {
            engine: EngineState {
                state: EngineRunState::Running,
                logs: vec!["step 3/20 - 1.5it/s".to_string()],
                ..EngineState::default()
            },
            job: Some(json!({
                "id": "job-1",
                "state": "running",
                "percent": 41.6,
                "prompt": "katze",
                "startedAt": 1_700_000_000_000.0,
                "modelId": "sdxl-turbo",
                "engineId": "sd-cpp"
            })),
            download: Some(json!({ "kind": "model", "modelId": "sd-1.5", "state": "running" })),
            ..ImageServiceState::default()
        };

        let value = status(&state, &settings);
        // `Math.round(41.6)` → 42; die Portierung führt gerundete Prozente als
        // `f64` (siehe die Tests zu `public_job` in `image_service.rs`).
        assert_eq!(value["job"]["percent"], json!(42.0));
        assert_eq!(value["job"]["speed"], json!(1.5));
        assert_eq!(value["job"]["lastLog"], json!("step 3/20 - 1.5it/s"));
        assert_eq!(value["download"]["percent"], json!(0.0));
        assert_eq!(value["download"]["state"], json!("running"));
    }

    /* -------------------------------- catalog ------------------------------ */

    fn catalog_input<'a>(
        settings: &'a ImageSettings,
        hardware: &'a HwInfo,
        installed: &'a [Value],
        gallery: &'a [GalleryItem],
        comfy: &'a ComfyState,
    ) -> CatalogInput<'a> {
        CatalogInput {
            settings,
            hardware: Some(hardware),
            installed_engines: installed,
            free_disk_gb: Some(200.0),
            comfy,
            gallery,
        }
    }

    #[test]
    fn catalog_liefert_engines_modelle_und_empfehlungen() {
        let settings = settings_at(&data_dir());
        let hardware = strong_hw();
        let installed = vec![manifest(SD_ENGINE)];
        let comfy = ComfyState {
            url: "http://127.0.0.1:8188".to_string(),
            dir: "/opt/ComfyUI".to_string(),
            online: true,
            ..ComfyState::default()
        };
        let mut state = ImageServiceState::default();

        let value = catalog(
            &mut state,
            catalog_input(&settings, &hardware, &installed, &[], &comfy),
        );

        let engines = value["engines"].as_array().expect("Engines");
        assert_eq!(engines.len(), image_logic::engines().len());
        assert_eq!(engines[0]["id"], json!("sd-cpp"));
        assert_eq!(engines[0]["recommended"], json!(true));
        assert_eq!(engines[0]["installed"], json!(true));
        assert_eq!(
            engines[0]["manifest"]["serverPath"],
            json!("/opt/modelharbor/bin/server")
        );
        assert_eq!(engines[0]["approxMB"], json!(45.0));

        let models = value["models"].as_array().expect("Modelle");
        assert_eq!(models.len(), image_logic::models().len());
        assert_eq!(value["recommendedEngine"], json!("sd-cpp"));
        assert_eq!(value["recommendedReason"], json!("img.why.sdCppVulkan"));
        assert_eq!(
            value["recommendedModelIds"].as_array().map(Vec::len),
            Some(3)
        );
        assert_eq!(value["hardware"]["vramGB"], json!(24.0));
        assert_eq!(value["hardware"]["ramGB"], json!(64.0));
    }

    #[test]
    fn catalog_markiert_comfyui_als_installiert_wenn_online() {
        let settings = settings_at(&data_dir());
        let hardware = clean_hw();
        let offline = ComfyState::default();
        let online = ComfyState {
            online: true,
            ..ComfyState::default()
        };
        let mut state = ImageServiceState::default();

        let offline_value = catalog(
            &mut state,
            catalog_input(&settings, &hardware, &[], &[], &offline),
        );
        let comfy_entry = offline_value["engines"]
            .as_array()
            .expect("Engines")
            .iter()
            .find(|entry| entry["id"] == json!(COMFY_ENGINE))
            .cloned()
            .expect("ComfyUI-Engine");
        assert_eq!(comfy_entry["available"], json!(true));
        assert_eq!(comfy_entry["installed"], json!(false));
        assert_eq!(comfy_entry["manifest"], Value::Null);

        let online_value = catalog(
            &mut state,
            catalog_input(&settings, &hardware, &[], &[], &online),
        );
        let comfy_entry = online_value["engines"]
            .as_array()
            .expect("Engines")
            .iter()
            .find(|entry| entry["id"] == json!(COMFY_ENGINE))
            .cloned()
            .expect("ComfyUI-Engine");
        assert_eq!(comfy_entry["installed"], json!(true));
    }

    #[test]
    fn catalog_modelle_tragen_fit_installiert_und_workflows() {
        let root = temp_dir("catalog-models");
        let settings = settings_at(&root);
        install_model(&settings.paths.models_dir, "sd-1.5");
        let hardware = strong_hw();
        let comfy = ComfyState::default();
        let mut state = ImageServiceState::default();

        let value = catalog(
            &mut state,
            catalog_input(&settings, &hardware, &[], &[], &comfy),
        );
        let models = value["models"].as_array().expect("Modelle");
        let sd15 = models
            .iter()
            .find(|entry| entry["id"] == json!("sd-1.5"))
            .cloned()
            .expect("sd-1.5");
        assert_eq!(sd15["installed"], json!(true));
        assert_eq!(sd15["fit"]["verdict"], json!("gpu"));
        assert_eq!(sd15["fit"]["canRun"], json!(true));
        assert!(sd15["workflows"].as_array().is_some_and(|w| !w.is_empty()));
        assert!(sd15["recommendedWorkflow"].is_string());
        // Katalogfelder des Roh-JSON bleiben erhalten (Spread im JS).
        assert_eq!(sd15["engine"], json!(SD_ENGINE));
        assert_eq!(sd15["sizeGB"], json!(4.27));

        let tela = models
            .iter()
            .find(|entry| entry["id"] == json!("tela-fl2va"))
            .cloned()
            .expect("tela-fl2va");
        assert_eq!(tela["installed"], json!(false));
    }

    #[test]
    fn catalog_aktualisiert_zustand_mit_disk_comfy_und_gallery() {
        let settings = settings_at(&data_dir());
        let hardware = clean_hw();
        let comfy = ComfyState {
            url: "http://127.0.0.1:8188".to_string(),
            online: true,
            version: Some("0.3.40".to_string()),
            checkpoints: vec!["sd15.safetensors".to_string()],
            ..ComfyState::default()
        };
        let mut state = ImageServiceState::default();

        let value = catalog(
            &mut state,
            catalog_input(&settings, &hardware, &[], &[], &comfy),
        );

        assert_eq!(state.free_disk_gb, Some(200.0));
        assert_eq!(state.comfy, comfy);
        // Leere Galerie: `list.length + ':' + Math.round(newest)` = "0:0".
        assert_eq!(state.gallery_version, "0:0");
        assert_eq!(value["galleryVersion"], json!("0:0"));
        assert_eq!(value["comfy"]["version"], json!("0.3.40"));
        assert_eq!(value["paths"]["freeDiskGB"], json!(200.0));
        assert_eq!(
            value["status"]["comfy"]["checkpoints"],
            json!(["sd15.safetensors"])
        );
    }

    #[test]
    fn catalog_nutzt_die_js_feldnamen_im_fit() {
        let settings = settings_at(&data_dir());
        let hardware = clean_hw();
        let comfy = ComfyState::default();
        let mut state = ImageServiceState::default();

        let value = catalog(
            &mut state,
            catalog_input(&settings, &hardware, &[], &[], &comfy),
        );
        let model = value["models"]
            .as_array()
            .expect("Modelle")
            .iter()
            .find(|entry| entry["id"] == json!("sd-1.5"))
            .cloned()
            .expect("sd-1.5");
        // Ohne GPU und mit 8 GB RAM ist sd-1.5 zu groß — die Feldnamen müssen
        // trotzdem die der Oberfläche sein (`vramGB`, `needRamGB`, …).
        assert_eq!(model["fit"]["verdict"], json!("too-big"));
        assert_eq!(model["fit"]["vramGB"], json!(0.0));
        assert_eq!(model["fit"]["needVramGB"], json!(4.0));
        assert_eq!(model["fit"]["needRamGB"], json!(6.0));
        assert_eq!(model["fit"]["freeDiskGB"], json!(200.0));
        assert_eq!(model["fit"]["vars"]["vram"], json!(0.0));
    }

    /* ------------------------------- loadModel ----------------------------- */

    fn request<'a>(
        model_id: &'a str,
        settings: &'a ImageSettings,
        hardware: &'a HwInfo,
        installed: &'a [Value],
        comfy: &'a ComfyState,
    ) -> LoadModelRequest<'a> {
        LoadModelRequest {
            model_id,
            engine: &EMPTY_ENGINE,
            job: None,
            settings,
            hardware: Some(hardware),
            free_disk_gb: Some(200.0),
            installed_engines: installed,
            comfy,
            now_ms: 1_700_000_000_000.0,
        }
    }

    /// Statischer „gestoppter" Engine-Zustand für die Request-Fixture.
    static EMPTY_ENGINE: EngineState = EngineState {
        state: EngineRunState::Stopped,
        engine_id: None,
        model_id: None,
        model_name: None,
        port: None,
        url: None,
        error: None,
        logs: Vec::new(),
        started_at: None,
        phase: None,
    };

    #[test]
    fn load_model_lehnt_leere_id_ab() {
        let settings = settings_at(&data_dir());
        let hardware = strong_hw();
        let comfy = ComfyState::default();
        let error =
            load_model(&request("   ", &settings, &hardware, &[], &comfy)).expect_err("leere ID");
        assert_eq!(error, LoadModelError::ModelUnknown { id: String::new() });
        assert_eq!(error.code(), "img.error.modelUnknown");
    }

    #[test]
    fn load_model_lehnt_laufenden_job_ab() {
        let settings = settings_at(&data_dir());
        let hardware = strong_hw();
        let comfy = ComfyState::default();
        let running_job = json!({ "state": "running" });
        let mut req = request("sd-1.5", &settings, &hardware, &[], &comfy);
        req.job = Some(&running_job);

        assert_eq!(load_model(&req), Err(LoadModelError::Busy));
    }

    #[test]
    fn load_model_lehnt_ladende_engine_ab() {
        let settings = settings_at(&data_dir());
        let hardware = strong_hw();
        let comfy = ComfyState::default();
        let engine = loading_engine();
        let mut req = request("sd-1.5", &settings, &hardware, &[], &comfy);
        req.engine = &engine;

        assert_eq!(load_model(&req), Err(LoadModelError::EngineBusy));
    }

    #[test]
    fn load_model_nimmt_comfy_checkpoint_ohne_engine_start() {
        let settings = settings_at(&data_dir());
        let hardware = strong_hw();
        let comfy = ComfyState {
            url: "http://127.0.0.1:8188".to_string(),
            online: true,
            checkpoints: vec!["sd15.safetensors".to_string()],
            ..ComfyState::default()
        };

        let outcome = load_model(&request(
            " ckpt:sd15.safetensors ",
            &settings,
            &hardware,
            &[],
            &comfy,
        ))
        .expect("Checkpoint vorhanden");

        assert!(!outcome.starting);
        assert_eq!(outcome.engine_id, COMFY_ENGINE);
        assert_eq!(outcome.model_id, "ckpt:sd15.safetensors");
        assert_eq!(outcome.engine.state, EngineRunState::Running);
        assert_eq!(outcome.engine.engine_id.as_deref(), Some(COMFY_ENGINE));
        assert_eq!(
            outcome.engine.model_name.as_deref(),
            Some("sd15.safetensors")
        );
        assert_eq!(outcome.engine.url.as_deref(), Some("http://127.0.0.1:8188"));
        assert_eq!(outcome.engine.started_at, Some(1_700_000_000_000.0));
        assert_eq!(outcome.settings_patch.get("workflowId"), Some(&Value::Null));
        assert_eq!(outcome.result()["starting"], json!(false));
    }

    #[test]
    fn load_model_lehnt_offline_comfy_und_unbekannten_checkpoint_ab() {
        let settings = settings_at(&data_dir());
        let hardware = strong_hw();
        let offline = ComfyState::default();
        assert_eq!(
            load_model(&request(
                "ckpt:sd15.safetensors",
                &settings,
                &hardware,
                &[],
                &offline
            )),
            Err(LoadModelError::ComfyOffline)
        );

        let online = ComfyState {
            url: "http://127.0.0.1:8188".to_string(),
            online: true,
            checkpoints: vec!["anderer.safetensors".to_string()],
            ..ComfyState::default()
        };
        assert_eq!(
            load_model(&request(
                "ckpt:sd15.safetensors",
                &settings,
                &hardware,
                &[],
                &online
            )),
            Err(LoadModelError::ComfyCheckpoint {
                name: "sd15.safetensors".to_string()
            })
        );

        // `ckpt:` ohne Namen ist ebenfalls ein Checkpoint-Fehler.
        assert_eq!(
            load_model(&request("ckpt:  ", &settings, &hardware, &[], &online)),
            Err(LoadModelError::ComfyCheckpoint {
                name: "ckpt:".to_string()
            })
        );
    }

    #[test]
    fn load_model_startet_tela_modell_nur_mit_manifest_und_ordner() {
        let root = temp_dir("tela");
        let settings = settings_at(&root);
        let hardware = strong_hw();
        let comfy = ComfyState::default();
        let installed = vec![manifest(TELA_ENGINE)];

        assert_eq!(
            load_model(&request(
                "tela-fl2va",
                &settings,
                &hardware,
                &installed,
                &comfy
            )),
            Err(LoadModelError::ModelMissing {
                id: "MiniMax H3 FL2VA".to_string()
            })
        );

        std::fs::create_dir_all(root.join("image-models").join("tela-fl2va"))
            .expect("Modellordner");
        let outcome = load_model(&request(
            "tela-fl2va",
            &settings,
            &hardware,
            &installed,
            &comfy,
        ))
        .expect("tela-Modell");
        assert!(!outcome.starting);
        assert_eq!(outcome.engine.state, EngineRunState::Running);
        assert_eq!(outcome.engine.phase.as_deref(), Some("ready"));
        assert!(outcome
            .settings_patch
            .get("workflowId")
            .is_some_and(|v| v.is_string()));

        // Ohne Manifest fehlt die Engine.
        assert_eq!(
            load_model(&request("tela-fl2va", &settings, &hardware, &[], &comfy)),
            Err(LoadModelError::EngineMissing {
                id: TELA_ENGINE.to_string()
            })
        );
    }

    #[test]
    fn load_model_prueft_bei_ncnn_h3_den_h3image_ordner() {
        let root = temp_dir("ncnn");
        let settings = settings_at(&root);
        let hardware = clean_hw();
        let comfy = ComfyState::default();
        let installed = vec![manifest(NCNN_ENGINE)];

        assert_eq!(
            load_model(&request(
                "minimax-h3-ncnn",
                &settings,
                &hardware,
                &installed,
                &comfy
            )),
            Err(LoadModelError::ModelMissing {
                id: "MiniMax H3 Image".to_string()
            })
        );

        std::fs::create_dir_all(
            root.join("image-models")
                .join("minimax-h3-ncnn")
                .join("h3image"),
        )
        .expect("h3image");
        let outcome = load_model(&request(
            "minimax-h3-ncnn",
            &settings,
            &hardware,
            &installed,
            &comfy,
        ))
        .expect("ncnn-Modell");
        assert!(!outcome.starting);
        assert_eq!(outcome.engine_id, NCNN_ENGINE);
        assert_eq!(outcome.engine.phase, None);

        assert_eq!(
            load_model(&request(
                "minimax-h3-ncnn",
                &settings,
                &hardware,
                &[],
                &comfy
            )),
            Err(LoadModelError::EngineMissing {
                id: NCNN_ENGINE.to_string()
            })
        );
    }

    #[test]
    fn load_model_setzt_sd_cpp_auf_loading_und_meldet_starting() {
        let root = temp_dir("sdcpp");
        let settings = settings_at(&root);
        install_model(&settings.paths.models_dir, "z-image-turbo");
        let hardware = strong_hw();
        let comfy = ComfyState::default();
        let installed = vec![manifest(SD_ENGINE)];

        let outcome = load_model(&request(
            "z-image-turbo",
            &settings,
            &hardware,
            &installed,
            &comfy,
        ))
        .expect("sd-cpp-Modell");

        assert!(outcome.starting);
        assert_eq!(outcome.engine.state, EngineRunState::Loading);
        assert_eq!(outcome.engine.model_name.as_deref(), Some("Z-Image Turbo"));
        // Port und URL bestimmt erst der Spawn-Code.
        assert_eq!(outcome.engine.port, None);
        assert_eq!(outcome.engine.url, None);
        assert_eq!(outcome.engine.started_at, Some(1_700_000_000_000.0));
        assert_eq!(
            outcome.settings_patch.get("engineId"),
            Some(&json!(SD_ENGINE))
        );
        assert_eq!(
            outcome.settings_patch.get("modelId"),
            Some(&json!("z-image-turbo"))
        );
        assert_eq!(outcome.result()["starting"], json!(true));

        // Ohne installiertes Modell kein Start.
        let empty = temp_dir("sdcpp-leer");
        let empty_settings = settings_at(&empty);
        assert_eq!(
            load_model(&request(
                "z-image-turbo",
                &empty_settings,
                &hardware,
                &installed,
                &comfy
            )),
            Err(LoadModelError::ModelMissing {
                id: "Z-Image Turbo".to_string()
            })
        );
    }

    #[test]
    fn load_model_lehnt_zu_grosses_sd_modell_ab() {
        let root = temp_dir("sdcpp-fit");
        let settings = settings_at(&root);
        install_model(&settings.paths.models_dir, "z-image-turbo");
        let hardware = clean_hw();
        let comfy = ComfyState::default();
        let installed = vec![manifest(SD_ENGINE)];

        assert_eq!(
            load_model(&request(
                "z-image-turbo",
                &settings,
                &hardware,
                &installed,
                &comfy
            )),
            Err(LoadModelError::ModelTooBig {
                id: "Z-Image Turbo".to_string()
            })
        );
    }

    #[test]
    fn load_model_lehnt_unbekanntes_modell_ab() {
        let settings = settings_at(&data_dir());
        let hardware = strong_hw();
        let comfy = ComfyState::default();
        assert_eq!(
            load_model(&request("gibt-es-nicht", &settings, &hardware, &[], &comfy)),
            Err(LoadModelError::ModelUnknown {
                id: "gibt-es-nicht".to_string()
            })
        );
    }

    /* -------------------------------- unload ------------------------------- */

    #[test]
    fn unload_setzt_engine_zurueck_und_liefert_patch() {
        let mut state = ImageServiceState {
            engine: loading_engine(),
            free_disk_gb: Some(12.0),
            ..ImageServiceState::default()
        };

        let outcome = unload(&mut state);

        assert!(outcome.unloaded);
        assert_eq!(state.engine, EngineState::default());
        assert_eq!(state.free_disk_gb, Some(12.0));
        assert_eq!(outcome.settings_patch.get("engineId"), Some(&Value::Null));
        assert_eq!(outcome.settings_patch.get("modelId"), Some(&Value::Null));
        assert_eq!(outcome.settings_patch.get("workflowId"), Some(&Value::Null));
        assert_eq!(outcome.result(), json!({ "unloaded": true }));
    }

    /* ----------------------- Ordner und Einstellungen ---------------------- */

    #[test]
    fn ensure_dirs_legt_die_drei_bildordner_an() {
        let root = temp_dir("dirs");
        let settings = settings_at(&root);

        let paths = ensure_dirs(&settings).expect("Ordner anlegen");

        assert!(paths.models_dir.is_dir());
        assert!(paths.backends_dir.is_dir());
        assert!(paths.images_dir.is_dir());
    }

    #[test]
    fn save_image_settings_merged_und_legt_ordner_an() {
        let root = temp_dir("save");
        let models_dir = root.join("models");
        let patch = json!({
            "paths": { "modelsDir": models_dir.to_string_lossy() },
            "comfy": { "url": "http://127.0.0.1:8188" }
        });

        let resolved = save_image_settings(&json!({}), &patch, &root).expect("Patch gültig");

        assert_eq!(resolved.paths.models_dir, models_dir);
        assert_eq!(resolved.paths.images_dir, root.join("images"));
        assert_eq!(resolved.comfy.url, "http://127.0.0.1:8188");
        assert!(models_dir.is_dir());
        assert!(root.join("image-backends").is_dir());
        assert!(root.join("images").is_dir());

        // Der Guard greift vor jedem Ordneranlegen.
        let broken = json!({ "paths": { "imagesDir": "relativ/ordner" } });
        assert!(matches!(
            save_image_settings(&json!({}), &broken, &root),
            Err(OrchestrationError::Settings(ImageServiceError::InvalidPath))
        ));
    }

    #[test]
    fn save_image_settings_lehnt_nicht_http_comfy_url_ab() {
        let root = temp_dir("save-comfy");
        let broken = json!({ "comfy": { "url": "ftp://127.0.0.1:8188" } });
        assert!(matches!(
            save_image_settings(&json!({}), &broken, &root),
            Err(OrchestrationError::Settings(
                ImageServiceError::InvalidComfyUrl
            ))
        ));

        // Leere URL ist erlaubt (`if (nextComfy.url && !isHttpUrl(...))`) und
        // fällt beim Auflösen auf die Standard-URL aus `imageSettings()` zurück.
        let cleared = json!({ "comfy": { "url": "" } });
        let resolved = save_image_settings(&json!({}), &cleared, &root).expect("leere URL");
        assert_eq!(resolved.comfy.url, "http://127.0.0.1:8188");
    }
}
