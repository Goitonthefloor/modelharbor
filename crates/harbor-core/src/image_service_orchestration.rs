//! Bild-Service-Orchestrierung — Port der zustandsbehafteten Abläufe aus
//! `electron/image-service.js`: `status()`, `catalog()`, `loadModel()`,
//! `unload()`, `generate()`, `jobStatus()`, `cancelJob()`, `stop()`,
//! `ensureDirs()` und `saveImageSettings()`.
//!
//! Der Zustand, den das JS in der Closure hält (`state`, `jobs`, `comfyCache`),
//! wird hier explizit als [`ImageServiceState`] hereingereicht und — wie im
//! Original — von [`catalog`], [`load_model`], [`generate`], [`cancel_job`] und
//! [`stop`] fortgeschrieben.
//!
//! Was hier bewusst **nicht** passiert:
//!
//! * **Kein Engine-Spawn und kein Prozess-Management** (`startSd`,
//!   `startComfyLocal`, `runJob`, `stopEngine`). [`load_model`] und [`generate`]
//!   liefern den *Plan* — den
//!   neuen Zustand plus Einstellungs-Patch beziehungsweise Job —, den die
//!   Laufzeit anwendet und für den sie den Prozess startet.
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
//! Abweichungen, die aus dem fehlenden Spawn folgen:
//!
//! * Die Vorbedingungen von `startSd` (Engine-Manifest, installiertes Modell,
//!   Fit) prüft [`load_model`] **synchron**. Im JS liefen sie asynchron und
//!   landeten im Fehlerzustand der Engine; hier bekommt der Aufrufer denselben
//!   i18n-Schlüssel als `Err`.
//! * `runJob()` prüft die Engine-ID erst, nachdem der Job angelegt ist, und
//!   schreibt den Fehler in den Job. Hier entscheidet [`generate`] den Runner
//!   vorher und liefert `Err(GenerateError::UnknownEngine)` — es entsteht kein
//!   Job, den niemand ausführen kann.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::image_download::{self, GalleryItem};
use crate::image_engine::JobCancel;
use crate::image_logic::{self, HwInfo, RecommendOptions};
use crate::image_service::{
    current_download_guard, delete_model_guard, engine_logs, image_settings, job_activity,
    merge_image_settings, normalize_comfy_params, public_download, public_job, remove_engine_guard,
    to_budget, ImagePaths, ImageServiceError, ImageSettings,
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
    /// Griff des laufenden Engine-Prozesses (im JS `state.engine.child`).
    /// Nicht Teil des JSON — die Oberfläche sieht den Handle nicht.
    #[serde(skip)]
    pub child: Option<u64>,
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
            child: None,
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
    /// `jobs` — die Job-Historie in Einfügereihenfolge. Wie im JS bleiben nur
    /// [`MAX_JOBS`] Einträge; `job` zeigt zusätzlich auf den zuletzt angelegten.
    pub jobs: Vec<Value>,
    /// `state.startedComfy` — der von der App gestartete ComfyUI-Prozess.
    /// Im Port hält das Feld nur den Griff der Laufzeit (im JS ein `ChildProcess`).
    pub started_comfy: Option<Value>,
    /// `state.download.controller` — das Abbruchsignal des laufenden Downloads.
    /// Wie im Original gehört es zum Eintrag und wird je Download neu gesetzt.
    pub download_cancel: JobCancel,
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
            jobs: Vec::new(),
            started_comfy: None,
            download_cancel: JobCancel::new(),
        }
    }
}

impl ImageServiceState {
    /// `jobs.get(id)` — der gespeicherte Job mit dieser ID.
    pub fn job_by_id(&self, job_id: &str) -> Option<&Value> {
        self.jobs
            .iter()
            .find(|job| job.get("id").and_then(Value::as_str) == Some(job_id))
    }

    /// `jobs.set(job.id, job)` plus `state.job = job` und der Kürzung auf
    /// [`MAX_JOBS`] (ältester Eintrag zuerst).
    pub fn store_job(&mut self, job: Value) {
        self.jobs.push(job.clone());
        while self.jobs.len() > MAX_JOBS {
            self.jobs.remove(0);
        }
        self.job = Some(job);
    }

    /// Ersetzt einen gespeicherten Job anhand seiner ID und zieht `job` mit,
    /// wenn dort derselbe Job liegt. Der Runner-Slice schreibt damit Fortschritt
    /// zurück, ohne dass Historie und aktueller Job auseinanderlaufen.
    pub fn update_job(&mut self, job: Value) {
        let Some(id) = job.get("id").and_then(Value::as_str).map(str::to_string) else {
            return;
        };
        match self
            .jobs
            .iter_mut()
            .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            Some(entry) => *entry = job.clone(),
            None => self.jobs.push(job.clone()),
        }
        if self
            .job
            .as_ref()
            .and_then(|current| current.get("id").and_then(Value::as_str))
            == Some(id.as_str())
        {
            self.job = Some(job);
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
        child: None,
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
            child: None,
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

/* -------------------------------- Jobs --------------------------------- */

/// Maximale Zahl gehaltener Jobs (`MAX_JOBS` im Original); der älteste fällt raus.
pub const MAX_JOBS: usize = 12;

/// Längengrenze des Prompts (`prompt.length > 4000`). Gezählt wird in
/// UTF-16-Codeeinheiten, weil `String#length` im Original so zählt.
pub const MAX_PROMPT_LENGTH: usize = 4000;

/// Ziel-Runner eines Jobs — die Verzweigung aus `runJob()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerateTarget {
    /// `sd-cpp` — HTTP gegen den lokal gestarteten stable-diffusion.cpp-Server.
    Sd,
    /// `ncnn-h3` — ein eigener Prozess pro Bild.
    Ncnn,
    /// `tela` — In-Process-Backend ohne Server.
    Tela,
    /// `comfyui` — HTTP gegen ComfyUI.
    Comfy,
}

impl GenerateTarget {
    /// `runJob`-Dispatch: Engine-ID → Runner. `None` entspricht dem
    /// `else throw new Error('Unbekannte Engine: …')` im Original.
    pub fn from_engine_id(engine_id: &str) -> Option<Self> {
        match engine_id {
            SD_ENGINE => Some(GenerateTarget::Sd),
            NCNN_ENGINE => Some(GenerateTarget::Ncnn),
            TELA_ENGINE => Some(GenerateTarget::Tela),
            COMFY_ENGINE => Some(GenerateTarget::Comfy),
            _ => None,
        }
    }
}

/// Fehler von [`generate`]. `code()` liefert den i18n-Schlüssel; die
/// Interpolationswerte transportieren die Varianten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerateError {
    /// Es läuft bereits ein Job (`img.error.busy`).
    Busy,
    /// Kein Modell geladen (`img.error.notReady`).
    NotReady,
    /// Leerer Prompt (`img.error.promptEmpty`).
    PromptEmpty,
    /// Prompt länger als [`MAX_PROMPT_LENGTH`] (`img.error.promptLong`).
    PromptLong,
    /// Modell nicht im Katalog (`img.error.modelUnknown`).
    UnknownModel { id: String },
    /// Engine-ID ohne Runner (`img.error.engineUnknown`).
    UnknownEngine { id: String },
}

impl GenerateError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            GenerateError::Busy => "img.error.busy",
            GenerateError::NotReady => "img.error.notReady",
            GenerateError::PromptEmpty => "img.error.promptEmpty",
            GenerateError::PromptLong => "img.error.promptLong",
            GenerateError::UnknownModel { .. } => "img.error.modelUnknown",
            GenerateError::UnknownEngine { .. } => "img.error.engineUnknown",
        }
    }
}

impl std::fmt::Display for GenerateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GenerateError::Busy => write!(f, "Es läuft bereits ein Bild-Job"),
            GenerateError::NotReady => write!(f, "Kein Bildmodell geladen"),
            GenerateError::PromptEmpty => write!(f, "Der Prompt ist leer"),
            GenerateError::PromptLong => {
                write!(f, "Der Prompt ist länger als {MAX_PROMPT_LENGTH} Zeichen")
            }
            GenerateError::UnknownModel { id } => write!(f, "Unbekanntes Bildmodell: {id}"),
            GenerateError::UnknownEngine { id } => write!(f, "Unbekannte Engine: {id}"),
        }
    }
}

impl std::error::Error for GenerateError {}

/// Fehler von [`cancel_job`]: es gibt keinen Job mit dieser ID
/// (`img.error.jobGone`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelJobError {
    /// Kein Job mit dieser ID (`img.error.jobGone`).
    Gone,
}

impl CancelJobError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            CancelJobError::Gone => "img.error.jobGone",
        }
    }
}

impl std::fmt::Display for CancelJobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CancelJobError::Gone => write!(f, "Der Auftrag existiert nicht mehr"),
        }
    }
}

impl std::error::Error for CancelJobError {}

/// Die Vorgaben, die `generate` im JS selbst beschafft oder erzeugt.
///
/// Uhr, Zufallstoken und Ersatz-Seed gibt der Aufrufer vor — nur so bleibt der
/// Port ohne `Date.now()`/`crypto.randomInt()` testbar.
pub struct GenerateContext<'a> {
    /// Der Payload aus `images:generate` (`{prompt, params, negative_prompt}`).
    pub payload: &'a Value,
    /// Ergebnis von `imageSettings()`.
    pub settings: &'a ImageSettings,
    /// `Date.now()` in Millisekunden.
    pub now_ms: f64,
    /// Zufallstoken der Job-ID (`crypto.randomBytes(3).toString('hex')`,
    /// also sechs Hexzeichen).
    pub token: &'a str,
    /// Ersatz-Seed, wenn die Parameter keinen setzen
    /// (`crypto.randomInt(1, 2147483646)` im Original).
    pub random_seed: i64,
}

/// Ergebnis von [`generate`]: der angelegte Job, seine ID und der Runner, den
/// der Aufrufer startet.
#[derive(Debug, Clone, PartialEq)]
pub struct GenerateOutcome {
    pub job_id: String,
    /// Der Runner, der den Job ausführt ([`GenerateTarget`]).
    pub target: GenerateTarget,
    /// Der vollständige Job-Eintrag, wie er in `jobs` liegt.
    pub job: Value,
}

impl GenerateOutcome {
    /// Die Antwort des IPC-Handlers (`{jobId}`).
    pub fn result(&self) -> Value {
        let mut out = Map::new();
        out.insert("jobId".into(), Value::String(self.job_id.clone()));
        Value::Object(out)
    }
}

/// `Number.prototype.toString(36)` für nichtnegative Ganzzahlen — die
/// `Date.now().toString(36)`-Hälfte der Job-ID.
fn base36(mut value: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0".to_string();
    }
    let mut digits = Vec::new();
    while value > 0 {
        digits.push(DIGITS[(value % 36) as usize]);
        value /= 36;
    }
    digits.reverse();
    String::from_utf8(digits).unwrap_or_else(|_| "0".to_string())
}

/// Zahlen so ablegen, wie `JSON.stringify` sie schreibt: ganze Werte ohne
/// `.0` (`8`), alles andere als Fließkommazahl.
fn number_value(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9.007e15 {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

/// `String(wert)` für die skalaren Werte, die hier vorkommen (Prompt,
/// `roughMode`, `gpuId`). Objekte und Arrays liefert das Original als
/// `[object Object]`/`1,2` — das bildet der Port nicht nach.
fn js_string_value(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => "[object Object]".to_string(),
    }
}

/// `{...cfg.params, ...raw}` plus `negative_prompt`-Überschreibung.
fn merge_generate_params(settings: &ImageSettings, payload: &Value) -> Map<String, Value> {
    let mut merged = settings.params.clone();
    if let Some(raw) = payload.get("params").and_then(Value::as_object) {
        for (key, value) in raw {
            merged.insert(key.clone(), value.clone());
        }
    }
    // `if (payload.negative_prompt != null) merged.negative = payload.negative_prompt`
    if let Some(negative) = payload
        .get("negative_prompt")
        .filter(|value| !value.is_null())
    {
        merged.insert("negative".into(), negative.clone());
    }
    merged
}

/// `toBudget(value)` in JSON-Form: positive Ganzzahl oder `null`.
fn budget_value(value: Option<&Value>) -> Value {
    value
        .and_then(to_budget)
        .map(Value::from)
        .unwrap_or(Value::Null)
}

/// Wandelt ganzzahlige Fließkommazahlen einer flachen Map in ganze Zahlen.
///
/// `normalizeComfyParams` rechnet mit `Math.round`, deshalb schreibt
/// `JSON.stringify` dort `20` und nicht `20.0` — die Job-Parameter sollen im
/// JSON identisch aussehen.
fn integral_numbers(value: &Value) -> Value {
    let Some(map) = value.as_object() else {
        return value.clone();
    };
    Value::Object(
        map.iter()
            .map(|(key, entry)| {
                let converted = match entry {
                    Value::Number(number) => match number.as_f64() {
                        Some(float) => number_value(float),
                        None => entry.clone(),
                    },
                    _ => entry.clone(),
                };
                (key.clone(), converted)
            })
            .collect(),
    )
}

/// `raw.x == null ? null : String(raw.x)`.
fn optional_text(value: Option<&Value>) -> Value {
    match value {
        Some(inner) if !inner.is_null() => Value::String(js_string_value(inner)),
        _ => Value::Null,
    }
}

/// [`image_logic::ImageParams`] in der Feldreihenfolge und Zahlenform, die
/// `normalizeParams()` im JS liefert.
fn params_to_map(params: &image_logic::ImageParams) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("steps".into(), number_value(params.steps));
    map.insert("cfg".into(), number_value(params.cfg));
    map.insert("sampler".into(), Value::String(params.sampler.clone()));
    map.insert("scheduler".into(), Value::String(params.scheduler.clone()));
    map.insert("width".into(), number_value(params.width));
    map.insert("height".into(), number_value(params.height));
    map.insert("seed".into(), Value::from(params.seed));
    map.insert("batch".into(), number_value(params.batch));
    map.insert("negative".into(), Value::String(params.negative.clone()));
    if let Some(frames) = params.frames {
        map.insert("frames".into(), number_value(frames));
    }
    if let Some(audio) = &params.audio {
        map.insert("audio".into(), Value::String(audio.clone()));
    }
    map
}

/// `generate(payload)`: Guards, Parameter, Job-Eintrag — **ohne** Prozessstart
/// und ohne HTTP.
///
/// Der Aufrufer wendet das Ergebnis an (`state.jobs`/`state.job`) und startet
/// für [`GenerateOutcome::target`] den passenden Runner. Genau diesen Schritt
/// macht das JS am Ende von `generate` selbst (`runJob(job)`).
pub fn generate(
    state: &mut ImageServiceState,
    ctx: &GenerateContext<'_>,
) -> Result<GenerateOutcome, GenerateError> {
    // `if (state.job && state.job.state === 'running')`
    if state
        .job
        .as_ref()
        .and_then(|job| job.get("state").and_then(Value::as_str))
        == Some("running")
    {
        return Err(GenerateError::Busy);
    }

    // `if (engineState.state !== 'running' || !engineState.modelId)`
    let engine = state.engine.clone();
    let Some(model_id) = engine.model_id.clone().filter(|id| !id.is_empty()) else {
        return Err(GenerateError::NotReady);
    };
    if engine.state != EngineRunState::Running {
        return Err(GenerateError::NotReady);
    }
    let engine_id = engine.engine_id.clone().unwrap_or_default();

    // `String(payload.prompt || '').trim()`
    let prompt = ctx
        .payload
        .get("prompt")
        .filter(|value| crate::image_service::js_truthy(value))
        .map(js_string_value)
        .unwrap_or_default()
        .trim()
        .to_string();
    if prompt.is_empty() {
        return Err(GenerateError::PromptEmpty);
    }
    if prompt.encode_utf16().count() > MAX_PROMPT_LENGTH {
        return Err(GenerateError::PromptLong);
    }

    // `runJob`-Dispatch — im Original erst nach dem Anlegen des Jobs; hier
    // vorher, weil der Aufrufer den Runner selbst startet (siehe Modul-Doku).
    let target =
        GenerateTarget::from_engine_id(&engine_id).ok_or_else(|| GenerateError::UnknownEngine {
            id: engine_id.clone(),
        })?;

    let merged = merge_generate_params(ctx.settings, ctx.payload);
    let params = if engine_id == COMFY_ENGINE {
        // ComfyUI bekommt seine eigene Parameterform, ohne Modell-Lookup.
        let mut params = integral_numbers(&normalize_comfy_params(&Value::Object(merged)));
        let seed = params.get("seed").and_then(Value::as_i64).unwrap_or(-1);
        if seed < 0 {
            params["seed"] = Value::from(ctx.random_seed);
        }
        params
    } else {
        let normalized = image_logic::normalize_params(&model_id, &merged).map_err(|_| {
            GenerateError::UnknownModel {
                id: model_id.clone(),
            }
        })?;
        let mut map = params_to_map(&normalized);
        if normalized.seed == -1 {
            map.insert("seed".into(), Value::from(ctx.random_seed));
        }
        // ncnn-h3 bekommt Budgets und Gerätewahl aus dem ROHEN Payload
        // (`raw.ramBudget`), nicht aus den gemergten Einstellungen.
        if engine_id == NCNN_ENGINE {
            let raw = ctx.payload.get("params").and_then(Value::as_object);
            map.insert(
                "ramBudget".into(),
                budget_value(raw.and_then(|value| value.get("ramBudget"))),
            );
            map.insert(
                "vramBudget".into(),
                budget_value(raw.and_then(|value| value.get("vramBudget"))),
            );
            map.insert(
                "roughMode".into(),
                optional_text(raw.and_then(|value| value.get("roughMode"))),
            );
            map.insert(
                "gpuId".into(),
                optional_text(raw.and_then(|value| value.get("gpuId"))),
            );
        }
        Value::Object(map)
    };

    // `count: params.batch || 1`
    let count = params
        .get("batch")
        .and_then(Value::as_f64)
        .filter(|batch| *batch != 0.0)
        .map(number_value)
        .unwrap_or_else(|| Value::from(1));

    let job_id = format!("img-{}-{}", base36(ctx.now_ms as u64), ctx.token);
    let mut job = Map::new();
    job.insert("id".into(), Value::String(job_id.clone()));
    job.insert("state".into(), Value::String("running".into()));
    job.insert("phase".into(), Value::String("queued".into()));
    job.insert("percent".into(), Value::from(0));
    job.insert("step".into(), Value::Null);
    job.insert("total".into(), Value::Null);
    job.insert("index".into(), Value::Null);
    job.insert("count".into(), count);
    job.insert("engineId".into(), Value::String(engine_id));
    job.insert("modelId".into(), Value::String(model_id));
    job.insert(
        "modelName".into(),
        engine
            .model_name
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    job.insert("prompt".into(), Value::String(prompt));
    job.insert("params".into(), params);
    job.insert("files".into(), Value::Array(Vec::new()));
    job.insert("error".into(), Value::Null);
    job.insert("cancelRequested".into(), Value::Bool(false));
    job.insert("child".into(), Value::Null);
    job.insert("abort".into(), Value::Null);
    job.insert("startedAt".into(), number_value(ctx.now_ms));
    job.insert("finishedAt".into(), Value::Null);

    let job = Value::Object(job);
    state.store_job(job.clone());
    Ok(GenerateOutcome {
        job_id,
        target,
        job,
    })
}

/// `jobStatus(jobId)`: die [`public_job`]-Projektion des gespeicherten Jobs,
/// `None` für unbekannte IDs (das Original liefert dort `null`, keinen Fehler).
///
/// Geschwindigkeit und letzte Zeile kommen wie im Original aus den Engine-Logs.
pub fn job_status(state: &ImageServiceState, job_id: &str) -> Option<Value> {
    let job = state.job_by_id(job_id)?;
    let activity = job_activity(Some(&logs_value(&state.engine.logs)));
    public_job(Some(job), activity)
}

/// Ergebnis von [`cancel_job`] — die Antwort des IPC-Handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelOutcome {
    /// `false`, wenn der Job schon beendet war.
    pub cancelled: bool,
    /// Der Zustand des Jobs, wenn er nicht mehr lief (`undefined` ⇒ fehlt im
    /// JSON, wie im Original).
    pub state: Option<String>,
}

impl CancelOutcome {
    /// `{cancelled: true}` beziehungsweise `{cancelled: false, state}`.
    pub fn result(&self) -> Value {
        let mut out = Map::new();
        out.insert("cancelled".into(), Value::Bool(self.cancelled));
        if let Some(state) = &self.state {
            out.insert("state".into(), Value::String(state.clone()));
        }
        Value::Object(out)
    }
}

/// `cancelJob(jobId)`: markiert einen laufenden Job als abgebrochen.
///
/// Das gesetzte `cancelRequested` ist genau das Signal, das alle Runner im
/// Original vor jedem Schritt prüfen. Die Folgeaktionen des Originals
/// (`job.abort.abort()`, `child.kill('SIGTERM')`, `POST /interrupt`) gehören
/// dem Runner-Slice — hier gibt es weder Prozess noch HTTP. Der Job bleibt
/// `running`, bis der Runner ihn beendet; so macht es das JS auch.
pub fn cancel_job(
    state: &mut ImageServiceState,
    job_id: &str,
) -> Result<CancelOutcome, CancelJobError> {
    let Some(job) = state.job_by_id(job_id).cloned() else {
        return Err(CancelJobError::Gone);
    };
    let job_state = job.get("state").and_then(Value::as_str).unwrap_or("");
    if job_state != "running" {
        return Ok(CancelOutcome {
            cancelled: false,
            state: if job_state.is_empty() {
                None
            } else {
                Some(job_state.to_string())
            },
        });
    }
    let mut updated = job;
    updated["cancelRequested"] = Value::Bool(true);
    state.update_job(updated);
    Ok(CancelOutcome {
        cancelled: true,
        state: None,
    })
}

/* ------------------- Galerie-Version und Downloads --------------------- */

/// `refreshGalleryVersion()`: Galerie neu lesen und Version fortschreiben.
pub fn refresh_gallery_version(
    state: &mut ImageServiceState,
    settings: &ImageSettings,
) -> Vec<GalleryItem> {
    let gallery =
        image_download::gallery_list(&settings.paths.images_dir, image_download::GALLERY_LIMIT);
    state.gallery_version = image_download::gallery_version(&gallery);
    gallery
}

/// `notifyDownload` sendet höchstens alle 150 ms (`Date.now() - last < 150`).
pub const NOTIFY_THROTTLE_MS: f64 = 150.0;

/// `notifyDownload(force)`: gedrosselte Fortschrittsmeldung an die Oberfläche.
///
/// `last` ist der Zeitpunkt der letzten Meldung; `force` (Abschluss und
/// Fehler) geht immer sofort raus. Gibt zurück, ob gesendet wurde.
pub fn notify_download(
    last: &mut f64,
    force: bool,
    now_ms: f64,
    entry: Option<&Value>,
    emit: &mut dyn FnMut(Option<Value>),
) -> bool {
    if !force && now_ms - *last < NOTIFY_THROTTLE_MS {
        return false;
    }
    *last = now_ms;
    emit(public_download(entry));
    true
}

/// Fehler des Arbeitsteils (aus [`crate::image_download`]).
pub type WorkerError = image_download::EngineError;

/// Der Arbeitsteil eines Engine-Downloads (`dl.installEngine` im Original).
///
/// Tests setzen einen Doppel ein; die Vorgabe [`HttpDownloader`] lädt echt.
pub trait EngineInstaller: Send + Sync {
    fn install<'a>(
        &'a self,
        engine_id: &'a str,
        backends_dir: &'a Path,
        on_progress: &'a mut (dyn FnMut(Value) + Send),
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Value, WorkerError>> + Send + 'a>>;
}

/// Der Arbeitsteil eines Modell-Downloads (`dl.downloadModel` im Original).
pub trait ModelDownloader: Send + Sync {
    fn download<'a>(
        &'a self,
        model_id: &'a str,
        models_dir: &'a Path,
        cancel: &'a AtomicBool,
        on_progress: &'a mut (dyn FnMut(Value) + Send),
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Value, WorkerError>> + Send + 'a>>;
}

/// Vorgabe beider Arbeitsteile: echter Download über [`crate::image_download`].
pub struct HttpDownloader {
    pub client: reqwest::Client,
}

impl HttpDownloader {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }
}

impl EngineInstaller for HttpDownloader {
    fn install<'a>(
        &'a self,
        engine_id: &'a str,
        backends_dir: &'a Path,
        on_progress: &'a mut (dyn FnMut(Value) + Send),
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Value, WorkerError>> + Send + 'a>> {
        Box::pin(async move {
            image_download::install_engine(&self.client, engine_id, backends_dir, |progress| {
                on_progress(progress)
            })
            .await
        })
    }
}

impl ModelDownloader for HttpDownloader {
    fn download<'a>(
        &'a self,
        model_id: &'a str,
        models_dir: &'a Path,
        cancel: &'a AtomicBool,
        on_progress: &'a mut (dyn FnMut(Value) + Send),
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Value, WorkerError>> + Send + 'a>> {
        Box::pin(async move {
            let done = image_download::download_model(
                &self.client,
                model_id,
                models_dir,
                Some(cancel),
                |progress| on_progress(to_json(&progress)),
            )
            .await?;
            Ok(to_json(&done))
        })
    }
}

/// `Object.assign(entry, patch)` auf `state.download`.
fn merge_entry(state: &mut ImageServiceState, patch: &Value) {
    let Some(patch) = patch.as_object() else {
        return;
    };
    if let Some(Value::Object(entry)) = state.download.as_mut() {
        for (key, value) in patch {
            entry.insert(key.clone(), value.clone());
        }
    }
}

fn set_entry_field(state: &mut ImageServiceState, key: &str, value: Value) {
    if let Some(Value::Object(entry)) = state.download.as_mut() {
        entry.insert(key.to_string(), value);
    }
}

/// `state.download.state` (im JS `entry.state`).
fn entry_state(state: &ImageServiceState) -> Option<&str> {
    state
        .download
        .as_ref()?
        .get("state")
        .and_then(Value::as_str)
}

/// Wie `controller.abort()`: `None`, sobald das Signal gesetzt ist.
async fn abortable<F>(cancel: &JobCancel, poll: Duration, future: F) -> Option<F::Output>
where
    F: std::future::Future,
{
    let mut future = std::pin::pin!(future);
    loop {
        tokio::select! {
            output = &mut future => return Some(output),
            _ = tokio::time::sleep(poll) => {
                if cancel.is_cancelled() {
                    return None;
                }
            }
        }
    }
}

/// Ende eines Downloads — die drei Fälle des `try/catch` im Original.
enum DownloadEnd {
    Ok,
    Cancelled,
    Failed(String),
}

/// Ein laufender Download: Fortschritt, Drosselung und Endzustand.
///
/// Entspricht `state.download` plus `lastDownloadNotify` aus der JS-Closure.
/// Der Zustand selbst bleibt in [`ImageServiceState::download`], damit
/// `status()` und die Guards ihn live sehen (wie im Original dasselbe Objekt).
pub struct DownloadRun<'a> {
    /// `Date.now()`.
    pub clock: &'a (dyn Fn() -> f64 + Sync),
    /// `onDownload` des Originals.
    pub notify: &'a mut (dyn FnMut(Option<Value>) + Send),
    /// Takt der Abbruch-Prüfung.
    pub poll: Duration,
    last_notify: f64,
}

impl<'a> DownloadRun<'a> {
    pub fn new(
        clock: &'a (dyn Fn() -> f64 + Sync),
        notify: &'a mut (dyn FnMut(Option<Value>) + Send),
        poll: Duration,
    ) -> Self {
        Self {
            clock,
            notify,
            poll,
            // `let lastDownloadNotify = 0` im Original.
            last_notify: 0.0,
        }
    }

    /// `notifyDownload(force)`.
    pub fn notify_download(&mut self, force: bool, state: &ImageServiceState) -> bool {
        let entry = state.download.clone();
        notify_download(
            &mut self.last_notify,
            force,
            (self.clock)(),
            entry.as_ref(),
            self.notify,
        )
    }

    /// `Object.assign(entry, progress)` plus gedrosselte Meldung.
    pub fn progress(&mut self, state: &mut ImageServiceState, patch: &Value) {
        merge_entry(state, patch);
        self.notify_download(false, state);
    }

    /// Führt den Engine-Download aus und schreibt den Endzustand.
    pub async fn install_engine(
        &mut self,
        state: &mut ImageServiceState,
        settings: &ImageSettings,
        engine_id: &str,
        installer: &dyn EngineInstaller,
    ) -> Value {
        let cancel = state.download_cancel.clone();
        let poll = self.poll;
        let end = {
            let mut on_progress = |patch: Value| self.progress(state, &patch);
            let future =
                installer.install(engine_id, &settings.paths.backends_dir, &mut on_progress);
            match abortable(&cancel, poll, future).await {
                None => DownloadEnd::Cancelled,
                Some(Ok(_)) => DownloadEnd::Ok,
                Some(Err(error)) => DownloadEnd::Failed(error.to_string()),
            }
        };
        self.finish_download(state, end)
    }

    /// Führt den Modell-Download aus und schreibt den Endzustand.
    pub async fn download_model(
        &mut self,
        state: &mut ImageServiceState,
        settings: &ImageSettings,
        model_id: &str,
        downloader: &dyn ModelDownloader,
    ) -> Value {
        let cancel = state.download_cancel.clone();
        let poll = self.poll;
        let end = {
            let mut on_progress = |progress: Value| {
                // `Object.assign(entry, progress, { kind: 'model', modelId })`
                let mut patch = progress;
                if let Some(map) = patch.as_object_mut() {
                    map.insert("kind".to_string(), Value::String("model".to_string()));
                    map.insert("modelId".to_string(), Value::String(model_id.to_string()));
                }
                self.progress(state, &patch);
            };
            let future = downloader.download(
                model_id,
                &settings.paths.models_dir,
                cancel.flag(),
                &mut on_progress,
            );
            match abortable(&cancel, poll, future).await {
                None => DownloadEnd::Cancelled,
                Some(Ok(_)) => DownloadEnd::Ok,
                Some(Err(error)) => DownloadEnd::Failed(error.to_string()),
            }
        };
        self.finish_download(state, end)
    }

    fn finish_download(&mut self, state: &mut ImageServiceState, end: DownloadEnd) -> Value {
        match end {
            DownloadEnd::Ok => {
                set_entry_field(state, "state", Value::String("done".to_string()));
                set_entry_field(state, "phase", Value::String("done".to_string()));
                set_entry_field(state, "percent", Value::from(100));
            }
            DownloadEnd::Cancelled => {
                // Im Original setzt `cancelDownload` den Zustand schon vorher;
                // der `catch` ergänzt nur noch den Fehlertext.
                set_entry_field(state, "state", Value::String("cancelled".to_string()));
                set_entry_field(state, "error", Value::String("Abgebrochen.".to_string()));
            }
            DownloadEnd::Failed(message) => {
                set_entry_field(state, "state", Value::String("error".to_string()));
                set_entry_field(state, "error", Value::String(message));
            }
        }
        self.notify_download(true, state);
        state.download.clone().unwrap_or(Value::Null)
    }
}

/// Antwort von `installEngine(id)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallStart {
    /// `{ started: true, engineId }`.
    Started { engine_id: String },
    /// `{ alreadyInstalled: true, engineId }`.
    AlreadyInstalled { engine_id: String },
}

impl InstallStart {
    pub fn result(&self) -> Value {
        let mut out = Map::new();
        match self {
            InstallStart::Started { engine_id } => {
                out.insert("started".into(), Value::Bool(true));
                out.insert("engineId".into(), Value::String(engine_id.clone()));
            }
            InstallStart::AlreadyInstalled { engine_id } => {
                out.insert("alreadyInstalled".into(), Value::Bool(true));
                out.insert("engineId".into(), Value::String(engine_id.clone()));
            }
        }
        Value::Object(out)
    }
}

/// Antwort von `downloadModel(id)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelDownloadStart {
    /// `{ started: true, modelId }`.
    Started { model_id: String },
    /// `{ alreadyInstalled: true, modelId }`.
    AlreadyInstalled { model_id: String },
}

impl ModelDownloadStart {
    pub fn result(&self) -> Value {
        let mut out = Map::new();
        match self {
            ModelDownloadStart::Started { model_id } => {
                out.insert("started".into(), Value::Bool(true));
                out.insert("modelId".into(), Value::String(model_id.clone()));
            }
            ModelDownloadStart::AlreadyInstalled { model_id } => {
                out.insert("alreadyInstalled".into(), Value::Bool(true));
                out.insert("modelId".into(), Value::String(model_id.clone()));
            }
        }
        Value::Object(out)
    }
}

/// Fehler vor dem Start eines Downloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadStartError {
    /// Es läuft bereits ein Download (`img.error.downloadRunning`).
    Running,
    /// Unbekannte Engine (`img.error.engineUnknown`).
    EngineUnknown { id: String },
    /// ComfyUI wird nicht über ModelHarbor geladen (`img.error.comfyNoDownload`).
    ComfyNoDownload,
    /// Unbekanntes Modell (`img.error.modelUnknown`).
    ModelUnknown { id: String },
}

impl DownloadStartError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            DownloadStartError::Running => "img.error.downloadRunning",
            DownloadStartError::EngineUnknown { .. } => "img.error.engineUnknown",
            DownloadStartError::ComfyNoDownload => "img.error.comfyNoDownload",
            DownloadStartError::ModelUnknown { .. } => "img.error.modelUnknown",
        }
    }
}

impl std::fmt::Display for DownloadStartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DownloadStartError::Running => f.write_str("Es läuft bereits ein Download."),
            DownloadStartError::EngineUnknown { id } => write!(f, "Unbekannte Engine: {id}"),
            DownloadStartError::ComfyNoDownload => {
                f.write_str("ComfyUI wird nicht über ModelHarbor heruntergeladen.")
            }
            DownloadStartError::ModelUnknown { id } => write!(f, "Unbekanntes Modell: {id}"),
        }
    }
}

impl std::error::Error for DownloadStartError {}

impl From<ImageServiceError> for DownloadStartError {
    /// `currentDownloadGuard()` meldet ausschließlich „läuft bereits“.
    fn from(_: ImageServiceError) -> Self {
        DownloadStartError::Running
    }
}

/// `installEngine(engineId)`: Guards, Doppel-Prüfung, Download-Eintrag.
///
/// Der Eintrag landet in `state.download` (`state: running`); die Meldung
/// verschickt der Aufrufer über [`DownloadRun::notify_download`], wie das JS
/// direkt nach dem Setzen `notifyDownload()` ruft.
pub fn prepare_engine_install(
    state: &mut ImageServiceState,
    settings: &ImageSettings,
    engine_id: &str,
    now_ms: f64,
) -> Result<InstallStart, DownloadStartError> {
    current_download_guard(state.download.as_ref())?;
    let Some(def) = image_logic::engine(engine_id) else {
        return Err(DownloadStartError::EngineUnknown {
            id: engine_id.to_string(),
        });
    };
    if engine_id == COMFY_ENGINE {
        return Err(DownloadStartError::ComfyNoDownload);
    }
    let installed = image_download::list_installed_engines(&settings.paths.backends_dir);
    if installed
        .iter()
        .any(|entry| entry.get("id").and_then(Value::as_str) == Some(engine_id))
    {
        return Ok(InstallStart::AlreadyInstalled {
            engine_id: engine_id.to_string(),
        });
    }
    let mut entry = Map::new();
    entry.insert("kind".into(), Value::String("engine".into()));
    entry.insert("engineId".into(), Value::String(engine_id.to_string()));
    entry.insert("file".into(), Value::String(def.name.clone()));
    entry.insert("phase".into(), Value::String("download".into()));
    entry.insert("state".into(), Value::String("running".into()));
    entry.insert("percent".into(), Value::from(0));
    entry.insert("received".into(), Value::from(0));
    entry.insert("total".into(), Value::Null);
    entry.insert("startedAt".into(), number_value(now_ms));
    state.download = Some(Value::Object(entry));
    state.download_cancel = JobCancel::new();
    Ok(InstallStart::Started {
        engine_id: engine_id.to_string(),
    })
}

/// `downloadModel(modelId)`: Guards, Doppel-Prüfung, Download-Eintrag.
pub fn prepare_model_download(
    state: &mut ImageServiceState,
    settings: &ImageSettings,
    model_id: &str,
    now_ms: f64,
) -> Result<ModelDownloadStart, DownloadStartError> {
    current_download_guard(state.download.as_ref())?;
    let Some(model) = image_logic::model(model_id) else {
        return Err(DownloadStartError::ModelUnknown {
            id: model_id.to_string(),
        });
    };
    if model.engine == COMFY_ENGINE {
        return Err(DownloadStartError::ComfyNoDownload);
    }
    if image_download::is_model_installed(&settings.paths.models_dir, model_id) {
        return Ok(ModelDownloadStart::AlreadyInstalled {
            model_id: model_id.to_string(),
        });
    }
    let mut entry = Map::new();
    entry.insert("kind".into(), Value::String("model".into()));
    entry.insert("modelId".into(), Value::String(model_id.to_string()));
    entry.insert("file".into(), Value::String(model.name.clone()));
    entry.insert("phase".into(), Value::String("download".into()));
    entry.insert("state".into(), Value::String("running".into()));
    entry.insert("percent".into(), Value::from(0));
    entry.insert("received".into(), Value::from(0));
    entry.insert("total".into(), Value::Null);
    entry.insert("filesDone".into(), Value::from(0));
    entry.insert("filesTotal".into(), Value::from(model.components.len()));
    entry.insert("startedAt".into(), number_value(now_ms));
    state.download = Some(Value::Object(entry));
    state.download_cancel = JobCancel::new();
    Ok(ModelDownloadStart::Started {
        model_id: model_id.to_string(),
    })
}

/// Ergebnis von [`install_engine`]: Startantwort plus Endzustand des Eintrags.
#[derive(Debug, Clone, PartialEq)]
pub struct InstallEngineOutcome {
    pub start: InstallStart,
    pub entry: Value,
}

impl InstallEngineOutcome {
    /// Die Antwort des IPC-Handlers (`{started}` beziehungsweise
    /// `{alreadyInstalled}`) — im Original schon vor dem Download.
    pub fn result(&self) -> Value {
        self.start.result()
    }
}

/// Ergebnis von [`download_model`].
#[derive(Debug, Clone, PartialEq)]
pub struct ModelDownloadOutcome {
    pub start: ModelDownloadStart,
    pub entry: Value,
}

impl ModelDownloadOutcome {
    pub fn result(&self) -> Value {
        self.start.result()
    }
}

/// `installEngine(engineId)` samt Download bis zum Endzustand.
///
/// Das Original liefert `{started:true}` sofort und arbeitet im Hintergrund
/// weiter. Hier läuft der Download im selben Future; die Laufzeit startet
/// diesen Aufruf als Task und gibt `outcome.result()` schon vorher heraus —
/// dafür gibt es [`prepare_engine_install`] plus [`DownloadRun::install_engine`].
pub async fn install_engine(
    state: &mut ImageServiceState,
    settings: &ImageSettings,
    engine_id: &str,
    now_ms: f64,
    run: &mut DownloadRun<'_>,
    installer: &dyn EngineInstaller,
) -> Result<InstallEngineOutcome, DownloadStartError> {
    let start = prepare_engine_install(state, settings, engine_id, now_ms)?;
    if matches!(start, InstallStart::AlreadyInstalled { .. }) {
        return Ok(InstallEngineOutcome {
            start,
            entry: Value::Null,
        });
    }
    run.notify_download(false, state);
    let entry = run
        .install_engine(state, settings, engine_id, installer)
        .await;
    Ok(InstallEngineOutcome { start, entry })
}

/// `downloadModel(modelId)` samt Download bis zum Endzustand.
pub async fn download_model(
    state: &mut ImageServiceState,
    settings: &ImageSettings,
    model_id: &str,
    now_ms: f64,
    run: &mut DownloadRun<'_>,
    downloader: &dyn ModelDownloader,
) -> Result<ModelDownloadOutcome, DownloadStartError> {
    let start = prepare_model_download(state, settings, model_id, now_ms)?;
    if matches!(start, ModelDownloadStart::AlreadyInstalled { .. }) {
        return Ok(ModelDownloadOutcome {
            start,
            entry: Value::Null,
        });
    }
    run.notify_download(false, state);
    let entry = run
        .download_model(state, settings, model_id, downloader)
        .await;
    Ok(ModelDownloadOutcome { start, entry })
}

/// `cancelDownload()`: bricht den laufenden Download ab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelDownloadOutcome {
    pub cancelled: bool,
}

impl CancelDownloadOutcome {
    /// `{cancelled}` wie im Original.
    pub fn result(&self) -> Value {
        json!({ "cancelled": self.cancelled })
    }
}

/// `cancelDownload()`: Signal setzen, Zustand `cancelled`, sofort melden.
pub fn cancel_download(
    state: &mut ImageServiceState,
    run: &mut DownloadRun<'_>,
) -> CancelDownloadOutcome {
    if entry_state(state) != Some("running") {
        return CancelDownloadOutcome { cancelled: false };
    }
    state.download_cancel.request();
    set_entry_field(state, "state", Value::String("cancelled".to_string()));
    run.notify_download(true, state);
    CancelDownloadOutcome { cancelled: true }
}

/* ------------------------- Entfernen und Löschen ------------------------ */

/// Fehler von [`remove_engine`].
#[derive(Debug)]
pub enum RemoveEngineError {
    /// Guard aus [`crate::image_service`].
    Guard(ImageServiceError),
    /// Löschen des Backend-Ordners.
    Engine(image_download::EngineError),
}

impl std::fmt::Display for RemoveEngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoveEngineError::Guard(err) => err.fmt(f),
            RemoveEngineError::Engine(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for RemoveEngineError {}

impl From<ImageServiceError> for RemoveEngineError {
    fn from(err: ImageServiceError) -> Self {
        RemoveEngineError::Guard(err)
    }
}

impl From<image_download::EngineError> for RemoveEngineError {
    fn from(err: image_download::EngineError) -> Self {
        RemoveEngineError::Engine(err)
    }
}

/// `removeEngine(engineId)`: Guard prüfen, dann den Backend-Ordner löschen.
pub fn remove_engine(
    state: &ImageServiceState,
    settings: &ImageSettings,
    engine_id: &str,
) -> Result<(), RemoveEngineError> {
    remove_engine_guard(
        engine_id,
        state.engine.engine_id.as_deref(),
        state.download.as_ref(),
    )?;
    image_download::remove_engine(&settings.paths.backends_dir, engine_id)?;
    Ok(())
}

/// Fehler von [`delete_model`].
#[derive(Debug)]
pub enum DeleteModelError {
    /// Guard aus [`crate::image_service`].
    Guard(ImageServiceError),
    /// Löschen des Modellordners.
    Files(image_download::ImageDownloadError),
}

impl std::fmt::Display for DeleteModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeleteModelError::Guard(err) => err.fmt(f),
            DeleteModelError::Files(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for DeleteModelError {}

impl From<ImageServiceError> for DeleteModelError {
    fn from(err: ImageServiceError) -> Self {
        DeleteModelError::Guard(err)
    }
}

impl From<image_download::ImageDownloadError> for DeleteModelError {
    fn from(err: image_download::ImageDownloadError) -> Self {
        DeleteModelError::Files(err)
    }
}

/// `deleteModel(modelId)`: Guard prüfen, dann den Modellordner löschen.
pub fn delete_model(
    state: &ImageServiceState,
    settings: &ImageSettings,
    model_id: &str,
) -> Result<String, DeleteModelError> {
    delete_model_guard(
        model_id,
        state.engine.model_id.as_deref(),
        state.download.as_ref(),
    )?;
    Ok(image_download::delete_model_files(
        &settings.paths.models_dir,
        model_id,
    )?)
}

/// `stop()`: Zustandsbereinigung ohne Prozess-Kill.
///
/// Wie im Original bleiben `engineId`/`modelId`/`url` und die Job-Historie
/// stehen — nur der Laufzustand, der ComfyUI-Prozess und der aktuelle Job
/// werden geräumt. Die `SIGKILL`s des Originals macht die Laufzeit.
pub fn stop(state: &mut ImageServiceState) -> bool {
    state.engine.state = EngineRunState::Stopped;
    state.started_comfy = None;
    state.job = None;
    true
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_logic::GpuInfo;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;
    use std::sync::Arc;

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
            child: None,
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
                child: None,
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
                child: None,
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
                child: None,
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
        // `Math.round(41.6)` → 42, als ganze Zahl wie bei `JSON.stringify`.
        assert_eq!(value["job"]["percent"], json!(42));
        assert_eq!(value["job"]["speed"], json!(1.5));
        assert_eq!(value["job"]["lastLog"], json!("step 3/20 - 1.5it/s"));
        assert_eq!(value["download"]["percent"], json!(0));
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
        child: None,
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

    /* --------------------------------- Jobs -------------------------------- */

    /// Zustand mit laufendem sd-cpp-Server und geladenem Modell.
    fn running_sd_state() -> ImageServiceState {
        ImageServiceState {
            engine: EngineState {
                child: None,
                state: EngineRunState::Running,
                engine_id: Some(SD_ENGINE.to_string()),
                model_id: Some("sdxl-turbo".to_string()),
                model_name: Some("SDXL Turbo".to_string()),
                url: Some("http://127.0.0.1:10120".to_string()),
                started_at: Some(1_700_000_000_000.0),
                ..EngineState::default()
            },
            ..ImageServiceState::default()
        }
    }

    /// `generate`-Kontext mit fester Uhr, festem Token und festem Ersatz-Seed.
    fn gen_ctx<'a>(payload: &'a Value, settings: &'a ImageSettings) -> GenerateContext<'a> {
        GenerateContext {
            payload,
            settings,
            now_ms: 1_797_089_082_000.0,
            token: "a1b2c3",
            random_seed: 123_456,
        }
    }

    #[test]
    fn base36_entspricht_der_js_job_id() {
        // `node -e "console.log((1797089082000).toString(36))"`
        assert_eq!(base36(1_797_089_082_000), "mxkkfu6o");
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35), "z");
        assert_eq!(base36(36), "10");
    }

    #[test]
    fn generate_legt_job_an_und_waehlt_den_sd_runner() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();
        let payload = json!({ "prompt": "  eine katze  " });

        let outcome = generate(&mut state, &gen_ctx(&payload, &settings)).expect("Job");

        assert_eq!(outcome.job_id, "img-mxkkfu6o-a1b2c3");
        assert_eq!(outcome.target, GenerateTarget::Sd);
        assert_eq!(outcome.result(), json!({ "jobId": "img-mxkkfu6o-a1b2c3" }));

        // Der Job liegt in der Historie und ist zugleich der aktuelle Job.
        assert_eq!(state.jobs.len(), 1);
        assert_eq!(state.job, Some(outcome.job.clone()));

        let job = &outcome.job;
        assert_eq!(job["id"], json!("img-mxkkfu6o-a1b2c3"));
        assert_eq!(job["state"], json!("running"));
        assert_eq!(job["phase"], json!("queued"));
        assert_eq!(job["percent"], json!(0));
        assert_eq!(job["step"], Value::Null);
        assert_eq!(job["total"], Value::Null);
        assert_eq!(job["index"], Value::Null);
        assert_eq!(job["count"], json!(1));
        assert_eq!(job["engineId"], json!("sd-cpp"));
        assert_eq!(job["modelId"], json!("sdxl-turbo"));
        assert_eq!(job["modelName"], json!("SDXL Turbo"));
        assert_eq!(job["prompt"], json!("eine katze"));
        assert_eq!(job["files"], json!([]));
        assert_eq!(job["error"], Value::Null);
        assert_eq!(job["cancelRequested"], json!(false));
        assert_eq!(job["child"], Value::Null);
        assert_eq!(job["abort"], Value::Null);
        assert_eq!(job["startedAt"], json!(1_797_089_082_000i64));
        assert_eq!(job["finishedAt"], Value::Null);
    }

    #[test]
    fn generate_klemmt_parameter_am_katalog() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();
        let payload = json!({
            "prompt": "katze",
            "params": { "steps": 999, "cfg": 99, "width": 1000, "height": 100, "batch": 9, "seed": 7 }
        });

        let outcome = generate(&mut state, &gen_ctx(&payload, &settings)).expect("Job");

        // Referenz: `normalizeParams('sdxl-turbo', {...})` im JS.
        assert_eq!(
            outcome.job["params"],
            json!({
                "steps": 8,
                "cfg": 2,
                "sampler": "euler_a",
                "scheduler": "discrete",
                "width": 1024,
                "height": 256,
                "seed": 7,
                "batch": 4,
                "negative": "blurry, low quality, watermark, text"
            })
        );
        // `count: params.batch || 1`
        assert_eq!(outcome.job["count"], json!(4));
    }

    #[test]
    fn generate_nimmt_die_einstellungen_als_basis_und_payload_als_vorrang() {
        let settings = image_settings(
            &json!({ "params": { "steps": 2, "negative": "aus den Einstellungen" } }),
            data_dir(),
        );
        let mut state = running_sd_state();
        let payload = json!({ "prompt": "katze", "params": { "seed": 5 } });

        let outcome = generate(&mut state, &gen_ctx(&payload, &settings)).expect("Job");

        assert_eq!(outcome.job["params"]["steps"], json!(2));
        assert_eq!(outcome.job["params"]["seed"], json!(5));
        assert_eq!(
            outcome.job["params"]["negative"],
            json!("aus den Einstellungen")
        );
    }

    #[test]
    fn generate_uebernimmt_negative_prompt_aus_dem_payload() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();
        let payload = json!({
            "prompt": "katze",
            "negative_prompt": "hässlich",
            "params": { "negative": "wird überschrieben" }
        });

        let outcome = generate(&mut state, &gen_ctx(&payload, &settings)).expect("Job");

        assert_eq!(outcome.job["params"]["negative"], json!("hässlich"));
    }

    #[test]
    fn generate_setzt_den_ersatz_seed_wenn_keiner_kommt() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();

        // Kein `seed` im Payload ⇒ `normalizeParams` liefert -1 ⇒ Ersatz-Seed.
        let payload = json!({ "prompt": "katze" });
        let outcome = generate(&mut state, &gen_ctx(&payload, &settings)).expect("Job");
        assert_eq!(outcome.job["params"]["seed"], json!(123_456));

        // Ausdrückliches `seed: -1` wird genauso ersetzt.
        let mut second = running_sd_state();
        let payload = json!({ "prompt": "katze", "params": { "seed": -1 } });
        let outcome = generate(&mut second, &gen_ctx(&payload, &settings)).expect("Job");
        assert_eq!(outcome.job["params"]["seed"], json!(123_456));

        // `seed: 0` gilt im JS als gesetzt und bleibt stehen.
        let mut third = running_sd_state();
        let payload = json!({ "prompt": "katze", "params": { "seed": 0 } });
        let outcome = generate(&mut third, &gen_ctx(&payload, &settings)).expect("Job");
        assert_eq!(outcome.job["params"]["seed"], json!(0));
    }

    #[test]
    fn generate_comfy_nutzt_die_comfy_parameter() {
        let settings = settings_at(&data_dir());
        let mut state = ImageServiceState {
            engine: EngineState {
                child: None,
                state: EngineRunState::Running,
                engine_id: Some(COMFY_ENGINE.to_string()),
                model_id: Some("ckpt:sd_xl_base_1.0.safetensors".to_string()),
                model_name: Some("sd_xl_base_1.0.safetensors".to_string()),
                url: Some("http://127.0.0.1:8188".to_string()),
                ..EngineState::default()
            },
            ..ImageServiceState::default()
        };
        let payload = json!({
            "prompt": "katze",
            "params": {
                "steps": 500, "cfg": 99, "width": 1000, "height": 100, "batch": 9,
                "sampler": "dpmpp_2m", "scheduler": "karras", "seed": -1
            }
        });

        let outcome = generate(&mut state, &gen_ctx(&payload, &settings)).expect("Job");

        assert_eq!(outcome.target, GenerateTarget::Comfy);
        assert_eq!(outcome.job["engineId"], json!("comfyui"));
        assert_eq!(
            outcome.job["modelId"],
            json!("ckpt:sd_xl_base_1.0.safetensors")
        );
        assert_eq!(
            outcome.job["params"],
            json!({
                "steps": 100,
                "cfg": 30,
                "width": 1024,
                "height": 256,
                "seed": 123_456,
                "batch": 4,
                "sampler": "dpmpp_2m",
                "scheduler": "karras",
                "negative": ""
            })
        );
        assert_eq!(outcome.job["count"], json!(4));
    }

    #[test]
    fn generate_ncnn_ergaenzt_budgets_und_geraetewahl() {
        let settings = settings_at(&data_dir());
        let mut state = ImageServiceState {
            engine: EngineState {
                child: None,
                state: EngineRunState::Running,
                engine_id: Some(NCNN_ENGINE.to_string()),
                model_id: Some("minimax-h3-ncnn".to_string()),
                model_name: Some("MiniMax H3 Image".to_string()),
                ..EngineState::default()
            },
            ..ImageServiceState::default()
        };
        let payload = json!({
            "prompt": "katze",
            "params": { "ramBudget": 12.6, "vramBudget": 0, "roughMode": "light", "batch": 2 }
        });

        let outcome = generate(&mut state, &gen_ctx(&payload, &settings)).expect("Job");

        assert_eq!(outcome.target, GenerateTarget::Ncnn);
        let params = &outcome.job["params"];
        assert_eq!(params["steps"], json!(6));
        assert_eq!(params["batch"], json!(2));
        assert_eq!(params["seed"], json!(123_456));
        // `toBudget(12.6)` ⇒ 13, `toBudget(0)` ⇒ null.
        assert_eq!(params["ramBudget"], json!(13));
        assert_eq!(params["vramBudget"], Value::Null);
        assert_eq!(params["roughMode"], json!("light"));
        // Fehlendes `gpuId` wird wie `null` behandelt.
        assert_eq!(params["gpuId"], Value::Null);
    }

    #[test]
    fn generate_ohne_geladenes_modell_scheitert() {
        let settings = settings_at(&data_dir());
        let payload = json!({ "prompt": "katze" });

        // Engine gestoppt.
        let mut stopped = ImageServiceState::default();
        let error =
            generate(&mut stopped, &gen_ctx(&payload, &settings)).expect_err("nicht bereit");
        assert_eq!(error, GenerateError::NotReady);
        assert_eq!(error.code(), "img.error.notReady");
        assert!(stopped.jobs.is_empty());

        // Engine läuft, aber ohne Modell.
        let mut without_model = running_sd_state();
        without_model.engine.model_id = None;
        let error =
            generate(&mut without_model, &gen_ctx(&payload, &settings)).expect_err("kein Modell");
        assert_eq!(error, GenerateError::NotReady);

        // Leere Modell-ID zählt wie keine Modell-ID (`!engineState.modelId`).
        let mut empty_model = running_sd_state();
        empty_model.engine.model_id = Some(String::new());
        let error =
            generate(&mut empty_model, &gen_ctx(&payload, &settings)).expect_err("leere ID");
        assert_eq!(error, GenerateError::NotReady);
    }

    #[test]
    fn generate_waehrend_eines_laufenden_jobs_scheitert() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();
        state.job = Some(json!({ "id": "alt", "state": "running" }));
        let payload = json!({ "prompt": "katze" });

        let error = generate(&mut state, &gen_ctx(&payload, &settings)).expect_err("belegt");
        assert_eq!(error, GenerateError::Busy);
        assert_eq!(error.code(), "img.error.busy");

        // Ein beendeter Job blockiert nicht.
        state.job = Some(json!({ "id": "alt", "state": "done" }));
        assert!(generate(&mut state, &gen_ctx(&payload, &settings)).is_ok());
    }

    #[test]
    fn generate_mit_leerem_oder_zu_langem_prompt_scheitert() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();

        let blank = json!({ "prompt": "   " });
        let error = generate(&mut state, &gen_ctx(&blank, &settings)).expect_err("leer");
        assert_eq!(error, GenerateError::PromptEmpty);
        assert_eq!(error.code(), "img.error.promptEmpty");

        let missing = json!({});
        let error = generate(&mut state, &gen_ctx(&missing, &settings)).expect_err("fehlt");
        assert_eq!(error, GenerateError::PromptEmpty);

        let long = json!({ "prompt": "a".repeat(MAX_PROMPT_LENGTH + 1) });
        let error = generate(&mut state, &gen_ctx(&long, &settings)).expect_err("zu lang");
        assert_eq!(error, GenerateError::PromptLong);
        assert_eq!(error.code(), "img.error.promptLong");

        // Genau an der Grenze ist erlaubt.
        let edge = json!({ "prompt": "a".repeat(MAX_PROMPT_LENGTH) });
        assert!(generate(&mut state, &gen_ctx(&edge, &settings)).is_ok());
    }

    #[test]
    fn generate_mit_unbekannter_engine_scheitert_ohne_job() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();
        state.engine.engine_id = Some("unbekannt".to_string());
        let payload = json!({ "prompt": "katze" });

        let error = generate(&mut state, &gen_ctx(&payload, &settings)).expect_err("kein Runner");
        assert_eq!(
            error,
            GenerateError::UnknownEngine {
                id: "unbekannt".to_string()
            }
        );
        assert_eq!(error.code(), "img.error.engineUnknown");
        assert!(state.jobs.is_empty());
        assert!(state.job.is_none());
    }

    #[test]
    fn generate_ignoriert_einen_laufenden_download() {
        // 1:1: `generate()` prüft den Download-Guard im Original NICHT
        // (der gilt für `installEngine`/`downloadModel`). Hier festgehalten,
        // damit die Semantik nicht stillschweigend „verbessert“ wird.
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();
        state.download = Some(json!({ "kind": "model", "modelId": "sd-1.5", "state": "running" }));
        let payload = json!({ "prompt": "katze" });

        assert!(generate(&mut state, &gen_ctx(&payload, &settings)).is_ok());
    }

    #[test]
    fn generate_kappt_die_job_historie_auf_zwoelf() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();
        let mut ids = Vec::new();

        for index in 0..13 {
            let token = format!("t{index:05}");
            let payload = json!({ "prompt": "katze" });
            let ctx = GenerateContext {
                payload: &payload,
                settings: &settings,
                now_ms: 1_797_089_082_000.0 + f64::from(index),
                token: &token,
                random_seed: 1,
            };
            let outcome = generate(&mut state, &ctx).expect("Job");
            // Der Runner würde den Job beenden; hier direkt nachziehen.
            let mut finished = outcome.job.clone();
            finished["state"] = json!("done");
            state.update_job(finished);
            ids.push(outcome.job_id);
        }

        assert_eq!(state.jobs.len(), MAX_JOBS);
        assert_eq!(state.jobs[0]["id"], json!(ids[1]));
        assert_eq!(state.jobs[MAX_JOBS - 1]["id"], json!(ids[12]));
        assert_eq!(
            state.job.as_ref().expect("aktueller Job")["id"],
            json!(ids[12])
        );
        // Die älteste ID fällt aus Historie und Abfrage.
        assert!(job_status(&state, &ids[0]).is_none());
        assert!(job_status(&state, &ids[12]).is_some());
    }

    #[test]
    fn job_status_projiziert_rundet_und_kuerzt_den_prompt() {
        let mut state = running_sd_state();
        state.engine.logs = vec!["load model".to_string(), "step 3/20 - 3.2it/s".to_string()];
        state.update_job(json!({
            "id": "job-1",
            "state": "running",
            "phase": "sampling",
            "percent": 41.6,
            "step": 0,
            "total": 20,
            "index": 2,
            "count": 4,
            "startedAt": 1_700_000_000_000i64,
            "finishedAt": 0,
            "error": "",
            "modelId": "sdxl-turbo",
            "engineId": "sd-cpp",
            "prompt": "p".repeat(600),
            "files": [{
                "id": "a", "file": "a.png", "width": 1024, "height": 1024,
                "seed": 7, "extra": "wird nicht ausgeliefert"
            }]
        }));

        let value = job_status(&state, "job-1").expect("Projektion");

        assert_eq!(value["percent"], json!(42));
        // `job.step || null` — 0 wird zu null.
        assert_eq!(value["step"], Value::Null);
        assert_eq!(value["total"], json!(20));
        assert_eq!(value["index"], json!(2));
        assert_eq!(value["count"], json!(4));
        assert_eq!(value["finishedAt"], Value::Null);
        assert_eq!(value["error"], Value::Null);
        assert_eq!(value["speed"], json!(3.2));
        assert_eq!(value["lastLog"], json!("step 3/20 - 3.2it/s"));
        assert_eq!(value["prompt"].as_str().expect("Prompt").len(), 500);
        assert_eq!(
            value["files"],
            json!([{ "id": "a", "file": "a.png", "width": 1024, "height": 1024, "seed": 7 }])
        );
        // Genau die Felder aus `publicJob`, nichts mehr.
        let keys = value.as_object().expect("Objekt");
        assert_eq!(keys.len(), 17);
        assert!(!keys.contains_key("params"));
        assert!(!keys.contains_key("cancelRequested"));
    }

    #[test]
    fn job_status_liefert_null_fuer_unbekannte_ids() {
        let state = running_sd_state();
        assert!(job_status(&state, "gibts-nicht").is_none());
        assert!(job_status(&state, "").is_none());
    }

    #[test]
    fn cancel_job_markiert_laufenden_job_und_meldet_abbruch() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();
        let payload = json!({ "prompt": "katze" });
        let outcome = generate(&mut state, &gen_ctx(&payload, &settings)).expect("Job");

        let cancel = cancel_job(&mut state, &outcome.job_id).expect("Abbruch");

        assert_eq!(cancel.result(), json!({ "cancelled": true }));
        // Signal in Historie UND aktuellem Job; der Zustand bleibt bis zum
        // Runner-Ende `running` (wie im Original).
        assert_eq!(state.jobs[0]["cancelRequested"], json!(true));
        assert_eq!(
            state.job.as_ref().expect("aktueller Job")["cancelRequested"],
            json!(true)
        );
        assert_eq!(state.jobs[0]["state"], json!("running"));
    }

    #[test]
    fn cancel_job_meldet_den_zustand_eines_beendeten_jobs() {
        let mut state = running_sd_state();
        state.update_job(json!({ "id": "job-1", "state": "done", "cancelRequested": false }));

        let cancel = cancel_job(&mut state, "job-1").expect("bekannter Job");

        assert_eq!(
            cancel.result(),
            json!({ "cancelled": false, "state": "done" })
        );
        assert_eq!(state.jobs[0]["cancelRequested"], json!(false));
    }

    #[test]
    fn cancel_job_meldet_unbekannte_ids_als_weg() {
        let mut state = running_sd_state();
        let error = cancel_job(&mut state, "gibts-nicht").expect_err("unbekannt");
        assert_eq!(error, CancelJobError::Gone);
        assert_eq!(error.code(), "img.error.jobGone");
    }

    #[test]
    fn stop_raeumt_engine_job_und_comfy_prozess_ab() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();
        let payload = json!({ "prompt": "katze" });
        generate(&mut state, &gen_ctx(&payload, &settings)).expect("Job");
        state.started_comfy = Some(json!({ "pid": 4711 }));

        assert!(stop(&mut state));

        assert_eq!(state.engine.state, EngineRunState::Stopped);
        assert!(state.job.is_none());
        assert!(state.started_comfy.is_none());
        // Wie im Original bleiben Engine-Kennung und Adresse stehen.
        assert_eq!(state.engine.engine_id.as_deref(), Some(SD_ENGINE));
        assert_eq!(state.engine.url.as_deref(), Some("http://127.0.0.1:10120"));
    }

    #[test]
    fn stop_behaelt_die_job_historie() {
        let settings = settings_at(&data_dir());
        let mut state = running_sd_state();
        let payload = json!({ "prompt": "katze" });
        let outcome = generate(&mut state, &gen_ctx(&payload, &settings)).expect("Job");

        stop(&mut state);

        // `jobs` bleibt im JS unangetastet — `jobStatus` findet alte Jobs weiter.
        assert_eq!(state.jobs.len(), 1);
        assert!(job_status(&state, &outcome.job_id).is_some());
    }

    /* ------------------------ Downloads ------------------------- */

    /// Installer-Doppel: meldet Fortschritt, wartet optional und endet dann.
    struct FakeInstaller {
        progress: Vec<Value>,
        outcome: Result<Value, String>,
        delay: Duration,
    }

    impl FakeInstaller {
        fn ok(progress: Vec<Value>) -> Self {
            Self {
                progress,
                outcome: Ok(json!({"id": "ncnn-h3"})),
                delay: Duration::ZERO,
            }
        }

        fn failing(progress: Vec<Value>) -> Self {
            Self {
                progress,
                outcome: Err("Netz weg".to_string()),
                delay: Duration::ZERO,
            }
        }

        fn hanging() -> Self {
            Self {
                progress: vec![json!({"percent": 5})],
                outcome: Ok(json!({})),
                delay: Duration::from_secs(30),
            }
        }
    }

    impl EngineInstaller for FakeInstaller {
        fn install<'a>(
            &'a self,
            _engine_id: &'a str,
            _backends_dir: &'a Path,
            on_progress: &'a mut (dyn FnMut(Value) + Send),
        ) -> Pin<Box<dyn std::future::Future<Output = Result<Value, WorkerError>> + Send + 'a>>
        {
            let progress = self.progress.clone();
            let outcome = self.outcome.clone();
            let delay = self.delay;
            Box::pin(async move {
                for patch in progress {
                    on_progress(patch);
                    tokio::task::yield_now().await;
                }
                tokio::time::sleep(delay).await;
                match outcome {
                    Ok(value) => Ok(value),
                    Err(message) => Err(WorkerError::Unknown(message)),
                }
            })
        }
    }

    /// Downloader-Attrappe für Modell-Downloads.
    struct FakeDownloader {
        progress: Vec<Value>,
        fail: bool,
    }

    impl ModelDownloader for FakeDownloader {
        fn download<'a>(
            &'a self,
            _model_id: &'a str,
            _models_dir: &'a Path,
            _cancel: &'a AtomicBool,
            on_progress: &'a mut (dyn FnMut(Value) + Send),
        ) -> Pin<Box<dyn std::future::Future<Output = Result<Value, WorkerError>> + Send + 'a>>
        {
            let progress = self.progress.clone();
            let fail = self.fail;
            Box::pin(async move {
                for patch in progress {
                    on_progress(patch);
                    tokio::task::yield_now().await;
                }
                if fail {
                    return Err(WorkerError::Unknown("kaputt".to_string()));
                }
                Ok(json!({"modelId": "sdxl-turbo"}))
            })
        }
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

    #[test]
    fn notify_download_drosselt_und_sendet_force_sofort() {
        let entry = json!({"kind": "engine", "state": "running", "percent": 10});
        let mut sent = Vec::new();
        let mut last = 0.0;
        assert!(notify_download(
            &mut last,
            false,
            1_000.0,
            Some(&entry),
            &mut |value| { sent.push(value) }
        ));
        // 100 ms später: gedrosselt.
        assert!(!notify_download(
            &mut last,
            false,
            1_100.0,
            Some(&entry),
            &mut |value| { sent.push(value) }
        ));
        assert_eq!(sent.len(), 1);
        // Abschluss geht immer sofort raus.
        assert!(notify_download(
            &mut last,
            true,
            1_120.0,
            Some(&entry),
            &mut |value| { sent.push(value) }
        ));
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].as_ref().unwrap()["percent"], json!(10));
    }

    #[test]
    fn prepare_engine_install_blockt_laufenden_download() {
        let root = temp_dir("dl-guard");
        let settings = settings_at(&root);
        let mut state = ImageServiceState {
            download: Some(json!({"state": "running"})),
            ..Default::default()
        };
        let error = prepare_engine_install(&mut state, &settings, "ncnn-h3", 1_000.0).unwrap_err();
        assert_eq!(error, DownloadStartError::Running);
        assert_eq!(error.code(), "img.error.downloadRunning");
        // Der laufende Eintrag bleibt unangetastet.
        assert_eq!(state.download.as_ref().unwrap()["state"], json!("running"));
    }

    #[test]
    fn prepare_engine_install_meldet_unbekannte_engine() {
        let root = temp_dir("dl-unknown");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        let error = prepare_engine_install(&mut state, &settings, "wat", 1_000.0).unwrap_err();
        assert_eq!(
            error,
            DownloadStartError::EngineUnknown { id: "wat".into() }
        );
        assert_eq!(error.code(), "img.error.engineUnknown");
        assert!(state.download.is_none());
    }

    #[test]
    fn prepare_engine_install_meldet_comfy_ohne_download() {
        let root = temp_dir("dl-comfy");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        let error =
            prepare_engine_install(&mut state, &settings, COMFY_ENGINE, 1_000.0).unwrap_err();
        assert_eq!(error, DownloadStartError::ComfyNoDownload);
        assert_eq!(error.code(), "img.error.comfyNoDownload");
    }

    #[test]
    fn prepare_engine_install_meldet_bereits_installiert() {
        let root = temp_dir("dl-installed");
        let settings = settings_at(&root);
        install_manifest(&settings, "ncnn-h3");
        let mut state = ImageServiceState::default();
        let start = prepare_engine_install(&mut state, &settings, "ncnn-h3", 1_000.0).unwrap();
        assert_eq!(
            start,
            InstallStart::AlreadyInstalled {
                engine_id: "ncnn-h3".into()
            }
        );
        assert_eq!(
            start.result(),
            json!({"alreadyInstalled": true, "engineId": "ncnn-h3"})
        );
        assert!(state.download.is_none());
    }

    #[test]
    fn prepare_model_download_meldet_unbekanntes_modell() {
        let root = temp_dir("dl-model-unknown");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        let error = prepare_model_download(&mut state, &settings, "wat", 1_000.0).unwrap_err();
        assert_eq!(error, DownloadStartError::ModelUnknown { id: "wat".into() });
    }

    #[tokio::test]
    async fn install_engine_fuehrt_zustand_bis_done() {
        let root = temp_dir("dl-engine-done");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        let ticks = std::sync::atomic::AtomicI64::new(900);
        let clock = move || (ticks.fetch_add(1, Ordering::SeqCst) + 100) as f64;
        let installer = FakeInstaller::ok(vec![
            json!({"phase": "download", "engineId": "ncnn-h3", "file": "x.zip", "received": 10, "total": 100, "percent": 10.0}),
            json!({"phase": "download", "engineId": "ncnn-h3", "received": 50, "percent": 50.0}),
            json!({"phase": "extract", "engineId": "ncnn-h3", "percent": 100.0}),
        ]);
        let mut notifications: Vec<Option<Value>> = Vec::new();
        let outcome = {
            let mut notify = |value: Option<Value>| notifications.push(value);
            let mut run = DownloadRun::new(&clock, &mut notify, Duration::from_millis(5));
            install_engine(
                &mut state, &settings, "ncnn-h3", 1_000.0, &mut run, &installer,
            )
            .await
        }
        .expect("Start");

        assert_eq!(
            outcome.result(),
            json!({"started": true, "engineId": "ncnn-h3"})
        );
        assert_eq!(state.download.as_ref().unwrap()["state"], json!("done"));
        assert_eq!(state.download.as_ref().unwrap()["phase"], json!("done"));
        assert_eq!(state.download.as_ref().unwrap()["percent"], json!(100));
        assert_eq!(state.download.as_ref().unwrap()["received"], json!(50));
        assert_eq!(state.download.as_ref().unwrap()["kind"], json!("engine"));
        // Erste Meldung beim Start, Abschlussmeldung — dazwischen gedrosselt.
        assert_eq!(notifications.len(), 2);
        assert_eq!(
            notifications[0].as_ref().unwrap()["state"],
            json!("running")
        );
        assert_eq!(notifications[1].as_ref().unwrap()["state"], json!("done"));
    }

    #[tokio::test]
    async fn install_engine_setzt_fehlerzustand_mit_text() {
        let root = temp_dir("dl-engine-error");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        let clock = || 5_000.0;
        let installer = FakeInstaller::failing(vec![json!({"percent": 12.0})]);
        let mut sent = 0usize;
        {
            let mut notify = |_value: Option<Value>| sent += 1;
            let mut run = DownloadRun::new(&clock, &mut notify, Duration::from_millis(5));
            install_engine(
                &mut state, &settings, "ncnn-h3", 1_000.0, &mut run, &installer,
            )
            .await
            .expect("Start");
        }

        let entry = state.download.clone().unwrap();
        assert_eq!(entry["state"], json!("error"));
        assert!(entry["error"].as_str().unwrap_or("").contains("Netz weg"));
        assert_eq!(sent, 2, "Start plus Abschluss-Fehler");
    }

    #[tokio::test]
    async fn install_engine_bricht_laufenden_download_ab() {
        let root = temp_dir("dl-engine-cancel");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        prepare_engine_install(&mut state, &settings, "ncnn-h3", 1_000.0).expect("Eintrag");
        let cancel = state.download_cancel.clone();
        let installer = Arc::new(FakeInstaller::hanging());
        let settings_for_task = settings.clone();

        let task = tokio::spawn(async move {
            let clock = || 1_000.0;
            let mut notify = |_value: Option<Value>| {};
            let mut run = DownloadRun::new(&clock, &mut notify, Duration::from_millis(5));
            run.install_engine(
                &mut state,
                &settings_for_task,
                "ncnn-h3",
                installer.as_ref(),
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        cancel.request();
        let entry = task.await.expect("Task");
        assert_eq!(entry["state"], json!("cancelled"));
        assert_eq!(entry["error"], json!("Abgebrochen."));
    }

    #[tokio::test]
    async fn download_model_fuehrt_zustand_bis_done() {
        let root = temp_dir("dl-model-done");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        let clock = || 5_000.0;
        let downloader = FakeDownloader {
            progress: vec![
                json!({"modelId": "sdxl-turbo", "file": "a.safetensors", "role": "model",
                       "doneBytes": 5, "totalBytes": 10, "filesDone": 0, "filesTotal": 1,
                       "received": 5, "fileTotal": 10, "percent": 50.0}),
                json!({"modelId": "sdxl-turbo", "doneBytes": 10, "totalBytes": 10,
                       "filesDone": 1, "filesTotal": 1, "percent": 100.0, "phase": "done"}),
            ],
            fail: false,
        };
        let mut sent = 0usize;
        let outcome = {
            let mut notify = |_value: Option<Value>| sent += 1;
            let mut run = DownloadRun::new(&clock, &mut notify, Duration::from_millis(5));
            download_model(
                &mut state,
                &settings,
                "sdxl-turbo",
                1_000.0,
                &mut run,
                &downloader,
            )
            .await
        }
        .expect("Start");

        assert_eq!(
            outcome.result(),
            json!({"started": true, "modelId": "sdxl-turbo"})
        );
        let entry = state.download.clone().unwrap();
        assert_eq!(entry["state"], json!("done"));
        assert_eq!(entry["phase"], json!("done"));
        assert_eq!(entry["percent"], json!(100));
        assert_eq!(entry["filesDone"], json!(1));
        assert_eq!(entry["kind"], json!("model"));
        assert_eq!(entry["modelId"], json!("sdxl-turbo"));
        assert!(sent >= 2);
    }

    #[tokio::test]
    async fn download_model_setzt_fehlerzustand() {
        let root = temp_dir("dl-model-error");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        let clock = || 5_000.0;
        let downloader = FakeDownloader {
            progress: vec![json!({"percent": 3.0})],
            fail: true,
        };
        {
            let mut notify = |_value: Option<Value>| {};
            let mut run = DownloadRun::new(&clock, &mut notify, Duration::from_millis(5));
            download_model(
                &mut state,
                &settings,
                "sdxl-turbo",
                1_000.0,
                &mut run,
                &downloader,
            )
            .await
            .expect("Start");
        }
        let entry = state.download.clone().unwrap();
        assert_eq!(entry["state"], json!("error"));
        assert!(entry["error"].as_str().unwrap_or("").contains("kaputt"));
    }

    #[test]
    fn cancel_download_ohne_laufenden_download_ist_false() {
        let mut state = ImageServiceState::default();
        let clock = || 5_000.0;
        let mut sent = 0usize;
        let mut notify = |_value: Option<Value>| sent += 1;
        let mut run = DownloadRun::new(&clock, &mut notify, Duration::from_millis(5));
        let outcome = cancel_download(&mut state, &mut run);
        assert!(!outcome.cancelled);
        assert_eq!(outcome.result(), json!({"cancelled": false}));
        assert_eq!(sent, 0);
    }

    #[test]
    fn cancel_download_setzt_zustand_und_signal() {
        let mut state = ImageServiceState {
            download: Some(json!({"kind": "engine", "state": "running", "percent": 30})),
            ..Default::default()
        };
        let clock = || 5_000.0;
        let mut sent: Vec<Option<Value>> = Vec::new();
        let mut notify = |value: Option<Value>| sent.push(value);
        let mut run = DownloadRun::new(&clock, &mut notify, Duration::from_millis(5));
        let outcome = cancel_download(&mut state, &mut run);
        assert!(outcome.cancelled);
        assert!(state.download_cancel.is_cancelled());
        assert_eq!(
            state.download.as_ref().unwrap()["state"],
            json!("cancelled")
        );
        assert_eq!(sent.len(), 1);
        let pushed = sent[0].as_ref().expect("Meldung");
        assert_eq!(pushed["state"], json!("cancelled"));
        assert_eq!(pushed["percent"], json!(30));
    }

    #[test]
    fn delete_model_loescht_den_modellordner() {
        let root = temp_dir("del-model");
        let settings = settings_at(&root);
        let state = ImageServiceState::default();
        install_model(&settings.paths.models_dir, "sdxl-turbo");
        let dir = settings.paths.models_dir.join("sdxl-turbo");
        assert!(dir.exists());
        let removed = delete_model(&state, &settings, "sdxl-turbo").expect("Löschung");
        assert_eq!(removed, "sdxl-turbo");
        assert!(!dir.exists());
    }

    #[test]
    fn delete_model_blockt_geladenes_modell() {
        let root = temp_dir("del-model-loaded");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        state.engine.model_id = Some("sdxl-turbo".to_string());
        install_model(&settings.paths.models_dir, "sdxl-turbo");
        let error = delete_model(&state, &settings, "sdxl-turbo").unwrap_err();
        assert!(matches!(
            error,
            DeleteModelError::Guard(ImageServiceError::ModelLoaded)
        ));
        assert!(settings.paths.models_dir.join("sdxl-turbo").exists());
    }

    #[test]
    fn remove_engine_entfernt_den_backend_ordner() {
        let root = temp_dir("del-engine");
        let settings = settings_at(&root);
        let state = ImageServiceState::default();
        let binary = install_manifest(&settings, "ncnn-h3");
        assert!(binary.exists());
        remove_engine(&state, &settings, "ncnn-h3").expect("Entfernen");
        assert!(!settings.paths.backends_dir.join("ncnn-h3").exists());
    }

    #[test]
    fn remove_engine_blockt_laufende_engine() {
        let root = temp_dir("del-engine-busy");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        state.engine.engine_id = Some("ncnn-h3".to_string());
        install_manifest(&settings, "ncnn-h3");
        let error = remove_engine(&state, &settings, "ncnn-h3").unwrap_err();
        assert!(matches!(
            error,
            RemoveEngineError::Guard(ImageServiceError::EngineInUse)
        ));
    }

    #[test]
    fn refresh_gallery_version_setzt_die_version() {
        use crate::image_download;
        let root = temp_dir("gallery-version");
        let settings = settings_at(&root);
        let mut state = ImageServiceState::default();
        assert_eq!(state.gallery_version, "0");
        let meta = serde_json::Map::new();
        image_download::save_image(&settings.paths.images_dir, b"PNG", &meta).expect("Bild");
        let gallery = refresh_gallery_version(&mut state, &settings);
        assert_eq!(gallery.len(), 1);
        assert_ne!(state.gallery_version, "0");
        assert!(state.gallery_version.contains(':'));
    }
}
