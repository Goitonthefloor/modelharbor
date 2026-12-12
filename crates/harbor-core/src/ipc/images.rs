//! Image channels — port of the `images:*` handlers of `electron/main.js`
//! (592–623).
//!
//! The image logic itself lives in the slices: [`crate::image_service`]
//! (settings, guards, public shapes), [`crate::image_download`] (files,
//! gallery, engine archives), [`crate::image_engine`] (HTTP, probes, engine
//! processes) and [`crate::image_service_orchestration`] (the `createImageService`
//! methods). This module is the channel layer the JS closure was: it maps
//! `handle('images:x', …)` onto the slice function, applies the outcome to
//! `ImageServiceState` and persists what `saveImageSettings()` persisted.
//!
//! **Not ported, on purpose:**
//!
//! * `images:thumb` needs `nativeImage` (Electron) to downscale; without
//!   Electron there is no thumbnail — the renderer scales the full image
//!   instead. The ID→file resolution it wraps is [`image_download::image_path`],
//!   which *is* ported (see [`Images::reveal_image`]).
//! * `shell.openPath` (`images:openDir`) and `shell.showItemInFolder`
//!   (`images:revealImage`) are shell actions. The folder/path work is here
//!   ([`Images::open_dir`], [`Images::reveal_image`]); opening is the window's
//!   job.
//! * Process work — starting the engine (`startComfy`, `startSd`), the job
//!   runners and the download pumps ([`image_service_orchestration::DownloadRun`])
//!   — belongs to the runtime. The channel layer does the guard and
//!   preparation steps, which is exactly what the JS handler did before the
//!   first `await` of a process start.
//!
//! Why the facts are parameters: the JS service called `scanHardware()`,
//! `diskFreeGB()`, `listInstalledEngines()`, `comfyProbe()` and
//! `galleryList()` itself. Here the caller passes them in, so the channel layer
//! stays free of I/O policy and testable.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::image_download::{self, GalleryError, GALLERY_LIMIT};
use crate::image_engine::{self, ComfyCache};
use crate::image_logic::HwInfo;
use crate::image_service::{self, ImageServiceError, ImageSettings};
use crate::image_service_orchestration::{
    self as orch, CatalogInput, ComfyState, DownloadRun, ImageServiceState,
};

use super::session::{self, Session};
use super::ErrorEnvelope;

/* ----------------------------- Dispatch-Tabelle ---------------------------- */

/// One `images:*` channel of `main.js`, in file order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageChannel {
    Catalog,
    Status,
    Load,
    Unload,
    Generate,
    Job,
    CancelJob,
    EngineInstall,
    EngineRemove,
    ModelDownload,
    ModelDelete,
    CancelDownload,
    Gallery,
    Thumb,
    Full,
    DeleteImage,
    RevealImage,
    SaveSettings,
    CheckComfy,
    ComfyCheckpoints,
    ComfyStart,
    OpenDir,
}

/// What a channel changes in [`ImageServiceState`] or in the settings.
///
/// This is the table the round-trip tests check: the channel name decides which
/// piece of state moves, independent of the slice that does the work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageEffect {
    /// Engine lifecycle (`state.engine`) — load/unload/start/stop.
    Engine,
    /// Job store (`state.jobs`/`state.job`).
    Job,
    /// Download entry (`state.download`, guards, cancel signal).
    Download,
    /// Persisted `settings.images`.
    Settings,
    /// Gallery files plus `state.galleryVersion`.
    Gallery,
    /// Read-only answer — nothing in the state moves.
    None,
}

impl ImageChannel {
    /// `handle('images:x', …)` name → channel.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        let rest = name.strip_prefix("images:")?;
        Some(match rest {
            "catalog" => Self::Catalog,
            "status" => Self::Status,
            "load" => Self::Load,
            "unload" => Self::Unload,
            "generate" => Self::Generate,
            "job" => Self::Job,
            "cancelJob" => Self::CancelJob,
            "engineInstall" => Self::EngineInstall,
            "engineRemove" => Self::EngineRemove,
            "modelDownload" => Self::ModelDownload,
            "modelDelete" => Self::ModelDelete,
            "cancelDownload" => Self::CancelDownload,
            "gallery" => Self::Gallery,
            "thumb" => Self::Thumb,
            "full" => Self::Full,
            "deleteImage" => Self::DeleteImage,
            "revealImage" => Self::RevealImage,
            "saveSettings" => Self::SaveSettings,
            "checkComfy" => Self::CheckComfy,
            "comfyCheckpoints" => Self::ComfyCheckpoints,
            "comfyStart" => Self::ComfyStart,
            "openDir" => Self::OpenDir,
            _ => return None,
        })
    }

    /// `false` only for the channel that cannot exist without Electron.
    #[must_use]
    pub fn ported(self) -> bool {
        self != Self::Thumb
    }

    /// Expected state effect of the channel.
    #[must_use]
    pub fn effect(self) -> ImageEffect {
        match self {
            Self::Load | Self::Unload | Self::ComfyStart => ImageEffect::Engine,
            Self::Generate | Self::Job | Self::CancelJob => ImageEffect::Job,
            Self::EngineInstall | Self::ModelDownload | Self::CancelDownload => {
                ImageEffect::Download
            }
            Self::SaveSettings | Self::CheckComfy => ImageEffect::Settings,
            Self::Gallery | Self::Full | Self::DeleteImage | Self::RevealImage => {
                ImageEffect::Gallery
            }
            Self::Catalog
            | Self::Status
            | Self::EngineRemove
            | Self::ModelDelete
            | Self::ComfyCheckpoints
            | Self::Thumb
            | Self::OpenDir => ImageEffect::None,
        }
    }
}

/* ------------------------------- Kanal-Schicht ----------------------------- */

/// Facts `loadModel()` fetched itself in the JS (`scanHardware`, `diskFreeGB`,
/// `listInstalledEngines`, `refreshComfy`).
pub struct LoadFacts<'a> {
    pub settings: &'a ImageSettings,
    pub hardware: Option<&'a HwInfo>,
    pub free_disk_gb: Option<f64>,
    pub installed_engines: &'a [Value],
    pub comfy: &'a ComfyState,
    pub now_ms: f64,
}

/// The `createImageService` closure state plus the settings document it saved.
pub struct Images<'a> {
    pub state: &'a mut ImageServiceState,
    /// The `Session` keeps `settings.json`; `settings.images` is what the
    /// service wrote with `saveImageSettings()`.
    pub session: &'a mut Session,
}

impl<'a> Images<'a> {
    #[must_use]
    pub fn new(state: &'a mut ImageServiceState, session: &'a mut Session) -> Self {
        Self { state, session }
    }

    fn lang(&self) -> &str {
        self.session
            .settings
            .get("language")
            .and_then(Value::as_str)
            .unwrap_or(crate::i18n::DEFAULT_LANG)
    }

    /// `imageSettings()`.
    #[must_use]
    pub fn settings(&self) -> ImageSettings {
        let images = self
            .session
            .settings
            .get("images")
            .cloned()
            .unwrap_or(Value::Null);
        image_service::image_settings(&images, &self.session.data_dir)
    }

    fn images_value(&self) -> Value {
        self.session
            .settings
            .get("images")
            .cloned()
            .unwrap_or_else(|| json!({}))
    }

    /// `saveImageSettings(patch)` including the write: merge, validate, create
    /// the folders, persist `settings.images` and answer with the resolved
    /// settings (the JS returned `imageSettings()`).
    pub fn save_settings(&mut self, patch: &Value) -> Result<Value, ErrorEnvelope> {
        let previous = self.images_value();
        let data_dir = self.session.data_dir.clone();
        let merged = image_service::merge_image_settings(&previous, patch, &data_dir)
            .map_err(|err| self.settings_error(err))?;
        let images = Value::Object(merged);
        let resolved = image_service::image_settings(&images, &data_dir);
        orch::ensure_dirs(&resolved).map_err(|err| self.orchestration_error(err))?;
        session::save_settings(self.session, &json!({ "images": images }))?;
        Ok(serde_json::to_value(&resolved).unwrap_or(Value::Null))
    }

    /// `catalog()` — engines, models, ComfyUI, hardware, gallery and status.
    pub fn catalog(&mut self, input: CatalogInput<'_>) -> Value {
        orch::catalog(self.state, input)
    }

    /// `status()`.
    #[must_use]
    pub fn status(&self) -> Value {
        orch::status(self.state, &self.settings())
    }

    /// `loadModel(modelId)` — guards, resolved engine, persisted choice.
    ///
    /// The process start (`stopEngine()`/`startSd`) stays with the runtime; the
    /// JS returned `{starting}` before that await, so the answer is complete.
    pub fn load_model(
        &mut self,
        model_id: &str,
        facts: &LoadFacts<'_>,
    ) -> Result<Value, ErrorEnvelope> {
        let outcome = {
            let request = crate::image_service_orchestration::LoadModelRequest {
                model_id,
                engine: &self.state.engine,
                job: self.state.job.as_ref(),
                settings: facts.settings,
                hardware: facts.hardware,
                free_disk_gb: facts.free_disk_gb,
                installed_engines: facts.installed_engines,
                comfy: facts.comfy,
                now_ms: facts.now_ms,
            };
            orch::load_model(&request).map_err(|err| load_error(self.lang(), err))?
        };
        self.state.engine = outcome.engine.clone();
        self.save_settings(&Value::Object(outcome.settings_patch.clone()))?;
        Ok(outcome.result())
    }

    /// `unload()` — engine back to `stopped`, model choice cleared.
    pub fn unload(&mut self) -> Result<Value, ErrorEnvelope> {
        let outcome = orch::unload(self.state);
        self.save_settings(&Value::Object(outcome.settings_patch.clone()))?;
        Ok(outcome.result())
    }

    /// `generate(payload)` — job entry, ID and the runner the caller starts.
    pub fn generate(
        &mut self,
        payload: &Value,
        now_ms: f64,
        token: &str,
        random_seed: i64,
    ) -> Result<Value, ErrorEnvelope> {
        let settings = self.settings();
        let outcome = {
            let context = crate::image_service_orchestration::GenerateContext {
                payload,
                settings: &settings,
                now_ms,
                token,
                random_seed,
            };
            orch::generate(self.state, &context).map_err(|err| generate_error(self.lang(), err))?
        };
        self.state.store_job(outcome.job.clone());
        Ok(outcome.result())
    }

    /// `jobStatus(jobId)` — `null` for an unknown ID (the JS returned
    /// `undefined`, which the renderer treats the same way).
    #[must_use]
    pub fn job(&self, job_id: &str) -> Value {
        orch::job_status(self.state, job_id).unwrap_or(Value::Null)
    }

    /// `cancelJob(jobId)` — sets `cancelRequested`; the runner stops the step.
    pub fn cancel_job(&mut self, job_id: &str) -> Result<Value, ErrorEnvelope> {
        let outcome = orch::cancel_job(self.state, job_id)
            .map_err(|err| envelope(self.lang(), err.code(), None))?;
        Ok(outcome.result())
    }

    /// `installEngine(engineId)` — guards plus the download entry. The download
    /// itself is [`DownloadRun::install_engine`].
    pub fn engine_install(&mut self, engine_id: &str, now_ms: f64) -> Result<Value, ErrorEnvelope> {
        let settings = self.settings();
        let start = orch::prepare_engine_install(self.state, &settings, engine_id, now_ms)
            .map_err(|err| download_start_error(self.lang(), err))?;
        Ok(start.result())
    }

    /// `removeEngine(engineId)` — guard, then the backend folder goes.
    pub fn engine_remove(&mut self, engine_id: &str) -> Result<Value, ErrorEnvelope> {
        let settings = self.settings();
        orch::remove_engine(self.state, &settings, engine_id)
            .map_err(|err| remove_engine_error(self.lang(), err))?;
        Ok(Value::Null)
    }

    /// `downloadModel(modelId)` — guards plus the download entry. The download
    /// itself is [`DownloadRun::download_model`].
    pub fn model_download(&mut self, model_id: &str, now_ms: f64) -> Result<Value, ErrorEnvelope> {
        let settings = self.settings();
        let start = orch::prepare_model_download(self.state, &settings, model_id, now_ms)
            .map_err(|err| download_start_error(self.lang(), err))?;
        Ok(start.result())
    }

    /// `deleteModel(modelId)` — guard, then the model folder goes.
    pub fn model_delete(&mut self, model_id: &str) -> Result<Value, ErrorEnvelope> {
        let settings = self.settings();
        orch::delete_model(self.state, &settings, model_id)
            .map_err(|err| delete_model_error(self.lang(), err))?;
        Ok(Value::Null)
    }

    /// `cancelDownload()` — cancel signal plus `state: cancelled`.
    pub fn cancel_download(&mut self, run: &mut DownloadRun<'_>) -> Value {
        orch::cancel_download(self.state, run).result()
    }

    /// `gallery()` — the media list, newest first.
    #[must_use]
    pub fn gallery(&self) -> Value {
        let settings = self.settings();
        let list = image_download::gallery_list(&settings.paths.images_dir, GALLERY_LIMIT);
        serde_json::to_value(&list).unwrap_or_else(|_| json!([]))
    }

    /// `full(id)` — `{id, mime, bytes, data}` with the data URL.
    pub fn full(&self, id: &str) -> Result<Value, ErrorEnvelope> {
        let settings = self.settings();
        let image = image_download::image_full(&settings.paths.images_dir, id)
            .map_err(|err| gallery_error(self.lang(), err))?;
        Ok(serde_json::to_value(&image).unwrap_or(Value::Null))
    }

    /// `deleteImage(id)` — file plus sidecar, then the gallery version moves.
    ///
    /// The JS called `refreshGalleryVersion()` afterwards; the renderer polls
    /// `status()`/`catalog()` and notices the new fingerprint.
    pub fn delete_image(&mut self, id: &str) -> Result<Value, ErrorEnvelope> {
        let settings = self.settings();
        image_download::delete_image(&settings.paths.images_dir, id)
            .map_err(|err| gallery_error(self.lang(), err))?;
        orch::refresh_gallery_version(self.state, &settings);
        Ok(Value::String(id.to_string()))
    }

    /// `revealImage(id)` — the resolved file, guarded by the gallery pattern.
    /// `shell.showItemInFolder` of the handler stays outside.
    pub fn reveal_image(&self, id: &str) -> Result<Value, ErrorEnvelope> {
        let settings = self.settings();
        let path = image_download::image_path(&settings.paths.images_dir, id)
            .map_err(|err| gallery_error(self.lang(), err))?;
        Ok(Value::String(path.to_string_lossy().to_string()))
    }

    /// `saveSettings(patch)` — `saveImageOptions()` filtered patch, then the
    /// full settings merge.
    pub fn save_options(&mut self, patch: &Value) -> Result<Value, ErrorEnvelope> {
        let allowed = Value::Object(image_service::save_image_options(patch));
        self.save_settings(&allowed)
    }

    /// `paths: () => imageSettings().paths`.
    #[must_use]
    pub fn paths(&self) -> Value {
        Value::Object(self.settings().paths.to_map())
    }

    /// `checkComfy(url)` — normalise, probe, remember the address.
    pub async fn check_comfy(
        &mut self,
        client: &reqwest::Client,
        cache: &mut ComfyCache,
        url: Option<&str>,
        now_ms: f64,
    ) -> Result<Value, ErrorEnvelope> {
        let settings = self.settings();
        let outcome = image_engine::check_comfy(client, self.state, &settings, url, cache, now_ms)
            .await
            .map_err(|err| self.settings_error(err))?;
        self.save_settings(&outcome.settings_patch)?;
        Ok(serde_json::to_value(&outcome.comfy).unwrap_or(Value::Null))
    }

    /// `comfyCheckpoints()` — checkpoint names of the configured ComfyUI.
    pub async fn comfy_checkpoints(
        &mut self,
        client: &reqwest::Client,
        cache: &mut ComfyCache,
        now_ms: f64,
    ) -> Value {
        let settings = self.settings();
        let names =
            image_engine::comfy_checkpoints_list(client, self.state, &settings, cache, now_ms)
                .await;
        json!(names)
    }

    /// `openDir(which)` — resolve the folder, `mkdir -p`, answer with the path.
    /// `shell.openPath` of the handler stays outside.
    ///
    /// `'models'`/`'backends'` pick those folders, everything else (the JS
    /// `else` branch) the gallery folder.
    pub fn open_dir(&mut self, which: Option<&str>) -> Result<Value, ErrorEnvelope> {
        let settings = self.settings();
        let dir: PathBuf = match which {
            Some("models") => settings.paths.models_dir.clone(),
            Some("backends") => settings.paths.backends_dir.clone(),
            _ => settings.paths.images_dir.clone(),
        };
        std::fs::create_dir_all(&dir)
            .map_err(|_| ErrorEnvelope::new("error.io", "Ordner anlegen fehlgeschlagen"))?;
        Ok(Value::String(dir.to_string_lossy().to_string()))
    }

    /* ------------------------------ Fehler-Mapping ----------------------------- */

    fn settings_error(&self, err: ImageServiceError) -> ErrorEnvelope {
        envelope(self.lang(), err.code(), None)
    }

    fn orchestration_error(&self, err: orch::OrchestrationError) -> ErrorEnvelope {
        match err {
            orch::OrchestrationError::Settings(inner) => self.settings_error(inner),
            // `mkdir -p` failed: the JS surfaced the OS text unchanged.
            orch::OrchestrationError::Io(source) => ErrorEnvelope::io(&source),
        }
    }
}

/* -------------------------------- Helfer -------------------------------- */

/// `ErrorEnvelope` for an i18n key plus its interpolation values.
fn envelope(lang: &str, key: &str, params: Option<&Value>) -> ErrorEnvelope {
    let pairs: Vec<(String, String)> = match params {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(name, value)| {
                let text = match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                (name.clone(), text)
            })
            .collect(),
        _ => Vec::new(),
    };
    let refs: Vec<(&str, &str)> = pairs
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    ErrorEnvelope::i18n(lang, key, &refs)
}

fn load_error(lang: &str, err: orch::LoadModelError) -> ErrorEnvelope {
    use orch::LoadModelError as E;
    let params = match &err {
        E::ModelUnknown { id }
        | E::EngineMissing { id }
        | E::ModelMissing { id }
        | E::ModelTooBig { id } => Some(json!({ "id": id })),
        E::ComfyCheckpoint { name } => Some(json!({ "name": name, "id": name })),
        E::Busy | E::EngineBusy | E::ComfyOffline => None,
    };
    envelope(lang, err.code(), params.as_ref())
}

fn generate_error(lang: &str, err: orch::GenerateError) -> ErrorEnvelope {
    use orch::GenerateError as E;
    let params = match &err {
        E::UnknownModel { id } | E::UnknownEngine { id } => Some(json!({ "id": id })),
        E::Busy | E::NotReady | E::PromptEmpty | E::PromptLong => None,
    };
    envelope(lang, err.code(), params.as_ref())
}

fn download_start_error(lang: &str, err: orch::DownloadStartError) -> ErrorEnvelope {
    use orch::DownloadStartError as E;
    let params = match &err {
        E::EngineUnknown { id } | E::ModelUnknown { id } => Some(json!({ "id": id })),
        E::Running | E::ComfyNoDownload => None,
    };
    envelope(lang, err.code(), params.as_ref())
}

fn gallery_error(lang: &str, err: GalleryError) -> ErrorEnvelope {
    envelope(lang, err.code(), err.params().as_ref())
}

fn remove_engine_error(lang: &str, err: orch::RemoveEngineError) -> ErrorEnvelope {
    match err {
        orch::RemoveEngineError::Guard(inner) => envelope(lang, inner.code(), None),
        orch::RemoveEngineError::Engine(inner) => engine_error(lang, &inner),
    }
}

fn delete_model_error(lang: &str, err: orch::DeleteModelError) -> ErrorEnvelope {
    match err {
        orch::DeleteModelError::Guard(inner) => envelope(lang, inner.code(), None),
        orch::DeleteModelError::Files(inner) => {
            envelope(lang, inner.code(), inner.params().as_ref())
        }
    }
}

fn engine_error(lang: &str, err: &image_download::EngineError) -> ErrorEnvelope {
    envelope(lang, err.code(), err.params().as_ref())
}

/// Guard for the gallery ID shape used by `thumb` — the JS `imageData()` helper
/// checked the same pattern before reading the file.
#[must_use]
pub fn is_gallery_id(id: &str) -> bool {
    crate::image_logic::is_image_id(id)
}

/// The gallery folder of the resolved settings (used by the shell to open it).
#[must_use]
pub fn images_dir(settings: &ImageSettings) -> &Path {
    &settings.paths.images_dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_service_orchestration::EngineRunState;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mh-ipc-images-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Session on the temp folder; `settings.images` starts empty, so the
    /// folders fall back to the `dataDir` defaults (`image-models`, `images`).
    fn session_at(dir: &Path) -> Session {
        session::load_settings(dir, &session::server_defaults())
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    /* --------------------------- Dispatch-Tabelle --------------------------- */

    #[test]
    fn kanal_tabelle_deckt_alle_images_handle_ab() {
        // channel → expected state effect, in the order of `main.js`.
        let table: [(&str, ImageChannel, ImageEffect, bool); 22] = [
            (
                "images:catalog",
                ImageChannel::Catalog,
                ImageEffect::None,
                true,
            ),
            (
                "images:status",
                ImageChannel::Status,
                ImageEffect::None,
                true,
            ),
            ("images:load", ImageChannel::Load, ImageEffect::Engine, true),
            (
                "images:unload",
                ImageChannel::Unload,
                ImageEffect::Engine,
                true,
            ),
            (
                "images:generate",
                ImageChannel::Generate,
                ImageEffect::Job,
                true,
            ),
            ("images:job", ImageChannel::Job, ImageEffect::Job, true),
            (
                "images:cancelJob",
                ImageChannel::CancelJob,
                ImageEffect::Job,
                true,
            ),
            (
                "images:engineInstall",
                ImageChannel::EngineInstall,
                ImageEffect::Download,
                true,
            ),
            (
                "images:engineRemove",
                ImageChannel::EngineRemove,
                ImageEffect::None,
                true,
            ),
            (
                "images:modelDownload",
                ImageChannel::ModelDownload,
                ImageEffect::Download,
                true,
            ),
            (
                "images:modelDelete",
                ImageChannel::ModelDelete,
                ImageEffect::None,
                true,
            ),
            (
                "images:cancelDownload",
                ImageChannel::CancelDownload,
                ImageEffect::Download,
                true,
            ),
            (
                "images:gallery",
                ImageChannel::Gallery,
                ImageEffect::Gallery,
                true,
            ),
            // Native thumbnails need `nativeImage` — the only Electron-only channel.
            (
                "images:thumb",
                ImageChannel::Thumb,
                ImageEffect::None,
                false,
            ),
            (
                "images:full",
                ImageChannel::Full,
                ImageEffect::Gallery,
                true,
            ),
            (
                "images:deleteImage",
                ImageChannel::DeleteImage,
                ImageEffect::Gallery,
                true,
            ),
            (
                "images:revealImage",
                ImageChannel::RevealImage,
                ImageEffect::Gallery,
                true,
            ),
            (
                "images:saveSettings",
                ImageChannel::SaveSettings,
                ImageEffect::Settings,
                true,
            ),
            (
                "images:checkComfy",
                ImageChannel::CheckComfy,
                ImageEffect::Settings,
                true,
            ),
            (
                "images:comfyCheckpoints",
                ImageChannel::ComfyCheckpoints,
                ImageEffect::None,
                true,
            ),
            (
                "images:comfyStart",
                ImageChannel::ComfyStart,
                ImageEffect::Engine,
                true,
            ),
            (
                "images:openDir",
                ImageChannel::OpenDir,
                ImageEffect::None,
                true,
            ),
        ];
        for (name, channel, effect, ported) in table {
            assert_eq!(ImageChannel::parse(name), Some(channel), "{name}");
            assert_eq!(channel.effect(), effect, "{name}");
            assert_eq!(channel.ported(), ported, "{name}");
        }
        assert_eq!(ImageChannel::parse("images:gibtsnicht"), None);
        assert_eq!(ImageChannel::parse("server:logs"), None, "nur images:*");
        assert_eq!(ImageChannel::parse("thumb"), None);
    }

    /* ------------------------------- Engine -------------------------------- */

    #[test]
    fn unload_setzt_die_engine_zurueck_und_leert_die_wahl() {
        let dir = scratch("unload");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        state.engine.state = EngineRunState::Running;
        state.engine.model_id = Some("sd15".to_string());
        let mut images = Images::new(&mut state, &mut session);

        let out = images.unload().unwrap();
        assert_eq!(out, json!({ "unloaded": true }));
        assert_eq!(images.state.engine.state, EngineRunState::Stopped);
        assert_eq!(images.state.engine.model_id, None);
        assert_eq!(images.settings().model_id, None);
    }

    #[test]
    fn load_model_ohne_bekanntes_modell_meldet_model_unknown() {
        let dir = scratch("load-unknown");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        let mut images = Images::new(&mut state, &mut session);
        let settings = images.settings();
        let comfy = ComfyState::default();
        let facts = LoadFacts {
            settings: &settings,
            hardware: None,
            free_disk_gb: None,
            installed_engines: &[],
            comfy: &comfy,
            now_ms: 1000.0,
        };
        let err = images.load_model("gibt-es-nicht", &facts).unwrap_err();
        assert_eq!(err.code, "img.error.modelUnknown");
        assert_eq!(images.state.engine.state, EngineRunState::Stopped);
    }

    /* --------------------------------- Jobs -------------------------------- */

    #[test]
    fn job_kanal_liest_gespeicherte_jobs_und_meldet_unbekannte_als_null() {
        let dir = scratch("job-read");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        state.store_job(json!({ "id": "job-1", "state": "running", "prompt": "katze" }));
        let images = Images::new(&mut state, &mut session);

        assert_eq!(images.job("job-1")["id"], json!("job-1"));
        assert_eq!(images.job("job-1")["prompt"], json!("katze"));
        assert_eq!(images.job("gibt-es-nicht"), Value::Null);
    }

    #[test]
    fn cancel_job_setzt_das_abbruchsignal_und_meldet_unbekannte_jobs() {
        let dir = scratch("cancel-job");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        state.store_job(json!({ "id": "job-1", "state": "running" }));
        state.store_job(json!({ "id": "job-2", "state": "done" }));
        let mut images = Images::new(&mut state, &mut session);

        let out = images.cancel_job("job-1").unwrap();
        assert_eq!(out, json!({ "cancelled": true }));
        // `store_job` leaves `state.job` on the newest entry, so the signal is
        // checked on the job itself, not on `state.job`.
        let cancelled = images
            .state
            .jobs
            .iter()
            .find(|job| job["id"] == json!("job-1"))
            .expect("job-1");
        assert_eq!(cancelled["cancelRequested"], json!(true));

        // A finished job is not cancelled twice (`{cancelled: false, state}`).
        let out = images.cancel_job("job-2").unwrap();
        assert_eq!(out, json!({ "cancelled": false, "state": "done" }));

        let err = images.cancel_job("gibt-es-nicht").unwrap_err();
        assert_eq!(err.code, "img.error.jobGone");
    }

    #[test]
    fn generate_ohne_geladenes_modell_meldet_not_ready_und_legt_keinen_job_an() {
        let dir = scratch("generate-not-ready");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        let mut images = Images::new(&mut state, &mut session);

        let err = images
            .generate(
                &json!({ "prompt": "katze", "params": {} }),
                1000.0,
                "abc123",
                42,
            )
            .unwrap_err();
        assert_eq!(err.code, "img.error.notReady");
        assert!(images.state.jobs.is_empty(), "kein Job bei Fehler");
        assert_eq!(images.state.job, None);
    }

    /* ----------------------------- Download-Guards -------------------------- */

    #[test]
    fn engine_install_legt_den_eintrag_an_und_blockt_den_zweiten_download() {
        let dir = scratch("engine-install");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        let mut images = Images::new(&mut state, &mut session);
        let engine = crate::image_logic::engines()
            .iter()
            .find(|entry| entry.id != "comfyui")
            .expect("mindestens eine Nicht-Comfy-Engine")
            .clone();

        // Unknown engine is checked first — the download guard only matters
        // once an entry exists (same order as `prepareEngineInstall`).
        let err = images.engine_install("gibt-es-nicht", 900.0).unwrap_err();
        assert_eq!(err.code, "img.error.engineUnknown");

        let out = images.engine_install(&engine.id, 1000.0).unwrap();
        assert_eq!(out["started"], json!(true));
        assert_eq!(out["engineId"], json!(engine.id));
        assert_eq!(
            images.state.download.as_ref().unwrap()["state"],
            json!("running")
        );

        let err = images.engine_install(&engine.id, 2000.0).unwrap_err();
        assert_eq!(err.code, "img.error.downloadRunning");
    }

    #[test]
    fn entfern_kanlle_melden_fehler_fuer_unbekannte_ziele() {
        let dir = scratch("remove");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        let mut images = Images::new(&mut state, &mut session);

        assert_eq!(
            images.engine_remove("gibt-es-nicht").unwrap_err().code,
            "img.error.engineUnknown"
        );
        assert!(images.model_delete("gibt-es-nicht").is_err());
    }

    /* ------------------------------ Einstellungen --------------------------- */

    #[test]
    fn save_settings_nimmt_nur_erlaubte_felder_und_schreibt_sie_weg() {
        let dir = scratch("save-settings");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        let mut images = Images::new(&mut state, &mut session);
        let paths_before = images.paths();

        let out = images
            .save_options(&json!({ "adultConfirmed": true, "nonsense": 1 }))
            .unwrap();
        assert_eq!(out["adultConfirmed"], json!(true));
        assert_eq!(out["paths"], paths_before, "Ordner bleiben");
        assert_eq!(out["nonsense"], Value::Null, "unbekanntes Feld fällt weg");

        let stored = read_json(&session::settings_file(&dir));
        assert_eq!(stored["images"]["adultConfirmed"], json!(true));
        assert!(stored["images"]["paths"]["imagesDir"].is_string());
        assert_eq!(stored["images"]["nonsense"], Value::Null);
    }

    #[test]
    fn relative_pfade_werden_abgelehnt() {
        let dir = scratch("save-relative");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        let mut images = Images::new(&mut state, &mut session);

        let err = images
            .save_options(&json!({ "paths": { "imagesDir": "relativ/bilder" } }))
            .unwrap_err();
        assert_eq!(err.code, "error.invalidPath");
        // `load_settings` already wrote the defaults, so the check is that the
        // relative path did not reach the file.
        let stored = read_json(&session::settings_file(&dir));
        assert_ne!(
            stored["images"]["paths"]["imagesDir"],
            json!("relativ/bilder")
        );
    }

    #[test]
    fn paths_kanal_liefert_die_drei_ordner() {
        let dir = scratch("paths");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        let images = Images::new(&mut state, &mut session);
        let paths = images.paths();
        assert!(paths["modelsDir"]
            .as_str()
            .unwrap()
            .ends_with("image-models"));
        assert!(paths["backendsDir"]
            .as_str()
            .unwrap()
            .ends_with("image-backends"));
        assert!(paths["imagesDir"].as_str().unwrap().ends_with("images"));
    }

    /* --------------------------------- Galerie ------------------------------ */

    #[test]
    fn galerie_kanlle_lesen_oeffnen_und_loeschen_bilder() {
        let dir = scratch("gallery");
        let mut session = session_at(&dir);
        let settings = image_service::image_settings(&Value::Null, &dir);
        let folder = settings.paths.images_dir.clone();
        fs::create_dir_all(&folder).unwrap();
        let id = crate::image_logic::image_id();
        fs::write(folder.join(format!("{id}.png")), b"\x89PNG-fake").unwrap();
        fs::write(folder.join(format!("{id}.json")), br#"{"prompt":"katze"}"#).unwrap();

        let mut state = ImageServiceState::default();
        let mut images = Images::new(&mut state, &mut session);

        let gallery = images.gallery();
        assert_eq!(gallery[0]["id"], json!(id));
        assert_eq!(gallery[0]["prompt"], json!("katze"));

        let full = images.full(&id).unwrap();
        assert_eq!(full["mime"], json!("image/png"));
        assert!(full["data"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));

        let revealed = images.reveal_image(&id).unwrap();
        assert!(revealed.as_str().unwrap().ends_with(&format!("{id}.png")));
        assert_eq!(
            images.reveal_image("../etc/passwd").unwrap_err().code,
            "error.invalidPath"
        );

        let version_before = images.state.gallery_version.clone();
        assert_eq!(images.delete_image(&id).unwrap(), json!(id));
        assert!(!folder.join(format!("{id}.png")).exists());
        assert!(!folder.join(format!("{id}.json")).exists());
        assert_ne!(
            images.state.gallery_version, version_before,
            "Galerie-Version muss nach dem Löschen wandern"
        );
        assert_eq!(
            images.delete_image(&id).unwrap_err().code,
            "img.error.imageMissing"
        );
    }

    #[test]
    fn open_dir_legt_den_gewaehlten_ordner_an() {
        let dir = scratch("open-dir");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        let mut images = Images::new(&mut state, &mut session);

        let images_dir = images.open_dir(Some("images")).unwrap();
        assert!(Path::new(images_dir.as_str().unwrap()).is_dir());

        let models = images.open_dir(Some("models")).unwrap();
        assert!(models.as_str().unwrap().ends_with("image-models"));
        let backends = images.open_dir(Some("backends")).unwrap();
        assert!(backends.as_str().unwrap().ends_with("image-backends"));

        // Unknown key falls into the `else` branch of the original (gallery).
        assert_eq!(images.open_dir(Some("quatsch")).unwrap(), images_dir);
        assert_eq!(images.open_dir(None).unwrap(), images_dir);
    }

    #[test]
    fn status_kanal_ist_rein_lesend() {
        let dir = scratch("status");
        let mut session = session_at(&dir);
        let mut state = ImageServiceState::default();
        let images = Images::new(&mut state, &mut session);
        let status = images.status();
        assert!(status["engine"].is_object());
        assert!(status["paths"]["imagesDir"].is_string());
        assert!(status["comfy"]["url"].is_string());
    }
}
