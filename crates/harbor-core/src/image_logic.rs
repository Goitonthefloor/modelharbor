//! image_logic.rs — reine Logik für den Bilder-Tab.
//!
//! Port von `electron/image-logic.js` (1:1). Keine Netzwerk-, Datei- oder
//! Prozessaufrufe: der Slice enthält nur Katalog-Zugriff, Fit-Bewertung,
//! Parameter-Normalisierung und Argument-/Payload-Bau.
//!
//! Sicherheitsannahme wie im JS-Original: Alles, was aus dem Renderer kommt
//! (`normalizeParams`-Rohwerte), wird geklemmt und gegen den Katalog geprüft —
//! unbekannte Modelle werden abgelehnt, nicht geraten.

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Eingebetteter Katalog, erzeugt aus `electron/image-data.js` +
/// `electron/image-models.js` (`crates/harbor-core/assets/image-catalog.json`).
static CATALOG_JSON: &str = include_str!("../assets/image-catalog.json");

/// Nimmt `null` im Katalog als Default-Wert (das JS-Original nutzt `wert || {}`).
fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

// ───────────────────────────── Katalogtypen ─────────────────────────────

/// Inhaltseinstufung eines Modells.
pub const CONTENT_STANDARD: &str = "standard";
/// Inhaltseinstufung eines Modells.
pub const CONTENT_UNCENSORED: &str = "uncensored";

/// Engine-Unterstützung je Parameter (steuert, was `normalizeParams` zulässt).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Supports {
    pub negative: bool,
    pub cfg: bool,
    pub steps: bool,
    pub sampler: bool,
    pub scheduler: bool,
    pub seed: bool,
    pub width: bool,
    pub height: bool,
    pub batch: bool,
    pub n: bool,
    pub img2img: bool,
    pub loras: bool,
}

/// Ein Release-Asset-Muster (Regex je Plattform/Architektur).
#[derive(Debug, Clone, Deserialize)]
pub struct AssetPattern {
    pub re: String,
    #[serde(default)]
    pub flags: Option<String>,
}

impl AssetPattern {
    /// Baut das Muster als Regex; `flags` mit `i` wird case-insensitiv.
    pub fn compile(&self) -> Option<Regex> {
        let insensitive = self
            .flags
            .as_deref()
            .is_some_and(|flags| flags.contains('i'));
        RegexBuilder::new(&self.re)
            .case_insensitive(insensitive)
            .build()
            .ok()
    }
}

/// Asset-Tabelle einer Engine: Plattform → Architektur → Muster.
pub type AssetTable = BTreeMap<String, BTreeMap<String, AssetPattern>>;

/// Eine Engine aus `image-data.js`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EngineInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub runtime_key: String,
    pub repo: String,
    pub release_api: Option<String>,
    #[serde(rename = "approxMB")]
    pub approx_mb: Option<f64>,
    pub binary_names: Vec<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub asset: AssetTable,
    /// Standard-URL für Remote-Engines (`ComfyUI`: `http://127.0.0.1:8188`).
    pub default_url: Option<String>,
    pub supports: Supports,
    pub samplers: Vec<String>,
    pub schedulers: Vec<String>,
    pub note_key: Option<String>,
    pub desc_key: Option<String>,
    pub use_key: Option<String>,
    pub why_key: Option<String>,
    pub step_default: Option<f64>,
    pub step_fixed: bool,
    pub size_multiple: Option<f64>,
    pub rough_modes: Vec<String>,
}

/// Wertebereich eines Modellparameters (`steps`, `cfg`).
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default)]
pub struct Range {
    pub min: f64,
    pub max: f64,
    pub def: f64,
}

/// Eine herunterladbare Datei eines Modells.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Component {
    pub role: Option<String>,
    pub repo: Option<String>,
    pub base: Option<String>,
    pub path: Option<String>,
    pub dest: Option<String>,
    /// Ordnername-Präfix (Truthiness wie im JS: nicht-leerer String).
    pub prefix: Option<String>,
    /// Pfadpräfix, das beim Datei-Pick ausgeschlossen wird (`image-download.js`).
    pub exclude_prefix: Option<String>,
    #[serde(rename = "sizeGB")]
    pub size_gb: Option<f64>,
}

/// Ein Workflow-Preset eines Modells.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Workflow {
    pub id: String,
    pub steps: f64,
    pub width: f64,
    pub height: f64,
    pub cfg: Option<f64>,
    pub sampler: Option<String>,
    pub scheduler: Option<String>,
    pub negative: Option<String>,
    pub note_key: Option<String>,
}

/// Ein Bildmodell aus `image-models.js`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelInfo {
    pub id: String,
    pub engine: String,
    pub name: String,
    pub family: String,
    pub content: String,
    pub quality: Option<f64>,
    pub speed: Option<f64>,
    #[serde(rename = "sizeGB")]
    pub size_gb: Option<f64>,
    #[serde(rename = "needVramGB")]
    pub need_vram_gb: Option<f64>,
    #[serde(rename = "needRamGB")]
    pub need_ram_gb: Option<f64>,
    pub steps: Range,
    pub cfg: Option<Range>,
    pub width: f64,
    pub height: f64,
    pub sampler: String,
    pub scheduler: String,
    pub negative: String,
    pub prompt_prefix: Option<String>,
    pub badge_key: Option<String>,
    pub description_key: Option<String>,
    pub components: Vec<Component>,
    pub workflows: Vec<Workflow>,
    pub video: bool,
    pub frames_def: Option<f64>,
    pub defaults: Map<String, Value>,
}

/// Der vollständige Bilder-Katalog.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImageCatalog {
    pub content: BTreeMap<String, String>,
    pub engine_ids: Vec<String>,
    pub engines: Vec<EngineInfo>,
    pub models: Vec<ModelInfo>,
}

/// Lädt den eingebetteten Katalog (einmalig, danach statisch).
pub fn catalog() -> &'static ImageCatalog {
    static CELL: OnceLock<ImageCatalog> = OnceLock::new();
    CELL.get_or_init(|| {
        serde_json::from_str(CATALOG_JSON).expect("eingebetteter Bilder-Katalog ist gültig")
    })
}

/// Alle Engines in Katalogreihenfolge.
pub fn engines() -> &'static [EngineInfo] {
    &catalog().engines
}

/// Alle Modelle in Katalogreihenfolge.
pub fn models() -> &'static [ModelInfo] {
    &catalog().models
}

/// Die Modelleinträge als Roh-JSON — für Stellen, die das `...entry`-Spread
/// des JS nachbilden und dabei Felder brauchen, die [`ModelInfo`] nicht führt
/// (etwa `experimental`).
pub fn models_json() -> &'static [Value] {
    static CELL: OnceLock<Vec<Value>> = OnceLock::new();
    CELL.get_or_init(|| {
        let catalog: Value =
            serde_json::from_str(CATALOG_JSON).expect("eingebetteter Bilder-Katalog ist gültig");
        catalog
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    })
}

/// Engine-IDs in Katalogreihenfolge.
pub fn engine_ids() -> &'static [String] {
    &catalog().engine_ids
}

/// Inhaltseinstufungen (`standard`/`uncensored`).
pub fn content() -> &'static BTreeMap<String, String> {
    &catalog().content
}

/// Engine per ID; unbekannt ⇒ `None`.
pub fn engine(id: &str) -> Option<&'static EngineInfo> {
    engines().iter().find(|entry| entry.id == id)
}

/// Modell per ID; unbekannt ⇒ `None`.
pub fn model(id: &str) -> Option<&'static ModelInfo> {
    models().iter().find(|entry| entry.id == id)
}

/// Was eine Engine kann — leeres Objekt für unbekannte Modelle.
pub fn engine_supports(model_id: &str) -> Supports {
    match model(model_id).and_then(|entry| engine(&entry.engine)) {
        Some(parent) => parent.supports.clone(),
        None => Supports::default(),
    }
}

// ─────────────────────────────── Hardware ───────────────────────────────

/// Eine erkannte GPU.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpuInfo {
    pub name: Option<String>,
    pub vendor: Option<String>,
    // `vramGB` (nicht `vramGb`): Feldname des Scanners und der Oberfläche.
    #[serde(rename = "vramGB")]
    pub vram_gb: Option<f64>,
}

/// Hardware-Bericht, wie ihn der Scanner liefert.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HwInfo {
    pub gpus: Vec<GpuInfo>,
    #[serde(rename = "totalMemGB")]
    pub total_mem_gb: Option<f64>,
    pub platform: Option<String>,
    pub arch: Option<String>,
}

/// Das für Fit-Entscheidungen relevante Budget.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareBudget {
    #[serde(rename = "vramGB")]
    pub vram_gb: f64,
    pub gpu: Option<String>,
    #[serde(rename = "ramGB")]
    pub ram_gb: f64,
    pub platform: String,
    pub arch: String,
}

/// Node-Plattformname (`process.platform`) dieser Zielplattform.
pub fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        "linux" => "linux",
        "freebsd" => "freebsd",
        other => other,
    }
}

/// Node-Architekturname (`process.arch`) dieser Zielplattform.
pub fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

/// Die GPU mit dem meisten VRAM; `None`, wenn keine brauchbare GPU erkannt wurde.
pub fn primary_gpu(hw: &HwInfo) -> Option<GpuInfo> {
    let mut list: Vec<&GpuInfo> = hw
        .gpus
        .iter()
        .filter(|gpu| gpu.vram_gb.unwrap_or(0.0) > 0.0)
        .collect();
    list.sort_by(|a, b| {
        b.vram_gb
            .unwrap_or(0.0)
            .partial_cmp(&a.vram_gb.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    list.first().map(|gpu| (*gpu).clone())
}

/// Rechnet den Hardware-Bericht auf das Fit-Budget herunter.
pub fn hardware_budget(hw: Option<&HwInfo>) -> HardwareBudget {
    let empty = HwInfo::default();
    let host = hw.unwrap_or(&empty);
    let gpu = primary_gpu(host);
    let ram = host
        .total_mem_gb
        .filter(|value| value.is_finite() && *value != 0.0)
        .unwrap_or(8.0);
    HardwareBudget {
        vram_gb: gpu.as_ref().and_then(|g| g.vram_gb).unwrap_or(0.0),
        gpu: gpu.map(|g| g.name.unwrap_or_default()),
        ram_gb: ram,
        platform: host
            .platform
            .clone()
            .unwrap_or_else(|| node_platform().to_string()),
        arch: host.arch.clone().unwrap_or_else(|| node_arch().to_string()),
    }
}

/// `Number.isFinite`-Klemmung: unbrauchbare Werte fallen auf `fallback` zurück.
pub fn clamp_number(value: Option<f64>, min: f64, max: f64, fallback: f64) -> f64 {
    match value {
        Some(number) if number.is_finite() => max.min(min.max(number)),
        _ => fallback,
    }
}

/// Rundet auf das 64er-Raster (Grenzen 256…2048).
pub fn snap_size(value: Option<f64>, fallback: f64) -> f64 {
    let number = clamp_number(value, 256.0, 2048.0, fallback);
    (number / 64.0).round() * 64.0
}

/// Alle erlaubten Kantenlängen (256…2048 in `multiple`-Schritten).
pub fn size_grid(multiple: Option<f64>) -> Vec<f64> {
    let step = multiple.unwrap_or(64.0);
    let mut out = Vec::new();
    let mut value = 256.0;
    while value <= 2048.0 {
        out.push(value);
        value += step;
    }
    out
}

// ───────────────────────────────── Fit ─────────────────────────────────

/// Ergebnis der Laufbarkeits-Bewertung.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    Gpu,
    Hybrid,
    Ram,
    TooBig,
}

impl Verdict {
    /// Schlüsselbasis für Label/Detail (`img.fit.<key>`).
    pub fn key(self) -> &'static str {
        match self {
            Verdict::Gpu => "gpu",
            Verdict::Hybrid => "hybrid",
            Verdict::Ram => "ram",
            Verdict::TooBig => "tooBig",
        }
    }
}

/// Interpolationsvariablen für die Übersetzungstexte.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FitVars {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_vram: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_ram: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_disk: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_disk: Option<Value>,
    #[serde(rename = "vramGB", skip_serializing_if = "Option::is_none")]
    pub vram_gb: Option<f64>,
    #[serde(rename = "ramGB", skip_serializing_if = "Option::is_none")]
    pub ram_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
}

/// Vollständige Fit-Bewertung eines Modells.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFit {
    pub disk_ok: bool,
    pub offload: bool,
    #[serde(rename = "needVramGB")]
    pub need_vram_gb: f64,
    #[serde(rename = "needRamGB")]
    pub need_ram_gb: f64,
    #[serde(rename = "vramGB")]
    pub vram_gb: f64,
    #[serde(rename = "ramGB")]
    pub ram_gb: f64,
    #[serde(rename = "freeDiskGB")]
    pub free_disk_gb: Option<f64>,
    pub verdict: Verdict,
    pub label_key: String,
    pub detail_key: String,
    pub vars: FitVars,
    pub can_run: bool,
}

fn fit_vars_for_budget(budget: &HardwareBudget) -> FitVars {
    FitVars {
        vram_gb: Some(budget.vram_gb),
        gpu: Some(budget.gpu.clone().unwrap_or_default()),
        ram_gb: Some(budget.ram_gb),
        platform: Some(budget.platform.clone()),
        arch: Some(budget.arch.clone()),
        ..FitVars::default()
    }
}

/// Bewertet, ob ein Modell auf dieser Hardware läuft.
///
/// `gpu` = komplett in die GPU, `hybrid` = Gewichte teilweise im RAM,
/// `ram` = CPU-Betrieb, `too-big` = gar nicht sinnvoll.
pub fn evaluate_model_fit(
    model_id: &str,
    hw: Option<&HwInfo>,
    free_disk_gb: Option<f64>,
) -> ModelFit {
    evaluate_fit_entry(model(model_id), hw, free_disk_gb)
}

/// Wie [`evaluate_model_fit`], aber für ein bereits aufgelöstes Modell.
pub fn evaluate_fit_entry(
    entry: Option<&ModelInfo>,
    hw: Option<&HwInfo>,
    free_disk_gb: Option<f64>,
) -> ModelFit {
    let budget = hardware_budget(hw);
    let base = |verdict: Verdict, label: String, detail: String, vars: FitVars| ModelFit {
        disk_ok: false,
        offload: true,
        need_vram_gb: 0.0,
        need_ram_gb: 0.0,
        vram_gb: budget.vram_gb,
        ram_gb: budget.ram_gb,
        free_disk_gb,
        verdict,
        label_key: label,
        detail_key: detail,
        vars,
        can_run: false,
    };

    let Some(entry) = entry else {
        let mut vars = fit_vars_for_budget(&budget);
        vars.need_disk = Some(0.0);
        return base(
            Verdict::TooBig,
            "img.fit.tooBig".to_string(),
            "img.fit.unknownDetail".to_string(),
            vars,
        );
    };

    let need_vram = entry.need_vram_gb.filter(|v| v.is_finite()).unwrap_or(4.0);
    let need_ram = entry
        .need_ram_gb
        .filter(|v| v.is_finite())
        .unwrap_or(need_vram + 4.0);

    let verdict = if entry.engine == "ncnn-h3" {
        if budget.vram_gb >= 1.5 {
            Verdict::Gpu
        } else if budget.ram_gb >= need_ram {
            Verdict::Ram
        } else if budget.ram_gb >= 4.0 {
            Verdict::Hybrid
        } else {
            Verdict::TooBig
        }
    } else if budget.vram_gb != 0.0 && budget.vram_gb * 0.88 >= need_vram {
        Verdict::Gpu
    } else if budget.vram_gb >= 3f64.max(need_vram * 0.55) && budget.ram_gb >= need_ram {
        Verdict::Hybrid
    } else if budget.ram_gb >= need_ram + 4.0 {
        Verdict::Ram
    } else {
        Verdict::TooBig
    };

    let need_disk = (entry.size_gb.filter(|v| v.is_finite()).unwrap_or(0.0)).ceil() + 2.0;
    let disk_ok = match free_disk_gb {
        None => true,
        Some(free) => free >= need_disk,
    };
    let can_run = verdict != Verdict::TooBig && disk_ok;
    let size = entry.size_gb.filter(|v| v.is_finite()).unwrap_or(0.0);
    let vars = FitVars {
        need_vram: Some(need_vram),
        need_ram: Some(need_ram),
        vram: Some(budget.vram_gb),
        ram: Some(budget.ram_gb),
        gpu: Some(budget.gpu.clone().unwrap_or_default()),
        size: Some(size),
        need_disk: Some(need_disk),
        free_disk: free_disk_gb.map(|free| json!(free)),
        ..FitVars::default()
    };
    ModelFit {
        disk_ok,
        offload: verdict != Verdict::Gpu,
        need_vram_gb: need_vram,
        need_ram_gb: need_ram,
        vram_gb: budget.vram_gb,
        ram_gb: budget.ram_gb,
        free_disk_gb,
        verdict,
        label_key: format!("img.fit.{}", verdict.key()),
        detail_key: format!("img.fit.{}Detail", verdict.key()),
        vars,
        can_run,
    }
}

/// Qualitäts-/Tempo-/Speicher-Score; nicht lauffähige Modelle fallen auf −∞.
pub fn model_score(entry: &ModelInfo, hw: Option<&HwInfo>) -> f64 {
    let fit = evaluate_fit_entry(Some(entry), hw, None);
    if fit.verdict == Verdict::TooBig {
        return f64::NEG_INFINITY;
    }
    let fit_bonus = match fit.verdict {
        Verdict::Gpu => 30.0,
        Verdict::Hybrid => 12.0,
        _ => 0.0,
    };
    let adult_bonus = if entry.content == CONTENT_UNCENSORED {
        -2.0
    } else {
        0.0
    };
    entry.quality.filter(|v| v.is_finite()).unwrap_or(3.0) * 8.0
        + entry.speed.filter(|v| v.is_finite()).unwrap_or(3.0) * 5.0
        - entry.size_gb.filter(|v| v.is_finite()).unwrap_or(0.0) * 0.28
        + fit_bonus
        + adult_bonus
}

/// Optionen für [`recommend_models`].
#[derive(Debug, Clone, Copy)]
pub struct RecommendOptions {
    pub include_uncensored: bool,
    pub free_disk_gb: Option<f64>,
}

impl Default for RecommendOptions {
    fn default() -> Self {
        Self {
            include_uncensored: true,
            free_disk_gb: None,
        }
    }
}

/// Eine Modell-Empfehlung samt Fit.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRecommendation {
    pub id: String,
    pub content: String,
    pub score: f64,
    pub fit: ModelFit,
}

/// Sortiert lauffähige Modelle nach Score (absteigend).
pub fn recommend_models(
    hw: Option<&HwInfo>,
    options: RecommendOptions,
) -> Vec<ModelRecommendation> {
    let mut out: Vec<ModelRecommendation> = Vec::new();
    for entry in models() {
        if !options.include_uncensored && entry.content == CONTENT_UNCENSORED {
            continue;
        }
        let fit = evaluate_fit_entry(Some(entry), hw, options.free_disk_gb);
        if fit.verdict == Verdict::TooBig {
            continue;
        }
        out.push(ModelRecommendation {
            id: entry.id.clone(),
            content: entry.content.clone(),
            score: model_score(entry, hw),
            fit,
        });
    }
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

/// Empfohlene Engine für diese Hardware.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineRecommendation {
    pub primary: String,
    pub reason_key: String,
    pub alternatives: Vec<String>,
}

/// Wählt die Engine: ohne ausreichend VRAM ncnn, sonst stable-diffusion.cpp.
pub fn recommend_engine(hw: Option<&HwInfo>) -> EngineRecommendation {
    let budget = hardware_budget(hw);
    if budget.vram_gb == 0.0 || budget.vram_gb < 3.0 {
        return EngineRecommendation {
            primary: "ncnn-h3".to_string(),
            reason_key: "img.why.ncnnLowVram".to_string(),
            alternatives: vec!["sd-cpp".to_string()],
        };
    }
    EngineRecommendation {
        primary: "sd-cpp".to_string(),
        reason_key: "img.why.sdCppVulkan".to_string(),
        alternatives: vec!["comfyui".to_string(), "ncnn-h3".to_string()],
    }
}

// ───────────────────────────── Workflows ─────────────────────────────

/// Ein aufgelöster Workflow (Defaults des Modells eingesetzt).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedWorkflow {
    pub id: String,
    pub steps: f64,
    pub width: f64,
    pub height: f64,
    pub cfg: f64,
    pub sampler: String,
    pub scheduler: String,
    pub negative: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note_key: Option<String>,
}

/// Workflows eines Modells mit den Modell-Defaults gefüllt.
pub fn workflows_for(model_id: &str) -> Vec<ResolvedWorkflow> {
    let Some(entry) = model(model_id) else {
        return Vec::new();
    };
    let cfg_default = entry.cfg.map(|cfg| cfg.def).unwrap_or(1.0);
    entry
        .workflows
        .iter()
        .map(|flow| ResolvedWorkflow {
            id: flow.id.clone(),
            steps: flow.steps,
            width: flow.width,
            height: flow.height,
            cfg: flow.cfg.unwrap_or(cfg_default),
            sampler: flow
                .sampler
                .clone()
                .unwrap_or_else(|| entry.sampler.clone()),
            scheduler: flow
                .scheduler
                .clone()
                .unwrap_or_else(|| entry.scheduler.clone()),
            negative: flow
                .negative
                .clone()
                .unwrap_or_else(|| entry.negative.clone()),
            note_key: flow.note_key.clone(),
        })
        .collect()
}

/// Empfohlener Workflow: `fast` bei Offload, sonst `balanced` (bzw. der erste).
pub fn recommended_workflow(model_id: &str, hw: Option<&HwInfo>) -> Option<String> {
    let flows = workflows_for(model_id);
    if flows.is_empty() {
        return None;
    }
    let fit = evaluate_model_fit(model_id, hw, None);
    if fit.verdict == Verdict::TooBig {
        return None;
    }
    let want = if fit.offload { "fast" } else { "balanced" };
    Some(
        flows
            .iter()
            .find(|flow| flow.id == want)
            .unwrap_or(&flows[0])
            .id
            .clone(),
    )
}

// ──────────────────────────── Parameter ────────────────────────────

/// Fehler beim Auflösen von Modellwerten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageError {
    /// Unbekanntes Modell (Renderer hat eine fremde ID geschickt).
    UnknownModel(String),
    /// Pflichtkomponente fehlt im Katalog.
    MissingPath(String),
    /// Modellfamilie ohne bekannte Argumente.
    UnknownFamily(String),
}

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageError::UnknownModel(id) => write!(f, "Unbekanntes Bildmodell: {id}"),
            ImageError::MissingPath(id) => write!(f, "Modellpfad fehlt: {id}"),
            ImageError::UnknownFamily(family) => write!(f, "Unbekannte Modellfamilie: {family}"),
        }
    }
}

impl std::error::Error for ImageError {}

/// Normalisierte Generierungsparameter.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageParams {
    pub steps: f64,
    pub cfg: f64,
    pub sampler: String,
    pub scheduler: String,
    pub width: f64,
    pub height: f64,
    pub seed: i64,
    pub batch: f64,
    pub negative: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frames: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<String>,
}

/// Rohparameter, wie sie aus dem Renderer kommen.
pub type RawParams = Map<String, Value>;

fn json_number(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(number)) => number.as_f64(),
        _ => None,
    }
}

fn json_integer(value: Option<&Value>) -> Option<i64> {
    let number = json_number(value)?;
    if !number.is_finite() || number.fract() != 0.0 {
        return None;
    }
    if number < i64::MIN as f64 || number > i64::MAX as f64 {
        return None;
    }
    Some(number as i64)
}

fn json_text(value: Option<&Value>, fallback: &str) -> String {
    match value {
        None | Some(Value::Null) => fallback.to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(other) => other.to_string(),
    }
}

/// Klemmt Rohwerte auf den Katalog und füllt fehlende Felder mit Defaults.
pub fn normalize_params(model_id: &str, raw: &RawParams) -> Result<ImageParams, ImageError> {
    let Some(entry) = model(model_id) else {
        return Err(ImageError::UnknownModel(model_id.to_string()));
    };
    let supports = entry.engine_supports();
    let mut source = entry.defaults.clone();
    for (key, value) in raw {
        source.insert(key.clone(), value.clone());
    }

    let steps = if entry.engine_step_fixed() {
        entry.steps.def
    } else {
        clamp_number(
            json_number(source.get("steps")),
            entry.steps.min,
            entry.steps.max,
            entry.steps.def,
        )
        .round()
    };
    let cfg = match entry.cfg {
        Some(range) if supports.cfg => {
            (clamp_number(
                json_number(source.get("cfg")),
                range.min,
                range.max,
                range.def,
            ) * 100.0)
                .round()
                / 100.0
        }
        _ => 1.0,
    };
    let width = snap_size(json_number(source.get("width")), entry.width);
    let height = snap_size(json_number(source.get("height")), entry.height);
    let seed = match json_integer(source.get("seed")) {
        Some(value) if value >= -1 => value,
        _ => -1,
    };
    let sampler = pick_option(
        supports.sampler,
        source.get("sampler"),
        &entry.supports_samplers(),
        &entry.sampler,
    );
    let scheduler = pick_option(
        supports.scheduler,
        source.get("scheduler"),
        &entry.supports_schedulers(),
        &entry.scheduler,
    );
    let tela_video = entry.engine == "tela" && entry.video;
    let mut params = ImageParams {
        steps,
        cfg,
        sampler,
        scheduler,
        width,
        height,
        seed,
        batch: if supports.batch {
            clamp_number(json_number(source.get("batch")), 1.0, 4.0, 1.0).round()
        } else {
            1.0
        },
        negative: if supports.negative {
            json_text(source.get("negative"), &entry.negative)
        } else {
            String::new()
        },
        frames: None,
        audio: None,
    };
    if tela_video {
        params.frames = Some(
            clamp_number(
                json_number(source.get("frames")),
                17.0,
                362.0,
                entry.frames_def.unwrap_or(73.0),
            )
            .round(),
        );
        params.audio = Some(
            match source.get("audio").and_then(|value| value.as_str()) {
                Some("none") => "none",
                _ => "generate",
            }
            .to_string(),
        );
    }
    Ok(params)
}

fn pick_option(enabled: bool, raw: Option<&Value>, allowed: &[String], fallback: &str) -> String {
    if enabled {
        if let Some(candidate) = raw.and_then(|value| value.as_str()) {
            if allowed.iter().any(|item| item == candidate) {
                return candidate.to_string();
            }
        }
    }
    fallback.to_string()
}

// ─────────────────────────── Release-Assets ───────────────────────────

/// Ein Asset aus einem GitHub-Release.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReleaseAsset {
    pub name: Option<String>,
    pub size: Option<f64>,
    pub browser_download_url: Option<String>,
    pub digest: Option<String>,
}

/// Die Release-Antwort der GitHub-API (nur die genutzten Felder).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Release {
    pub tag_name: Option<String>,
    pub assets: Vec<ReleaseAsset>,
}

/// Das ausgewählte, herunterladbare Engine-Artefakt.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedAsset {
    pub name: String,
    pub size: f64,
    pub url: String,
    pub sha256: Option<String>,
    pub tag: String,
}

/// Liefert das kompilierte Muster für Engine/Plattform/Architektur.
pub fn asset_pattern(engine_id: &str, platform: Option<&str>, arch: Option<&str>) -> Option<Regex> {
    let entry = engine(engine_id)?;
    let platform: &str = match platform {
        Some(value) => value,
        None => node_platform(),
    };
    let arch: &str = match arch {
        Some(value) => value,
        None => node_arch(),
    };
    let pattern = entry.asset.get(platform)?.get(arch)?;
    pattern.compile()
}

/// Sucht das passende Asset im Release; `None`, wenn keins passt.
pub fn pick_engine_asset(
    engine_id: &str,
    release: Option<&Release>,
    platform: Option<&str>,
    arch: Option<&str>,
) -> Option<PickedAsset> {
    let pattern = asset_pattern(engine_id, platform, arch)?;
    let empty = Release::default();
    let release = release.unwrap_or(&empty);
    let asset = release
        .assets
        .iter()
        .find(|candidate| pattern.is_match(candidate.name.as_deref().unwrap_or("")))?;
    let digest = asset.digest.clone().unwrap_or_default();
    Some(PickedAsset {
        name: asset.name.clone().unwrap_or_default(),
        size: asset.size.filter(|v| v.is_finite()).unwrap_or(0.0),
        url: asset.browser_download_url.clone().unwrap_or_default(),
        sha256: sha256_from_digest(&digest),
        tag: release.tag_name.clone().unwrap_or_default(),
    })
}

fn sha256_from_digest(digest: &str) -> Option<String> {
    static DIGEST_RE: OnceLock<Regex> = OnceLock::new();
    let re = DIGEST_RE
        .get_or_init(|| Regex::new(r"^sha256:[0-9a-f]{64}$").expect("Digest-Muster ist gültig"));
    if re.is_match(digest) {
        Some(digest[7..].to_lowercase())
    } else {
        None
    }
}

// ─────────────────────── Dateinamen und -pfade ───────────────────────

fn basename(value: &str) -> String {
    let tail = Path::new(value)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if tail.is_empty() {
        String::new()
    } else {
        tail.to_string()
    }
}

fn component_source(component: &Component) -> String {
    component
        .base
        .clone()
        .filter(|base| !base.is_empty())
        .or_else(|| component.path.clone().filter(|path| !path.is_empty()))
        .unwrap_or_else(|| "model.bin".to_string())
}

/// Dateiname der Komponente (ohne Verzeichnis).
pub fn component_file_name(component: Option<&Component>) -> String {
    let Some(component) = component else {
        return "model.bin".to_string();
    };
    let name = basename(&component_source(component));
    if name.is_empty() {
        "model.bin".to_string()
    } else {
        name
    }
}

/// Zielname der Komponente im Modellordner.
pub fn component_dest(component: Option<&Component>) -> String {
    let Some(component) = component else {
        return "model.bin".to_string();
    };
    if let Some(dest) = component.dest.clone().filter(|dest| !dest.is_empty()) {
        return dest;
    }
    let name = basename(&component_source(component));
    if name.is_empty() {
        "model.bin".to_string()
    } else {
        name
    }
}

/// Zielpfade je Rolle (`model`, `vae`, `clip_l`, …) im Modellordner.
pub fn component_paths(model_id: &str, dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(entry) = model(model_id) else {
        return out;
    };
    for component in &entry.components {
        let role = component
            .role
            .clone()
            .filter(|role| !role.is_empty())
            .unwrap_or_else(|| "file".to_string());
        let path = if component.prefix.as_deref().is_some_and(|p| !p.is_empty()) {
            dir.join("h3image")
        } else {
            dir.join(component_dest(Some(component)))
        };
        out.insert(role, path.to_string_lossy().to_string());
    }
    out
}

/// Modellargumente für `sd-server`, abhängig von der Modellfamilie.
pub fn sd_server_model_args(model_id: &str, dir: &Path) -> Result<Vec<String>, ImageError> {
    let Some(entry) = model(model_id) else {
        return Err(ImageError::UnknownModel(model_id.to_string()));
    };
    let paths = component_paths(model_id, dir);
    let need = |role: &str| -> Result<String, ImageError> {
        paths
            .get(role)
            .cloned()
            .ok_or_else(|| ImageError::MissingPath(model_id.to_string()))
    };
    match entry.family.as_str() {
        "sd1" | "sdxl" => Ok(vec!["-m".to_string(), need("model")?]),
        "flux" => Ok(vec![
            "--diffusion-model".to_string(),
            need("diffusion")?,
            "--vae".to_string(),
            need("vae")?,
            "--clip_l".to_string(),
            need("clip_l")?,
            "--t5xxl".to_string(),
            need("t5xxl")?,
        ]),
        "zimage" | "qwen" => Ok(vec![
            "--diffusion-model".to_string(),
            need("diffusion")?,
            "--vae".to_string(),
            need("vae")?,
            "--llm".to_string(),
            need("llm")?,
        ]),
        other => Err(ImageError::UnknownFamily(other.to_string())),
    }
}

/// Parameter der CLI-Engines (ncnn, tela) — bewusst eigener Typ, damit die
/// Aufrufer nur die Felder setzen, die die jeweilige Engine versteht.
#[derive(Debug, Clone, Default)]
pub struct GenParams {
    pub prompt: String,
    pub width: f64,
    pub height: f64,
    pub steps: f64,
    pub seed: i64,
    pub cfg: f64,
    pub negative: String,
    pub frames: Option<f64>,
    pub audio: Option<String>,
    pub ram_budget: Option<f64>,
    pub vram_budget: Option<f64>,
    pub rough_mode: Option<String>,
    pub gpu_id: Option<f64>,
}

fn num(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// Argumente für `h3image-ncnn-vulkan`.
pub fn ncnn_args(
    model_id: &str,
    model_dir: &Path,
    params: &GenParams,
    output: &Path,
) -> Result<Vec<String>, ImageError> {
    if model(model_id).is_none() {
        return Err(ImageError::UnknownModel(model_id.to_string()));
    }
    let mut args = vec![
        "-m".to_string(),
        model_dir.to_string_lossy().to_string(),
        "-p".to_string(),
        params.prompt.clone(),
        "-o".to_string(),
        output.to_string_lossy().to_string(),
        "-s".to_string(),
        format!("{},{}", num(params.width), num(params.height)),
        "-l".to_string(),
        num(params.steps),
        "-r".to_string(),
        params.seed.to_string(),
        "-b".to_string(),
        "1".to_string(),
    ];
    if let Some(budget) = params.ram_budget {
        args.push("--ram-budget".to_string());
        args.push(num(budget));
    }
    if let Some(budget) = params.vram_budget {
        args.push("--vram-budget".to_string());
        args.push(num(budget));
    }
    if let Some(mode) = &params.rough_mode {
        args.push("--rough-mode".to_string());
        args.push(mode.clone());
    }
    if let Some(gpu) = params.gpu_id {
        args.push("-g".to_string());
        args.push(num(gpu));
    }
    Ok(args)
}

/// Argumente für `tela render`.
pub fn tela_args(
    model_id: &str,
    model_dir: &Path,
    params: &GenParams,
    output: &Path,
) -> Result<Vec<String>, ImageError> {
    if model(model_id).is_none() {
        return Err(ImageError::UnknownModel(model_id.to_string()));
    }
    let paths = component_paths(model_id, model_dir);
    let Some(checkpoint) = paths.get("diffusion") else {
        return Err(ImageError::MissingPath(model_id.to_string()));
    };
    let audio = match params.audio.as_deref() {
        Some("none") => "none",
        _ => "generate",
    };
    let mut args = vec![
        "render".to_string(),
        "--models".to_string(),
        model_dir.to_string_lossy().to_string(),
        "--checkpoint".to_string(),
        checkpoint.clone(),
        "--quant".to_string(),
        "dit=w4a8".to_string(),
        "--quant".to_string(),
        "vae-video-dec=int8".to_string(),
        "--lora".to_string(),
        "none".to_string(),
        "--prompt".to_string(),
        params.prompt.clone(),
        "--size".to_string(),
        format!("{}x{}", num(params.width), num(params.height)),
        "--frames".to_string(),
        num(params.frames.unwrap_or(73.0)),
        "--seed".to_string(),
        params.seed.to_string(),
        "--audio".to_string(),
        audio.to_string(),
        "--preview".to_string(),
        "off".to_string(),
        "-o".to_string(),
        output.to_string_lossy().to_string(),
    ];
    if !params.negative.is_empty() && params.cfg > 1.0 {
        args.push("--prompt-neg".to_string());
        args.push(params.negative.clone());
    }
    Ok(args)
}

// ──────────────────────── API-Payloads und Graphen ────────────────────────

/// Request-Body für einen AUTOMATIC1111-kompatiblen `/sdapi/v1/txt2img`.
pub fn sd_api_body(model_id: &str, params: &ImageParams, prompt: &str) -> Value {
    let prefix = model(model_id)
        .and_then(|entry| entry.prompt_prefix.clone())
        .unwrap_or_default();
    json!({
        "prompt": format!("{prefix}{}", prompt.trim()),
        "negative_prompt": params.negative,
        "steps": params.steps,
        "cfg_scale": params.cfg,
        "width": params.width,
        "height": params.height,
        "seed": params.seed,
        "batch_size": params.batch,
        "n_iter": 1,
        "sampler_name": params.sampler,
        "scheduler": params.scheduler,
    })
}

/// Abbildung der sd.cpp-Sampler auf ComfyUI-Namen.
pub fn comfy_sampler(name: &str) -> String {
    let mapped = match name {
        "euler" => Some("euler"),
        "euler_a" => Some("euler_ancestral"),
        "heun" => Some("heun"),
        "dpm2" => Some("dpm_2"),
        "dpm++2s_a" => Some("dpmpp_2s_ancestral"),
        "dpm++2m" => Some("dpmpp_2m"),
        "dpm++2mv2" => Some("dpmpp_2mv2"),
        "lcm" => Some("lcm"),
        "ddim_trailing" => Some("ddim"),
        "tcd" => Some("euler"),
        "res_multistep" => Some("dpmpp_2m"),
        "res_2s" => Some("dpmpp_2m"),
        "uni_pc" => Some("uni_pc"),
        _ => None,
    };
    match mapped {
        Some(value) => value.to_string(),
        None if name.is_empty() => "euler".to_string(),
        None => name.to_string(),
    }
}

/// ComfyUI kennt die sd.cpp-Scheduler nicht — diese fallen auf `normal` zurück.
pub fn comfy_scheduler(name: &str) -> String {
    if name.is_empty() || name == "discrete" || name == "gkd" || name == "ays" {
        return "normal".to_string();
    }
    name.to_string()
}

/// ComfyUI-Workflow-Graph (API-Format) für einen einfachen txt2img-Lauf.
pub fn comfy_graph(checkpoint: &str, params: &ImageParams, prompt: &str, seed_rev: i64) -> Value {
    json!({
        "1": { "class_type": "CheckpointLoaderSimple", "inputs": { "ckpt_name": checkpoint } },
        "2": { "class_type": "CLIPTextEncode", "inputs": { "text": prompt, "clip": ["1", 1] } },
        "3": { "class_type": "CLIPTextEncode", "inputs": { "text": params.negative, "clip": ["1", 3] } },
        "4": { "class_type": "EmptyLatentImage", "inputs": { "width": params.width, "height": params.height, "batch_size": params.batch } },
        "5": {
            "class_type": "KSampler",
            "inputs": {
                "seed": seed_rev,
                "steps": params.steps,
                "cfg": params.cfg,
                "sampler_name": comfy_sampler(&params.sampler),
                "scheduler": comfy_scheduler(&params.scheduler),
                "denoise": 1,
                "model": ["1", 0],
                "positive": ["2", 0],
                "negative": ["3", 0],
                "latent_image": ["4", 0],
            },
        },
        "6": { "class_type": "VAEDecode", "inputs": { "samples": ["5", 0], "vae": ["1", 2] } },
        "7": { "class_type": "SaveImage", "inputs": { "images": ["6", 0], "filename_prefix": "ModelHarbor" } },
    })
}

// ───────────────────────── Dateinamen der Galerie ─────────────────────────

/// Gültige Bilder-ID: `mh-JJJJMMTT-HHMMSS-xxxx`.
pub fn is_image_id(value: &str) -> bool {
    static ID_RE: OnceLock<Regex> = OnceLock::new();
    let re = ID_RE.get_or_init(|| {
        RegexBuilder::new(r"^mh-\d{8}-\d{6}-[a-z0-9]{4,8}$")
            .case_insensitive(true)
            .build()
            .expect("ID-Muster ist gültig")
    });
    re.is_match(value)
}

fn pad2(value: u32) -> String {
    format!("{value:02}")
}

/// Zerlegt einen UNIX-Zeitstempel in lokale Datums-/Zeitanteile.
fn local_parts(seconds: i64) -> (i32, u32, u32, u32, u32, u32) {
    #[cfg(unix)]
    {
        // SAFETY: `localtime_r` schreibt nur in den übergebenen Puffer und
        // arbeitet mit einer Kopie des Zeitstempels.
        unsafe {
            let stamp: libc::time_t = seconds as libc::time_t;
            let mut tm: libc::tm = std::mem::zeroed();
            if !libc::localtime_r(&stamp, &mut tm).is_null() {
                return (
                    tm.tm_year + 1900,
                    (tm.tm_mon + 1) as u32,
                    tm.tm_mday as u32,
                    tm.tm_hour as u32,
                    tm.tm_min as u32,
                    tm.tm_sec as u32,
                );
            }
        }
    }
    // Rückfall (Windows/fmt-Fehler): UTC über Zivildatum-Umrechnung.
    let days = seconds.div_euclid(86_400);
    let rem = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    (
        year,
        month,
        day,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

/// Wandelt Tage seit 1970-01-01 in (Jahr, Monat, Tag) — Howard Hinnant.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if m <= 2 { y + 1 } else { y } as i32;
    (year, m, d)
}

/// Zeitstempel-Anteil einer Bilder-ID: `JJJJMMTT-HHMMSS` (Ortszeit).
pub fn file_stamp_at(timestamp: SystemTime) -> String {
    let seconds = timestamp
        .duration_since(UNIX_EPOCH)
        .map(|delta| delta.as_secs() as i64)
        .unwrap_or(0);
    file_stamp_seconds(seconds)
}

/// Wie [`file_stamp_at`], aber für einen UNIX-Zeitstempel.
pub fn file_stamp_seconds(seconds: i64) -> String {
    let (year, month, day, hour, minute, second) = local_parts(seconds);
    format!(
        "{year}{}{}-{}{}{}",
        pad2(month),
        pad2(day),
        pad2(hour),
        pad2(minute),
        pad2(second)
    )
}

/// Zeitstempel jetzt (Ortszeit).
pub fn file_stamp() -> String {
    file_stamp_at(SystemTime::now())
}

const ID_ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// Neue Bilder-ID (`mh-JJJJMMTT-HHMMSS-xxxxxx`).
pub fn image_id() -> String {
    let mut bytes = [0u8; 6];
    if getrandom::getrandom(&mut bytes).is_err() {
        // Ohne Zufall lieber eine gültige, aber zeitbasierte ID als keine.
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|delta| delta.subsec_nanos())
            .unwrap_or(0);
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = (nanos >> (index * 5)) as u8;
        }
    }
    let tail: String = bytes
        .iter()
        .map(|byte| ID_ALPHABET[(*byte as usize) % ID_ALPHABET.len()] as char)
        .collect();
    format!("mh-{}-{}", file_stamp(), tail)
}

/// Größenangabe für die Oberfläche (`6.7 GB`, `12 GB`); leer bei Unfug.
pub fn format_gb(value: Option<f64>) -> String {
    let Some(number) = value else {
        return String::new();
    };
    if !number.is_finite() {
        return String::new();
    }
    if number < 10.0 {
        format!("{number:.1} GB")
    } else {
        format!("{} GB", number.round())
    }
}

impl ModelInfo {
    /// Unterstützte Sampler der eigenen Engine (für die Prüfung der Rohwerte).
    fn supports_samplers(&self) -> Vec<String> {
        engine(&self.engine)
            .map(|parent| parent.samplers.clone())
            .unwrap_or_default()
    }

    /// Unterstützte Scheduler der eigenen Engine.
    fn supports_schedulers(&self) -> Vec<String> {
        engine(&self.engine)
            .map(|parent| parent.schedulers.clone())
            .unwrap_or_default()
    }

    /// Ob die Engine die Schrittweite selbst festlegt (`stepFixed`).
    fn engine_step_fixed(&self) -> bool {
        engine(&self.engine).is_some_and(|parent| parent.step_fixed)
    }
}

trait EngineSupports {
    fn engine_supports(&self) -> Supports;
}

impl EngineSupports for ModelInfo {
    fn engine_supports(&self) -> Supports {
        engine(&self.engine)
            .map(|parent| parent.supports.clone())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu12() -> HwInfo {
        HwInfo {
            gpus: vec![GpuInfo {
                name: Some("RTX 4070".to_string()),
                vendor: Some("NVIDIA".to_string()),
                vram_gb: Some(12.0),
            }],
            total_mem_gb: Some(32.0),
            platform: None,
            arch: None,
        }
    }

    fn gpu24() -> HwInfo {
        HwInfo {
            gpus: vec![GpuInfo {
                name: Some("RTX 4090".to_string()),
                vendor: Some("NVIDIA".to_string()),
                vram_gb: Some(24.0),
            }],
            total_mem_gb: Some(64.0),
            platform: None,
            arch: None,
        }
    }

    fn no_gpu() -> HwInfo {
        HwInfo {
            gpus: Vec::new(),
            total_mem_gb: Some(8.0),
            platform: None,
            arch: None,
        }
    }

    fn raw(entries: &[(&str, Value)]) -> RawParams {
        let mut map = RawParams::new();
        for (key, value) in entries {
            map.insert((*key).to_string(), value.clone());
        }
        map
    }

    #[test]
    fn katalog_enthaelt_die_erwarteten_modelle_und_engines() {
        let ids: Vec<&str> = models().iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "z-image-turbo",
                "qwen-image-2.1",
                "flux1-schnell",
                "sdxl-turbo",
                "sd-1.5",
                "minimax-h3-ncnn",
                "tela-fl2va",
                "pony-v6-xl",
                "z-image-nsfw",
                "qwen-image-uncensored",
            ]
        );
        let engine_list: Vec<&str> = engines().iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(engine_list, vec!["sd-cpp", "ncnn-h3", "tela", "comfyui"]);
        assert_eq!(engine_ids().len(), 4);
        for entry in models() {
            assert!(
                engine(&entry.engine).is_some(),
                "Engine fehlt: {}",
                entry.engine
            );
            assert!(
                !entry.components.is_empty(),
                "Komponenten fehlen: {}",
                entry.id
            );
            assert!(entry.size_gb.unwrap_or(0.0) > 0.0);
            assert!(
                entry.content == CONTENT_STANDARD || entry.content == CONTENT_UNCENSORED,
                "unbekannte Einstufung: {}",
                entry.content
            );
        }
    }

    /// Vollständigkeit des aus `electron/image-data.js` erzeugten Katalogs:
    /// Inhalts-Konstanten, Engine-Reihenfolge und die Felder, die nur einzelne
    /// Engines tragen (Default-URL, feste Schrittweite, Rastervielfache).
    #[test]
    fn engine_daten_entsprechen_dem_js_katalog() {
        // CONTENT = { STANDARD: 'standard', UNCENSORED: 'uncensored' }
        assert_eq!(
            content().get("STANDARD").map(String::as_str),
            Some("standard")
        );
        assert_eq!(
            content().get("UNCENSORED").map(String::as_str),
            Some("uncensored")
        );
        assert_eq!(content().len(), 2);

        // ENGINE_IDS = ENGINES.map(entry => entry.id)
        let ids: Vec<&str> = engine_ids().iter().map(String::as_str).collect();
        let aus_engines: Vec<&str> = engines().iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(ids, aus_engines);

        let sd_cpp = engine("sd-cpp").expect("sd-cpp fehlt");
        assert_eq!(sd_cpp.name, "stable-diffusion.cpp");
        assert_eq!(sd_cpp.kind, "server");
        assert_eq!(sd_cpp.approx_mb, Some(45.0));
        assert_eq!(sd_cpp.binary_names, vec!["sd-server"]);
        assert_eq!(
            sd_cpp.samplers,
            vec![
                "euler",
                "euler_a",
                "heun",
                "dpm2",
                "dpm++2s_a",
                "dpm++2m",
                "dpm++2mv2",
                "ipndm",
                "ipndm_v",
                "lcm",
                "ddim_trailing",
                "tcd",
                "res_multistep",
                "res_2s"
            ]
        );
        assert_eq!(
            sd_cpp.schedulers,
            vec![
                "discrete",
                "karras",
                "exponential",
                "ays",
                "gkd",
                "sgm_uniform",
                "simple",
                "ddim_uniform"
            ]
        );
        assert!(sd_cpp.supports.sampler && sd_cpp.supports.scheduler);
        assert!(!sd_cpp.supports.img2img && !sd_cpp.supports.loras);
        // Nur Remote-Engines tragen eine Default-URL.
        assert_eq!(sd_cpp.default_url, None);
        assert_eq!(sd_cpp.step_default, None);

        let ncnn = engine("ncnn-h3").expect("ncnn-h3 fehlt");
        assert_eq!(ncnn.kind, "cli");
        assert_eq!(ncnn.binary_names, vec!["h3image-ncnn-vulkan", "h3img"]);
        assert_eq!(ncnn.samplers, vec!["pdd"]);
        assert_eq!(ncnn.schedulers, vec!["default"]);
        assert_eq!(ncnn.step_default, Some(6.0));
        assert!(ncnn.step_fixed);
        assert_eq!(ncnn.size_multiple, Some(32.0));
        assert_eq!(ncnn.rough_modes, vec!["0", "1", "2", "3"]);
        assert!(!ncnn.supports.negative && !ncnn.supports.cfg);

        let tela = engine("tela").expect("tela fehlt");
        assert!(tela.samplers.is_empty() && tela.schedulers.is_empty());
        assert_eq!(tela.step_default, Some(25.0));
        assert!(!tela.step_fixed);
        assert_eq!(tela.size_multiple, Some(64.0));
        assert!(!tela.supports.batch && !tela.supports.n);

        let comfy = engine("comfyui").expect("comfyui fehlt");
        assert_eq!(comfy.kind, "remote");
        assert_eq!(comfy.release_api, None);
        assert_eq!(comfy.approx_mb, Some(0.0));
        assert!(comfy.binary_names.is_empty());
        assert_eq!(comfy.default_url.as_deref(), Some("http://127.0.0.1:8188"));
        assert!(comfy.supports.sampler && comfy.supports.scheduler);
        assert!(!comfy.supports.n && !comfy.supports.img2img);
        assert_eq!(comfy.samplers.len(), 9);
        assert_eq!(comfy.schedulers.len(), 6);
    }

    #[test]
    fn fit_stuft_12_gb_gpu_modelle_als_gpu_faehig_ein() {
        let fit = evaluate_model_fit("z-image-turbo", Some(&gpu12()), Some(200.0));
        assert_eq!(fit.verdict, Verdict::Gpu);
        assert!(fit.can_run);
        assert_eq!(fit.vars.gpu.as_deref(), Some("RTX 4070"));
        assert_eq!(fit.label_key, "img.fit.gpu");
        assert_eq!(fit.detail_key, "img.fit.gpuDetail");
        let flux = evaluate_model_fit("flux1-schnell", Some(&gpu12()), Some(200.0));
        assert_eq!(flux.verdict, Verdict::Hybrid);
    }

    #[test]
    fn minimax_h3_fl2va_laeuft_auf_12_gb_vram_und_32_gb_ram() {
        let fit = evaluate_model_fit("tela-fl2va", Some(&gpu12()), Some(200.0));
        assert_eq!(fit.verdict, Verdict::Hybrid);
        assert!(fit.can_run);
        assert!(fit.offload);
        assert_eq!(fit.vars.need_ram, Some(32.0));
        assert_eq!(fit.vars.need_vram, Some(12.0));
    }

    #[test]
    fn fl2va_braucht_mindestens_32_gb_system_ram() {
        let hw = HwInfo {
            gpus: vec![GpuInfo {
                name: Some("RTX 4070".to_string()),
                vendor: Some("NVIDIA".to_string()),
                vram_gb: Some(12.0),
            }],
            total_mem_gb: Some(24.0),
            platform: None,
            arch: None,
        };
        let fit = evaluate_model_fit("tela-fl2va", Some(&hw), Some(200.0));
        assert_eq!(fit.verdict, Verdict::TooBig);
        assert!(!fit.can_run);
    }

    #[test]
    fn ohne_gpu_und_wenig_ram_ist_nichts_lauffaehig() {
        for id in ["z-image-turbo", "sd-1.5", "flux1-schnell"] {
            let fit = evaluate_model_fit(id, Some(&no_gpu()), Some(200.0));
            assert!(!fit.can_run, "{id}");
            assert_eq!(fit.verdict, Verdict::TooBig, "{id}");
        }
    }

    #[test]
    fn zu_wenig_speicherplatz_sperrt_den_download() {
        let fit = evaluate_model_fit("z-image-turbo", Some(&gpu12()), Some(1.0));
        assert!(!fit.disk_ok);
        assert!(!fit.can_run);
        assert_eq!(fit.verdict, Verdict::Gpu);
    }

    #[test]
    fn unbekanntes_modell_wird_abgelehnt_nicht_geraten() {
        let fit = evaluate_model_fit("gibt-es-nicht", Some(&gpu12()), Some(200.0));
        assert!(!fit.can_run);
        assert_eq!(fit.verdict, Verdict::TooBig);
        assert_eq!(fit.vars.need_disk, Some(0.0));
        assert_eq!(fit.detail_key, "img.fit.unknownDetail");
    }

    #[test]
    fn empfehlungen_enthalten_uncensored_nur_nach_18() {
        let safe = recommend_models(
            Some(&gpu12()),
            RecommendOptions {
                include_uncensored: false,
                free_disk_gb: Some(500.0),
            },
        );
        assert!(!safe.iter().any(|item| item.content == CONTENT_UNCENSORED));
        let adult = recommend_models(
            Some(&gpu12()),
            RecommendOptions {
                include_uncensored: true,
                free_disk_gb: Some(500.0),
            },
        );
        assert!(adult.iter().any(|item| item.content == CONTENT_UNCENSORED));
        // Sortierung: absteigender Score.
        for pair in adult.windows(2) {
            assert!(pair[0].score >= pair[1].score);
        }
    }

    #[test]
    fn workflows_liefern_gueltige_schritte_und_folgen_dem_modell() {
        for entry in models() {
            let flows = workflows_for(&entry.id);
            assert!(!flows.is_empty(), "{}", entry.id);
            for flow in &flows {
                assert!(
                    flow.steps >= entry.steps.min && flow.steps <= entry.steps.max,
                    "{}/{}",
                    entry.id,
                    flow.id
                );
                assert!(flow.width >= 256.0 && flow.height >= 256.0);
            }
            let hw = if entry.engine == "tela" {
                gpu24()
            } else {
                gpu12()
            };
            let recommended = recommended_workflow(&entry.id, Some(&hw));
            assert!(flows
                .iter()
                .any(|flow| Some(&flow.id) == recommended.as_ref()));
        }
    }

    #[test]
    fn parameter_werden_begrenzt_und_auf_64er_raster_gerundet() {
        let params = normalize_params(
            "z-image-turbo",
            &raw(&[
                ("steps", json!(999)),
                ("cfg", json!(99)),
                ("width", json!(1000)),
                ("height", json!(300)),
                ("seed", json!(-5)),
                ("batch", json!(9)),
            ]),
        )
        .unwrap();
        assert_eq!(params.steps, 20.0);
        assert_eq!(params.cfg, 3.0);
        assert_eq!(params.width, 1024.0);
        assert_eq!(params.height, 320.0);
        assert_eq!(params.seed, -1);
        assert_eq!(params.batch, 4.0);
        let fixed = normalize_params("minimax-h3-ncnn", &raw(&[("steps", json!(50))])).unwrap();
        assert_eq!(fixed.steps, model("minimax-h3-ncnn").unwrap().steps.def);
        assert!(normalize_params("gibt-es-nicht", &RawParams::new()).is_err());
    }

    #[test]
    fn jede_engine_mit_asset_hat_ein_muster_fuer_linux_und_win32() {
        for entry in engines() {
            if entry.asset.is_empty() {
                continue;
            }
            assert!(
                asset_pattern(&entry.id, Some("linux"), Some("x64")).is_some(),
                "{}",
                entry.id
            );
            assert!(
                asset_pattern(&entry.id, Some("win32"), Some("x64")).is_some(),
                "{}",
                entry.id
            );
        }
        assert!(asset_pattern("comfyui", Some("linux"), Some("x64")).is_none());
    }

    #[test]
    fn tela_frames_und_audio_nur_fuer_video_modelle() {
        let tela = normalize_params(
            "tela-fl2va",
            &raw(&[
                ("frames", json!(41)),
                ("audio", json!("none")),
                ("width", json!(1200)),
                ("height", json!(704)),
                ("cfg", json!(2)),
            ]),
        )
        .unwrap();
        assert_eq!(tela.frames, Some(41.0));
        assert_eq!(tela.audio.as_deref(), Some("none"));
        assert_eq!(tela.batch, 1.0);
        assert_eq!(tela.width % 64.0, 0.0);

        let defaults = normalize_params("tela-fl2va", &RawParams::new()).unwrap();
        assert_eq!(defaults.frames, Some(73.0));
        assert_eq!(defaults.audio.as_deref(), Some("generate"));

        let clamped = normalize_params("tela-fl2va", &raw(&[("frames", json!(9999))])).unwrap();
        assert_eq!(clamped.frames, Some(362.0));

        let other = normalize_params(
            "z-image-turbo",
            &raw(&[("frames", json!(41)), ("audio", json!("none"))]),
        )
        .unwrap();
        assert_eq!(other.frames, None);
        assert_eq!(other.audio, None);

        let params = GenParams {
            prompt: String::new(),
            width: defaults.width,
            height: defaults.height,
            steps: defaults.steps,
            seed: defaults.seed,
            cfg: defaults.cfg,
            negative: defaults.negative.clone(),
            frames: defaults.frames,
            audio: defaults.audio.clone(),
            ..GenParams::default()
        };
        let args = tela_args(
            "tela-fl2va",
            Path::new("/models"),
            &params,
            Path::new("/tmp/out.mp4"),
        )
        .unwrap();
        let frames_at = args.iter().position(|arg| arg == "--frames").unwrap();
        assert_eq!(args[frames_at + 1], "73");
        let audio_at = args.iter().position(|arg| arg == "--audio").unwrap();
        assert_eq!(args[audio_at + 1], "generate");
    }

    #[test]
    fn bild_ids_werden_geprueft() {
        assert!(is_image_id("mh-20260101-120000-abc123"));
        assert!(is_image_id(&image_id()));
        assert!(!is_image_id("mh-20260101-120000"));
        assert!(!is_image_id("../geheim"));
    }

    #[test]
    fn zeitstempel_hat_das_erwartete_format() {
        let stamp = file_stamp_seconds(0);
        assert_eq!(stamp.len(), 15);
        assert_eq!(&stamp[8..9], "-");
        assert_eq!(format_gb(Some(6.7)), "6.7 GB");
        assert_eq!(format_gb(Some(12.4)), "12 GB");
        assert_eq!(format_gb(None), "");
    }
}
