//! `catalog` — HuggingFace-Katalog, Quant-Heuristik und Hardware-Fit.
//!
//! Port von `electron/models.js` (Ausschnitt „Hilfsfunktionen“,
//! „ONNX / OGA“ und die Quant-/Fit-Logik), aber **ohne Netzzugriff**:
//! alle Funktionen hier sind rein und werden mit den HF-`siblings` gefüttert,
//! die Phase P3 (`download`) abruft.
//!
//! Vertrauensannahme (aus dem JS-Original übernommen): Repo-Dateinamen kommen
//! von einer fremden API. Sie sind hier nur Anzeige- und Auswahl-Metadaten;
//! wer daraus Pfade baut, muss weiterhin durch [`crate::paths`] prüfen, dass
//! das Ziel im vorgesehenen Modellordner bleibt. `repoPath` kann `/` und
//! `..` enthalten und ist genau deshalb kein Dateisystempfad.
//!
//! Kernregel: Begründungen und Labels sind i18n-Schlüssel, keine Anzeigetexte.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::kv::kv_factor;

/// Basis-URL der HuggingFace-API (P3 nutzt sie; hier nur als Konstante, damit
/// sie nicht an mehreren Stellen getippt wird).
pub const HF: &str = "https://huggingface.co";

const GIB: f64 = 1_073_741_824.0;

/// Quantisierung: Bits pro Gewicht (grob, inkl. Overhead).
///
/// Reihenfolge ist bindend: [`quant_from_name`] fällt der Reihe nach über diese
/// Liste (längste Namen zuerst, Gleichstand in Tabellenreihenfolge).
const QUANT_BITS_TABLE: &[(&str, f64)] = &[
    ("F32", 32.0),
    ("F16", 16.0),
    ("BF16", 16.0),
    ("Q8_0", 8.5),
    ("Q8_K", 8.4),
    ("Q6_K", 6.6),
    ("Q6_K_L", 6.7),
    ("Q5_K_M", 5.7),
    ("Q5_K_S", 5.5),
    ("Q5_K_L", 5.8),
    ("Q5_0", 5.5),
    ("Q5_1", 5.6),
    ("Q4_K_M", 4.8),
    ("Q4_K_S", 4.6),
    ("Q4_K_L", 4.9),
    ("Q4_0", 4.5),
    ("Q4_1", 4.7),
    ("IQ4_XS", 4.3),
    ("IQ4_NL", 4.5),
    ("Q3_K_M", 3.9),
    ("Q3_K_S", 3.5),
    ("Q3_K_L", 4.1),
    ("IQ3_M", 3.7),
    ("IQ3_XS", 3.3),
    ("Q2_K", 3.0),
    ("IQ2_M", 2.7),
    ("IQ2_XS", 2.4),
    ("IQ1_S", 1.6),
];

/// Bits pro Gewicht für einen exakt gelisteten Quantnamen.
#[must_use]
fn table_bits(quant: &str) -> Option<f64> {
    QUANT_BITS_TABLE
        .iter()
        .find(|(name, _)| *name == quant)
        .map(|(_, bits)| *bits)
}

/* --------------------------- Hilfsfunktionen --------------------------- */

/// Letzter Pfadteil eines Repo-Dateinamens (`path.basename`).
fn basename(file: &str) -> &str {
    file.rsplit('/').next().unwrap_or(file)
}

/// Quantname aus einem Dateinamen lesen (`m-Q4_K_M.gguf` → `Q4_K_M`).
///
/// Erkennt auch Unsloth-UD-Quants (`UD-Q4_K_XL`), IQ-Varianten und MXFP4.
/// Namen, die nicht in [`QUANT_BITS_TABLE`] stehen, bleiben erhalten
/// (`IQ2_XXS`, `Q4_K_XL`), statt auf einen Default zu fallen.
#[must_use]
pub fn quant_from_name(file: &str) -> Option<String> {
    let base = basename(file).to_lowercase();
    let re =
        Regex::new(r"(?:^|[-_.])((?:ud-)?(?:i?q\d+(?:_[a-z0-9]+)*)|f16|bf16|f32|mxfp4)(?:[-_.]|$)")
            .expect("statisches Quant-Muster ist gültig");
    if let Some(caps) = re.captures(&base) {
        let found = caps[1].to_uppercase();
        let q = found.strip_prefix("UD-").unwrap_or(&found).to_string();
        // Bekannt oder einer der Sondernamen: Name zurückgeben. Unbekannte
        // IQ-/K-Varianten ebenfalls — der Name ist die Information.
        return Some(q);
    }
    let mut candidates: Vec<&(&str, f64)> = QUANT_BITS_TABLE.iter().collect();
    candidates.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    for (quant, _) in candidates {
        let norm = quant.to_lowercase();
        if base.contains(&format!("-{norm}."))
            || base.contains(&format!("_{norm}."))
            || base.contains(&format!("-{norm}-"))
            || base.contains(&format!(".{norm}."))
        {
            return Some((*quant).to_string());
        }
    }
    let word = |pattern: &str| Regex::new(pattern).expect("statisch").is_match(&base);
    if word(r"\bf16\b") {
        return Some("F16".to_string());
    }
    if word(r"\bbf16\b") {
        return Some("BF16".to_string());
    }
    if word(r"\bf32\b") {
        return Some("F32".to_string());
    }
    None
}

/// Bits pro Gewicht, auch für nicht exakt gelistete Quantnamen.
#[must_use]
pub fn quant_bits(quant: Option<&str>) -> f64 {
    let Some(q) = quant else { return 4.8 };
    let key = q.to_uppercase().replace("UD-", "");
    if let Some(bits) = table_bits(&key) {
        return bits;
    }
    if key.contains("MXFP4") {
        return 4.3;
    }
    if key.contains("F32") {
        return 32.0;
    }
    if key.contains("BF16") || key.contains("F16") {
        return 16.0;
    }
    if let Some(caps) = Regex::new(r"Q(\d)").expect("statisch").captures(&key) {
        let digit = caps[1].parse::<u8>().unwrap_or(4);
        return match digit {
            1 => 1.8,
            2 => 3.0,
            3 => 3.9,
            4 => 4.6,
            5 => 5.6,
            6 => 6.6,
            8 => 8.5,
            _ => 4.6,
        };
    }
    4.8
}

/// Teil eines gesplitteten GGUF-Modells (`…-00002-of-00003.gguf`)?
#[must_use]
pub fn is_split_part(file: &str) -> bool {
    Regex::new(r"(?i)-\d{5}-of-\d{5}\.gguf$")
        .expect("statisch")
        .is_match(file)
}

/// Gruppierungsschlüssel eines Splits: Dateiname ohne `-NNNNN-of-NNNNN`.
#[must_use]
pub fn split_key(file: &str) -> String {
    Regex::new(r"(?i)-\d{5}-of-\d{5}(\.gguf)$")
        .expect("statisch")
        .replace(file, "$1")
        .into_owned()
}

/// Begleitdatei (mmproj, Doku, Quantisierungs-Matrix) — kein Modellgewicht.
#[must_use]
pub fn is_auxiliary(file: &str) -> bool {
    let b = basename(file).to_lowercase();
    b.starts_with("mmproj") || b.ends_with(".md") || b.contains("imatrix") || b.contains("readme")
}

/// Echte Modelldatei (GGUF, kein mmproj/imatrix/README)?
#[must_use]
pub fn is_model_gguf(file: &str) -> bool {
    Regex::new(r"(?i)\.gguf$").expect("statisch").is_match(file) && !is_auxiliary(file)
}

/// mmproj-Projektor (Vision-Anteil) eines GGUF-Modells.
#[must_use]
pub fn is_vision_projector(file: &str) -> bool {
    let b = basename(file).to_lowercase();
    b.starts_with("mmproj") && b.ends_with(".gguf")
}

/// Vision-Projektor (mmproj) in einer Dateiliste — `None`, wenn keiner liegt.
#[must_use]
pub fn find_vision_projector(files: &[String]) -> Option<&String> {
    files.iter().find(|f| is_vision_projector(f))
}

/* --------------------------- HF-siblings --------------------------- */

/// Ein Eintrag aus `siblings` der HF-API (`?blobs=true`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct HfSibling {
    #[serde(default)]
    pub rfilename: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub lfs: Option<HfLfs>,
    #[serde(default, rename = "blobId")]
    pub blob_id: Option<String>,
}

/// LFS-Metadaten eines siblings.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct HfLfs {
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
}

/// Größe eines siblings: `size` hat Vorrang, sonst `lfs.size`.
#[must_use]
fn bytes_from_size_entry(s: &HfSibling) -> u64 {
    if let Some(size) = s.size {
        return size;
    }
    s.lfs.as_ref().and_then(|l| l.size).unwrap_or(0)
}

/// Erwartete Inhalts-Hashes eines siblings.
///
/// LFS-Dateien (GGUF, ONNX-Gewichte) liefern `lfs.sha256`, kleine
/// Nicht-LFS-Dateien (config/tokenizer) den Git-Blob-SHA1. Fehlen beide, muss
/// der Download die Datei ablehnen (fail closed) statt nur der Größe zu trauen.
#[must_use]
pub fn digests_from_entry(s: &HfSibling) -> (Option<String>, Option<String>) {
    (
        s.lfs.as_ref().and_then(|l| l.sha256.clone()),
        s.blob_id.clone(),
    )
}

/// Ein GGUF-Eintrag eines Repos.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelFile {
    pub name: String,
    pub size: u64,
    pub quant: Option<String>,
    pub auxiliary: bool,
    pub split: bool,
    pub sha256: Option<String>,
    pub blob_id: Option<String>,
}

/// Eine downloadbare Einheit: Einzeldatei oder zusammengefasste Split-Gruppe.
#[derive(Debug, Clone, PartialEq)]
pub struct FileGroup {
    /// Basisname ohne Split-Suffix — zugleich Zielname im Modellordner.
    pub name: String,
    pub size: u64,
    pub quant: Option<String>,
    pub parts: Vec<String>,
    pub auxiliary: bool,
    pub split: bool,
    /// Vorformatierte Größe (`4.68 GB`) oder `None` bei 0 Byte.
    pub size_label: Option<String>,
}

/// Ergebnis der Datei-Aufbereitung für ein Repo.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelFiles {
    /// Downloadbare Gruppen, größter Quant zuerst.
    pub files: Vec<FileGroup>,
    /// Alle GGUF-Einträge inkl. Begleitdateien (ungegruppiert).
    pub all_files: Vec<ModelFile>,
}

/// Baut aus den HF-siblings die GGUF-Dateien und Split-Gruppen.
///
/// Rein funktional (kein Netz), damit testbar. Gruppen ohne Gewicht
/// (`auxiliary`) tauchen nur in [`ModelFiles::all_files`] auf.
#[must_use]
pub fn model_files(siblings: &[HfSibling]) -> ModelFiles {
    let mut all_files = Vec::new();
    for s in siblings {
        let name = s.rfilename.clone();
        if name.is_empty() || !name.to_lowercase().ends_with(".gguf") {
            continue;
        }
        let (sha256, blob_id) = digests_from_entry(s);
        all_files.push(ModelFile {
            quant: quant_from_name(&name),
            size: bytes_from_size_entry(s),
            auxiliary: is_auxiliary(&name),
            split: is_split_part(&name),
            sha256,
            blob_id,
            name,
        });
    }

    // Splits gruppieren; Reihenfolge des ersten Auftretens bleibt erhalten.
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, FileGroup> = HashMap::new();
    for f in &all_files {
        if f.auxiliary {
            continue;
        }
        let key = split_key(&f.name);
        if !groups.contains_key(&key) {
            order.push(key.clone());
            groups.insert(
                key.clone(),
                FileGroup {
                    name: key.clone(),
                    size: 0,
                    quant: f.quant.clone(),
                    parts: Vec::new(),
                    auxiliary: false,
                    split: false,
                    size_label: None,
                },
            );
        }
        let g = groups.get_mut(&key).expect("gerade eingefügt");
        g.parts.push(f.name.clone());
        g.size += f.size;
        if f.split {
            g.split = true;
        }
    }

    let mut files: Vec<FileGroup> = order
        .into_iter()
        .map(|key| {
            let mut g = groups.remove(&key).expect("Schlüssel stammt aus order");
            g.parts.sort();
            g.size_label = if g.size > 0 {
                Some(format!("{:.2} GB", g.size as f64 / GIB))
            } else {
                None
            };
            g
        })
        .collect();
    // bester/größter Quant zuerst — stabil, also Gleichstand in Repo-Reihenfolge
    files.sort_by_key(|f| std::cmp::Reverse(f.size));

    ModelFiles { files, all_files }
}

/* --------------------------- Quant-Auswahl --------------------------- */

/// Wählt den besten Quant für ein Budget (VRAM oder RAM-Anteil).
///
/// Zwei Schwellen: bis 88 % des Budgets gilt als „passt“, bis 65 % als
/// „passt mit Luft“. Sehr große Quants (Q8/F16) kommen nur bei viel Luft in
/// Frage — sonst leidet die Geschwindigkeit stärker als die Qualität gewinnt.
/// Ist kein Quant unter der Luftgrenze, greift die Passt-Grenze, sonst die
/// volle Liste. `prefer` gewinnt, solange er im so gewählten Pool liegt.
#[must_use]
pub fn pick_best_quant<'a>(
    files: &'a [FileGroup],
    budget_gb: f64,
    prefer: Option<&str>,
) -> Option<&'a FileGroup> {
    let usable: Vec<&FileGroup> = files.iter().filter(|f| !f.auxiliary).collect();
    if usable.is_empty() {
        return None;
    }
    let budget = budget_gb;
    let quality_cap = budget * 0.65;
    let fits_cap = budget * 0.88;
    let size_gb = |f: &FileGroup| f.size as f64 / GIB;

    let roomy: Vec<&FileGroup> = usable
        .iter()
        .copied()
        .filter(|f| size_gb(f) <= quality_cap)
        .collect();
    let fits: Vec<&FileGroup> = usable
        .iter()
        .copied()
        .filter(|f| size_gb(f) <= fits_cap)
        .collect();
    let pool: Vec<&FileGroup> = if !roomy.is_empty() {
        roomy
    } else if !fits.is_empty() {
        fits
    } else {
        usable.clone()
    };

    if let Some(prefer) = prefer {
        let want = prefer.to_lowercase();
        if let Some(exact) = pool
            .iter()
            .find(|f| f.quant.as_deref().unwrap_or("").to_lowercase() == want)
        {
            return Some(exact);
        }
    }

    // größter Quant aus dem Pool — F32/F16/BF16 nur, wenn sonst nichts passt
    let sensible: Vec<&FileGroup> = pool
        .iter()
        .copied()
        .filter(|f| !matches!(f.quant.as_deref(), Some("F32" | "F16" | "BF16")))
        .collect();
    let candidates = if sensible.is_empty() { pool } else { sensible };
    candidates.into_iter().max_by_key(|f| f.size)
}

/* --------------------------- Speicherbedarf --------------------------- */

/// Parameterzahl in Milliarden, geschätzt aus Dateigröße und Quant-Bits.
#[must_use]
pub fn estimate_params_billions(file_name: &str, size_bytes: u64) -> f64 {
    let quant = quant_from_name(file_name).unwrap_or_else(|| "Q4_K_M".to_string());
    let bits = quant_bits(Some(&quant));
    let bytes_per_param = bits / 8.0;
    let size_gb = size_bytes as f64 / GIB;
    (size_gb / bytes_per_param).max(0.1)
}

/// KV-Cache-Bedarf in GB bei f16 — Basis der Quantisierungsrechnung.
#[must_use]
pub fn kv_cache_gb(size_bytes: u64, file_name: &str, ctx: Option<u32>) -> f64 {
    let params_b = estimate_params_billions(file_name, size_bytes);
    let context = ctx.filter(|c| *c > 0).unwrap_or(8192);
    params_b * 0.045 * (f64::from(context) / 4096.0)
}

/// Eine erkannte GPU als Fit-Eingabe (nur Name und VRAM sind relevant).
#[derive(Debug, Clone, PartialEq)]
pub struct FitGpu {
    pub name: String,
    pub vram_gb: f64,
}

/// Hardware-Sicht für den Fit-Check.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FitHardware {
    pub gpus: Vec<FitGpu>,
    pub total_mem_gb: Option<f64>,
}

impl FitHardware {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn gpu(mut self, name: impl Into<String>, vram_gb: f64) -> Self {
        self.gpus.push(FitGpu {
            name: name.into(),
            vram_gb,
        });
        self
    }

    #[must_use]
    pub fn total_mem_gb(mut self, gb: f64) -> Self {
        self.total_mem_gb = Some(gb);
        self
    }
}

/// Verdikt, ob ein Modell auf die vorhandene Hardware passt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Vollständig in den VRAM.
    Gpu,
    /// Teil-Offload: GPU so weit wie möglich, Rest CPU.
    Hybrid,
    /// Nur im RAM (kein brauchbarer VRAM-Anteil).
    Ram,
    /// Passt nirgends.
    TooBig,
}

impl Verdict {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gpu => "gpu",
            Self::Hybrid => "hybrid",
            Self::Ram => "ram",
            Self::TooBig => "too-big",
        }
    }

    /// i18n-Schlüssel des Kurzlabels.
    #[must_use]
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Gpu => "fit.gpu.label",
            Self::Hybrid => "fit.hybrid.label",
            Self::Ram => "fit.ram.label",
            Self::TooBig => "fit.tooBig.label",
        }
    }

    /// i18n-Schlüssel der Begründung (Parameter: siehe [`Fit::detail`]).
    #[must_use]
    pub fn detail_key(self) -> &'static str {
        match self {
            Self::Gpu => "fit.gpu.detail",
            Self::Hybrid => "fit.hybrid.detail",
            Self::Ram => "fit.ram.detail",
            Self::TooBig => "fit.tooBig.detail",
        }
    }
}

/// Fit-Ergebnis mit i18n-Schlüsseln statt Anzeigetexten.
#[derive(Debug, Clone, PartialEq)]
pub struct Fit {
    pub verdict: Verdict,
    /// Speicherbedarf in GB, auf eine Dezimale gerundet.
    pub need_gb: f64,
    /// `999` = voller Offload, `0` = CPU.
    pub gpu_layers: u32,
    /// VRAM der stärksten GPU, `None` ohne GPU.
    pub vram_gb: Option<f64>,
    pub ram_gb: f64,
    /// Platzhalterwerte für [`Verdict::detail_key`]: `need`, `vram`, `gpu`,
    /// `available`. Nicht gesetzte Werte fehlen im Kontext.
    pub detail: BTreeMapDetail,
}

/// Parameter der i18n-Begründung (`fit.*.detail`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BTreeMapDetail {
    /// Bedarf als Text mit einer Dezimale (`9.1`).
    pub need: String,
    pub vram: Option<f64>,
    pub gpu: Option<String>,
    /// Bei `too-big`: größerer der beiden Werte aus VRAM und 75 % RAM.
    pub available: Option<f64>,
}

/// Speicherbedarf schätzen und gegen Hardware prüfen.
///
/// Grenzen: voll in VRAM bis 90 % des VRAM; Hybrid, wenn der Bedarf höchstens
/// das 1,9-fache des VRAM und höchstens 80 % des RAM ist; RAM bis 75 % RAM;
/// sonst zu groß. `kv` quantisiert den KV-Cache (`None` = f16/f16).
#[must_use]
pub fn evaluate_fit(
    size_bytes: u64,
    file_name: &str,
    hw: &FitHardware,
    ctx: Option<u32>,
    kv: (Option<&str>, Option<&str>),
) -> Fit {
    let file_gb = size_bytes as f64 / GIB;
    let context = ctx.filter(|c| *c > 0);
    let factor = kv_factor(kv.0, kv.1);
    let kv_gb = kv_cache_gb(size_bytes, file_name, context) * factor;
    let need_gb = file_gb + kv_gb + 0.6;

    let mut usable: Vec<&FitGpu> = hw.gpus.iter().filter(|g| g.vram_gb > 0.0).collect();
    usable.sort_by(|a, b| b.vram_gb.total_cmp(&a.vram_gb));
    let best = usable.first().copied();
    let vram = best.map_or(0.0, |g| g.vram_gb);
    let ram = hw.total_mem_gb.filter(|r| *r > 0.0).unwrap_or(8.0);

    let need = format!("{need_gb:.1}");
    let (verdict, gpu_layers) = if vram > 0.0 && need_gb <= vram * 0.9 {
        (Verdict::Gpu, 999)
    } else if vram > 0.0 && need_gb <= vram * 1.9 && need_gb <= ram * 0.8 {
        (Verdict::Hybrid, 999)
    } else if need_gb <= ram * 0.75 {
        (Verdict::Ram, 0)
    } else {
        (Verdict::TooBig, 0)
    };

    let detail = match verdict {
        Verdict::Gpu => BTreeMapDetail {
            need,
            vram: Some(vram),
            gpu: best.map(|g| g.name.clone()),
            available: None,
        },
        Verdict::Hybrid => BTreeMapDetail {
            need,
            vram: Some(vram),
            gpu: None,
            available: None,
        },
        Verdict::Ram => BTreeMapDetail {
            need,
            vram: None,
            gpu: None,
            available: None,
        },
        Verdict::TooBig => BTreeMapDetail {
            need,
            vram: None,
            gpu: None,
            available: Some(vram.max((ram * 0.75).round())),
        },
    };

    Fit {
        verdict,
        need_gb: (need_gb * 10.0).round() / 10.0,
        gpu_layers,
        vram_gb: if vram > 0.0 { Some(vram) } else { None },
        ram_gb: ram,
        detail,
    }
}

/* --------------------------- ONNX / OGA --------------------------- */

/// Dateien, die ein OnnxRuntime-GenAI-Modellordner braucht (flach).
fn onnx_file_re() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(\.onnx(\.data)?|genai_config\.json|tokenizer\.json|tokenizer_config\.json|tokenizer\.model|added_tokens\.json|special_tokens_map\.json|config\.json|vocab\.json|merges\.txt)$",
        )
        .expect("statisches ONNX-Dateimuster ist gültig")
    })
}

/// Dateien, die bei einem Repo-weiten Ordner-Download nicht mitkommen:
/// Git-Kram, Doku, Logs.
fn onnx_folder_skip_re() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:\.?gitattributes|readme[^/]*|license[^/]*|.*\.log|.*\.md)$")
            .expect("statisches Skip-Muster ist gültig")
    })
}

/// Eine Datei eines ONNX-Modells inkl. vollem Repo-Pfad.
#[derive(Debug, Clone, PartialEq)]
pub struct OnnxFile {
    /// Flacher Name im Zielordner (ohne Unterpfade).
    pub name: String,
    /// Vollständiger Pfad im Repo — Download-URL, kein Dateisystempfad.
    pub repo_path: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub blob_id: Option<String>,
}

/// Filtert aus den siblings die Dateien des OGA-Unterordners `onnx_sub` und
/// gibt sie **flach** zurück (Pfad-Prefix entfernt) — so entsteht ein Ordner,
/// den `list_local` als ONNX-Modell erkennt (`genai_config.json` im Root).
#[must_use]
pub fn parse_onnx_files(siblings: &[HfSibling], onnx_sub: Option<&str>) -> Vec<OnnxFile> {
    let sub = onnx_sub.unwrap_or("").trim_matches('/');
    let prefix = if sub.is_empty() {
        String::new()
    } else {
        format!("{sub}/")
    };
    let mut out = Vec::new();
    for s in siblings {
        let Some(rfilename) = Some(s.rfilename.as_str()).filter(|r| !r.is_empty()) else {
            continue;
        };
        let Some(rel) = rfilename.strip_prefix(&prefix) else {
            continue;
        };
        if rel.is_empty() || rel.contains('/') {
            continue; // nur Dateien direkt in onnx_sub
        }
        if !onnx_file_re().is_match(rel) {
            continue;
        }
        let (sha256, blob_id) = digests_from_entry(s);
        out.push(OnnxFile {
            name: rel.to_string(),
            repo_path: rfilename.to_string(),
            size: bytes_from_size_entry(s),
            sha256,
            blob_id,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Dateiliste für einen Repo-weiten Ordner-Download (`onnx_sub == None`, z. B.
/// amd-Ryzen-AI-Repos mit `genai_config.json` im Root): nur Dateien **direkt**
/// im Root, ohne Doku/Logs.
#[must_use]
pub fn parse_onnx_folder_files(siblings: &[HfSibling]) -> Vec<OnnxFile> {
    let mut out = Vec::new();
    for s in siblings {
        let rfilename = s.rfilename.as_str();
        if rfilename.is_empty() || rfilename.contains('/') {
            continue; // Root only — cache/, partitioned/ usw. raus
        }
        if onnx_folder_skip_re().is_match(rfilename) {
            continue;
        }
        let (sha256, blob_id) = digests_from_entry(s);
        out.push(OnnxFile {
            name: basename(rfilename).to_string(),
            repo_path: rfilename.to_string(),
            size: bytes_from_size_entry(s),
            sha256,
            blob_id,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Repo-Name, der nach ONNX-/NPU-/Ryzen-AI-Build aussieht
/// (`amd/Qwen…_rai_…_npu`, `…-onnx-ryzenai-npu`, `…-onnx-hybrid`).
#[must_use]
pub fn onnx_repo_matches(id: &str) -> bool {
    Regex::new(r"(?i)(?:^|[-_.])(?:onnx|ryzenai|rai|npu|oga|genai)(?:[-_.]|$)")
        .expect("statisch")
        .is_match(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sibling(name: &str, size: u64) -> HfSibling {
        HfSibling {
            rfilename: name.to_string(),
            size: Some(size),
            ..HfSibling::default()
        }
    }

    fn group(name: &str, size_gb: f64, quant: Option<&str>) -> FileGroup {
        FileGroup {
            name: name.to_string(),
            size: (size_gb * GIB) as u64,
            quant: quant.map(str::to_string),
            parts: vec![name.to_string()],
            auxiliary: false,
            split: false,
            size_label: None,
        }
    }

    /// Fixture aus `test/unit.test.js` (Quant-Auswahl & Fit).
    fn sample_files() -> Vec<FileGroup> {
        vec![
            group("m-Q8_0.gguf", 8.11, Some("Q8_0")),
            group("m-Q6_K.gguf", 6.26, Some("Q6_K")),
            group("m-Q5_K_M.gguf", 5.45, Some("Q5_K_M")),
            group("m-Q4_K_M.gguf", 4.68, Some("Q4_K_M")),
        ]
    }

    /// Fixture `hw` aus `test/unit.test.js` / `test/model-settings.test.js`.
    fn hw_12gb() -> FitHardware {
        FitHardware::new().gpu("RTX 4070", 12.0).total_mem_gb(32.0)
    }

    #[test]
    fn pick_best_quant_12gb_gets_biggest_fitting_quant() {
        let files = sample_files();
        let best = pick_best_quant(&files, 12.0, None).expect("Kandidat");
        assert_eq!(best.quant.as_deref(), Some("Q6_K")); // 6.26 GB passt in 12 GB * 0.88
    }

    #[test]
    fn pick_best_quant_6gb_gets_q4_k_m() {
        let files = sample_files();
        let best = pick_best_quant(&files, 6.0, None).expect("Kandidat");
        assert_eq!(best.quant.as_deref(), Some("Q4_K_M"));
    }

    #[test]
    fn pick_best_quant_preferred_wins_when_it_fits() {
        let files = sample_files();
        let best = pick_best_quant(&files, 12.0, Some("Q4_K_M")).expect("Kandidat");
        assert_eq!(best.quant.as_deref(), Some("Q4_K_M"));
    }

    #[test]
    fn pick_best_quant_preferred_dropped_when_too_big() {
        let files = sample_files();
        let best = pick_best_quant(&files, 6.0, Some("Q8_0")).expect("Kandidat");
        assert_ne!(best.quant.as_deref(), Some("Q8_0"));
    }

    #[test]
    fn pick_best_quant_without_files_is_none() {
        assert!(pick_best_quant(&[], 12.0, None).is_none());
        let mut aux = group("mmproj-F16.gguf", 0.5, Some("F16"));
        aux.auxiliary = true;
        assert!(pick_best_quant(&[aux], 12.0, None).is_none());
    }

    #[test]
    fn evaluate_fit_model_fits_vram() {
        let fit = evaluate_fit(
            (4.68 * GIB) as u64,
            "m-Q4_K_M.gguf",
            &hw_12gb(),
            Some(8192),
            (None, None),
        );
        assert_eq!(fit.verdict, Verdict::Gpu);
        assert_eq!(fit.gpu_layers, 999);
        assert_eq!(fit.verdict.as_str(), "gpu");
        assert_eq!(fit.verdict.label_key(), "fit.gpu.label");
        assert_eq!(fit.detail.gpu.as_deref(), Some("RTX 4070"));
        assert_eq!(fit.vram_gb, Some(12.0));
    }

    #[test]
    fn evaluate_fit_too_big_for_vram_but_ram_enough_is_hybrid() {
        let hw = FitHardware::new().gpu("RTX 3060", 6.0).total_mem_gb(32.0);
        let fit = evaluate_fit(
            (8.38 * GIB) as u64,
            "m-Q4_K_M.gguf",
            &hw,
            Some(8192),
            (None, None),
        );
        assert_eq!(fit.verdict, Verdict::Hybrid);
        assert_eq!(fit.gpu_layers, 999);
        assert_eq!(fit.detail.vram, Some(6.0));
    }

    #[test]
    fn evaluate_fit_without_gpu_is_ram_and_too_big() {
        let hw = FitHardware::new().total_mem_gb(16.0);
        let ram = evaluate_fit(GIB as u64, "m-Q4_K_M.gguf", &hw, Some(8192), (None, None));
        assert_eq!(ram.verdict, Verdict::Ram);
        assert_eq!(ram.gpu_layers, 0);
        assert_eq!(ram.vram_gb, None);

        let small = FitHardware::new().total_mem_gb(8.0);
        let big = evaluate_fit(
            (30.0 * GIB) as u64,
            "m-Q4_K_M.gguf",
            &small,
            Some(8192),
            (None, None),
        );
        assert_eq!(big.verdict, Verdict::TooBig);
        assert_eq!(big.detail.available, Some(6.0)); // max(0, round(8 * 0.75))
    }

    #[test]
    fn evaluate_fit_quantized_kv_cache_lowers_need() {
        let hw = hw_12gb();
        let size = (8.0 * GIB) as u64;
        let f16 = evaluate_fit(
            size,
            "modell-8b-Q4_K_M.gguf",
            &hw,
            Some(32768),
            (None, None),
        );
        let q4 = evaluate_fit(
            size,
            "modell-8b-Q4_K_M.gguf",
            &hw,
            Some(32768),
            (Some("q4_0"), Some("q4_0")),
        );
        assert!(q4.need_gb < f16.need_gb);
        let kv_f16 = kv_cache_gb(size, "modell-8b-Q4_K_M.gguf", Some(32768));
        assert!((f16.need_gb - q4.need_gb - kv_f16 * (1.0 - 0.28125)).abs() < 0.15);
    }

    #[test]
    fn kv_estimate_scales_linearly_with_context() {
        // Fixture aus test/model-settings.test.js
        assert_eq!(
            crate::kv::kv_estimate_gb(2.0, 8192.0, 8192.0, None, None),
            2.0
        );
        assert_eq!(
            crate::kv::kv_estimate_gb(2.0, 8192.0, 16384.0, None, None),
            4.0
        );
        let q4 = crate::kv::kv_estimate_gb(2.0, 8192.0, 8192.0, Some("q4_0"), Some("q4_0"));
        assert!((q4 - 0.5625).abs() < 1e-9);
    }

    #[test]
    fn quant_from_name_detects_common_names() {
        assert_eq!(
            quant_from_name("Qwen3-8B-Q4_K_M.gguf").as_deref(),
            Some("Q4_K_M")
        );
        assert_eq!(
            quant_from_name("qwen2.5-0.5b-instruct-q5_k_m.gguf").as_deref(),
            Some("Q5_K_M")
        );
        assert_eq!(
            quant_from_name("gemma-3-1b-it-Q8_0.gguf").as_deref(),
            Some("Q8_0")
        );
        assert_eq!(quant_from_name("model-f16.gguf").as_deref(), Some("F16"));
    }

    #[test]
    fn quant_from_name_keeps_unknown_variants() {
        assert_eq!(
            quant_from_name("big-UD-Q4_K_XL.gguf").as_deref(),
            Some("Q4_K_XL")
        );
        assert_eq!(
            quant_from_name("big-IQ2_XXS.gguf").as_deref(),
            Some("IQ2_XXS")
        );
        assert_eq!(quant_from_name("bert-mxfp4.gguf").as_deref(), Some("MXFP4"));
        assert_eq!(quant_from_name("plain.gguf"), None);
    }

    #[test]
    fn quant_bits_falls_back_by_digit() {
        assert_eq!(quant_bits(Some("Q4_K_M")), 4.8);
        assert_eq!(quant_bits(Some("UD-Q6_K")), 6.6);
        assert_eq!(quant_bits(Some("Q7_unknown")), 4.6); // kein Q7 im Sprungtisch
        assert_eq!(quant_bits(Some("MXFP4")), 4.3);
        assert_eq!(quant_bits(Some("F32")), 32.0);
        assert_eq!(quant_bits(None), 4.8);
    }

    #[test]
    fn split_parts_group_and_keep_size() {
        let siblings = vec![
            sibling("m-Q4_K_M-00001-of-00002.gguf", 2 * 1024 * 1024 * 1024),
            sibling("m-Q4_K_M-00002-of-00002.gguf", 1024 * 1024 * 1024),
            sibling("m-Q8_0.gguf", 4096),
            sibling("README.md", 10),
            sibling("mmproj-F16.gguf", 500),
            sibling("notes.txt", 5),
        ];
        let out = model_files(&siblings);
        let split = out
            .files
            .iter()
            .find(|f| f.name == "m-Q4_K_M.gguf")
            .expect("Split-Gruppe");
        assert!(split.split);
        assert_eq!(split.size, 3 * 1024 * 1024 * 1024);
        assert_eq!(
            split.parts,
            vec![
                "m-Q4_K_M-00001-of-00002.gguf",
                "m-Q4_K_M-00002-of-00002.gguf"
            ]
        );
        assert_eq!(out.files.len(), 2, "mmproj und README sind keine Gruppen");
        assert_eq!(out.files[0].name, "m-Q4_K_M.gguf", "größter Quant zuerst");
        // Begleitdateien bleiben in allFiles sichtbar
        assert!(out
            .all_files
            .iter()
            .any(|f| f.name == "mmproj-F16.gguf" && f.auxiliary));
        assert!(!out.all_files.iter().any(|f| f.name == "notes.txt"));
    }

    #[test]
    fn is_vision_projector_and_finder() {
        let files = vec!["m-Q4_K_M.gguf".to_string(), "mmproj-F16.gguf".to_string()];
        assert_eq!(
            find_vision_projector(&files).map(String::as_str),
            Some("mmproj-F16.gguf")
        );
        assert!(find_vision_projector(&["m.gguf".to_string()]).is_none());
        assert!(is_model_gguf("m-Q4_K_M.gguf"));
        assert!(!is_model_gguf("mmproj-F16.gguf"));
        assert!(!is_model_gguf("README.md"));
        assert!(is_auxiliary("imatrix-Q4_K_M.gguf"));
    }

    #[test]
    fn size_label_and_zero_size() {
        let siblings = vec![sibling("m-Q8_0.gguf", 0)];
        let out = model_files(&siblings);
        assert_eq!(out.files[0].size_label, None);
        assert_eq!(out.files[0].size, 0);
    }

    /// Fixture `onnxSiblings` aus `test/unit.test.js`.
    fn onnx_siblings() -> Vec<HfSibling> {
        [
            (".gitattributes", 100),
            ("README.md", 200),
            ("config.json", 876),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/genai_config.json",
                1539,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/model.onnx",
                107227,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/model.onnx.data",
                1856839680,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/tokenizer.json",
                9085657,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/tokenizer_config.json",
                54528,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/special_tokens_map.json",
                296,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/config.json",
                876,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/README.md",
                300,
            ),
            ("cuda/cuda-fp16/genai_config.json", 1713),
            ("cuda/cuda-fp16/model.onnx", 83869),
            ("gpu/gpu-int4-rtn-block-32/model.onnx.data", 999),
        ]
        .into_iter()
        .map(|(n, s)| sibling(n, s))
        .collect()
    }

    #[test]
    fn parse_onnx_files_takes_only_the_sub_folder() {
        let sub = "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4";
        let files = parse_onnx_files(&onnx_siblings(), Some(sub));
        let mut names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec![
                "config.json",
                "genai_config.json",
                "model.onnx",
                "model.onnx.data",
                "special_tokens_map.json",
                "tokenizer.json",
                "tokenizer_config.json",
            ]
        );
        for f in &files {
            assert!(!f.name.contains('/'), "{} ist flach", f.name);
            assert_eq!(f.repo_path, format!("{sub}/{}", f.name));
        }
        let data = files
            .iter()
            .find(|f| f.name == "model.onnx.data")
            .expect("Gewichte");
        assert_eq!(data.size, 1_856_839_680, "Größe kommt aus der HF-API");
        assert_eq!(data.sha256, None);
        assert_eq!(data.blob_id, None);
    }

    #[test]
    fn parse_onnx_files_foreign_sub_is_empty_and_invalid_does_not_panic() {
        assert!(parse_onnx_files(&onnx_siblings(), Some("cuda/cuda-int4-rtn-block-32")).is_empty());
        assert!(parse_onnx_files(&onnx_siblings(), Some("gibts/nicht")).is_empty());
        assert!(parse_onnx_files(&[], Some("x")).is_empty());
        // leerer onnxSub = Repo-Root
        assert_eq!(
            parse_onnx_files(&onnx_siblings(), Some("")),
            vec![OnnxFile {
                name: "config.json".to_string(),
                repo_path: "config.json".to_string(),
                size: 876,
                sha256: None,
                blob_id: None,
            }]
        );
        // fremder Unterordner bleibt getrennt (keine Vermischung von gpu/ und cpu_and_mobile/)
        assert_eq!(
            parse_onnx_files(&onnx_siblings(), Some("gpu/gpu-int4-rtn-block-32")),
            vec![OnnxFile {
                name: "model.onnx.data".to_string(),
                repo_path: "gpu/gpu-int4-rtn-block-32/model.onnx.data".to_string(),
                size: 999,
                sha256: None,
                blob_id: None,
            }]
        );
    }

    #[test]
    fn parse_onnx_files_handles_phi4_mini_vocab() {
        let siblings: Vec<HfSibling> = [
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/genai_config.json",
                1,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/model.onnx",
                2,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/model.onnx.data",
                3,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/vocab.json",
                4,
            ),
            (
                "cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4/merges.txt",
                5,
            ),
            ("gpu/gpu-int4-rtn-block-32/genai_config.json", 6),
        ]
        .into_iter()
        .map(|(n, s)| sibling(n, s))
        .collect();
        let files = parse_onnx_files(
            &siblings,
            Some("cpu_and_mobile/cpu-int4-rtn-block-32-acc-level-4"),
        );
        let mut names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec![
                "genai_config.json",
                "merges.txt",
                "model.onnx",
                "model.onnx.data",
                "vocab.json"
            ]
        );
    }

    #[test]
    fn parse_onnx_folder_files_only_root_without_docs() {
        let siblings: Vec<HfSibling> = [
            (".gitattributes", 100),
            ("gitattributes", 5),
            ("README.md", 200),
            ("LICENSE", 50),
            ("onnx_utils.log", 20),
            ("cache/txn_bins.zip", 2_285_153),
            ("partitioned/vision.onnx.data", 10_129_035),
            ("genai_config.json", 3000),
            ("chat_template.jinja", 900),
            ("dd_metastate_Llm_Token_x.fconst", 3_749_412_864),
            ("dd_metastate_Llm_Token_x.state", 128),
            ("text.onnx", 1_835_008),
            ("text.onnx.data", 614_891_469),
        ]
        .into_iter()
        .map(|(n, s)| sibling(n, s))
        .collect();
        let files = parse_onnx_folder_files(&siblings);
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "chat_template.jinja",
                "dd_metastate_Llm_Token_x.fconst",
                "dd_metastate_Llm_Token_x.state",
                "genai_config.json",
                "text.onnx",
                "text.onnx.data",
            ]
        );
        for f in &files {
            assert!(!f.name.contains('/'), "{} ist flach", f.name);
            assert_eq!(f.repo_path, f.name, "Repo-Root: repo_path == name");
        }
        assert!(parse_onnx_folder_files(&[]).is_empty());
    }

    #[test]
    fn onnx_parsing_passes_through_lfs_sha256_and_blob_id() {
        let hex = "c".repeat(64);
        let blob = "d".repeat(40);
        let siblings = vec![
            HfSibling {
                rfilename: "sub/model.onnx".to_string(),
                size: Some(5),
                lfs: Some(HfLfs {
                    sha256: Some(hex.clone()),
                    size: Some(5),
                }),
                blob_id: None,
            },
            HfSibling {
                rfilename: "sub/config.json".to_string(),
                size: Some(2),
                lfs: None,
                blob_id: Some(blob.clone()),
            },
            HfSibling {
                rfilename: "model.onnx".to_string(),
                size: Some(7),
                lfs: Some(HfLfs {
                    sha256: Some(hex.clone()),
                    size: Some(7),
                }),
                blob_id: None,
            },
            HfSibling {
                rfilename: "tokenizer.json".to_string(),
                size: Some(3),
                lfs: None,
                blob_id: Some(blob.clone()),
            },
        ];
        let sub = parse_onnx_files(&siblings, Some("sub"));
        assert_eq!(
            sub.iter()
                .find(|f| f.name == "model.onnx")
                .and_then(|f| f.sha256.as_deref()),
            Some(hex.as_str())
        );
        assert_eq!(
            sub.iter()
                .find(|f| f.name == "config.json")
                .and_then(|f| f.blob_id.as_deref()),
            Some(blob.as_str())
        );
        let root = parse_onnx_folder_files(&siblings);
        assert_eq!(
            root.iter()
                .find(|f| f.name == "model.onnx")
                .and_then(|f| f.sha256.as_deref()),
            Some(hex.as_str())
        );
        assert_eq!(
            root.iter()
                .find(|f| f.name == "tokenizer.json")
                .and_then(|f| f.blob_id.as_deref()),
            Some(blob.as_str())
        );
    }

    #[test]
    fn onnx_repo_matches_needs_onnx_marker() {
        assert!(onnx_repo_matches("amd/Qwen3.5_9B_rai_1.9.0_npu"));
        assert!(onnx_repo_matches("microsoft/Phi-4-mini-instruct-onnx"));
        assert!(!onnx_repo_matches("ggml-org/gemma-3-1b-it-GGUF"));
        assert!(!onnx_repo_matches("Qwen/Qwen3-4B-GGUF"));
    }

    #[test]
    fn bytes_from_size_entry_prefers_size_over_lfs() {
        let with_lfs = HfSibling {
            rfilename: "a.gguf".to_string(),
            size: None,
            lfs: Some(HfLfs {
                sha256: None,
                size: Some(42),
            }),
            blob_id: None,
        };
        assert_eq!(bytes_from_size_entry(&with_lfs), 42);
        assert_eq!(bytes_from_size_entry(&HfSibling::default()), 0);
        assert_eq!(bytes_from_size_entry(&sibling("a.gguf", 7)), 7);
    }
}

/* ------------------------------- Katalog ------------------------------- */

/// Kuratierter Katalog, 1:1 aus `electron/models.js` übernommen
/// (`assets/catalog.json`, nur live verifizierte Repos).
static CATALOG_JSON: &str = include_str!("../assets/catalog.json");

/// Ein Katalogeintrag.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub repo: String,
    pub name: String,
    pub params: String,
    pub family: String,
    pub tag: String,
    /// Standardtext; die UI überschreibt ihn mit [`blurb_key`].
    pub blurb: String,
    /// Wunsch-Quantisierung beim Datei-Download.
    #[serde(default)]
    pub prefer_quant: Option<String>,
    /// Kleinste brauchbare Modelldatei in GB (0 = egal).
    #[serde(default)]
    pub min_gb: f64,
    /// ONNX-/OGA-Eintrag: Ordner-Download statt Einzeldatei.
    #[serde(default)]
    pub onnx: bool,
    /// Unterordner im Repo; `None` = Repo-Root.
    #[serde(default)]
    pub onnx_sub: Option<String>,
    /// AMD Ryzen AI (NPU).
    #[serde(default)]
    pub rai: bool,
}

/// Der kuratierte Katalog (20 Einträge).
#[must_use]
pub fn catalog() -> &'static [CatalogEntry] {
    static CATALOG: LazyLock<Vec<CatalogEntry>> = LazyLock::new(|| {
        serde_json::from_str(CATALOG_JSON).expect("embedded catalog.json is valid")
    });
    &CATALOG
}

/// i18n-Schlüssel des Katalogtexts — die UI überschreibt damit [`CatalogEntry::blurb`].
#[must_use]
pub fn blurb_key(repo: &str) -> String {
    format!("modelBlurb.{repo}")
}

/// Repos mit ONNX-/NPU-Muster im Namen (`…-onnx-ryzenai-npu`, `…-onnx-hybrid`).
static ONNX_REPO_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[-_.])(?:onnx|ryzenai|rai|npu|oga|genai)(?:[-_.]|$)")
        .expect("onnx repo re")
});

/// Tags, die einen GGUF-Treffer kennzeichnen.
static GGUF_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)gguf|q\d|awq|gptq|mlx|it$|instruct").expect("gguf tag re"));

/// Tags, die einen ONNX-/NPU-Treffer kennzeichnen.
static ONNX_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)onnx|ryzenai|npu|hybrid|rai").expect("onnx tag re"));

/// Höchstens so viele Tags pro Treffer zeigt die UI.
pub const SEARCH_TAG_LIMIT: usize = 6;

/// Trifft ein Repo das ONNX-/NPU-Muster?
#[must_use]
pub fn is_onnx_repo(id: &str) -> bool {
    ONNX_REPO_RE.is_match(id)
}

fn pick_tags(tags: &[String], re: &Regex) -> Vec<String> {
    tags.iter()
        .filter(|tag| re.is_match(tag))
        .take(SEARCH_TAG_LIMIT)
        .cloned()
        .collect()
}

/// GGUF-relevante Tags eines Treffers.
#[must_use]
pub fn gguf_tags(tags: &[String]) -> Vec<String> {
    pick_tags(tags, &GGUF_TAG_RE)
}

/// ONNX-/NPU-relevante Tags eines Treffers.
#[must_use]
pub fn onnx_tags(tags: &[String]) -> Vec<String> {
    pick_tags(tags, &ONNX_TAG_RE)
}

/// Roh-Treffer der HF-Suche (`GET /api/models?search=…`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HfModelSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub downloads: Option<i64>,
    #[serde(default)]
    pub likes: Option<i64>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Ein Suchtreffer, wie ihn die UI erwartet.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub repo: String,
    pub downloads: i64,
    pub likes: i64,
    pub last_modified: Option<String>,
    pub onnx: bool,
    pub onnx_sub: Option<String>,
    pub tags: Vec<String>,
}

/// Projektion der GGUF-Suche: jeder Treffer mit `id` zählt.
#[must_use]
pub fn gguf_hits(list: &[HfModelSummary]) -> Vec<SearchHit> {
    list.iter()
        .filter(|model| !model.id.is_empty())
        .map(|model| SearchHit {
            repo: model.id.clone(),
            downloads: model.downloads.unwrap_or(0),
            likes: model.likes.unwrap_or(0),
            last_modified: model.last_modified.clone(),
            onnx: false,
            onnx_sub: None,
            tags: gguf_tags(&model.tags),
        })
        .collect()
}

/// Projektion der ONNX-Suche: nur Repos mit ONNX-/NPU-Muster, höchstens `limit`.
#[must_use]
pub fn onnx_hits(list: &[HfModelSummary], limit: usize) -> Vec<SearchHit> {
    let mut out = Vec::new();
    for model in list {
        if model.id.is_empty() || !is_onnx_repo(&model.id) {
            continue;
        }
        out.push(SearchHit {
            repo: model.id.clone(),
            downloads: model.downloads.unwrap_or(0),
            likes: model.likes.unwrap_or(0),
            last_modified: model.last_modified.clone(),
            onnx: true,
            // Unbekannt: der komplette Repo-Ordner wird geladen.
            onnx_sub: None,
            tags: onnx_tags(&model.tags),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// Zusammenführung beider Suchen: GGUF zuerst, ONNX-Treffer ohne Dubletten.
#[must_use]
pub fn merge_hits(gguf: Vec<SearchHit>, onnx: Vec<SearchHit>) -> Vec<SearchHit> {
    let seen: std::collections::HashSet<String> = gguf.iter().map(|hit| hit.repo.clone()).collect();
    let mut out = gguf;
    out.extend(onnx.into_iter().filter(|hit| !seen.contains(&hit.repo)));
    out
}

/// Rang für die Katalog-Sortierung: passende Modelle zuerst, Einträge ohne
/// Fit-Check zuletzt.
#[must_use]
pub fn fit_rank(verdict: Option<Verdict>) -> u8 {
    match verdict {
        Some(Verdict::Gpu) => 0,
        Some(Verdict::Hybrid) => 1,
        Some(Verdict::Ram) => 2,
        Some(Verdict::TooBig) => 3,
        None => 4,
    }
}

/// `${(size / 1073741824).toFixed(2)} GB`.
#[must_use]
pub fn size_label_gb(size: u64) -> String {
    format!("{:.2} GB", size as f64 / 1_073_741_824.0)
}

/* ---------------------------- Katalog-Tests ---------------------------- */

#[cfg(test)]
mod catalog_tests {
    use super::*;

    #[test]
    fn the_curated_catalog_is_embedded_verbatim() {
        let entries = catalog();
        assert_eq!(entries.len(), 20);
        let first = &entries[0];
        assert_eq!(first.repo, "ggml-org/gemma-3-1b-it-GGUF");
        assert_eq!(first.name, "Gemma 3 1B");
        assert_eq!(first.min_gb, 0.0);
        assert!(first
            .blurb
            .starts_with("Läuft auf praktisch jeder Hardware"));
        assert_eq!(first.prefer_quant.as_deref(), Some("Q4_K_M"));
    }

    #[test]
    fn onnx_entries_are_flagged_and_carry_their_subfolder() {
        let entries = catalog();
        let onnx: Vec<&CatalogEntry> = entries.iter().filter(|entry| entry.onnx).collect();
        assert_eq!(onnx.len(), 6);
        assert!(onnx
            .iter()
            .any(|entry| entry.repo == "microsoft/Phi-4-mini-instruct-onnx"));
        assert!(onnx
            .iter()
            .any(|entry| entry.rai && entry.repo.contains("ryzenai")));
        assert_eq!(
            blurb_key("ggml-org/gemma-3-1b-it-GGUF"),
            "modelBlurb.ggml-org/gemma-3-1b-it-GGUF"
        );
    }

    #[test]
    fn onnx_repos_are_recognised_by_name() {
        assert!(is_onnx_repo("amd/Qwen3-8B-awq-quant-onnx-hybrid"));
        assert!(is_onnx_repo("microsoft/Phi-3-mini-4k-instruct-onnx"));
        assert!(is_onnx_repo("onnx-community/Llama-3.2-1B-ONNX"));
        assert!(is_onnx_repo("org/model-ryzenai-npu"));
        assert!(!is_onnx_repo("ggml-org/gemma-3-1b-it-GGUF"));
        assert!(!is_onnx_repo("TheBloke/Mistral-7B-Instruct-v0.2-GGUF"));
    }

    #[test]
    fn tag_filters_keep_the_order_and_stop_at_six() {
        let tags: Vec<String> = [
            "gguf",
            "text-generation",
            "q4_k_m",
            "instruct",
            "safetensors",
            "conversational",
            "it",
        ]
        .iter()
        .map(|tag| (*tag).to_string())
        .collect();
        assert_eq!(gguf_tags(&tags), vec!["gguf", "q4_k_m", "instruct", "it"]);
        let onnx: Vec<String> = ["onnx", "npu", "audio", "hybrid"]
            .iter()
            .map(|tag| (*tag).to_string())
            .collect();
        assert_eq!(onnx_tags(&onnx), vec!["onnx", "npu", "hybrid"]);
    }

    #[test]
    fn gguf_hits_map_absent_numbers_to_zero() {
        let list = vec![
            HfModelSummary {
                id: "org/a-GGUF".into(),
                downloads: Some(42),
                likes: None,
                last_modified: Some("2026-12-01T00:00:00.000Z".into()),
                tags: vec!["gguf".into()],
            },
            HfModelSummary::default(),
        ];
        let hits = gguf_hits(&list);
        assert_eq!(hits.len(), 1, "Treffer ohne id entfallen");
        assert_eq!(hits[0].downloads, 42);
        assert_eq!(hits[0].likes, 0);
        assert!(!hits[0].onnx);
        assert_eq!(hits[0].onnx_sub, None);
        assert_eq!(hits[0].tags, vec!["gguf"]);
    }

    #[test]
    fn onnx_hits_filter_by_name_and_respect_the_limit() {
        let list: Vec<HfModelSummary> = ["a/one-onnx", "b/plain-gguf", "c/two-npu", "d/three-onnx"]
            .iter()
            .enumerate()
            .map(|(index, id)| HfModelSummary {
                id: (*id).to_string(),
                downloads: Some(index as i64),
                ..HfModelSummary::default()
            })
            .collect();
        let hits = onnx_hits(&list, 10);
        assert_eq!(hits.len(), 3);
        assert!(hits.iter().all(|hit| hit.onnx && hit.onnx_sub.is_none()));
        assert_eq!(onnx_hits(&list, 1).len(), 1);
    }

    #[test]
    fn merge_keeps_gguf_first_and_drops_duplicates() {
        let hit = |repo: &str, onnx: bool| SearchHit {
            repo: repo.into(),
            downloads: 0,
            likes: 0,
            last_modified: None,
            onnx,
            onnx_sub: None,
            tags: Vec::new(),
        };
        let merged = merge_hits(
            vec![hit("org/a", false)],
            vec![hit("org/a", true), hit("org/b", true)],
        );
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].repo, "org/a");
        assert!(!merged[0].onnx, "GGUF-Eintrag gewinnt");
        assert_eq!(merged[1].repo, "org/b");
    }

    #[test]
    fn fit_rank_sorts_matching_models_first() {
        assert!(fit_rank(Some(Verdict::Gpu)) < fit_rank(Some(Verdict::Hybrid)));
        assert!(fit_rank(Some(Verdict::Hybrid)) < fit_rank(Some(Verdict::Ram)));
        assert!(fit_rank(Some(Verdict::Ram)) < fit_rank(Some(Verdict::TooBig)));
        assert!(fit_rank(Some(Verdict::TooBig)) < fit_rank(None));
    }

    #[test]
    fn size_labels_use_two_decimals() {
        assert_eq!(size_label_gb(0), "0.00 GB");
        assert_eq!(size_label_gb(1_073_741_824), "1.00 GB");
        assert_eq!(size_label_gb(4_700_000_000), "4.38 GB");
    }
}
