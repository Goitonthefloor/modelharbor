//! Model and backend channels — 1:1 port of the matching `electron/main.js`
//! handlers.
//!
//! Covered here (`electron/main.js` line numbers of the JS original):
//! `backends:list` (327), `backends:install` (345), `backends:remove` (352),
//! `models:catalog` (357), `models:search` (362), `models:files` (364),
//! `models:download` (376), `models:local` (401), `models:delete` (467),
//! `models:sources` (479), `models:addSource` (488),
//! `models:removeSource` (504), `readAttachments` (282) with
//! `attachments:pick|read` (581/590).
//!
//! **Not ported, on purpose** — everything that needs the Electron process:
//!
//! * `dialog.showOpenDialog` (`attachments:pick`, `models:addSource`): the
//!   native file dialog belongs to the shell. `models_add_source` takes the
//!   chosen directory as a parameter; the cancel branch is
//!   [`models_add_source_canceled`], so the shell can return the same object
//!   the JS handler returned without the dialog.
//! * `shell.showItemInFolder` (`models:reveal`): a shell action with no payload
//!   logic — the path guard (`withinAnyRoot(modelRoots(), …)`) lives in
//!   [`crate::paths`] and is called by the shell.
//! * `send(channel, …)`: event delivery. Progress values are handed to a
//!   callback instead; throttling (120 ms in the JS `throttle()`) is the
//!   emitter's decision, exactly as it was `main.js`'s.
//!
//! The state the JS kept in module-level variables (`activeDownload`,
//! `nativeCtxCache`) lives in [`ModelRuntimeState`] and is passed in, so tests
//! run without a window and a future shell can own it per app instance.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use crate::attachments;
use crate::backend_install::{self, InstallContext, InstallError, InstallProgress};
use crate::backends::{self, BackendError, BackendRelease, ReleaseError};
use crate::catalog::{self, CatalogEntry, FileGroup, Fit};
use crate::delete;
use crate::gguf;
use crate::hf;
use crate::library;
use crate::model_download::{self, ModelDownloadError};
use crate::model_settings::{self, Overrides};
use crate::paths;

use super::session::{self, Session};
use super::ErrorEnvelope;

/// `MAX_ATTACHMENTS` — a chat message carries at most this many files.
pub const MAX_ATTACHMENTS: usize = 8;

/// Upper bound of the native-context cache; the JS original clears the whole
/// map once it grows past 500 entries.
const NATIVE_CTX_CACHE_LIMIT: usize = 500;

/// Default context window when the settings carry no usable value
/// (`settings.ctx || 8192`).
const DEFAULT_CTX: u32 = 8192;

/* --------------------------- shared plumbing --------------------------- */

/// Network endpoints of the handlers, injectable so tests hit a local server
/// instead of GitHub/HuggingFace.
#[derive(Debug, Clone)]
pub struct ModelsDeps {
    pub client: reqwest::Client,
    /// HuggingFace base (`catalog::HF`); download URLs and API calls derive
    /// from it.
    pub hf_base: String,
    /// Release list of the regular llama.cpp build.
    pub release_api: String,
    /// Release list of the PrismML fork.
    pub prism_release_api: String,
}

impl Default for ModelsDeps {
    fn default() -> Self {
        Self {
            client: crate::download::client(),
            hf_base: catalog::HF.to_string(),
            release_api: backends::LLAMA_RELEASES_API.to_string(),
            prism_release_api: backends::PRISM_RELEASES_API.to_string(),
        }
    }
}

impl ModelsDeps {
    /// Endpoints of the real world — the JS default wiring.
    #[must_use]
    pub fn detect() -> Self {
        Self::default()
    }

    /// Replaces the HuggingFace base (tests, mirrors).
    #[must_use]
    pub fn with_hf_base(mut self, base: impl Into<String>) -> Self {
        self.hf_base = base.into();
        self
    }

    /// Replaces both release endpoints (tests, mirrors).
    #[must_use]
    pub fn with_release_apis(mut self, llama: impl Into<String>, prism: impl Into<String>) -> Self {
        self.release_api = llama.into();
        self.prism_release_api = prism.into();
        self
    }
}

/// The download the app is currently running (`activeDownload` in `main.js`).
///
/// Only one at a time: a second `models:download` is refused with
/// `error.downloadRunning` before anything else happens — same order as the JS
/// guard.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveDownload {
    pub repo: String,
    pub file: Option<String>,
    pub onnx: bool,
    /// `Date.now()` at the moment the download started.
    pub started_at_ms: u128,
}

/// Per-process state of the model channels.
///
/// `active_download` is the reentrancy guard, `native_ctx_cache` mirrors the
/// `Map` in `main.js` (key = path + mtime + size, `None` cached as a miss just
/// like the JS original stored `null`).
#[derive(Debug, Default)]
pub struct ModelRuntimeState {
    pub active_download: Option<ActiveDownload>,
    pub native_ctx_cache: HashMap<String, Option<u64>>,
}

impl ModelRuntimeState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `nativeContext(filePath)` — native context window of a GGUF file,
    /// cached over path + modification time + size.
    fn native_context(&mut self, file_path: &str) -> Option<u64> {
        let Ok(meta) = fs::metadata(file_path) else {
            return None;
        };
        if !meta.is_file() {
            return None;
        }
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|delta| delta.as_millis())
            .unwrap_or(0);
        let key = format!("{file_path}:{mtime_ms}:{}", meta.len());
        if let Some(cached) = self.native_ctx_cache.get(&key) {
            return *cached;
        }
        let context = gguf::read_gguf_context(Path::new(file_path), gguf::MAX_READ);
        if self.native_ctx_cache.len() > NATIVE_CTX_CACHE_LIMIT {
            self.native_ctx_cache.clear();
        }
        self.native_ctx_cache.insert(key, context);
        context
    }
}

fn lang(state: &Session) -> &str {
    state
        .settings
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or(crate::i18n::DEFAULT_LANG)
}

/// `JSON.stringify` number formatting: `8.0` becomes `8`.
fn num(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// Interpolation text of a number — same output as `num`, as a string.
fn num_text(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// Turns the parameters of an error into `(name, text)` pairs that
/// [`crate::i18n::interpolate`] understands.
fn vars_of(params: Option<&Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(Value::Object(map)) = params {
        for (name, value) in map {
            let text = match value {
                Value::String(text) => text.clone(),
                Value::Number(number) => number.to_string(),
                Value::Bool(flag) => flag.to_string(),
                Value::Null => continue,
                other => other.to_string(),
            };
            out.push((name.clone(), text));
        }
    }
    out
}

/// Translated text of an i18n key with its parameters.
fn text(lang: &str, key: &str, params: Option<&Value>) -> String {
    let vars = vars_of(params);
    let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    crate::i18n::t(lang, key, &refs, None)
}

/// [`ErrorEnvelope`] for an i18n key plus its parameters.
fn envelope(lang: &str, key: &str, params: Option<&Value>) -> ErrorEnvelope {
    let vars = vars_of(params);
    let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    ErrorEnvelope::i18n(lang, key, &refs)
}

fn release_error(lang: &str, err: &ReleaseError) -> String {
    text(lang, err.key(), err.params().as_ref())
}

fn backend_error(lang: &str, err: &BackendError) -> ErrorEnvelope {
    let params = Value::Object(
        err.detail()
            .into_iter()
            .map(|(name, value)| (name.to_string(), Value::String(value)))
            .collect::<Map<String, Value>>(),
    );
    envelope(lang, err.key(), Some(&params))
}

fn install_error(lang: &str, err: &InstallError) -> ErrorEnvelope {
    let params = Value::Object(
        err.detail()
            .into_iter()
            .map(|(name, value)| (name.to_string(), Value::String(value)))
            .collect::<Map<String, Value>>(),
    );
    envelope(lang, err.key(), Some(&params))
}

fn hf_error(lang: &str, err: &hf::HfError) -> ErrorEnvelope {
    envelope(lang, err.code(), err.params().as_ref())
}

fn download_error(lang: &str, err: &ModelDownloadError) -> ErrorEnvelope {
    envelope(lang, err.code(), err.params().as_ref())
}

fn string_setting(settings: &Value, key: &str) -> Option<String> {
    settings
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|value| !value.is_empty())
}

fn dir_setting(state: &Session, key: &str) -> Result<PathBuf, ErrorEnvelope> {
    string_setting(&state.settings, key)
        .map(PathBuf::from)
        .ok_or_else(|| ErrorEnvelope::new("io", format!("settings.{key} is missing or not a path")))
}

/// `settings.extraModelDirs` as paths; anything else counts as empty.
fn extra_dirs(settings: &Value) -> Vec<PathBuf> {
    settings
        .get("extraModelDirs")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// The effective context window from the settings (`settings.ctx || 8192`).
fn settings_ctx(settings: &Value) -> u32 {
    settings
        .get("ctx")
        .and_then(Value::as_i64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_CTX)
}

/// Hardware view for [`catalog::evaluate_fit`] — GPUs with a known VRAM plus
/// the total memory of the machine.
fn fit_hardware(hw: &crate::hardware::HardwareScan) -> catalog::FitHardware {
    let mut fit = catalog::FitHardware::new().total_mem_gb(hw.total_mem_gb);
    for gpu in &hw.gpus {
        if let Some(vram) = gpu.vram_gb.filter(|value| *value > 0.0) {
            fit = fit.gpu(gpu.name.clone(), vram);
        }
    }
    fit
}

/// Fit result as the renderer object `evaluateFit` returned (translated label
/// and detail, keys in the order of the JS literal).
#[must_use]
pub fn fit_value(fit: &Fit, lang: &str) -> Value {
    let mut vars: Vec<(String, String)> = vec![("need".to_string(), fit.detail.need.clone())];
    if let Some(vram) = fit.detail.vram {
        vars.push(("vram".to_string(), num_text(vram)));
    }
    if let Some(gpu) = &fit.detail.gpu {
        vars.push(("gpu".to_string(), gpu.clone()));
    }
    if let Some(available) = fit.detail.available {
        vars.push(("available".to_string(), num_text(available)));
    }
    let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    json!({
        "verdict": fit.verdict.as_str(),
        "label": crate::i18n::t(lang, fit.verdict.label_key(), &[], None),
        "detail": crate::i18n::t(lang, fit.verdict.detail_key(), &refs, None),
        "needGB": num(fit.need_gb),
        "gpuLayers": fit.gpu_layers,
        "vramGB": fit.vram_gb.map_or(Value::Null, num),
        "ramGB": num(fit.ram_gb),
    })
}

/// One download group as the renderer sees it (`modelFiles` file object).
fn file_group_value(group: &FileGroup) -> Value {
    json!({
        "name": group.name,
        "size": group.size,
        "quant": group.quant,
        "parts": group.parts,
        "auxiliary": group.auxiliary,
        "split": group.split,
        "sizeLabel": group.size_label,
    })
}

/// One raw GGUF entry (`allFiles` in the renderer object).
fn model_file_value(file: &catalog::ModelFile) -> Value {
    json!({
        "name": file.name,
        "size": file.size,
        "quant": file.quant,
        "auxiliary": file.auxiliary,
        "split": file.split,
        "sha256": file.sha256,
        "blobId": file.blob_id,
    })
}

/// Catalog entry fields the JS `...entry` spread contributed.
fn catalog_entry_fields(entry: &CatalogEntry) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("repo".to_string(), json!(entry.repo));
    out.insert("name".to_string(), json!(entry.name));
    out.insert("params".to_string(), json!(entry.params));
    out.insert("family".to_string(), json!(entry.family));
    out.insert("tag".to_string(), json!(entry.tag));
    out.insert("blurb".to_string(), json!(entry.blurb));
    out.insert("preferQuant".to_string(), json!(entry.prefer_quant));
    out.insert("minGB".to_string(), json!(entry.min_gb));
    out
}

/// One `catalogWithFit` entry.
///
/// The ONNX branch carries `isOnnx`/`rai`, the GGUF branch does not — the JS
/// original only sets those keys there.
fn catalog_item_value(item: &hf::CatalogItem, lang: &str) -> Value {
    let entry = item.entry;
    let mut out = catalog_entry_fields(entry);
    out.insert(
        "blurb".to_string(),
        json!(crate::i18n::model_blurb(
            lang,
            &entry.repo,
            Some(&entry.blurb)
        )),
    );
    let fit = item.fit.as_ref().map(|fit| fit_value(fit, lang));
    if item.is_onnx {
        out.insert("onnx".to_string(), json!(true));
        out.insert("onnxSub".to_string(), json!(entry.onnx_sub));
        out.insert("rai".to_string(), json!(entry.rai));
        out.insert("isOnnx".to_string(), json!(true));
        out.insert("file".to_string(), Value::Null);
        out.insert("files".to_string(), json!([]));
        out.insert("onnxFileCount".to_string(), json!(item.onnx_file_count));
        out.insert("fit".to_string(), fit.unwrap_or(Value::Null));
        out.insert("downloads".to_string(), json!(item.downloads));
        out.insert("sizeLabel".to_string(), json!(item.size_label));
    } else {
        out.insert(
            "file".to_string(),
            item.file.as_ref().map_or(Value::Null, file_group_value),
        );
        out.insert(
            "files".to_string(),
            json!(item
                .files
                .iter()
                .map(file_group_value)
                .collect::<Vec<Value>>()),
        );
        out.insert("fit".to_string(), fit.unwrap_or(Value::Null));
        out.insert("downloads".to_string(), json!(item.downloads));
        out.insert("sizeLabel".to_string(), json!(item.size_label));
    }
    Value::Object(out)
}

/// Release projection of `backends:list`: `{tag, publishedAt, url}`.
fn release_value(release: &BackendRelease) -> Value {
    json!({
        "tag": release.tag,
        "publishedAt": release.published_at,
        "url": release.html_url,
    })
}

/* ------------------------------- backends ------------------------------- */

/// `backends:list` — releases, installed backends, what is available on this
/// hardware.
///
/// Failure of one release fetch is data, not an error: the text lands in
/// `error` and the other release still contributes. `available` is only
/// computed when at least one release arrived (empty vector otherwise), which
/// is the `(release || prismRelease)` condition of the original.
pub async fn backends_list(
    state: &Session,
    hw: &crate::hardware::HardwareScan,
    deps: &ModelsDeps,
) -> Result<Value, ErrorEnvelope> {
    let lang = lang(state);
    let mut error: Option<String> = None;

    let release = match backends::latest_release(&deps.client, &deps.release_api).await {
        Ok(release) => Some(release),
        Err(err) => {
            error = Some(release_error(lang, &err));
            None
        }
    };
    let prism_release =
        match backends::latest_prism_release(&deps.client, &deps.prism_release_api).await {
            Ok(release) => Some(release),
            Err(err) => {
                if error.is_none() {
                    error = Some(release_error(lang, &err));
                }
                None
            }
        };

    let install_root = dir_setting(state, "backendsDir")?;
    let installed =
        backends::list_installed(&install_root).map_err(|err| backend_error(lang, &err))?;
    let available = if release.is_some() || prism_release.is_some() {
        backends::available_backends(hw, &installed, release.as_ref(), prism_release.as_ref())
    } else {
        Vec::new()
    };

    let recommended = if hw.recommendation.primary.is_empty() {
        Value::Null
    } else {
        json!(hw.recommendation.primary)
    };
    Ok(json!({
        "release": release.as_ref().map(release_or_null),
        "prismRelease": prism_release.as_ref().map(release_or_null),
        "error": error,
        "available": json!(available),
        "installed": json!(installed),
        "recommended": recommended,
    }))
}

/// `release_value` returns `Value`, so `Option::map` can be used directly.
fn release_or_null(release: &BackendRelease) -> Value {
    release_value(release)
}

/// `backends:install` — download, verify, extract and register a backend.
///
/// The install module already emits the final `done` event with the manifest;
/// `main.js` sent one more, so the extra duplicate of the JS original is not
/// reproduced here.
pub async fn backends_install(
    state: &Session,
    ctx: &InstallContext,
    backend_id: &str,
    on_progress: &mut dyn FnMut(&InstallProgress),
) -> Result<Value, ErrorEnvelope> {
    let lang = lang(state);
    let install_root = dir_setting(state, "backendsDir")?;
    let manifest = backend_install::install_backend(ctx, &install_root, backend_id, |progress| {
        on_progress(progress);
    })
    .await
    .map_err(|err| install_error(lang, &err))?;
    Ok(json!(manifest))
}

/// `backends:remove` — deletes the install directory of a known backend.
pub fn backends_remove(state: &Session, backend_id: &str) -> Result<Value, ErrorEnvelope> {
    let lang = lang(state);
    let install_root = dir_setting(state, "backendsDir")?;
    backend_install::remove_backend(&install_root, backend_id)
        .map_err(|err| backend_error(lang, &err))?;
    Ok(json!({ "removed": backend_id }))
}

/* -------------------------------- catalog -------------------------------- */

/// `models:catalog` — curated catalogue with file lists and fit verdicts.
///
/// Per-entry network failures keep the entry visible without files, exactly
/// like the JS `try/catch` around each repo; the call itself cannot fail.
pub async fn models_catalog(
    state: &Session,
    deps: &ModelsDeps,
    hw: &crate::hardware::HardwareScan,
) -> Value {
    let items = hf::catalog_with_fit(
        &deps.client,
        &deps.hf_base,
        &fit_hardware(hw),
        hw.model_budget_gb,
    )
    .await;
    let lang = lang(state);
    json!(items
        .iter()
        .map(|item| catalog_item_value(item, lang))
        .collect::<Vec<Value>>())
}

/// `models:search` — GGUF hits first, ONNX/NPU hits below.
pub async fn models_search(
    state: &Session,
    deps: &ModelsDeps,
    query: &str,
) -> Result<Value, ErrorEnvelope> {
    let hits = hf::search_models(&deps.client, &deps.hf_base, query, 25)
        .await
        .map_err(|err| hf_error(lang(state), &err))?;
    Ok(json!(hits))
}

/// `models:files` — files of one repo with a fit verdict per download group.
pub async fn models_files(
    state: &Session,
    deps: &ModelsDeps,
    hw: &crate::hardware::HardwareScan,
    repo: &str,
) -> Result<Value, ErrorEnvelope> {
    let lang = lang(state);
    let info = hf::repo_files(&deps.client, &deps.hf_base, repo)
        .await
        .map_err(|err| hf_error(lang, &err))?;
    let ctx = settings_ctx(&state.settings);
    let fit_hardware = fit_hardware(hw);
    let files: Vec<Value> = info
        .files
        .files
        .iter()
        .map(|group| {
            let mut value = file_group_value(group);
            let fit = catalog::evaluate_fit(
                group.size,
                &group.name,
                &fit_hardware,
                Some(ctx),
                (None, None),
            );
            value["fit"] = fit_value(&fit, lang);
            value
        })
        .collect();
    let all_files: Vec<Value> = info.files.all_files.iter().map(model_file_value).collect();
    Ok(json!({
        "repo": info.repo,
        "files": files,
        "allFiles": all_files,
        "downloads": info.downloads,
        "likes": info.likes,
        "tags": info.tags,
    }))
}

/// `models:delete` — removes the files of one locally installed model.
pub fn models_delete(state: &Session, id: &str) -> Result<Value, ErrorEnvelope> {
    let lang = lang(state);
    let models_dir = dir_setting(state, "modelsDir")?;
    delete::delete_model(&models_dir, id).map_err(|err| envelope(lang, err.code(), None))?;
    Ok(json!({ "deleted": id }))
}

/* ------------------------------- download ------------------------------- */

/// Everything one `models:download` call needs besides state and hardware.
struct DownloadRequest<'a> {
    repo: &'a str,
    file: Option<&'a str>,
    is_onnx: bool,
    onnx_sub: Option<String>,
    download_id: &'a str,
    models_dir: &'a Path,
    ctx: u32,
    lang: &'a str,
}

/// One download run — the body of the JS `try` block.
///
/// Progress values are the module events (serialized as the renderer expects);
/// the `done`/`error` wrappers are added by [`models_download`].
async fn run_download(
    deps: &ModelsDeps,
    hw: &crate::hardware::HardwareScan,
    request: &DownloadRequest<'_>,
    on_progress: &mut dyn FnMut(Value),
) -> Result<Value, ErrorEnvelope> {
    let fit_hardware = fit_hardware(hw);
    if request.is_onnx {
        let downloaded = model_download::download_onnx_model(
            &deps.client,
            &deps.hf_base,
            request.repo,
            request.onnx_sub.as_deref(),
            request.models_dir,
            Some(request.download_id),
            &mut |progress| on_progress(json!(progress)),
        )
        .await
        .map_err(|err| download_error(request.lang, &err))?;
        let fit = catalog::evaluate_fit(
            downloaded.size_bytes,
            &downloaded.file,
            &fit_hardware,
            Some(request.ctx),
            (None, None),
        );
        return Ok(json!({
            "repo": downloaded.repo,
            "isOnnx": true,
            "onnxSub": downloaded.onnx_sub,
            "file": downloaded.file,
            "path": downloaded.path.display().to_string(),
            "dir": downloaded.dir.display().to_string(),
            "bytes": downloaded.bytes,
            "total": downloaded.total,
            "files": downloaded.files,
            "sizeBytes": downloaded.size_bytes,
            "sizeLabel": downloaded.size_label,
            "fit": fit_value(&fit, request.lang),
        }));
    }

    let file = request.file.unwrap_or("");
    let downloaded = model_download::download_model(
        &deps.client,
        &deps.hf_base,
        request.repo,
        file,
        request.models_dir,
        Some(request.download_id),
        &mut |progress| on_progress(json!(progress)),
    )
    .await
    .map_err(|err| download_error(request.lang, &err))?;
    let fit = catalog::evaluate_fit(
        downloaded.size_bytes,
        &downloaded.file,
        &fit_hardware,
        Some(request.ctx),
        (None, None),
    );
    Ok(json!({
        "repo": downloaded.repo,
        "file": downloaded.file,
        "path": downloaded.path.display().to_string(),
        "parts": downloaded
            .parts
            .iter()
            .map(|part| part.display().to_string())
            .collect::<Vec<String>>(),
        "sizeBytes": downloaded.size_bytes,
        "sizeLabel": downloaded.size_label,
        "fit": fit_value(&fit, request.lang),
    }))
}

/// `downloadId` of the JS handler: explicit value wins, otherwise
/// `<repo>::onnx` or `<repo>::<file>`.
fn download_id_of(opts: &Value, repo: &str, file: Option<&str>, is_onnx: bool) -> String {
    opts.get("downloadId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map_or_else(
            || {
                format!(
                    "{repo}::{}",
                    if is_onnx { "onnx" } else { file.unwrap_or("") }
                )
            },
            str::to_string,
        )
}

/// `onnxSub` of the JS handler: explicit value wins, otherwise the catalogue
/// entry of the repo (empty string counts as "not given", like the JS `||`).
fn onnx_sub_of(opts: &Value, repo: &str) -> Option<String> {
    opts.get("onnxSub")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            catalog::catalog()
                .iter()
                .find(|entry| entry.repo == repo)
                .and_then(|entry| entry.onnx_sub.clone())
        })
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|delta| delta.as_millis())
        .unwrap_or(0)
}

/// `models:download` — GGUF file or ONNX folder, with the reentrancy guard.
///
/// Order of the JS original: guard first (a running download refuses the new
/// call **without** any progress event), then register, then run, then always
/// clear the slot (`finally`).
pub async fn models_download(
    state: &mut Session,
    runtime: &mut ModelRuntimeState,
    deps: &ModelsDeps,
    hw: &crate::hardware::HardwareScan,
    opts: &Value,
    on_progress: &mut dyn FnMut(Value),
) -> Result<Value, ErrorEnvelope> {
    let lang = lang(state).to_string();
    let repo = opts.get("repo").and_then(Value::as_str).unwrap_or("");
    let file = opts.get("file").and_then(Value::as_str);
    let is_onnx = opts.get("isOnnx").and_then(Value::as_bool).unwrap_or(false);
    let onnx_sub = onnx_sub_of(opts, repo);

    if runtime.active_download.is_some() {
        return Err(ErrorEnvelope::i18n(&lang, "error.downloadRunning", &[]));
    }
    runtime.active_download = Some(ActiveDownload {
        repo: repo.to_string(),
        file: file.map(str::to_string),
        onnx: is_onnx,
        started_at_ms: now_ms(),
    });

    let download_id = download_id_of(opts, repo, file, is_onnx);
    // Without a models directory there is nowhere to put the files. The JS
    // original would have thrown a TypeError from `path.join(undefined, …)`;
    // here it is a reported error, and the slot is released right away.
    let Some(models_dir) = string_setting(&state.settings, "modelsDir").map(PathBuf::from) else {
        runtime.active_download = None;
        return Err(ErrorEnvelope::new(
            "io",
            "settings.modelsDir is missing or not a path",
        ));
    };
    let request = DownloadRequest {
        repo,
        file,
        is_onnx,
        onnx_sub,
        download_id: &download_id,
        models_dir: &models_dir,
        ctx: settings_ctx(&state.settings),
        lang: &lang,
    };

    let outcome = run_download(deps, hw, &request, on_progress).await;
    runtime.active_download = None;

    match outcome {
        Ok(result) => {
            on_progress(json!({
                "phase": "done",
                "downloadId": download_id,
                "percent": 100,
                "result": result,
            }));
            Ok(result)
        }
        Err(err) => {
            on_progress(json!({
                "phase": "error",
                "downloadId": download_id,
                "message": err.message,
            }));
            Err(err)
        }
    }
}

/* ----------------------------- local models ----------------------------- */

/// `models:local` — the local list enriched with fit data and per-model
/// settings, one object per model as the renderer expects it.
pub async fn models_local(
    state: &Session,
    runtime: &mut ModelRuntimeState,
    hw: &crate::hardware::HardwareScan,
) -> Vec<Value> {
    let models_dir = string_setting(&state.settings, "modelsDir")
        .map(PathBuf::from)
        .unwrap_or_default();
    let list = library::list_local(&models_dir, &extra_dirs(&state.settings)).await;
    let fit_hardware = fit_hardware(hw);
    let lang = lang(state).to_string();

    list.into_iter()
        .map(|model| {
            let id = Value::String(model.id.clone());
            let key = model_settings::model_key(&id);
            let stored = state.model_settings.get(&key).cloned().unwrap_or_default();
            let resolved = session::resolve_model_settings(state, &id, &Value::Null);
            let ctx = u32::try_from(resolved.ctx).ok().filter(|value| *value > 0);
            let fit = catalog::evaluate_fit(
                model.size_bytes,
                &model.file,
                &fit_hardware,
                ctx,
                (
                    Some(resolved.cache_type_k.as_str()),
                    Some(resolved.cache_type_v.as_str()),
                ),
            );
            let kv_base_gb = catalog::kv_cache_gb(
                model.size_bytes,
                &model.file,
                Some(ctx.unwrap_or(DEFAULT_CTX)),
            );
            let native_ctx = if model.is_onnx == Some(true) {
                Value::Null
            } else {
                runtime
                    .native_context(&model.path)
                    .map_or(Value::Null, |context| json!(context))
            };
            let settings_summary = if stored == Overrides::default() {
                String::new()
            } else {
                model_settings::summary(&resolved)
            };
            let mut value = serde_json::to_value(&model).unwrap_or_else(|_| json!({}));
            if let Value::Object(fields) = &mut value {
                fields.insert("fit".to_string(), fit_value(&fit, &lang));
                fields.insert("kvBaseGB".to_string(), num(kv_base_gb));
                fields.insert("fitCtx".to_string(), json!(resolved.ctx));
                fields.insert("nativeCtx".to_string(), native_ctx);
                fields.insert("modelSettings".to_string(), json!(stored));
                fields.insert("settingsSummary".to_string(), json!(settings_summary));
            }
            value
        })
        .collect()
}

/* --------------------------- extra model folders --------------------------- */

/// `models:sources` — the configured extra folders with an existence flag.
pub fn models_sources(state: &Session) -> Value {
    let entries = state
        .settings
        .get("extraModelDirs")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .enumerate()
                .map(|(index, dir)| {
                    let text = dir.as_str().unwrap_or("");
                    json!({
                        "index": index,
                        "dir": text,
                        "exists": Path::new(text).exists(),
                    })
                })
                .collect::<Vec<Value>>()
        })
        .unwrap_or_default();
    Value::Array(entries)
}

/// The JS cancel branch of `models:addSource` — the dialog belongs to the
/// shell, so the caller returns this object when the user aborts.
pub fn models_add_source_canceled(state: &Session) -> Value {
    json!({
        "canceled": true,
        "sources": state
            .settings
            .get("extraModelDirs")
            .cloned()
            .unwrap_or_else(|| json!([])),
    })
}

/// `models:addSource` with the directory the user picked in the native dialog.
///
/// Validation order of the original: directory check → same as `modelsDir` →
/// duplicate. The scan afterwards uses `maxDepth: 2` (LM-Studio layout).
pub async fn models_add_source(state: &mut Session, picked: &str) -> Result<Value, ErrorEnvelope> {
    let lang = lang(state).to_string();
    let dir = paths::resolve(Path::new(picked))
        .map_err(|_| ErrorEnvelope::i18n(&lang, "error.sourceInvalid", &[]))?;
    if !fs::metadata(&dir)
        .map(|meta| meta.is_dir())
        .unwrap_or(false)
    {
        return Err(ErrorEnvelope::i18n(&lang, "error.sourceInvalid", &[]));
    }
    let models_dir = dir_setting(state, "modelsDir")?;
    let models_dir = paths::resolve(&models_dir)
        .map_err(|_| ErrorEnvelope::i18n(&lang, "error.invalidPath", &[]))?;
    if dir == models_dir {
        return Err(ErrorEnvelope::i18n(&lang, "error.sourceIsModelsDir", &[]));
    }
    let list = extra_dirs(&state.settings);
    if list.iter().any(|existing| {
        paths::resolve(existing)
            .map(|value| value == dir)
            .unwrap_or(false)
    }) {
        return Err(ErrorEnvelope::i18n(&lang, "error.sourceDuplicate", &[]));
    }

    let mut next: Vec<PathBuf> = list;
    next.push(dir.clone());
    let sources: Vec<String> = next.iter().map(|path| path.display().to_string()).collect();
    session::save_settings(state, &json!({ "extraModelDirs": sources }))?;

    let found = library::scan_model_root(
        &dir,
        library::ScanOptions {
            origin: library::DirOrigin {
                external: true,
                source_index: (sources.len() as i64) - 1,
                source_dir: dir.clone(),
            },
            max_depth: 2,
        },
    )
    .await;
    Ok(json!({
        "canceled": false,
        "dir": dir.display().to_string(),
        "count": found.len(),
        "sources": sources,
    }))
}

/// `models:removeSource` — drops the entry only; the files stay untouched.
pub fn models_remove_source(state: &mut Session, dir: &Value) -> Result<Value, ErrorEnvelope> {
    let lang = lang(state).to_string();
    let raw = match dir {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    let target = paths::resolve(Path::new(&raw))
        .map_err(|_| ErrorEnvelope::i18n(&lang, "error.invalidPath", &[]))?;
    let next: Vec<String> = extra_dirs(&state.settings)
        .into_iter()
        .filter(|existing| {
            paths::resolve(existing)
                .map(|value| value != target)
                .unwrap_or(true)
        })
        .map(|path| path.display().to_string())
        .collect();
    session::save_settings(state, &json!({ "extraModelDirs": next }))?;
    Ok(json!({
        "removed": dir,
        "sources": next,
    }))
}

/* ------------------------------- attachments ------------------------------- */

/// `readAttachments(filePaths)` — at most [`MAX_ATTACHMENTS`] files.
///
/// A broken file must not sink the selection: it comes back as
/// `{ name, error }` while the rest is read normally. `name` is the basename of
/// the **original** path (the JS original did `path.basename(String(p))`), the
/// content is read from the resolved real path.
#[must_use]
pub fn attachments_read(paths_value: &Value) -> Vec<Value> {
    let empty = Vec::new();
    let paths = paths_value.as_array().unwrap_or(&empty);
    paths
        .iter()
        .take(MAX_ATTACHMENTS)
        .map(|entry| {
            let raw = match entry {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            let name = Path::new(&raw)
                .file_name()
                .map(|value| value.to_string_lossy().to_string())
                .unwrap_or_else(|| raw.clone());
            match fs::canonicalize(&raw) {
                Ok(real) => match attachments::read_attachment(&real, Default::default()) {
                    Ok(attachment) => json!(attachment),
                    Err(err) => json!({ "name": name, "error": err.to_string() }),
                },
                Err(err) => json!({ "name": name, "error": err.to_string() }),
            }
        })
        .collect()
}

/// `attachments.dialogFilters(mode)` — the native dialog filters of the shell.
#[must_use]
pub fn attachments_filters(mode: &str) -> Value {
    json!(attachments::dialog_filters(mode))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::{BackendCandidate, BackendRecommendation, GpuInfo, HardwareScan};
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /* ------------------------------ fixtures ------------------------------ */

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let base = std::env::temp_dir().join(format!(
            "mh-ipc-models-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).expect("temp dir");
        base
    }

    fn session_in(dir: &Path) -> Session {
        let mut session = session::load_settings(dir, &session::server_defaults());
        session.settings["modelsDir"] = json!(dir.join("models").display().to_string());
        session.settings["backendsDir"] = json!(dir.join("backends").display().to_string());
        session
    }

    fn gpu(name: &str, vram_gb: f64) -> GpuInfo {
        GpuInfo {
            vendor: "NVIDIA".to_string(),
            name: name.to_string(),
            vram_bytes: None,
            vram_free_bytes: None,
            driver: None,
            compute_cap: None,
            source: "test".to_string(),
            discrete: true,
            backends: vec!["vulkan".to_string()],
            vram_approx: None,
            vram_source: None,
            unified_memory: None,
            metal: None,
            vram_gb: Some(vram_gb),
            vram_label: None,
        }
    }

    fn hardware_scan(platform: &str, arch: &str, primary: &'static str) -> HardwareScan {
        HardwareScan {
            platform: platform.to_string(),
            arch: arch.to_string(),
            os_version: "test".to_string(),
            os_name: "Test".to_string(),
            cpu_model: "Test CPU".to_string(),
            cpu_cores: 8,
            total_mem_bytes: 32 * 1024 * 1024 * 1024,
            free_mem_bytes: 16 * 1024 * 1024 * 1024,
            gpus: vec![gpu("RTX Test", 8.0)],
            npus: Vec::new(),
            notes: Vec::new(),
            has_rocm: false,
            vulkan_devices: vec!["Test GPU".to_string()],
            has_npu: false,
            total_mem_gb: 32.0,
            free_mem_gb: 16.0,
            recommendation: BackendRecommendation {
                primary,
                candidates: vec![BackendCandidate {
                    id: primary,
                    reason: "reason.test",
                    priority: 100,
                    experimental: false,
                }],
            },
            model_budget_gb: 8.0,
            model_budget_source: "test".to_string(),
            unified_memory: None,
            memory_bytes: None,
        }
    }

    /// Minimal HTTP server: answers one request per connection from the first
    /// matching path prefix, then closes (the module clients keep no
    /// connection state that would matter here).
    async fn serve(routes: Vec<(&'static str, u16, Vec<u8>)>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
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
                let request = String::from_utf8_lossy(&buf).to_string();
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let response = routes
                    .iter()
                    .find(|(prefix, _, _)| path.contains(prefix))
                    .map(|(_, status, body)| (*status, body.clone()))
                    .unwrap_or((404, b"not found".to_vec()));
                let (status, body) = response;
                let reason = if status == 200 { "OK" } else { "Error" };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.flush().await;
                let _ = socket.shutdown().await;
            }
        });
        format!("http://{addr}")
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        format!("{:x}", hasher.finalize())
    }

    /// One release entry with five assets — the minimum the parser accepts for
    /// llama.cpp — including the linux-cpu asset pattern.
    fn llama_release_json() -> Vec<u8> {
        let assets: Vec<Value> = [
            "llama-b12232-bin-ubuntu-x64.tar.gz",
            "llama-b12232-bin-ubuntu-vulkan-x64.tar.gz",
            "llama-b12232-bin-win-cpu-x64.zip",
            "llama-b12232-bin-win-vulkan-x64.zip",
            "llama-b12232-bin-macos-arm64.tar.gz",
        ]
        .iter()
        .map(|name| {
            json!({
                "name": name,
                "browser_download_url": format!("https://example.test/{name}"),
                "size": 1024,
            })
        })
        .collect();
        serde_json::to_vec(&json!([{
            "tag_name": "b12232",
            "published_at": "2026-01-01T00:00:00Z",
            "html_url": "https://example.test/releases/b12232",
            "assets": assets,
        }]))
        .expect("release json")
    }

    fn write_manifest(root: &Path, id: &str) -> PathBuf {
        let dir = root.join(id);
        fs::create_dir_all(&dir).expect("backend dir");
        let server = dir.join("llama-server");
        fs::write(&server, b"#!/bin/sh\n").expect("server file");
        fs::write(
            dir.join(backends::MANIFEST_FILE),
            serde_json::to_vec(&json!({
                "id": id,
                "label": "CPU (x64)",
                "release": "b12232",
                "releaseUrl": "https://example.test/releases/b12232",
                "installedAt": "2026-01-01T00:00:00Z",
                "dir": dir.display().to_string(),
                "serverPath": server.display().to_string(),
                "assets": ["llama-b12232-bin-ubuntu-x64.tar.gz"],
            }))
            .expect("manifest json"),
        )
        .expect("manifest file");
        dir
    }

    /// Minimal valid GGUF with a native context window.
    fn gguf_bytes(context_length: u32) -> Vec<u8> {
        fn u32b(value: u32) -> Vec<u8> {
            value.to_le_bytes().to_vec()
        }
        fn u64b(value: u64) -> Vec<u8> {
            value.to_le_bytes().to_vec()
        }
        fn strb(value: &str) -> Vec<u8> {
            let mut out = u64b(value.len() as u64);
            out.extend_from_slice(value.as_bytes());
            out
        }
        let kv = |key: &str, ty: u32, value: &[u8]| {
            let mut out = strb(key);
            out.extend_from_slice(&u32b(ty));
            out.extend_from_slice(value);
            out
        };
        let mut out = b"GGUF".to_vec();
        out.extend_from_slice(&u32b(3));
        out.extend_from_slice(&u64b(0)); // tensor count
        out.extend_from_slice(&u64b(2)); // kv count
        out.extend_from_slice(&kv("general.architecture", 8, &strb("llama")));
        out.extend_from_slice(&kv("llama.context_length", 4, &u32b(context_length)));
        out
    }

    /* ------------------------------ backends ------------------------------ */

    #[tokio::test]
    async fn backends_list_meldet_fehler_einer_release_und_bleibt_sonst_vollstaendig() {
        let root = temp_dir("backends-list");
        let session = session_in(&root);
        let backends_dir = root.join("backends");
        fs::create_dir_all(&backends_dir).expect("backends dir");
        write_manifest(&backends_dir, "linux-cpu");

        let base = serve(vec![("/releases", 200, llama_release_json())]).await;
        let deps = ModelsDeps::default()
            .with_release_apis(format!("{base}/releases"), format!("{base}/prism-releases"));
        let hw = hardware_scan("linux", "x64", "linux-cpu");

        let payload = backends_list(&session, &hw, &deps)
            .await
            .expect("backends:list");

        assert_eq!(payload["release"]["tag"], "b12232");
        assert_eq!(
            payload["release"]["url"],
            "https://example.test/releases/b12232"
        );
        assert_eq!(payload["prismRelease"], Value::Null);
        let error = payload["error"]
            .as_str()
            .expect("Fehlertext der Prism-Release");
        assert!(
            !error.is_empty(),
            "der fehlgeschlagene Abruf muss gemeldet werden"
        );
        assert_eq!(
            session.settings["backendsDir"],
            json!(backends_dir.display().to_string())
        );

        let available = payload["available"].as_array().expect("available array");
        assert!(
            available
                .iter()
                .any(|item| item["id"] == json!("linux-cpu")),
            "trotz Prism-Fehler muss das llama-Backend verfügbar sein: {available:?}"
        );
        assert_eq!(payload["installed"][0]["id"], json!("linux-cpu"));
        assert_eq!(payload["recommended"], json!("linux-cpu"));
    }

    #[test]
    fn backends_remove_loescht_das_installationsverzeichnis() {
        let root = temp_dir("backends-remove");
        let session = session_in(&root);
        let backends_dir = root.join("backends");
        let dir = write_manifest(&backends_dir, "linux-cpu");

        let payload = backends_remove(&session, "linux-cpu").expect("backends:remove");
        assert_eq!(payload, json!({ "removed": "linux-cpu" }));
        assert!(!dir.exists(), "Installationsordner muss weg sein");
        // Unbekannte ID wird gemeldet, nicht still ignoriert.
        let err = backends_remove(&session, "gibt-es-nicht").expect_err("unknown backend");
        assert_eq!(err.code, "error.backendUnknown");
    }

    /* ------------------------------ download ------------------------------ */

    fn gguf_repo_json(file: &str, bytes: &[u8]) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "siblings": [{
                "rfilename": file,
                "size": bytes.len(),
                "lfs": { "sha256": sha256_hex(bytes), "size": bytes.len() },
            }],
            "downloads": 42,
            "likes": 3,
        }))
        .expect("repo json")
    }

    fn onnx_repo_json(files: &[(&str, &[u8])]) -> Vec<u8> {
        let siblings: Vec<Value> = files
            .iter()
            .map(|(name, bytes)| {
                json!({
                    "rfilename": name,
                    "size": bytes.len(),
                    "lfs": { "sha256": sha256_hex(bytes), "size": bytes.len() },
                })
            })
            .collect();
        serde_json::to_vec(&json!({ "siblings": siblings, "downloads": 7, "likes": 1 }))
            .expect("onnx repo json")
    }

    #[tokio::test]
    async fn models_download_gguf_meldet_fortschritt_done_und_fit() {
        let payload = b"test-modell-bytes".to_vec();
        let base = serve(vec![
            (
                "/api/models/org/repo",
                200,
                gguf_repo_json("model.gguf", &payload),
            ),
            ("/resolve/main/model.gguf", 200, payload.clone()),
        ])
        .await;
        let root = temp_dir("download-gguf");
        let mut session = session_in(&root);
        fs::create_dir_all(root.join("models")).expect("models dir");
        let mut runtime = ModelRuntimeState::new();
        let deps = ModelsDeps::default().with_hf_base(base);
        let hw = hardware_scan("linux", "x64", "linux-cpu");
        let mut progress = Vec::new();

        let result = models_download(
            &mut session,
            &mut runtime,
            &deps,
            &hw,
            &json!({ "repo": "org/repo", "file": "model.gguf" }),
            &mut |value| progress.push(value),
        )
        .await
        .expect("Download erfolgreich");

        assert_eq!(result["file"], json!("model.gguf"));
        assert_eq!(result["sizeBytes"], json!(payload.len()));
        assert_eq!(result["fit"]["verdict"], json!("gpu"));
        assert!(result["path"]
            .as_str()
            .expect("Pfad")
            .ends_with("org__repo/model.gguf"));
        assert_eq!(runtime.active_download, None, "Slot muss freigegeben sein");

        let download_events: Vec<&Value> = progress
            .iter()
            .filter(|event| event["phase"] == json!("download"))
            .collect();
        assert!(!download_events.is_empty(), "Zwischenstände fehlen");
        assert!(download_events
            .iter()
            .all(|event| event["downloadId"] == json!("org/repo::model.gguf")));
        let done = progress.last().expect("letztes Ereignis");
        assert_eq!(done["phase"], json!("done"));
        assert_eq!(done["percent"], json!(100));
        assert_eq!(done["result"]["file"], json!("model.gguf"));
    }

    #[tokio::test]
    async fn models_download_meldet_fehler_als_progress_und_rueckgabe() {
        let base = serve(vec![(
            "/api/models/org/repo",
            200,
            gguf_repo_json("model.gguf", b"irgendwas"),
        )])
        .await;
        let root = temp_dir("download-error");
        let mut session = session_in(&root);
        let mut runtime = ModelRuntimeState::new();
        let deps = ModelsDeps::default().with_hf_base(base);
        let hw = hardware_scan("linux", "x64", "linux-cpu");
        let mut progress = Vec::new();

        let err = models_download(
            &mut session,
            &mut runtime,
            &deps,
            &hw,
            &json!({ "repo": "org/repo", "file": "fehlt.gguf" }),
            &mut |value| progress.push(value),
        )
        .await
        .expect_err("Datei fehlt im Repo");

        assert_eq!(err.code, "error.fileNotInRepo");
        let last = progress.last().expect("Fehlerereignis");
        assert_eq!(last["phase"], json!("error"));
        assert_eq!(last["downloadId"], json!("org/repo::fehlt.gguf"));
        assert_eq!(last["message"], json!(err.message));
        assert_eq!(runtime.active_download, None);
    }

    #[tokio::test]
    async fn models_download_verweigert_zweiten_lauf_ohne_progress() {
        let root = temp_dir("download-guard");
        let mut session = session_in(&root);
        let mut runtime = ModelRuntimeState {
            active_download: Some(ActiveDownload {
                repo: "org/repo".to_string(),
                file: Some("model.gguf".to_string()),
                onnx: false,
                started_at_ms: 1,
            }),
            native_ctx_cache: HashMap::new(),
        };
        let deps = ModelsDeps::default().with_hf_base("http://127.0.0.1:9");
        let hw = hardware_scan("linux", "x64", "linux-cpu");
        let mut progress = Vec::new();

        let err = models_download(
            &mut session,
            &mut runtime,
            &deps,
            &hw,
            &json!({ "repo": "org/repo", "file": "model.gguf" }),
            &mut |value| progress.push(value),
        )
        .await
        .expect_err("laufender Download blockiert");

        assert_eq!(err.code, "error.downloadRunning");
        assert!(progress.is_empty(), "der Guard wirft vor jedem Progress");
        assert!(
            runtime.active_download.is_some(),
            "der laufende Eintrag bleibt"
        );
    }

    #[tokio::test]
    async fn models_download_onnx_nutzt_id_und_unterordner_aus_dem_katalog() {
        let onnx = b"onnx-modell-bytes".to_vec();
        let config = b"{\"model\":{}}".to_vec();
        let files: Vec<(&str, &[u8])> = vec![
            (
                "cpu_and_mobile/cpu-int4/genai_config.json",
                config.as_slice(),
            ),
            ("cpu_and_mobile/cpu-int4/model.onnx", onnx.as_slice()),
        ];
        let base = serve(vec![
            (
                "/api/models/microsoft/test-onnx",
                200,
                onnx_repo_json(&files),
            ),
            (
                "/resolve/main/cpu_and_mobile/cpu-int4/genai_config.json",
                200,
                config.clone(),
            ),
            (
                "/resolve/main/cpu_and_mobile/cpu-int4/model.onnx",
                200,
                onnx.clone(),
            ),
        ])
        .await;
        let root = temp_dir("download-onnx");
        let mut session = session_in(&root);
        fs::create_dir_all(root.join("models")).expect("models dir");
        let mut runtime = ModelRuntimeState::new();
        let deps = ModelsDeps::default().with_hf_base(base);
        let hw = hardware_scan("linux", "x64", "linux-cpu");
        let mut progress = Vec::new();

        let result = models_download(
            &mut session,
            &mut runtime,
            &deps,
            &hw,
            &json!({
                "repo": "microsoft/test-onnx",
                "isOnnx": true,
                "onnxSub": "cpu_and_mobile/cpu-int4",
            }),
            &mut |value| progress.push(value),
        )
        .await
        .expect("ONNX-Download erfolgreich");

        assert_eq!(result["isOnnx"], json!(true));
        assert_eq!(result["files"], json!(2));
        assert_eq!(result["onnxSub"], json!("cpu_and_mobile/cpu-int4"));
        assert_eq!(result["file"], json!("test-onnx"));
        assert_eq!(result["sizeBytes"], json!(onnx.len() + config.len()));
        assert_eq!(result["fit"]["verdict"], json!("gpu"));
        assert!(progress
            .iter()
            .any(|event| event["downloadId"] == json!("microsoft/test-onnx::onnx")));
        let done = progress.last().expect("done");
        assert_eq!(done["downloadId"], json!("microsoft/test-onnx::onnx"));
    }

    #[test]
    fn download_id_folgt_den_drei_formen() {
        assert_eq!(
            download_id_of(&json!({}), "org/repo", Some("m.gguf"), false),
            "org/repo::m.gguf"
        );
        assert_eq!(
            download_id_of(&json!({}), "org/repo", None, true),
            "org/repo::onnx"
        );
        assert_eq!(
            download_id_of(
                &json!({ "downloadId": "eigene-id" }),
                "org/repo",
                Some("m"),
                false
            ),
            "eigene-id"
        );
        assert_eq!(
            download_id_of(&json!({ "repo": "x" }), "org/repo", Some(""), false),
            "org/repo::"
        );
    }

    /* ---------------------------- local models ---------------------------- */

    #[tokio::test]
    async fn models_local_reichert_fit_native_ctx_und_einstellungen_an() {
        let root = temp_dir("local");
        let models_dir = root.join("models");
        fs::create_dir_all(models_dir.join("org")).expect("model folder");
        let file = models_dir.join("org").join("m.gguf");
        fs::write(&file, gguf_bytes(4096)).expect("gguf file");

        let mut session = session_in(&root);
        session.model_settings.insert(
            "org/m.gguf".to_string(),
            model_settings::normalize(&json!({ "ctx": 16384, "cacheTypeV": "q8_0" })),
        );

        let hw = hardware_scan("linux", "x64", "linux-cpu");
        let mut runtime = ModelRuntimeState::new();
        let list = models_local(&session, &mut runtime, &hw).await;

        assert_eq!(list.len(), 1, "genau ein Modell: {list:?}");
        let model = &list[0];
        assert_eq!(model["id"], json!("org/m.gguf"));
        assert_eq!(model["nativeCtx"], json!(4096));
        assert_eq!(model["fitCtx"], json!(16384));
        assert_eq!(model["fit"]["verdict"], json!("gpu"));
        assert!(model["kvBaseGB"].as_f64().expect("kvBaseGB") > 0.0);
        assert_eq!(model["modelSettings"]["cacheTypeV"], json!("q8_0"));
        assert!(model["settingsSummary"]
            .as_str()
            .expect("summary")
            .contains("V q8_0"));
        assert_eq!(runtime.native_ctx_cache.len(), 1);
    }

    #[tokio::test]
    async fn models_local_nutzt_den_native_ctx_cache_bei_gleichem_mtime_und_size() {
        let root = temp_dir("local-cache");
        let models_dir = root.join("models");
        fs::create_dir_all(models_dir.join("org")).expect("model folder");
        let file = models_dir.join("org").join("m.gguf");
        let good = gguf_bytes(8192);
        fs::write(&file, &good).expect("gguf file");
        let mtime = fs::metadata(&file)
            .expect("metadata")
            .modified()
            .expect("mtime");

        let session = session_in(&root);
        let hw = hardware_scan("linux", "x64", "linux-cpu");
        let mut runtime = ModelRuntimeState::new();
        let first = models_local(&session, &mut runtime, &hw).await;
        assert_eq!(first[0]["nativeCtx"], json!(8192));

        // Inhalt kaputt, aber Größe und Änderungszeit unverändert: der Cache
        // muss den Treffer liefern, ein erneutes Parsen wäre `null`.
        fs::write(&file, vec![0u8; good.len()]).expect("junk file");
        let handle = fs::File::options()
            .write(true)
            .open(&file)
            .expect("open junk");
        handle
            .set_times(fs::FileTimes::new().set_modified(mtime))
            .expect("restore mtime");
        drop(handle);
        let second = models_local(&session, &mut runtime, &hw).await;
        assert_eq!(
            second[0]["nativeCtx"],
            json!(8192),
            "Cache-Treffer trotz verändertem Inhalt"
        );
    }

    /* --------------------------- extra folders --------------------------- */

    async fn add_source(state: &mut Session, dir: &Path) -> Result<Value, ErrorEnvelope> {
        models_add_source(state, &dir.display().to_string()).await
    }

    #[tokio::test]
    async fn models_add_source_prueft_verzeichnis_modelsdir_und_duplikat() {
        let root = temp_dir("add-source");
        let mut session = session_in(&root);
        let models_dir = root.join("models");
        fs::create_dir_all(&models_dir).expect("models dir");

        let missing = root.join("fehlt");
        let err = add_source(&mut session, &missing)
            .await
            .expect_err("fehlender Ordner");
        assert_eq!(err.code, "error.sourceInvalid");

        let err = add_source(&mut session, &models_dir)
            .await
            .expect_err("Modellordner selbst");
        assert_eq!(err.code, "error.sourceIsModelsDir");

        let extra = temp_dir("add-source-extra");
        fs::create_dir_all(extra.join("publisher/model")).expect("extra layout");
        fs::write(extra.join("publisher/model/x.gguf"), b"x").expect("model file");

        let payload = add_source(&mut session, &extra)
            .await
            .expect("Zusatzordner");
        assert_eq!(payload["canceled"], json!(false));
        assert_eq!(payload["count"], json!(1));
        assert_eq!(payload["dir"], json!(extra.display().to_string()));
        assert_eq!(payload["sources"].as_array().expect("Quellen").len(), 1);
        assert_eq!(
            session.settings["extraModelDirs"], payload["sources"],
            "die Einstellung muss gespeichert sein"
        );

        let err = add_source(&mut session, &extra)
            .await
            .expect_err("Duplikat");
        assert_eq!(err.code, "error.sourceDuplicate");
    }

    #[test]
    fn models_sources_und_entfernen_liefern_die_js_formen() {
        let root = temp_dir("sources");
        let mut session = session_in(&root);
        let existing = root.join("vorhanden");
        fs::create_dir_all(&existing).expect("existing");
        let missing = root.join("fehlt");
        session.settings["extraModelDirs"] = json!([
            existing.display().to_string(),
            missing.display().to_string(),
        ]);

        let sources = models_sources(&session);
        assert_eq!(sources[0]["index"], json!(0));
        assert_eq!(sources[0]["exists"], json!(true));
        assert_eq!(sources[1]["exists"], json!(false));

        let canceled = models_add_source_canceled(&session);
        assert_eq!(canceled["canceled"], json!(true));

        let payload = models_remove_source(&mut session, &json!(existing.display().to_string()))
            .expect("entfernen");
        assert_eq!(payload["sources"].as_array().expect("sources").len(), 1);
        assert_eq!(
            session.settings["extraModelDirs"],
            json!([missing.display().to_string()])
        );
        // Die Dateien im Ordner bleiben unangetastet.
        assert!(existing.exists());
    }

    /* ----------------------------- attachments ----------------------------- */

    #[test]
    fn attachments_read_haelt_das_limit_und_isoliert_fehler() {
        let root = temp_dir("attachments");
        let mut paths = Vec::new();
        for index in 0..9 {
            let file = root.join(format!("n{index}.txt"));
            fs::write(&file, b"hallo").expect("text file");
            paths.push(json!(file.display().to_string()));
        }
        paths.push(json!(root.join("fehlt.txt").display().to_string()));
        paths.push(json!(root.join("notiz.xyz").display().to_string()));
        fs::write(root.join("notiz.xyz"), b"egal").expect("unknown file");

        let out = attachments_read(&json!(paths));
        assert_eq!(out.len(), MAX_ATTACHMENTS, "höchstens acht Anhänge");
        assert!(out.iter().all(|item| item["kind"] == json!("text")));

        let broken = attachments_read(&json!([root.join("fehlt.txt").display().to_string()]));
        assert_eq!(broken[0]["name"], json!("fehlt.txt"));
        assert!(!broken[0]["error"].as_str().expect("Fehlertext").is_empty());

        let unsupported = attachments_read(&json!([root.join("notiz.xyz").display().to_string()]));
        assert_eq!(unsupported[0]["name"], json!("notiz.xyz"));
        assert!(unsupported[0]["error"]
            .as_str()
            .expect("Fehlertext")
            .contains(".xyz"));

        assert!(attachments_read(&json!("kein Array")).is_empty());
    }

    /// PDF bleibt Electron-only (siehe `attachments`-Modulkommentar): der Kanal
    /// liefert einen Fehler je Datei, keinen leeren oder erfundenen Text.
    #[test]
    fn attachments_pdf_liefert_fehler_statt_text() {
        let dir = std::env::temp_dir().join(format!("harbor-ipc-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let pdf = dir.join("papier.pdf");
        std::fs::write(&pdf, b"%PDF-1.4\n").expect("pdf");
        let text = dir.join("notiz.txt");
        std::fs::write(&text, b"hallo").expect("text");

        let out = attachments_read(&json!([
            pdf.display().to_string(),
            text.display().to_string()
        ]));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["name"], json!("papier.pdf"));
        assert!(
            out[0]["error"].as_str().unwrap_or_default().contains("PDF"),
            "Fehlertext nennt PDF: {}",
            out[0]
        );
        assert!(
            out[0].get("text").is_none(),
            "kein leerer Text statt Fehler"
        );
        assert_eq!(
            out[1]["kind"],
            json!("text"),
            "Rest der Auswahl bleibt lesbar"
        );
        assert_eq!(out[1]["text"], json!("hallo"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attachments_filters_geben_die_dialog_filter() {
        let filters = attachments_filters("image");
        assert!(!filters.as_array().expect("Filterliste").is_empty());
        assert!(filters[0]["name"].is_string());
    }
}
