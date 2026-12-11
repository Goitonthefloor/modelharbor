//! hardware.rs — plattformübergreifende Hardware-Erkennung für ModelHarbor.
//!
//! Port von `electron/hardware.js`. Dieser Schritt enthält die reinen,
//! seiteneffektfreien Helfer (Hersteller-/VRAM-/Integriert-Erkennung); die
//! plattformspezifischen Sonden (`detectLinux`, `detectWindows`, `detectMac`)
//! folgen im nächsten Schritt und bauen ausschließlich auf diesen Funktionen
//! auf.
//!
//! Sicherheitsannahme wie im JS-Original: Die erkannten Werte sind nur
//! Vorschläge für Backend-/Offload-Entscheidungen, keine Vertrauensgrenze —
//! alles, was daraus in Dateipfade oder Prozessargumente fließt, muss weiter
//! durch `crate::paths` laufen.

use regex::Regex;
use std::sync::OnceLock;

/// PCI-Herstellerkennungen, die auf einer GPU sitzen können.
pub const GPU_VENDORS: &[(&str, &str)] = &[
    ("10de", "NVIDIA"),
    ("1002", "AMD"),
    ("1022", "AMD"),
    ("8086", "Intel"),
    ("106b", "Apple"),
    ("1af4", "VirtIO"),
    ("15ad", "VMware"),
    ("1234", "QEMU"),
    ("1414", "Microsoft"),
    ("1ae0", "Google"),
    ("13b5", "ARM"),
    ("5143", "Qualcomm"),
    ("17cb", "Qualcomm"),
];

fn re(pattern: &'static str) -> Regex {
    Regex::new(pattern).expect("statisches Regex-Muster")
}

macro_rules! regex_static {
    ($cell:ident, $pattern:expr) => {
        fn $cell() -> &'static Regex {
            static CELL: OnceLock<Regex> = OnceLock::new();
            CELL.get_or_init(|| re($pattern))
        }
    };
}

regex_static!(tm_re, r"(?i)\((?:tm|r)\)|®|™");
regex_static!(whitespace_re, r"\s+");
regex_static!(vendor_qualcomm_re, r"(?i)qualcomm|adreno|snapdragon");
regex_static!(
    vendor_nvidia_re,
    r"(?i)nvidia|geforce|quadro|tesla|\brtx\b|\bgtx\b"
);
regex_static!(
    vendor_amd_re,
    r"(?i)\bamd\b|radeon|advanced\s+micro\s+devices|\bati\b"
);
regex_static!(
    vendor_intel_re,
    r"(?i)intel|\barc\b|iris|\buhd\b|\bhd\s*graphics"
);
regex_static!(vendor_apple_re, r"(?i)apple");
regex_static!(
    software_gpu_re,
    r"(?i)microsoft\s+basic|\bbasic\s+display|\bbasic\s+render|virtual\s+vga|\badreno\b|\bsvga\b|\bqxl\b|virtio|\bvmware\b|virtualbox|hyper-v|parallels|\bvirgl\b|llvmpipe|swrast"
);
regex_static!(
    discrete_name_re,
    r"(?i)\bradeon\s+rx\b|\bradeon\s+pro\b|\bradeon\s+vii\b|\bradeon\s+hd\s*\d{3,4}\b|\bradeon\s+[rx][579]\s*\d{3}\b|\bnavi\s*\d|\bvega\s*(?:10|20|56|64)\b|\bgeforce\b|\bquadro\b|\btesla\b|\b(?:rtx|gtx)\s*\d{3,4}\b|\btitan\b|\barc\s*(?:pro\s*)?[ab]\d{2,4}\b"
);
regex_static!(
    integrated_name_re,
    r"(?i)microsoft\s+basic|\bbasic\s+display|\bbasic\s+render|virtual\s+vga|\badreno\b|\bradeon\s*\d{3}\s*m\b|\bradeon\b[^,]*\b(?:vega|graphics|integrated)\b|\bvega\s*\d{1,2}\b|\b(?:hd|uhd|iris)\s*(?:graphics|xe)?\b|\barc\s*\d{3}\s*v\b|\bgraphics\b|renoir|cezanne|raven|picasso|rembrandt|\bphoenix\d?\b|mendocino|\braphael\d?\b|strix|integrated|\bapu\b"
);
regex_static!(apple_m_re, r"(?i)\bm\d");
regex_static!(
    shared_memory_name_re,
    r"(?i)radeon\s*(?:graphics|vega)|vega\s*\d+\s*graphics|intel\s*(?:hd|uhd|iris)|\buhd\s*graphics\b|iris\s*xe|apple\s*m\d|\badreno\b|basic\s+display"
);
regex_static!(explicit_gb_re, r"(?i)\b(\d{1,2})\s*GB\b");
regex_static!(mobile_name_re, r"(?i)laptop|mobile|max-?q|notebook");
regex_static!(
    registry_num_re,
    r"(?i)\b(\d{3,4})\s*(?:m|ti|xt|xtx|super)?\b"
);
regex_static!(num_token_re, r"\b\d{3,4}\b");

/// Tabellen-VRAM der Desktop-Varianten, aus dem Gerätenamen geschätzt (GB).
const VRAM_NAMES: &[(&str, u32)] = &[
    // NVIDIA — spezifischere Namen zuerst (4070 Ti vor 4070)
    (r"(?i)rtx\s*5090", 32),
    (r"(?i)rtx\s*5080", 16),
    (r"(?i)rtx\s*5070\s*ti", 16),
    (r"(?i)rtx\s*5070", 12),
    (r"(?i)rtx\s*5060\s*ti", 8),
    (r"(?i)rtx\s*5060", 8),
    (r"(?i)rtx\s*4090", 24),
    (r"(?i)rtx\s*4080", 16),
    (r"(?i)rtx\s*4070\s*ti", 12),
    (r"(?i)rtx\s*4070", 12),
    (r"(?i)rtx\s*4060\s*ti", 8),
    (r"(?i)rtx\s*4060", 8),
    (r"(?i)rtx\s*3090", 24),
    (r"(?i)rtx\s*3080\s*ti", 12),
    (r"(?i)rtx\s*3080", 10),
    (r"(?i)rtx\s*3070\s*ti", 8),
    (r"(?i)rtx\s*3070", 8),
    (r"(?i)rtx\s*3060\s*ti", 8),
    (r"(?i)rtx\s*3060", 12),
    (r"(?i)rtx\s*3050", 8),
    (r"(?i)rtx\s*2080\s*ti", 11),
    (r"(?i)rtx\s*2080", 8),
    (r"(?i)rtx\s*2070", 8),
    (r"(?i)rtx\s*2060", 6),
    (r"(?i)gtx\s*1660\s*ti", 6),
    (r"(?i)gtx\s*1660", 6),
    (r"(?i)gtx\s*1650", 4),
    (r"(?i)gtx\s*1080\s*ti", 11),
    // AMD
    (r"(?i)rx\s*9070\s*xt", 16),
    (r"(?i)rx\s*9070", 16),
    (r"(?i)rx\s*9060\s*xt", 16),
    (r"(?i)rx\s*7900\s*xtx", 24),
    (r"(?i)rx\s*7900\s*xt", 20),
    (r"(?i)rx\s*7800\s*xt", 16),
    (r"(?i)rx\s*7700\s*xt", 12),
    (r"(?i)rx\s*7600", 8),
    (r"(?i)rx\s*6950", 16),
    (r"(?i)rx\s*6900", 16),
    (r"(?i)rx\s*6800\s*xt", 16),
    (r"(?i)rx\s*6800", 16),
    (r"(?i)rx\s*6700\s*xt", 12),
    (r"(?i)rx\s*6600\s*xt", 8),
    (r"(?i)rx\s*6600", 8),
    // Intel
    (r"(?i)arc\s*a770", 16),
    (r"(?i)arc\s*a750", 8),
    (r"(?i)arc\s*a380", 6),
    (r"(?i)arc\s*b580", 12),
    (r"(?i)arc\s*b570", 10),
];

/// Typischer VRAM (GB) der Mobil-/Laptop-Varianten. Diese haben einen anderen
/// Speicherausbau als die Desktop-Karte gleichen Namens (RTX 4090 Laptop =
/// 16 GB, Desktop = 24 GB) und brauchen deshalb eine eigene Tabelle.
/// Audit F5: vorher lieferten alle Laptop-Namen null.
const VRAM_MOBILE_NAMES: &[(&str, u32)] = &[
    (r"(?i)(?:rtx\s*)?5090\b", 24),
    (r"(?i)(?:rtx\s*)?5080\b", 16),
    (r"(?i)(?:rtx\s*)?5070\s*ti\b", 12),
    (r"(?i)(?:rtx\s*)?5070\b", 8),
    (r"(?i)(?:rtx\s*)?5060\b", 8),
    (r"(?i)(?:rtx\s*)?4090\b", 16),
    (r"(?i)(?:rtx\s*)?4080\b", 12),
    (r"(?i)(?:rtx\s*)?4070\b", 8),
    (r"(?i)(?:rtx\s*)?4060\b", 8),
    (r"(?i)(?:rtx\s*)?4050\b", 6),
    (r"(?i)(?:rtx\s*)?3080\s*ti\b", 16),
    (r"(?i)(?:rtx\s*)?3080\b", 8),
    (r"(?i)(?:rtx\s*)?3070\s*ti\b", 8),
    (r"(?i)(?:rtx\s*)?3070\b", 8),
    (r"(?i)(?:rtx\s*)?3060\b", 6),
    (r"(?i)(?:rtx\s*)?3050\s*ti\b", 4),
    (r"(?i)(?:rtx\s*)?3050\b", 4),
    (r"(?i)(?:rtx\s*)?2080\b", 8),
    (r"(?i)(?:rtx\s*)?2070\b", 8),
    (r"(?i)(?:rtx\s*)?2060\b", 6),
    (r"(?i)gtx\s*1660\s*ti\b", 6),
    (r"(?i)gtx\s*1650\b", 4),
    (r"(?i)rx\s*7900\s*m\b", 16),
    (r"(?i)rx\s*7600\s*m\b", 8),
    (r"(?i)rx\s*6800\s*m\b", 12),
    (r"(?i)rx\s*6700\s*m\b", 10),
    (r"(?i)rx\s*6600\s*m\b", 8),
    (r"(?i)rx\s*6500\s*m\b", 4),
];

fn table(names: &'static [(&'static str, u32)]) -> &'static Vec<(Regex, u32)> {
    // Tabellen werden einmal je Prozess kompiliert; die Zuordnung
    // Name -> Regex bleibt in Deklarationsreihenfolge (spezifisch vor generisch).
    static DESKTOP: OnceLock<Vec<(Regex, u32)>> = OnceLock::new();
    static MOBILE: OnceLock<Vec<(Regex, u32)>> = OnceLock::new();
    let cell = if std::ptr::eq(names, VRAM_NAMES) {
        &DESKTOP
    } else {
        &MOBILE
    };
    cell.get_or_init(|| {
        names
            .iter()
            .map(|(pattern, gb)| (re(pattern), *gb))
            .collect()
    })
}

/// Leitet den Hersteller aus einer PCI-Herstellerkennung (z. B. `10de`) ab.
pub fn vendor_from_pci_id(id: Option<&str>) -> Option<&'static str> {
    let id = id?;
    if id.is_empty() {
        return None;
    }
    let normalized = id.to_lowercase();
    let normalized = normalized.strip_prefix("0x").unwrap_or(&normalized);
    GPU_VENDORS
        .iter()
        .find(|(vendor_id, _)| *vendor_id == normalized)
        .map(|(_, vendor)| *vendor)
}

/// Leitet den Hersteller aus dem Gerätenamen ab.
///
/// Nötig, weil Quellen wie WMI (`Win32_VideoController.Name`), lspci-Zeilen
/// ohne aufgelöste PCI-ID oder ein Aufruf mit nur einem Argument keinen
/// Hersteller mitliefern. Ohne Ableitung war jede Klassifikation "diskret"
/// (Audit F5: `isIntegrated('Intel(R) UHD Graphics 770') === false`).
pub fn vendor_from_name(desc: Option<&str>) -> Option<&'static str> {
    let d = desc.unwrap_or("");
    if vendor_qualcomm_re().is_match(d) {
        return Some("Qualcomm");
    }
    if vendor_nvidia_re().is_match(d) {
        return Some("NVIDIA");
    }
    if vendor_amd_re().is_match(d) {
        return Some("AMD");
    }
    if vendor_intel_re().is_match(d) {
        return Some("Intel");
    }
    if vendor_apple_re().is_match(d) {
        return Some("Apple");
    }
    None
}

/// Entfernt `(TM)`/`(R)`/`®`/`™` und normalisiert Whitespace. Die Muster
/// scheitern sonst an Namen wie `Arc(TM) A770` oder `Radeon  Graphics`.
fn clean_name(desc: &str) -> String {
    let without_marks = tm_re().replace_all(desc, " ");
    whitespace_re()
        .replace_all(&without_marks, " ")
        .trim()
        .to_string()
}

/// Unterscheidet integrierte von diskreten GPUs (Ein-Argument-Aufruf).
///
/// Siehe [`is_integrated_for`] für die Zwei-Argument-Variante.
pub fn is_integrated(desc: &str) -> bool {
    classify_integrated(None, desc)
}

/// Unterscheidet integrierte von diskreten GPUs.
///
/// Erkennung läuft über Muster im Gerätenamen und ist damit
/// herstellerunabhängig; der (ggf. aus dem Namen abgeleitete) Hersteller
/// entscheidet nur noch im Fall "Muster sagt nichts" (Intel -> integriert,
/// sonst diskret).
///
/// `vendor` entspricht dem ersten Argument des JS-Aufrufs
/// `isIntegrated(vendor, desc)`; `None` bedeutet "nicht mitgeliefert" und
/// wird aus dem Namen abgeleitet.
pub fn is_integrated_for(vendor: Option<&str>, desc: &str) -> bool {
    classify_integrated(vendor, desc)
}

fn classify_integrated(vendor: Option<&str>, desc: &str) -> bool {
    let vendor = match vendor {
        Some(v) if !v.is_empty() => Some(v),
        _ => vendor_from_name(Some(desc)),
    };
    let name = clean_name(desc);
    // 1) Software-/Fallback-Adapter, virtuelle Grafiken und SoC-GPUs:
    //    geteilter Speicher.
    if software_gpu_re().is_match(&name) {
        return true;
    }
    // 2) eindeutig diskret (eigener VRAM)
    if discrete_name_re().is_match(&name) {
        return false;
    }
    // 3) eindeutig integriert
    if integrated_name_re().is_match(&name) {
        return true;
    }
    // 4) Apple M-Serie = Unified Memory, ältere Apple-Geräte mit dGPU nicht
    if vendor == Some("Apple") {
        return apple_m_re().is_match(&name);
    }
    // 5) Hersteller-Fallback: Intel baut fast nur iGPUs, Rest unbekannt -> diskret
    if vendor == Some("Intel") {
        return true;
    }
    false
}

/// Schätzt den typischen VRAM aus dem Gerätenamen — öffentliche API, Rückgabe
/// in GB oder `None` bei integrierten/unbekannten Namen.
///
/// Einheiten laut Doku: GB. Intern wird für Vergleiche mit `qwMemorySize`
/// [`estimate_vram_bytes_from_name`] verwendet.
pub fn estimate_vram_from_name(name: &str) -> Option<u32> {
    let n = clean_name(name);
    if n.is_empty() {
        return None;
    }
    // integrierte Grafik / Software-Adapter: kein eigener VRAM
    if shared_memory_name_re().is_match(&n) {
        return None;
    }
    // Explizite Größenangabe im Namen schlägt die Tabelle: sonst wird z. B. die
    // 16-GB-Variante der RTX 4060 Ti als 8 GB geschätzt.
    if let Some(caps) = explicit_gb_re().captures(&n) {
        let gb: u32 = caps[1].parse().unwrap_or(0);
        if (2..=96).contains(&gb) {
            return Some(gb);
        }
    }
    // Laptop-/Mobil-Varianten haben eigene Speichergrößen (eigene Tabelle)
    let mobile = mobile_name_re().is_match(&n);
    let entries = if mobile {
        table(VRAM_MOBILE_NAMES)
    } else {
        table(VRAM_NAMES)
    };
    for (pattern, gb) in entries {
        if pattern.is_match(&n) {
            return Some(*gb);
        }
    }
    None
}

/// Wie [`estimate_vram_from_name`], aber in Bytes (intern für
/// `qwMemorySize`-Vergleiche).
pub fn estimate_vram_bytes_from_name(name: &str) -> Option<u64> {
    estimate_vram_from_name(name).map(|gb| u64::from(gb) * 1024 * 1024 * 1024)
}

/// Ein Eintrag aus der Windows-Registry (`HardwareInformation.qwMemorySize`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryVramEntry {
    /// `driverDesc` aus der Registry — der Treibername, nicht immer der
    /// Gerätename aus WMI.
    pub driver_desc: String,
    /// Speichergröße in Bytes; `None` steht für einen unbrauchbaren Wert
    /// (im JS-Original `NaN`), der übersprungen wird.
    pub bytes: Option<u64>,
}

impl RegistryVramEntry {
    pub fn new(driver_desc: impl Into<String>, bytes: Option<u64>) -> Self {
        Self {
            driver_desc: driver_desc.into(),
            bytes,
        }
    }
}

/// Sucht zu einem GPU-Namen den passenden Registry-VRAM-Wert
/// (`HardwareInformation.qwMemorySize` ist ein QWORD und damit auch >4 GB
/// korrekt).
///
/// Auswahl deterministisch: erst der beste Namensrang (identischer
/// Treibername vor Namensvariante vor Modellnummer), bei gleichem Rang der
/// größte Speicherwert. Vorher gewann bei mehreren Treffern immer der größte
/// Wert — eine RTX 4060 bekam so den VRAM einer zusätzlich verbauten
/// 4060 Ti 16 GB.
pub fn pick_registry_vram(gpu_name: &str, entries: &[RegistryVramEntry]) -> Option<u64> {
    let name = gpu_name.trim().to_lowercase();
    if name.is_empty() || entries.is_empty() {
        return None;
    }
    let mut best_rank = 0u8;
    let mut best: Option<u64> = None;
    for entry in entries {
        let bytes = match entry.bytes {
            Some(b) if b > 0 => b,
            _ => continue,
        };
        let rank = registry_rank(&name, &entry.driver_desc);
        if rank == 0 {
            continue;
        }
        if rank > best_rank || (rank == best_rank && best.is_none_or(|b| bytes > b)) {
            best_rank = rank;
            best = Some(bytes);
        }
    }
    best
}

fn registry_rank(name: &str, driver_desc: &str) -> u8 {
    let d = driver_desc.trim().to_lowercase();
    if d.is_empty() {
        return 0;
    }
    if d == name {
        return 3; // identischer Treibername
    }
    if name.contains(&d) || d.contains(name) {
        return 2; // Namensvariante (Suffixe)
    }
    // Teiltreffer nur über die Modellnummer ("rtx 4090 24gb" ->
    // "nvidia geforce rtx 4090"); generische Herstellerwörter reichen dafür nicht.
    if let Some(caps) = registry_num_re().captures(&d) {
        let num = &caps[1];
        if num_token_re().find_iter(name).any(|m| m.as_str() == num) {
            return 1;
        }
    }
    0
}

/// Parst eine Zahl aus einer Systemtool-Ausgabe (`"16.384 MB"`, `"1,5 GHz"`).
///
/// Semantik wie `parseFloat(String(s).replace(',', '.').replace(/[^\d.]/g, ''))`
/// im Original: nur das erste Komma wird zum Dezimalpunkt, danach bleiben
/// ausschließlich Ziffern und Punkte stehen und `parseFloat` liest den
/// führenden Zahlenpräfix.
pub fn parse_number(s: Option<&str>) -> Option<f64> {
    let s = s?;
    let once = s.replacen(',', ".", 1);
    let cleaned: String = once
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut dots = 0;
    let mut head = String::new();
    for c in cleaned.chars() {
        if c == '.' {
            dots += 1;
            if dots > 1 {
                break;
            }
        }
        head.push(c);
    }
    let head = head.trim_end_matches('.');
    if head.is_empty() || head == "." {
        return None;
    }
    let parseable = if head.starts_with('.') {
        format!("0{head}")
    } else {
        head.to_string()
    };
    parseable.parse::<f64>().ok().filter(|v| v.is_finite())
}

/* ------------------------------------------------------------------ */
/* Aggregation + Empfehlung                                            */
/* ------------------------------------------------------------------ */

/// Formatiert eine Byte-Zahl wie `formatBytes` in der JS-App.
///
/// `None`, `0`, `NaN` und unendliche Werte ergeben `None`. Ab 100 in der
/// jeweiligen Einheit wird ganzzahlig gerundet, darunter mit einer
/// Nachkommastelle; die Einheiten sind binär (1024er-Schritte).
pub fn format_bytes(bytes: Option<f64>) -> Option<String> {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

    let mut v = bytes?;
    if v == 0.0 || !v.is_finite() {
        return None;
    }
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    let text = if v >= 100.0 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    };
    Some(format!("{text} {}", UNITS[unit]))
}

/// Gehört ein sysfs-Gerätepfad zur lspci-Adresse?
///
/// sysfs liefert die Adresse mit Domain (`0000:03:00.0`), lspci meist ohne
/// (`03:00.0`). Fehlende oder leere Angaben ergeben `false`.
pub fn pci_address_matches(device_path: Option<&str>, lspci_address: Option<&str>) -> bool {
    let addr = lspci_address.unwrap_or("").to_lowercase();
    let addr = addr.trim();
    if addr.is_empty() {
        return false;
    }
    let path = device_path.unwrap_or("").to_lowercase();
    let base = path.rsplit('/').next().unwrap_or("");

    // Wie `/^[0-9a-f]{4}:/`: nur eine exakt vierteilige Hex-Domain abschneiden.
    let bytes = base.as_bytes();
    let short =
        if bytes.len() >= 5 && bytes[4] == b':' && bytes[..4].iter().all(u8::is_ascii_hexdigit) {
            &base[5..]
        } else {
            base
        };

    short == addr || base == addr
}

/// Für die Backend-Empfehlung relevante Hardware-Merkmale.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HardwareSummary {
    /// Hersteller der erkannten GPUs (`NVIDIA`, `AMD`, `Intel`, `Apple`, …).
    pub gpu_vendors: Vec<String>,
    /// Hersteller der erkannten NPUs (z. B. `Intel`).
    pub npu_vendors: Vec<String>,
    /// ROCm ist auf dem System nutzbar (nur unter Linux relevant).
    pub has_rocm: bool,
}

impl HardwareSummary {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn gpu(mut self, vendor: impl Into<String>) -> Self {
        self.gpu_vendors.push(vendor.into());
        self
    }

    #[must_use]
    pub fn npu(mut self, vendor: impl Into<String>) -> Self {
        self.npu_vendors.push(vendor.into());
        self
    }

    #[must_use]
    pub fn rocm(mut self, available: bool) -> Self {
        self.has_rocm = available;
        self
    }
}

/// Ein vorgeschlagenes Backend.
///
/// `reason` ist ein i18n-Schlüssel (`reason.<plattform>.<variante>`), den die
/// Oberfläche übersetzt — der Kern kennt keine Anzeigetexte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendCandidate {
    pub id: &'static str,
    pub reason: &'static str,
    pub priority: u32,
    pub experimental: bool,
}

/// Ergebnis von [`recommend_backend`]: die erste Wahl plus alle Alternativen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendRecommendation {
    pub primary: &'static str,
    pub candidates: Vec<BackendCandidate>,
}

fn candidate(
    id: &'static str,
    reason: &'static str,
    priority: u32,
    experimental: bool,
) -> BackendCandidate {
    BackendCandidate {
        id,
        reason,
        priority,
        experimental,
    }
}

/// Empfiehlt Ausführungs-Backends aus den erkannten Geräten.
///
/// Die Reihenfolge der Kandidaten ist die Empfehlung: nach Priorität
/// absteigend sortiert (stabil) und je `id` auf den höchsten Eintrag
/// reduziert. `platform` und `arch` entsprechen `process.platform` bzw.
/// `process.arch` der JS-App.
#[must_use]
pub fn recommend_backend(
    hw: &HardwareSummary,
    platform: &str,
    arch: &str,
) -> BackendRecommendation {
    let has = |vendor: &str| hw.gpu_vendors.iter().any(|g| g == vendor);
    let has_nvidia = has("NVIDIA");
    let has_amd = has("AMD");
    let has_intel_gpu = has("Intel");
    let has_apple = has("Apple");
    let intel_npu = hw.npu_vendors.iter().any(|n| n == "Intel");

    let mut candidates: Vec<BackendCandidate> = Vec::new();

    if platform == "darwin" {
        candidates.push(if arch == "arm64" || has_apple {
            candidate("macos-arm64", "reason.darwin.apple", 100, false)
        } else {
            candidate("macos-x64", "reason.darwin.intel", 80, false)
        });
        let primary = candidates[0].id;
        return BackendRecommendation {
            primary,
            candidates,
        };
    }

    if platform == "win32" {
        if has_nvidia {
            candidates.push(candidate(
                "win-cuda-12.4",
                "reason.win.nvidiaCuda",
                100,
                false,
            ));
            candidates.push(candidate(
                "win-vulkan",
                "reason.win.vulkanNvidia",
                60,
                false,
            ));
        }
        if has_amd {
            candidates.push(candidate("win-vulkan", "reason.win.amdVulkan", 100, false));
            candidates.push(candidate("win-rocm", "reason.win.amdRocm", 40, true));
        }
        if has_intel_gpu {
            candidates.push(candidate("win-vulkan", "reason.win.intelVulkan", 90, false));
            if intel_npu {
                candidates.push(candidate("win-openvino", "reason.win.intelNpu", 30, true));
            }
        }
        if !has_nvidia && !has_amd && !has_intel_gpu {
            candidates.push(candidate("win-cpu-x64", "reason.win.noGpu", 50, false));
        }
        if arch == "arm64" {
            candidates.push(candidate("win-cpu-arm64", "reason.win.armCpu", 70, false));
            candidates.push(candidate(
                "win-vulkan-arm64",
                "reason.win.armVulkan",
                60,
                false,
            ));
        }
        if !has_nvidia {
            candidates.push(candidate(
                "win-cuda-12.4",
                "reason.win.cudaOption",
                10,
                false,
            ));
        }
        if has_nvidia {
            candidates.push(candidate(
                "win-cpu-x64",
                "reason.win.cpuFallback",
                20,
                false,
            ));
        }
    }

    if platform == "linux" {
        if has_nvidia {
            candidates.push(candidate(
                "linux-cuda-12.8",
                "reason.linux.nvidiaCuda",
                100,
                false,
            ));
            candidates.push(candidate(
                "linux-vulkan",
                "reason.linux.vulkanNvidia",
                60,
                false,
            ));
        }
        if has_amd {
            if hw.has_rocm {
                candidates.push(candidate("linux-rocm", "reason.linux.amdRocm", 100, false));
            } else {
                candidates.push(candidate(
                    "linux-vulkan",
                    "reason.linux.amdVulkan",
                    95,
                    false,
                ));
            }
        }
        if has_intel_gpu {
            candidates.push(candidate(
                "linux-vulkan",
                "reason.linux.intelVulkan",
                90,
                false,
            ));
            candidates.push(candidate(
                "linux-sycl-fp16",
                "reason.linux.intelSycl",
                40,
                true,
            ));
            if intel_npu {
                candidates.push(candidate(
                    "linux-openvino",
                    "reason.linux.intelNpu",
                    30,
                    true,
                ));
            }
        }
        if !has_nvidia && !has_amd && !has_intel_gpu {
            candidates.push(candidate("linux-cpu", "reason.linux.noGpu", 50, false));
        }
        if has_nvidia || has_amd {
            candidates.push(candidate(
                "linux-cpu",
                "reason.linux.cpuFallback",
                20,
                false,
            ));
        }
        if arch == "arm64" {
            candidates.push(candidate(
                "linux-cpu-arm64",
                "reason.linux.armCpu",
                80,
                false,
            ));
            candidates.push(candidate(
                "linux-vulkan-arm64",
                "reason.linux.armVulkan",
                60,
                false,
            ));
        }
    }

    if candidates.is_empty() {
        let id = if platform == "win32" {
            "win-cpu-x64"
        } else {
            "linux-cpu"
        };
        candidates.push(candidate(id, "reason.fallback", 10, false));
    }

    // Wie `Array.prototype.sort` (stabil): höhere Priorität zuerst.
    candidates.sort_by_key(|c| std::cmp::Reverse(c.priority));

    // Gleiche `id` behält den zuerst genannten, also den höchstprioren Eintrag.
    let mut unique: Vec<BackendCandidate> = Vec::with_capacity(candidates.len());
    for c in candidates {
        if unique.iter().any(|u| u.id == c.id) {
            continue;
        }
        unique.push(c);
    }

    let primary = unique[0].id;
    BackendRecommendation {
        primary,
        candidates: unique,
    }
}

#[cfg(test)]
mod aggregation_tests {
    use super::*;

    fn gpus(vendors: &[&str]) -> HardwareSummary {
        let mut hw = HardwareSummary::new();
        for v in vendors {
            hw = hw.gpu(*v);
        }
        hw
    }

    #[test]
    fn format_bytes_uses_binary_units() {
        assert_eq!(
            format_bytes(Some(1_073_741_824.0)).as_deref(),
            Some("1.0 GB")
        );
        assert_eq!(format_bytes(Some(1536.0)).as_deref(), Some("1.5 KB"));
        assert_eq!(format_bytes(None), None);
    }

    #[test]
    fn format_bytes_rejects_zero_and_non_finite() {
        assert_eq!(format_bytes(Some(0.0)), None);
        assert_eq!(format_bytes(Some(f64::NAN)), None);
        assert_eq!(format_bytes(Some(f64::INFINITY)), None);
        assert_eq!(format_bytes(Some(12.0)).as_deref(), Some("12.0 B"));
        assert_eq!(format_bytes(Some(512.0)).as_deref(), Some("512 B"));
        // Ab 100 ganzzahlig statt mit Nachkommastelle.
        assert_eq!(format_bytes(Some(104_857_600.0)).as_deref(), Some("100 MB"));
    }

    const CARD: &str = "/sys/devices/pci0000:00/0000:00:03.1/0000:03:00.0";

    #[test]
    fn pci_address_matches_with_and_without_domain() {
        assert!(pci_address_matches(Some(CARD), Some("03:00.0")));
        assert!(pci_address_matches(Some(CARD), Some("0000:03:00.0")));
        assert!(!pci_address_matches(Some(CARD), Some("01:00.0")));
        assert!(!pci_address_matches(Some(CARD), Some("")));
        assert!(!pci_address_matches(Some(""), Some("03:00.0")));
        assert!(!pci_address_matches(None, None));
    }

    #[test]
    fn nvidia_on_windows_recommends_cuda() {
        let rec = recommend_backend(&gpus(&["NVIDIA"]), "win32", "x64");
        assert_eq!(rec.primary, "win-cuda-12.4");
        assert!(
            rec.candidates.iter().any(|c| c.id == "win-vulkan"),
            "Vulkan als Alternative"
        );
    }

    #[test]
    fn amd_on_windows_prefers_vulkan_with_experimental_rocm() {
        let hw = gpus(&["AMD"]).rocm(true);
        let rec = recommend_backend(&hw, "win32", "x64");
        assert_eq!(rec.primary, "win-vulkan");
        let rocm = rec.candidates.iter().find(|c| c.id == "win-rocm");
        assert!(
            rocm.is_some_and(|c| c.experimental),
            "ROCm ist experimentell"
        );
    }

    #[test]
    fn amd_on_linux_uses_rocm_only_when_available() {
        let with = recommend_backend(&gpus(&["AMD"]).rocm(true), "linux", "x64");
        assert_eq!(with.primary, "linux-rocm");
        let without = recommend_backend(&gpus(&["AMD"]).rocm(false), "linux", "x64");
        assert_eq!(without.primary, "linux-vulkan");
    }

    #[test]
    fn apple_silicon_gets_native_build() {
        let rec = recommend_backend(&gpus(&["Apple"]), "darwin", "arm64");
        assert_eq!(rec.primary, "macos-arm64");
    }

    #[test]
    fn intel_mac_gets_x64_build() {
        let rec = recommend_backend(&gpus(&["Intel"]), "darwin", "x64");
        assert_eq!(rec.primary, "macos-x64");
    }

    #[test]
    fn linux_without_gpu_falls_back_to_cpu() {
        let rec = recommend_backend(&HardwareSummary::new(), "linux", "x64");
        assert_eq!(rec.primary, "linux-cpu");
    }

    #[test]
    fn intel_npu_offers_experimental_openvino_behind_the_gpu() {
        let hw = gpus(&["Intel"]).npu("Intel");
        let rec = recommend_backend(&hw, "win32", "x64");
        assert_eq!(rec.primary, "win-vulkan");
        let ov = rec.candidates.iter().find(|c| c.id == "win-openvino");
        assert!(
            ov.is_some_and(|c| c.experimental),
            "OpenVINO wird als experimentelle Option gelistet"
        );
    }

    #[test]
    fn duplicate_backend_ids_keep_the_highest_priority_reason() {
        // AMD und Intel erzeugen beide `win-vulkan`; AMD (100) gewinnt gegen Intel (90).
        let rec = recommend_backend(&gpus(&["AMD", "Intel"]), "win32", "x64");
        let vulkan: Vec<_> = rec
            .candidates
            .iter()
            .filter(|c| c.id == "win-vulkan")
            .collect();
        assert_eq!(vulkan.len(), 1, "Vulkan steht genau einmal in der Liste");
        assert_eq!(vulkan[0].priority, 100);
        assert_eq!(vulkan[0].reason, "reason.win.amdVulkan");
    }

    #[test]
    fn unknown_platform_uses_the_generic_fallback() {
        let rec = recommend_backend(&gpus(&["NVIDIA"]), "freebsd", "x64");
        assert_eq!(rec.primary, "linux-cpu");
        assert_eq!(rec.candidates[0].reason, "reason.fallback");
        assert_eq!(rec.candidates.len(), 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;

    fn entry(desc: &str, gb: u64) -> RegistryVramEntry {
        RegistryVramEntry::new(desc, Some(gb * GB))
    }

    /// [Quelle, Gerätename, erwartet integriert?] — echte Gerätenamen, wie sie
    /// auf Zielsystemen auftauchen:
    ///   - Windows: `wmic path win32_VideoController get name` / WMI-DriverDesc
    ///   - Linux:   `lspci -nn` bzw. `lspci -nnk` (VGA compatible controller)
    ///   - macOS:   `system_profiler SPDisplaysDataType` (Chipset-Modell)
    const FIXTURES: &[(&str, &str, bool)] = &[
        // ---------- Windows/WMI: Intel ----------
        ("wmic", "Intel(R) UHD Graphics 770", true),
        ("wmic", "Intel(R) UHD Graphics 630", true),
        ("wmic", "Intel(R) Iris(R) Xe Graphics", true),
        ("wmic", "Intel(R) HD Graphics 530", true),
        ("wmic", "Intel(R) Arc(TM) Graphics", true), // Meteor-Lake-iGPU
        ("wmic", "Intel(R) Arc(TM) 140V Graphics", true), // Lunar-Lake-iGPU
        ("wmic", "Intel(R) Arc(TM) A770 Graphics", false), // dGPU trotz "Graphics"
        ("wmic", "Intel(R) Arc(TM) B580 Graphics", false),
        // ---------- Windows/WMI: AMD ----------
        ("wmic", "AMD Radeon(TM) Graphics", true), // Zen-APU ohne Modellnummer
        ("wmic", "AMD Radeon(TM) 780M Graphics", true),
        ("wmic", "AMD Radeon 610M", true),
        ("wmic", "AMD Radeon 680M", true),
        ("wmic", "AMD Radeon 880M", true),
        ("wmic", "AMD Radeon RX 7900 XTX", false),
        ("wmic", "AMD Radeon HD 7970", false), // altes "HD" ist diskret, nicht Intels HD
        // ---------- Windows/WMI: NVIDIA ----------
        ("wmic", "NVIDIA GeForce RTX 4090", false),
        ("wmic", "NVIDIA GeForce RTX 3060 Laptop GPU", false),
        ("wmic", "NVIDIA GeForce GTX 1650", false),
        // ---------- Windows: virtuelle/Software-Adapter ----------
        ("wmic", "Microsoft Basic Display Adapter", true),
        ("wmic", "Microsoft Basic Render Driver", true),
        ("wmic", "VMware SVGA II Adapter", true),
        ("wmic", "VirtualBox Graphics Adapter", true),
        ("wmic", "Red Hat QXL controller", true),
        ("wmic", "Microsoft Hyper-V Video", true),
        // ---------- Linux: lspci -nn ----------
        (
            "lspci",
            "Intel Corporation AlderLake-S GT1 [UHD Graphics 770] [8086:4680] (rev 0c)",
            true,
        ),
        (
            "lspci",
            "Intel Corporation Raptor Lake-P [Iris Xe Graphics] (rev 04)",
            true,
        ),
        ("lspci", "Intel Corporation DG2 [Arc A770] (rev 08)", false),
        (
            "lspci",
            "Advanced Micro Devices, Inc. [AMD/ATI] Phoenix1 [Radeon 780M] (rev c1)",
            true,
        ),
        (
            "lspci",
            "Advanced Micro Devices, Inc. [AMD/ATI] Rembrandt [Radeon 680M] (rev c8)",
            true,
        ),
        (
            "lspci",
            "Advanced Micro Devices, Inc. [AMD/ATI] Renoir (rev c6)",
            true,
        ), // nur Codename
        (
            "lspci",
            "Advanced Micro Devices, Inc. [AMD/ATI] Cezanne [Radeon Vega Series / Radeon Vega Mobile Series]",
            true,
        ),
        (
            "lspci",
            "Advanced Micro Devices, Inc. [AMD/ATI] Strix1 [Radeon 890M] (rev 01)",
            true,
        ),
        (
            "lspci",
            "Advanced Micro Devices, Inc. [AMD/ATI] Navi 31 [Radeon RX 7900 XT] (rev c8)",
            false,
        ),
        (
            "lspci",
            "Advanced Micro Devices, Inc. [AMD/ATI] Vega 20 [Radeon Pro VII]",
            false,
        ),
        (
            "lspci",
            "Advanced Micro Devices, Inc. [AMD/ATI] Cape Verde PRO [Radeon HD 7750/8740 / R7 250E]",
            false,
        ),
        (
            "lspci",
            "NVIDIA Corporation AD102 [GeForce RTX 4090] (rev a1)",
            false,
        ),
        (
            "lspci",
            "NVIDIA Corporation GA104 [GeForce RTX 3070 Ti] (rev a1)",
            false,
        ),
        ("lspci", "Intel Corporation HD Graphics 620 (rev 02)", true),
        // ---------- macOS / SoC ----------
        ("system_profiler", "Apple M1", true),
        ("system_profiler", "Apple M2 Pro", true),
        ("system_profiler", "Apple M3 Max", true),
        ("wmic", "Qualcomm(R) Adreno(TM) 680 GPU", true),
        // ---------- Offscreen-Software-Renderer ----------
        ("glxinfo", "llvmpipe (LLVM 15.0.7, 256 bits)", true),
    ];

    #[test]
    fn f5_is_integrated_classifies_real_lspci_wmic_names() {
        let mut falsch: Vec<String> = Vec::new();
        for (quelle, name, erwartet) in FIXTURES {
            // Produktionsaufruf (vendor, desc) und der Ein-Argument-Aufruf
            // müssen dasselbe Ergebnis liefern — letzterer war vor F5 immer
            // false.
            let mit_vendor = is_integrated_for(vendor_from_name(Some(name)), name);
            let ohne_vendor = is_integrated(name);
            if mit_vendor != *erwartet || ohne_vendor != *erwartet {
                falsch.push(format!(
                    "{quelle}: \"{name}\" -> erwartet {erwartet}, erhalten {mit_vendor}/{ohne_vendor}"
                ));
            }
        }
        assert!(
            falsch.is_empty(),
            "Fehlklassifikationen:\n{}",
            falsch.join("\n")
        );
    }

    #[test]
    fn f5_the_three_audit_evidence_cases_are_answered() {
        // Vor dem Fix lieferten alle drei false, weil das Argument als
        // Hersteller gelesen wurde (electron/hardware.js: isIntegrated).
        assert!(is_integrated("Intel(R) UHD Graphics 770"));
        assert!(is_integrated("AMD Radeon 780M"));
        assert!(is_integrated("Microsoft Basic Display Adapter"));
        // Gegenprobe: eine echte dGPU bleibt diskret.
        assert!(!is_integrated("NVIDIA GeForce RTX 4090"));
    }

    #[test]
    fn f5_vendor_from_name_derives_the_vendor() {
        assert_eq!(
            vendor_from_name(Some("Intel(R) UHD Graphics 770")),
            Some("Intel")
        );
        assert_eq!(
            vendor_from_name(Some("AMD Radeon(TM) 780M Graphics")),
            Some("AMD")
        );
        assert_eq!(
            vendor_from_name(Some("NVIDIA GeForce RTX 4090")),
            Some("NVIDIA")
        );
        assert_eq!(vendor_from_name(Some("Apple M2 Pro")), Some("Apple"));
        assert_eq!(
            vendor_from_name(Some("Qualcomm(R) Adreno(TM) 680 GPU")),
            Some("Qualcomm")
        );
        // Unbekannt bleibt unbekannt (kein Raten).
        assert_eq!(
            vendor_from_name(Some("Microsoft Basic Display Adapter")),
            None
        );
        assert_eq!(vendor_from_name(Some("")), None);
        assert_eq!(vendor_from_name(None), None);
    }

    #[test]
    fn f5_estimate_vram_returns_gb_publicly_and_bytes_internally() {
        // Audit-Beleg: vorher 25769803776 (Bytes) statt 24 GB.
        assert_eq!(estimate_vram_from_name("NVIDIA GeForce RTX 4090"), Some(24));
        assert_eq!(estimate_vram_from_name("RTX 4090"), Some(24));
        assert_eq!(
            estimate_vram_bytes_from_name("NVIDIA GeForce RTX 4090"),
            Some(24 * GB)
        );
        // Audit-Beleg: Laptop-Name lieferte vorher null.
        assert_eq!(
            estimate_vram_from_name("NVIDIA GeForce RTX 4090 Laptop GPU"),
            Some(16)
        );
        assert_eq!(
            estimate_vram_bytes_from_name("NVIDIA GeForce RTX 4090 Laptop GPU"),
            Some(16 * GB)
        );
        // iGPUs und virtuelle Adapter haben keinen eigenen VRAM.
        for (_, name, integriert) in FIXTURES {
            if !*integriert {
                continue;
            }
            assert_eq!(
                estimate_vram_from_name(name),
                None,
                "iGPU mit VRAM-Schätzung: {name}"
            );
        }
    }

    #[test]
    fn f5_pick_registry_vram_is_deterministic() {
        // Audit-Beleg: 24-GB- und 8-GB-Eintrag zur selben Karte -> vorher null.
        let doppelt = [
            entry("NVIDIA GeForce RTX 4090", 24),
            entry("NVIDIA GeForce RTX 4090", 8),
        ];
        assert_eq!(
            pick_registry_vram("NVIDIA GeForce RTX 4090", &doppelt),
            Some(24 * GB)
        );
        // Reihenfolge der Einträge ändert das Ergebnis nicht.
        let umgedreht: Vec<RegistryVramEntry> = doppelt.iter().rev().cloned().collect();
        assert_eq!(
            pick_registry_vram("NVIDIA GeForce RTX 4090", &umgedreht),
            Some(24 * GB)
        );
        // Namensrang schlägt Größe: die 4060 bekommt nicht den VRAM der 4060 Ti.
        let gemischt = [
            entry("NVIDIA GeForce RTX 4060 Ti", 16),
            entry("NVIDIA GeForce RTX 4060", 8),
        ];
        assert_eq!(
            pick_registry_vram("NVIDIA GeForce RTX 4060", &gemischt),
            Some(8 * GB)
        );
        // Treibername mit Suffix ("(Desktop)", "24GB") findet den Basiseintrag.
        assert_eq!(
            pick_registry_vram(
                "NVIDIA GeForce RTX 4070 (Desktop)",
                &[entry("NVIDIA GeForce RTX 4070", 12)]
            ),
            Some(12 * GB)
        );
        assert_eq!(
            pick_registry_vram(
                "NVIDIA GeForce RTX 4090 24GB",
                &[entry("NVIDIA GeForce RTX 4090", 24)]
            ),
            Some(24 * GB)
        );
        // Kein Treffer / unbrauchbare Einträge -> null (kein Zufallswert).
        assert_eq!(
            pick_registry_vram("AMD Radeon(TM) Graphics", &gemischt),
            None
        );
        assert_eq!(pick_registry_vram("NVIDIA GeForce RTX 4060", &[]), None);
        assert_eq!(
            pick_registry_vram(
                "NVIDIA GeForce RTX 4060",
                &[RegistryVramEntry::new("NVIDIA GeForce RTX 4060", None)]
            ),
            None
        );
        assert_eq!(pick_registry_vram("", &doppelt), None);
        assert_eq!(pick_registry_vram("   ", &doppelt), None);
    }
}
