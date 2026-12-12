//! hardware.rs — plattformübergreifende Hardware-Erkennung für ModelHarbor.
//!
//! Port von `electron/hardware.js`. Enthalten sind die reinen Helfer
//! (Hersteller-/VRAM-/Integriert-Erkennung), die injizierbaren Sonden
//! (`CommandRunner`, `FsProbe`, `OsProbe`), `detect_linux()`,
//! `detect_windows()`, `detect_mac()` sowie `scan_hardware()` samt
//! Modell-Budget und die Backend-Empfehlung.
//!
//! `node`/`electron` aus dem JS-Basisobjekt fehlen: das sind Versionen der
//! Electron-Shell, keine Hardware.
//!
//! `detect()` wählt die Plattform wie das Original; alles außer
//! `linux`/`win32`/`darwin` liefert einen Fehler, den `scan_hardware` wie das
//! `try/catch` im Original in eine Notiz verwandelt.
//!
//! Abweichung mit Absicht: Notizen (`hw.*`) und Empfehlungsgründe werden als
//! i18n-Schlüssel plus Parameter ausgegeben statt als fertiger Satz — der Kern
//! kennt keine UI-Sprache. `ui/i18n.js` bleibt die eine Textquelle.
//!
//! Sicherheitsannahme wie im JS-Original: Die erkannten Werte sind nur
//! Vorschläge für Backend-/Offload-Entscheidungen, keine Vertrauensgrenze —
//! alles, was daraus in Dateipfade oder Prozessargumente fließt, muss weiter
//! durch `crate::paths` laufen.

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Serialize;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BackendCandidate {
    pub id: &'static str,
    pub reason: &'static str,
    pub priority: u32,
    pub experimental: bool,
}

/// Ergebnis von [`recommend_backend`]: die erste Wahl plus alle Alternativen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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

/* ------------------------------------------------------------------ */
/* Injizierbare Sonden: Kommandos, Dateisystem, OS                     */
/* ------------------------------------------------------------------ */

/// Ergebnis von `run(cmd, args)` aus dem JS-Original.
///
/// `Some` ist ein erfolgreich beendeter Prozess samt stdout (auch leer),
/// `None` jeder Fehlerfall: Startfehler, Exit ungleich 0, Timeout. stderr wird
/// wie im Original verworfen — die Aufrufer prüfen nur Erfolg und Inhalt.
pub trait CommandRunner {
    fn run(&self, cmd: &str, args: &[&str]) -> Option<String>;

    /// Wie [`CommandRunner::run`], aber mit eigenem Zeitlimit. Das Original
    /// startet `powershell.exe` mit 15 s und `system_profiler` mit 20 s statt
    /// der 6 s der übrigen Aufrufe. Die Vorgabe nimmt das Limit der Sonde,
    /// damit Test-Doubles nur `run` überschreiben müssen.
    fn run_with_timeout(&self, cmd: &str, args: &[&str], _timeout: Duration) -> Option<String> {
        self.run(cmd, args)
    }
}

/// Kommandos mit den Grenzen von `execFile(..., { timeout: 6000, maxBuffer: 8 MiB })`.
#[derive(Debug, Clone)]
pub struct SystemCommandRunner {
    timeout: Duration,
    max_output: usize,
}

impl Default for SystemCommandRunner {
    fn default() -> Self {
        Self {
            timeout: Duration::from_millis(6000),
            max_output: 8 * 1024 * 1024,
        }
    }
}

impl SystemCommandRunner {
    /// Wie im Original: 6 s Frist je Aufruf, Ausgabe auf 8 MiB gekappt.
    #[must_use]
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            ..Self::default()
        }
    }
}

impl CommandRunner for SystemCommandRunner {
    fn run(&self, cmd: &str, args: &[&str]) -> Option<String> {
        self.run_with_timeout(cmd, args, self.timeout)
    }

    fn run_with_timeout(&self, cmd: &str, args: &[&str], timeout: Duration) -> Option<String> {
        use std::process::{Command, Stdio};

        let mut child = Command::new(cmd)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdout = child.stdout.take()?;

        // Eigener Leser-Thread: sonst blockiert der Kindprozess, sobald der
        // Pipe-Puffer voll ist, und die Frist greift nie.
        let max_output = self.max_output;
        let reader = std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            let _ = stdout.take(max_output as u64).read_to_end(&mut buf);
            buf
        });

        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if started.elapsed() >= timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        // Der Leser-Thread bleibt losgelassen: ein Enkelprozess
                        // (z. B. `sh -c sleep`) haelt die Pipe sonst noch offen
                        // und `join` wuerde die Frist wieder aufheben.
                        return None;
                    }
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        };

        let out = reader.join().ok()?;
        if !status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out).into_owned())
    }
}

/// Dateizugriff der Linux-Erkennung (`readFileSafe`, `readdirSync`,
/// `realpathSync`). Fehler werden wie im Original verschluckt: `None` bzw. leere
/// Liste statt Ausnahme.
pub trait FsProbe {
    /// Inhalt einer Datei, getrimmt (`readFileSafe`).
    fn read_trimmed(&self, path: &str) -> Option<String>;
    /// Einträge eines Ordners; unlesbare Ordner ergeben eine leere Liste.
    fn read_dir(&self, path: &str) -> Vec<String>;
    /// Aufgelöster Pfad (`fs.realpathSync`), `None` bei Fehlern.
    fn realpath(&self, path: &str) -> Option<String>;
}

/// Reale Dateisonden.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemFs;

impl FsProbe for SystemFs {
    fn read_trimmed(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(path)
            .ok()
            .map(|s| s.trim().to_string())
    }

    fn read_dir(&self, path: &str) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(path) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn realpath(&self, path: &str) -> Option<String> {
        std::fs::canonicalize(path)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }
}

/// Betriebssystem-Werte, die `scanHardware()` im Original aus `process` und dem
/// `os`-Modul zieht. Injizierbar, damit Tests keine reale Maschine brauchen.
pub trait OsProbe {
    /// `process.platform` (`linux`, `win32`, `darwin`, …).
    fn platform(&self) -> String;
    /// `process.arch` (`x64`, `arm64`, …).
    fn arch(&self) -> String;
    /// `os.release()`.
    fn release(&self) -> String;
    /// `os.type()` (`Linux`, `Darwin`, `Windows_NT`).
    fn os_type(&self) -> String;
    /// `os.cpus()` — ein Eintrag pro logischer CPU.
    fn cpu_models(&self) -> Vec<String>;
    /// `os.totalmem()`.
    fn total_mem_bytes(&self) -> u64;
    /// `os.freemem()`.
    fn free_mem_bytes(&self) -> u64;
}

/// Werte des laufenden Systems. Auf Linux kommen sie aus `/proc/cpuinfo`,
/// `/proc/meminfo` und `uname(2)`; andere Unix-Systeme fallen auf `sysconf(3)`
/// zurück, Windows auf `wmic`.
///
/// `node`/`electron` aus dem JS-Basisblock fehlen bewusst: das sind Versionen
/// der Electron-Shell, keine Hardware — die Shell liefert sie später selbst.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemOsProbe;

impl OsProbe for SystemOsProbe {
    fn platform(&self) -> String {
        platform_name().to_string()
    }

    fn arch(&self) -> String {
        arch_name().to_string()
    }

    fn release(&self) -> String {
        if let Some((_, release, _)) = uname_triplet() {
            return release;
        }
        #[cfg(windows)]
        {
            windows_release().unwrap_or_default()
        }
        #[cfg(not(windows))]
        {
            String::new()
        }
    }

    fn os_type(&self) -> String {
        if let Some((sysname, _, _)) = uname_triplet() {
            return sysname;
        }
        #[cfg(windows)]
        {
            "Windows_NT".to_string()
        }
        #[cfg(not(windows))]
        {
            String::new()
        }
    }

    fn cpu_models(&self) -> Vec<String> {
        #[cfg(target_os = "linux")]
        {
            let models = linux_cpu_models();
            if !models.is_empty() {
                return models;
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(model) = cmd_stdout("sysctl", &["-n", "machdep.cpu.brand_string"]) {
                let count = cmd_stdout("sysctl", &["-n", "hw.logicalcpu"])
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(1);
                return vec![model.trim().to_string(); count.max(1)];
            }
        }
        #[cfg(windows)]
        {
            let model = std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default();
            let count = std::env::var("NUMBER_OF_PROCESSORS")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(1);
            return vec![model; count.max(1)];
        }
        let count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        vec![String::new(); count]
    }

    fn total_mem_bytes(&self) -> u64 {
        #[cfg(target_os = "linux")]
        {
            if let Some(kb) = meminfo_kb("MemTotal") {
                return kb * 1024;
            }
        }
        #[cfg(unix)]
        {
            if let Some(bytes) = sysconf_bytes(libc::_SC_PHYS_PAGES) {
                return bytes;
            }
        }
        #[cfg(windows)]
        {
            if let Some((total, _)) = windows_meminfo() {
                return total;
            }
        }
        0
    }

    fn free_mem_bytes(&self) -> u64 {
        #[cfg(target_os = "linux")]
        {
            // `MemFree` zählt nur unbelegte Seiten; `os.freemem()` liefert auf
            // dieser Plattform den für Anwendungen verfügbaren Wert
            // (MemAvailable, sonst MemFree).
            if let Some(kb) = meminfo_kb("MemAvailable").or_else(|| meminfo_kb("MemFree")) {
                return kb * 1024;
            }
        }
        #[cfg(unix)]
        {
            if let Some(bytes) = sysconf_bytes(libc::_SC_AVPHYS_PAGES) {
                return bytes;
            }
        }
        #[cfg(windows)]
        {
            if let Some((_, free)) = windows_meminfo() {
                return free;
            }
        }
        0
    }
}

/// `process.platform`-Namen für `std::env::consts::OS`.
#[must_use]
pub fn platform_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        "solaris" | "illumos" => "sunos",
        other => other,
    }
}

/// `process.arch`-Namen für `std::env::consts::ARCH`.
#[must_use]
pub fn arch_name() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

/// `sysname`, `release`, `machine` aus `uname(2)`.
#[cfg(unix)]
fn uname_triplet() -> Option<(String, String, String)> {
    // SAFETY: `uname` füllt die Struktur vollständig, wenn es 0 zurückgibt.
    let mut buf = std::mem::MaybeUninit::<libc::utsname>::zeroed();
    let ok = unsafe { libc::uname(buf.as_mut_ptr()) } == 0;
    if !ok {
        return None;
    }
    // SAFETY: siehe oben — die Struktur ist jetzt initialisiert.
    let name = unsafe { buf.assume_init() };
    fn field(raw: &[libc::c_char]) -> String {
        let bytes: Vec<u8> = raw
            .iter()
            .take_while(|c| **c != 0)
            .map(|c| *c as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
    Some((
        field(&name.sysname),
        field(&name.release),
        field(&name.machine),
    ))
}

#[cfg(not(unix))]
fn uname_triplet() -> Option<(String, String, String)> {
    None
}

/// Ein Kommando starten und stdout holen (für die realen Sonden).
#[allow(dead_code)]
fn cmd_stdout(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `model name`-Zeilen aus `/proc/cpuinfo` (eine je logischer CPU).
#[cfg(target_os = "linux")]
fn linux_cpu_models() -> Vec<String> {
    let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") else {
        return Vec::new();
    };
    let mut models: Vec<String> = text
        .lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(key, _)| is_model_name_field(key))
        .map(|(_, value)| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect();
    if models.is_empty() {
        // ARM-Kerne nennen das Feld "Model"/"Processor"/"Hardware" — einmal
        // reicht, die Anzahl kommt aus `available_parallelism`.
        for key in ["Model", "Processor", "Hardware"] {
            if let Some(value) = text
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(k, _)| k.trim() == key)
                .map(|(_, v)| v.trim().to_string())
                .filter(|v| !v.is_empty())
            {
                let count = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(1);
                models = vec![value; count];
                break;
            }
        }
    }
    models
}

#[cfg(target_os = "linux")]
fn is_model_name_field(key: &str) -> bool {
    key.trim() == "model name"
}

/// Wert in kB aus `/proc/meminfo`.
#[cfg(target_os = "linux")]
fn meminfo_kb(key: &str) -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        if name.trim() != key {
            continue;
        }
        let digits: String = rest
            .trim()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        return digits.parse().ok();
    }
    None
}

/// Speichergröße über `sysconf(3)` (POSIX, ohne `/proc`).
#[cfg(unix)]
fn sysconf_bytes(pages: libc::c_int) -> Option<u64> {
    // SAFETY: `sysconf` ist nebenwirkungsfrei und liefert -1 bei Fehlern.
    let count = unsafe { libc::sysconf(pages) };
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if count <= 0 || page_size <= 0 {
        return None;
    }
    Some(count as u64 * page_size as u64)
}

/// `os.release()` auf Windows: Build-Nummer aus `cmd /C ver`
/// (`[Version 10.0.22631.4317]` -> `10.0.22631`).
#[cfg(windows)]
fn windows_release() -> Option<String> {
    let out = cmd_stdout("cmd", &["/C", "ver"])?;
    let version = out.split("[Version").nth(1)?.split(']').next()?.trim();
    let mut parts = version.split('.');
    let mut short = Vec::new();
    for _ in 0..3 {
        let Some(part) = parts.next() else { break };
        short.push(part);
    }
    if short.is_empty() {
        return None;
    }
    Some(short.join("."))
}

/// Gesamt- und freier Speicher über `wmic` (Werte in kB).
#[cfg(windows)]
fn windows_meminfo() -> Option<(u64, u64)> {
    let out = cmd_stdout(
        "wmic",
        &[
            "OS",
            "get",
            "TotalVisibleMemorySize,FreePhysicalMemory",
            "/format:list",
        ],
    )?;
    let mut total = None;
    let mut free = None;
    for line in out.lines() {
        if let Some(value) = line.strip_prefix("TotalVisibleMemorySize=") {
            total = value.trim().parse::<u64>().ok().map(|kb| kb * 1024);
        }
        if let Some(value) = line.strip_prefix("FreePhysicalMemory=") {
            free = value.trim().parse::<u64>().ok().map(|kb| kb * 1024);
        }
    }
    Some((total?, free?))
}

/* ------------------------------------------------------------------ */
/* Erkennungsergebnis                                                  */
/* ------------------------------------------------------------------ */

/// Ein Hinweis aus der Erkennung.
///
/// Das Original liefert hier bereits übersetzten Text (`i18n.t(...)`). Der
/// Rust-Kern kennt keine UI-Sprache und gibt deshalb den i18n-Schlüssel samt
/// Parametern weiter — dieselbe Entscheidung wie bei
/// [`BackendCandidate::reason`]. Klartext-Hinweise (fehlgeschlagene Erkennung)
/// bleiben einfache Strings, damit das JSON dort unverändert ist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HardwareNote {
    /// `hw.*`-Schlüssel aus `ui/i18n.js` plus Interpolationswerte.
    Key {
        key: &'static str,
        params: Vec<(&'static str, String)>,
    },
    /// Fertig formulierter Text.
    Text(String),
}

impl HardwareNote {
    #[must_use]
    pub fn key(key: &'static str, params: Vec<(&'static str, String)>) -> Self {
        Self::Key { key, params }
    }

    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }
}

impl serde::Serialize for HardwareNote {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            Self::Text(text) => serializer.serialize_str(text),
            Self::Key { key, params } => {
                let map: BTreeMap<&str, &str> =
                    params.iter().map(|(k, v)| (*k, v.as_str())).collect();
                let mut out = serializer.serialize_map(Some(2))?;
                out.serialize_entry("key", key)?;
                out.serialize_entry("params", &map)?;
                out.end()
            }
        }
    }
}

/// Eine erkannte GPU.
///
/// Feldnamen wie im Original; `vramGB`/`vramLabel` werden erst beim Zusammenbau
/// in [`scan_hardware`] gefüllt und sind bei der reinen Erkennung `None`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub vendor: String,
    pub name: String,
    pub vram_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_free_bytes: Option<u64>,
    pub driver: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compute_cap: Option<String>,
    pub source: String,
    pub discrete: bool,
    pub backends: Vec<String>,
    /// Nur Windows und macOS: `vramSource`/`vramApprox` kennt das Original nur
    /// dort (`wmi`, `registry`, `estimate` bzw. „VRAM nicht belegt“).
    ///
    /// Abweichung mit Absicht: das Original schreibt bei fehlender Quelle
    /// `"vramSource": null`, hier entfällt der Schlüssel dann ganz — beide
    /// Leser behandeln `null` und „fehlt“ gleich.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_approx: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_source: Option<String>,
    /// Nur macOS: geteilter Systemspeicher (Apple Silicon) und Metal-Support.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unified_memory: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metal: Option<bool>,
    #[serde(rename = "vramGB", serialize_with = "opt_number")]
    pub vram_gb: Option<f64>,
    pub vram_label: Option<String>,
}

/// Eine erkannte NPU.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NpuInfo {
    pub vendor: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub pci_id: Option<String>,
    pub usable_by: String,
}

/// Ergebnis einer Plattform-Erkennung (`detectLinux`/`detectWindows`/`detectMac`).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedInfo {
    pub gpus: Vec<GpuInfo>,
    pub npus: Vec<NpuInfo>,
    pub notes: Vec<HardwareNote>,
    pub has_rocm: bool,
    pub vulkan_devices: Vec<String>,
    pub has_npu: bool,
    /// Nur macOS (`scanHardware`-Antwort): geteilter Speicher und die von
    /// `sysctl` gelesene Speichergröße. Linux und Windows lassen beide Felder
    /// weg, wie im Original.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unified_memory: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_bytes: Option<u64>,
}

/// Ergebnis von [`scan_hardware`] — das flache Objekt, das `scanHardware()`
/// zurückgibt.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareScan {
    pub platform: String,
    pub arch: String,
    pub os_version: String,
    pub os_name: String,
    pub cpu_model: String,
    pub cpu_cores: usize,
    pub total_mem_bytes: u64,
    pub free_mem_bytes: u64,
    pub gpus: Vec<GpuInfo>,
    pub npus: Vec<NpuInfo>,
    pub notes: Vec<HardwareNote>,
    pub has_rocm: bool,
    pub vulkan_devices: Vec<String>,
    pub has_npu: bool,
    #[serde(rename = "totalMemGB", serialize_with = "number")]
    pub total_mem_gb: f64,
    #[serde(rename = "freeMemGB", serialize_with = "number")]
    pub free_mem_gb: f64,
    pub recommendation: BackendRecommendation,
    #[serde(rename = "modelBudgetGB", serialize_with = "number")]
    pub model_budget_gb: f64,
    pub model_budget_source: String,
    /// Nur macOS: aus `detectMac()` durchgereicht (geteilter Speicher,
    /// Speichergröße laut `sysctl`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unified_memory: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_bytes: Option<u64>,
}

/// Serialisiert Zahlen wie `JSON.stringify`: `24.0` wird `24`, nicht `24.0`.
fn number<S: serde::Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        serializer.serialize_i64(*value as i64)
    } else {
        serializer.serialize_f64(*value)
    }
}

fn opt_number<S: serde::Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(v) => number(v, serializer),
        None => serializer.serialize_none(),
    }
}

/// Fehler der Plattform-Erkennung.
///
/// Tritt nur für Plattformen auf, die weder Linux, Windows noch macOS sind —
/// das Original fällt dort auf die Linux-Erkennung zurück, hier entsteht
/// stattdessen eine Notiz (siehe [`scan_hardware`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectError {
    UnsupportedPlatform(String),
}

impl DetectError {
    /// Text, der wie im Original hinter „Hardware-Erkennung teilweise
    /// fehlgeschlagen: “ steht.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::UnsupportedPlatform(platform) => {
                format!("{platform} wird nicht unterstützt")
            }
        }
    }
}

impl std::fmt::Display for DetectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for DetectError {}

/* ------------------------------------------------------------------ */
/* Linux-Erkennung                                                     */
/* ------------------------------------------------------------------ */

regex_static!(
    lspci_line_re,
    r"(?i)^([0-9a-f:.]+)\s+(VGA compatible controller|3D controller|Display controller|Processing accelerators?)\s*(?:\[[0-9a-f]+\])?:\s*(.+?)\s*\[([0-9a-f]{4}):([0-9a-f]{4})\]"
);
regex_static!(vulkan_device_re, r"deviceName\s*=\s*(.+)$");
regex_static!(device_only_re, r"(?i)^device$");
regex_static!(drm_card_re, r"^card\d+$");

const BYTES_PER_GB: f64 = 1024.0 * 1024.0 * 1024.0;

fn round_tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn bytes_to_gb(bytes: u64) -> f64 {
    round_tenth(bytes as f64 / BYTES_PER_GB)
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value.filter(|v| !v.is_empty()).map(str::to_string)
}

/// Megabytes in Bytes (`Math.round(mb * 1024 * 1024)`).
fn mb_to_bytes(megabytes: Option<f64>) -> Option<u64> {
    megabytes.map(|mb| (mb * 1024.0 * 1024.0).round().max(0.0) as u64)
}

/// `parseInt(s, 10)`: führende Ziffern, sonst `None`.
///
/// `NaN` im Original wird hier zu `None`, weil ein unbrauchbarer sysfs-Wert
/// sonst als VRAM durchginge (`NaN` ist in JS falsy — das Ergebnis bleibt
/// gleich, nur explizit).
fn parse_int_prefix(s: &str) -> Option<u64> {
    let digits: String = s.trim().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// GPU mit dem größten VRAM; bei Gleichstand gewinnt der erste Eintrag
/// (`sort` ist stabil, `[0]` ist der erste Treffer).
fn largest_by_vram<'a, I: Iterator<Item = &'a GpuInfo>>(mut iter: I) -> Option<&'a GpuInfo> {
    let mut best: Option<&GpuInfo> = None;
    for gpu in iter.by_ref() {
        let bigger = best.is_none_or(|current: &GpuInfo| {
            gpu.vram_bytes.unwrap_or(0) > current.vram_bytes.unwrap_or(0)
        });
        if bigger {
            best = Some(gpu);
        }
    }
    best
}

/// 1:1-Port von `detectLinux()` aus `electron/hardware.js`.
#[must_use]
pub fn detect_linux(cmd: &dyn CommandRunner, fs: &dyn FsProbe) -> DetectedInfo {
    let mut gpus: Vec<GpuInfo> = Vec::new();
    let mut npus: Vec<NpuInfo> = Vec::new();
    let mut notes: Vec<HardwareNote> = Vec::new();

    // NVIDIA via nvidia-smi (Treiber-Info inkl. VRAM)
    let smi = cmd.run(
        "nvidia-smi",
        &[
            "--query-gpu=name,memory.total,memory.free,driver_version,compute_cap",
            "--format=csv,noheader,nounits",
        ],
    );
    let mut nvidia_names: HashSet<String> = HashSet::new();
    if let Some(out) = smi.filter(|out| !out.trim().is_empty()) {
        for line in out.trim().split('\n') {
            let parts: Vec<&str> = line.split(',').map(str::trim).collect();
            if parts.first().copied().unwrap_or("").is_empty() {
                continue;
            }
            let name = parts[0].to_string();
            let vram_mb = parse_number(parts.get(1).copied());
            let free_mb = parse_number(parts.get(2).copied());
            nvidia_names.insert(name.to_lowercase());
            gpus.push(GpuInfo {
                vendor: "NVIDIA".to_string(),
                name,
                vram_bytes: mb_to_bytes(vram_mb),
                vram_free_bytes: mb_to_bytes(free_mb),
                driver: non_empty(parts.get(3).copied()),
                compute_cap: non_empty(parts.get(4).copied()),
                source: "nvidia-smi".to_string(),
                discrete: true,
                backends: vec!["cuda".to_string(), "vulkan".to_string()],
                vram_approx: None,
                vram_source: None,
                unified_memory: None,
                metal: None,
                vram_gb: None,
                vram_label: None,
            });
        }
    }

    // lspci: alle Display-/3D-/Accelerator-Geräte
    if let Some(out) = cmd.run("lspci", &["-nn"]) {
        for line in out.split('\n') {
            let Some(caps) = lspci_line_re().captures(line) else {
                continue;
            };
            let address = caps[1].to_string();
            let class_name = caps[2].to_string();
            let desc = caps[3].trim().to_string();
            let vendor_id = caps[4].to_string();
            let device_id = caps[5].to_string();
            let vendor = vendor_from_pci_id(Some(&vendor_id));
            let is_accel = class_name.to_lowercase().contains("accelerator");

            if is_accel {
                npus.push(NpuInfo {
                    vendor: vendor.unwrap_or("Unbekannt").to_string(),
                    name: desc,
                    status: None,
                    pci_id: Some(format!("{vendor_id}:{device_id}")),
                    usable_by: match vendor {
                        Some("Intel") => "openvino",
                        Some("AMD") => "ryzenai",
                        _ => "info",
                    }
                    .to_string(),
                });
                continue;
            }

            let desc_lower = desc.to_lowercase();
            let known_nvidia = nvidia_names.iter().any(|name| {
                let first = name.split(' ').next().unwrap_or("");
                !first.is_empty() && desc_lower.contains(first)
            });
            if vendor == Some("NVIDIA") && known_nvidia {
                continue;
            }
            if gpus.iter().any(|gpu| gpu.name == desc) {
                continue;
            }
            // Virtuelle Grafikkarten (VM) sind keine nutzbare GPU-Beschleunigung
            let virtual_vendor = matches!(vendor, Some("QEMU" | "VMware" | "VirtIO" | "Microsoft"));
            if virtual_vendor || device_only_re().is_match(&desc) {
                notes.push(HardwareNote::key(
                    "hw.note.virtualGpu",
                    vec![("name", desc)],
                ));
                continue;
            }

            // VRAM aus sysfs (amdgpu). Die Karte muss zur PCI-Adresse passen:
            // über den Vendor allein bekommt eine dGPU den VRAM der iGPU
            // (gleicher Vendor, z. B. APU + Radeon-Karte) — das verfälscht das
            // Modell-Budget.
            let mut vram_bytes: Option<u64> = None;
            let cards: Vec<String> = fs
                .read_dir("/sys/class/drm")
                .into_iter()
                .filter(|card| drm_card_re().is_match(card))
                .collect();
            for card in cards {
                let device_path = format!("/sys/class/drm/{card}/device");
                let Some(dev_path) = fs.realpath(&device_path) else {
                    continue;
                };
                if !pci_address_matches(Some(&dev_path), Some(&address)) {
                    continue;
                }
                if let Some(total) = fs.read_trimmed(&format!("{device_path}/mem_info_vram_total"))
                {
                    if !total.is_empty() {
                        vram_bytes = parse_int_prefix(&total);
                    }
                }
                break;
            }

            if vendor == Some("NVIDIA") && !nvidia_names.is_empty() {
                continue;
            }
            gpus.push(GpuInfo {
                vendor: vendor.unwrap_or("Unbekannt").to_string(),
                name: desc.clone(),
                vram_bytes,
                vram_free_bytes: None,
                driver: None,
                compute_cap: None,
                source: "lspci".to_string(),
                discrete: !is_integrated_for(vendor, &desc),
                backends: match vendor {
                    Some("AMD") => vec!["rocm", "vulkan"],
                    Some("Intel") => vec!["vulkan", "sycl", "openvino"],
                    _ => vec!["vulkan"],
                }
                .into_iter()
                .map(str::to_string)
                .collect(),
                vram_approx: None,
                vram_source: None,
                unified_memory: None,
                metal: None,
                vram_gb: None,
                vram_label: None,
            });
        }
    }

    // ROCm-Verfügbarkeit
    let has_rocm_runtime = cmd.run("rocminfo", &[]).is_some_and(|out| !out.is_empty());
    let has_rocm_smi = cmd.run("rocm-smi", &["--showproductname"]).is_some();

    // Vulkan
    let mut vulkan_devices: Vec<String> = Vec::new();
    if let Some(out) = cmd.run("vulkaninfo", &["--summary"]) {
        for line in out.split('\n') {
            if let Some(caps) = vulkan_device_re().captures(line) {
                vulkan_devices.push(caps[1].trim().to_string());
            }
        }
    }

    // NPU: /dev/accel
    let accel = fs.read_dir("/dev/accel");
    if !accel.is_empty() {
        notes.push(HardwareNote::key(
            "hw.note.accelDevice",
            vec![("list", accel.join(", "))],
        ));
    }

    let has_npu = !npus.is_empty() || !accel.is_empty();

    DetectedInfo {
        gpus,
        npus,
        notes,
        has_rocm: has_rocm_runtime || has_rocm_smi,
        vulkan_devices,
        has_npu,
        unified_memory: None,
        memory_bytes: None,
    }
}

/* ------------------------------------------------------------------ */
/* Windows                                                            */
/* ------------------------------------------------------------------ */

/// Registry-Zweig der Grafikkartentreiber. `HardwareInformation.qwMemorySize`
/// ist ein QWORD und damit auch jenseits von 4 GB korrekt (WMI-`AdapterRAM` ist
/// ein UInt32 und kappt bei 4 GB).
const PS_REGISTRY_VRAM: &str = r"$k='HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}'; Get-ChildItem $k -ErrorAction SilentlyContinue | ForEach-Object { $p = Get-ItemProperty -Path $_.PSPath -ErrorAction SilentlyContinue; if ($p.DriverDesc) { [pscustomobject]@{ DriverDesc=$p.DriverDesc; Vram=$p.'HardwareInformation.qwMemorySize' } } } | ConvertTo-Json -Compress";

const PS_GPU: &str = "Get-CimInstance Win32_VideoController | Select-Object Name,DriverVersion,AdapterRAM,VideoProcessor | ConvertTo-Json -Compress";

const PS_NPU: &str = "Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.Class -eq 'ComputeAccelerator' -or $_.FriendlyName -match 'NPU|Neural Processing|AI Boost|XDNA|Hexagon' } | Select-Object FriendlyName,Status,Class,InstanceId | ConvertTo-Json -Compress";

/// `powershell(script)` im Original: dieselben Argumente, 15 s Frist.
fn powershell(cmd: &dyn CommandRunner, script: &str) -> Option<String> {
    cmd.run_with_timeout(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ],
        Duration::from_secs(15),
    )
}

/// `ConvertTo-Json` liefert bei genau einem Element ein Objekt statt eines
/// Arrays; beides wird hier zur Liste normalisiert. Unparsbare Ausgabe ergibt
/// eine leere Liste (`try { JSON.parse } catch {}` im Original).
fn json_list(out: &str) -> Vec<serde_json::Value> {
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(serde_json::Value::Array(items)) => items,
        Ok(other) => vec![other],
        Err(_) => Vec::new(),
    }
}

/// `Number(v)` für JSON-Werte: Zahlen direkt, Strings über `parse::<f64>()`.
/// `null`, fehlende Felder und Nicht-Zahlen ergeben `None` (im Original
/// `NaN`/`0`, was an derselben Prüfung scheitert).
fn json_number(value: Option<&serde_json::Value>) -> Option<f64> {
    match value? {
        serde_json::Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
        _ => None,
    }
}

/// String-Feld, wobei ein leerer Wert wie im Original „nicht vorhanden“ ist
/// (`value || null`).
fn json_text(value: Option<&serde_json::Value>) -> Option<String> {
    match value? {
        serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// JavaScript-Wahrheitswert eines JSON-Feldes (`!!value`): `false`, `null`,
/// `0` und der leere String sind falsch, alles andere wahr.
fn json_truthy(value: Option<&serde_json::Value>) -> bool {
    match value {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0),
        Some(serde_json::Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

regex_static!(win_nvidia_re, r"(?i)nvidia");
regex_static!(win_amd_re, r"(?i)amd|radeon");
regex_static!(win_intel_re, r"(?i)intel|arc|iris");
regex_static!(win_qualcomm_re, r"(?i)qualcomm|adreno");
regex_static!(mac_apple_re, r"(?i)apple");
regex_static!(mac_amd_re, r"(?i)amd|radeon");
regex_static!(mac_intel_re, r"(?i)intel");
regex_static!(
    npu_looks_re,
    r"(?i)\bNPU\b|Neural|AI Boost|XDNA|Hexagon|\bVPU\b|Vision Processing|Compute Accelerator"
);
regex_static!(
    npu_noise_re,
    r"(?i)USB|Input Device|\bHID\b|Root Hub|Composite|Bluetooth|Audio"
);
regex_static!(metal_in_json_re, r"(?i)metal");

/// Hersteller eines Windows-Gerätenamens (Reihenfolge wie im Original).
fn windows_vendor(name: &str) -> &'static str {
    if win_nvidia_re().is_match(name) {
        "NVIDIA"
    } else if win_amd_re().is_match(name) {
        "AMD"
    } else if win_intel_re().is_match(name) {
        "Intel"
    } else if win_qualcomm_re().is_match(name) {
        "Qualcomm"
    } else {
        "Unbekannt"
    }
}

/// 1:1-Port von `detectWindows()` aus `electron/hardware.js`.
///
/// Vorrang wie im Original: `nvidia-smi` (echte Treiberdaten inkl. VRAM),
/// Registry-`qwMemorySize` (QWORD, >4 GB korrekt), WMI-`AdapterRAM` (UInt32,
/// nur Startwert), zuletzt die Namensschätzung für diskrete Karten. NPUs
/// kommen aus der PnP-Geräteliste; USB-/HID-Geräte fallen dort raus, auch wenn
/// die WMI-Abfrage sie liefert.
#[must_use]
pub fn detect_windows(cmd: &dyn CommandRunner) -> DetectedInfo {
    let mut gpus: Vec<GpuInfo> = Vec::new();
    let mut npus: Vec<NpuInfo> = Vec::new();

    // 1) nvidia-smi: Name, VRAM, freier VRAM, Treiber, Compute-Capability
    let mut nvidia_names: HashSet<String> = HashSet::new();
    let smi = cmd
        .run(
            "nvidia-smi",
            &[
                "--query-gpu=name,memory.total,memory.free,driver_version,compute_cap",
                "--format=csv,noheader,nounits",
            ],
        )
        .filter(|out| !out.trim().is_empty());
    if let Some(out) = smi {
        for line in out.trim().split('\n') {
            let parts: Vec<&str> = line.split(',').map(str::trim).collect();
            let Some(name) = parts.first().copied().filter(|name| !name.is_empty()) else {
                continue;
            };
            let total_mb = parse_number(parts.get(1).copied());
            let free_mb = parse_number(parts.get(2).copied());
            nvidia_names.insert(name.to_lowercase());
            gpus.push(GpuInfo {
                vendor: "NVIDIA".to_string(),
                name: name.to_string(),
                vram_bytes: mb_to_bytes(total_mb),
                vram_free_bytes: mb_to_bytes(free_mb),
                driver: non_empty(parts.get(3).copied()),
                compute_cap: non_empty(parts.get(4).copied()),
                source: "nvidia-smi".to_string(),
                discrete: true,
                backends: vec!["cuda".to_string(), "vulkan".to_string()],
                vram_approx: None,
                vram_source: None,
                unified_memory: None,
                metal: None,
                vram_gb: None,
                vram_label: None,
            });
        }
    }

    // 2) Registry: echter VRAM je Treiberbeschreibung
    let mut registry: Vec<RegistryVramEntry> = Vec::new();
    if let Some(out) = powershell(cmd, PS_REGISTRY_VRAM).filter(|out| !out.trim().is_empty()) {
        for item in json_list(&out) {
            let Some(entry) = item.as_object() else {
                continue;
            };
            let Some(desc) = json_text(entry.get("DriverDesc")) else {
                continue;
            };
            let Some(bytes) = json_number(entry.get("Vram")).filter(|bytes| *bytes > 0.0) else {
                continue;
            };
            registry.push(RegistryVramEntry::new(
                desc,
                Some(bytes.round().max(0.0) as u64),
            ));
        }
    }

    // 3) WMI: alle Video-Controller, die nicht schon über smi bekannt sind
    if let Some(out) = powershell(cmd, PS_GPU).filter(|out| !out.trim().is_empty()) {
        for item in json_list(&out) {
            let Some(controller) = item.as_object() else {
                continue;
            };
            let name =
                json_text(controller.get("Name")).unwrap_or_else(|| "Unbekannte GPU".to_string());
            let name_lower = name.to_lowercase();
            let known_nvidia = nvidia_names.iter().any(|known| {
                let first = known.split(' ').next().unwrap_or("");
                !first.is_empty() && name_lower.contains(first)
            });
            if known_nvidia {
                continue;
            }
            if gpus.iter().any(|gpu| gpu.name == name) {
                continue;
            }

            // AdapterRAM ist ein UInt32: Werte ab 4 GB sind gekappt, der Wert
            // am Maximum ist deshalb unbrauchbar und fliegt raus.
            let mut vram_bytes = json_number(controller.get("AdapterRAM"))
                .filter(|bytes| *bytes > 0.0 && *bytes < 4_294_967_295.0)
                .map(|bytes| bytes.round() as u64);
            let mut vram_source = vram_bytes.map(|_| "wmi".to_string());
            if let Some(reg_bytes) = pick_registry_vram(&name, &registry) {
                if vram_bytes.is_none_or(|wmi| reg_bytes > wmi) {
                    vram_bytes = Some(reg_bytes);
                    vram_source = Some("registry".to_string());
                }
            }
            let vendor = windows_vendor(&name);
            let discrete = !is_integrated_for(Some(vendor), &name);
            // Letzter Fallback: VRAM aus dem Gerätenamen schätzen, nur bei
            // diskreten Karten (integrierte haben keinen eigenen Speicher).
            if discrete && vram_bytes.is_none_or(|bytes| bytes < 1_073_741_824) {
                if let Some(estimate) = estimate_vram_bytes_from_name(&name) {
                    vram_bytes = Some(estimate);
                    vram_source = Some("estimate".to_string());
                }
            }
            gpus.push(GpuInfo {
                vendor: vendor.to_string(),
                name,
                vram_bytes,
                vram_free_bytes: None,
                driver: json_text(controller.get("DriverVersion")),
                compute_cap: None,
                source: "wmi".to_string(),
                discrete,
                backends: match vendor {
                    "NVIDIA" => vec!["cuda".to_string(), "vulkan".to_string()],
                    "AMD" => vec!["rocm".to_string(), "vulkan".to_string()],
                    "Intel" => vec![
                        "vulkan".to_string(),
                        "sycl".to_string(),
                        "openvino".to_string(),
                    ],
                    _ => vec!["vulkan".to_string()],
                },
                vram_approx: Some(vram_source.as_deref() != Some("registry")),
                vram_source,
                unified_memory: None,
                metal: None,
                vram_gb: None,
                vram_label: None,
            });
        }
    }

    // 4) NPU: PnP-Geräte der Klasse ComputeAccelerator bzw. mit NPU-Namen
    if let Some(out) = powershell(cmd, PS_NPU).filter(|out| !out.trim().is_empty()) {
        for item in json_list(&out) {
            let Some(device) = item.as_object() else {
                continue;
            };
            let Some(name) = json_text(device.get("FriendlyName")) else {
                continue;
            };
            let class = json_text(device.get("Class")).unwrap_or_default();
            // Nur echte Beschleuniger: PnP-Klasse oder eindeutiger Name.
            // USB-/HID-Geräte fallen hier raus, auch wenn die WMI-Abfrage sie
            // liefert.
            let is_accel_class = class == "ComputeAccelerator";
            let looks_npu = npu_looks_re().is_match(&name);
            let is_noise = npu_noise_re().is_match(&name);
            if !is_accel_class && (!looks_npu || is_noise) {
                continue;
            }
            if npus.iter().any(|npu| npu.name == name) {
                continue;
            }
            let vendor = if win_intel_re().is_match(&name) {
                "Intel"
            } else if win_amd_re().is_match(&name) {
                "AMD"
            } else if win_qualcomm_re().is_match(&name) {
                "Qualcomm"
            } else {
                "Unbekannt"
            };
            npus.push(NpuInfo {
                vendor: vendor.to_string(),
                name,
                status: json_text(device.get("Status")),
                pci_id: None,
                usable_by: match vendor {
                    "Intel" => "openvino",
                    "AMD" => "ryzenai",
                    _ => "experimental",
                }
                .to_string(),
            });
        }
    }

    let has_rocm = gpus.iter().any(|gpu| gpu.vendor == "AMD");
    let vulkan_devices = gpus.iter().map(|gpu| gpu.name.clone()).collect();
    let has_npu = !npus.is_empty();
    DetectedInfo {
        gpus,
        npus,
        notes: Vec::new(),
        has_rocm,
        vulkan_devices,
        has_npu,
        unified_memory: None,
        memory_bytes: None,
    }
}

/* ------------------------------------------------------------------ */
/* macOS                                                              */
/* ------------------------------------------------------------------ */

/// 1:1-Port von `detectMac()` aus `electron/hardware.js`.
///
/// Apple Silicon hat Unified Memory: der „VRAM“ ist ein Anteil des
/// System-Speichers (66 % wie im Original), die GPU gilt deshalb als nicht
/// diskret und die Empfehlung geht auf Metal. Fehlt der Eintrag in
/// `system_profiler`, wird auf Apple Silicon aus `sysctl`-Daten eine GPU
/// erzeugt.
#[must_use]
pub fn detect_mac(cmd: &dyn CommandRunner, os: &dyn OsProbe) -> DetectedInfo {
    let arch = os.arch();
    let is_apple_silicon = arch == "arm64";
    let brand = cmd
        .run("sysctl", &["-n", "machdep.cpu.brand_string"])
        .map(|out| out.trim().to_string())
        .unwrap_or_default();
    let mem_bytes = cmd
        .run("sysctl", &["-n", "hw.memsize"])
        .and_then(|out| parse_int_prefix(&out))
        .filter(|bytes| *bytes != 0)
        .unwrap_or_else(|| os.total_mem_bytes());

    let mut gpus: Vec<GpuInfo> = Vec::new();
    let mut npus: Vec<NpuInfo> = Vec::new();
    let mut notes: Vec<HardwareNote> = Vec::new();

    let displays = cmd
        .run_with_timeout(
            "system_profiler",
            &["SPDisplaysDataType", "-json"],
            Duration::from_secs(20),
        )
        .filter(|out| !out.trim().is_empty())
        .and_then(|out| serde_json::from_str::<serde_json::Value>(&out).ok())
        .and_then(|parsed| {
            parsed
                .get("SPDisplaysDataType")
                .and_then(|value| value.as_array())
                .cloned()
        })
        .unwrap_or_default();

    for item in &displays {
        let name = json_text(item.get("sppci_model"))
            .or_else(|| json_text(item.get("_name")))
            .unwrap_or_else(|| "GPU".to_string());
        let vram_text = json_text(item.get("spdisplays_vram"))
            .or_else(|| json_text(item.get("spdisplays_vram_shared")))
            .unwrap_or_default();
        // `vram` ist eine GB-Angabe als Text ("8 GB"); 0 ist im Original falsch
        // und bedeutet „kein VRAM erkannt“.
        let vram = parse_number(Some(vram_text.as_str())).filter(|gb| *gb != 0.0);
        // Metal steht als „Supported“/true in den Feldern oder irgendwo im
        // JSON des Eintrags (im Original `JSON.stringify(d)`).
        let serialized = serde_json::to_string(item).unwrap_or_default();
        let metal = json_truthy(item.get("spdisplays_mtlsupport"))
            || json_truthy(item.get("spdisplays_metal"))
            || metal_in_json_re().is_match(&serialized);
        let vendor = if mac_apple_re().is_match(&name) {
            "Apple"
        } else if mac_amd_re().is_match(&name) {
            "AMD"
        } else if mac_intel_re().is_match(&name) {
            "Intel"
        } else {
            "Unbekannt"
        };
        let vram_bytes = if is_apple_silicon {
            Some(sixty_six_percent(mem_bytes))
        } else {
            vram.map(|gb| (gb * BYTES_PER_GB).round().max(0.0) as u64)
        };
        gpus.push(GpuInfo {
            vendor: vendor.to_string(),
            name,
            vram_bytes,
            vram_free_bytes: None,
            driver: None,
            compute_cap: None,
            source: "system_profiler".to_string(),
            discrete: !is_apple_silicon,
            backends: vec!["metal".to_string()],
            vram_approx: Some(is_apple_silicon),
            vram_source: None,
            unified_memory: Some(is_apple_silicon),
            metal: Some(metal),
            vram_gb: None,
            vram_label: None,
        });
    }

    if gpus.is_empty() && is_apple_silicon {
        let name = if brand.is_empty() {
            "Apple Silicon".to_string()
        } else {
            brand
        };
        gpus.push(GpuInfo {
            vendor: "Apple".to_string(),
            name: format!("{name} (GPU)"),
            vram_bytes: Some(sixty_six_percent(mem_bytes)),
            vram_free_bytes: None,
            driver: None,
            compute_cap: None,
            source: "sysctl".to_string(),
            discrete: false,
            backends: vec!["metal".to_string()],
            vram_approx: Some(true),
            vram_source: None,
            unified_memory: Some(true),
            metal: Some(true),
            vram_gb: None,
            vram_label: None,
        });
    }

    if is_apple_silicon {
        npus.push(NpuInfo {
            vendor: "Apple".to_string(),
            name: "Apple Neural Engine (ANE)".to_string(),
            status: Some("vorhanden".to_string()),
            pci_id: None,
            usable_by: "info".to_string(),
        });
        notes.push(HardwareNote::key("hw.note.appleNeuralEngine", Vec::new()));
    }

    DetectedInfo {
        gpus,
        npus,
        notes,
        has_rocm: false,
        vulkan_devices: Vec::new(),
        has_npu: is_apple_silicon,
        unified_memory: Some(is_apple_silicon),
        memory_bytes: Some(mem_bytes),
    }
}

/// Anteil des Unified Memory, den das Original als GPU-VRAM rechnet.
fn sixty_six_percent(mem_bytes: u64) -> u64 {
    (mem_bytes as f64 * 0.66).round().max(0.0) as u64
}

/// `win32`/`darwin` wie im Original: Linux, Windows und macOS haben je einen
/// eigenen Pfad; alles andere ergibt einen Fehler, den `scan_hardware` in eine
/// Notiz verwandelt.
fn detect(
    cmd: &dyn CommandRunner,
    fs: &dyn FsProbe,
    os: &dyn OsProbe,
) -> Result<DetectedInfo, DetectError> {
    match os.platform().as_str() {
        "win32" => Ok(detect_windows(cmd)),
        "darwin" => Ok(detect_mac(cmd, os)),
        "linux" => Ok(detect_linux(cmd, fs)),
        other => Err(DetectError::UnsupportedPlatform(other.to_string())),
    }
}

/* ------------------------------------------------------------------ */
/* Zusammenbau + Budget                                                */
/* ------------------------------------------------------------------ */

/// 1:1-Port von `scanHardware()`: Basisblock, Erkennung, Rundung,
/// Backend-Empfehlung und das Modell-Budget.
///
/// Das Budget ist der Kern: nur eine **diskrete** GPU mit VRAM zählt; eine
/// integrierte GPU hat ausschließlich geteiltes System-RAM, ihr kleiner
/// VRAM-Anteil würde das Budget sonst zu klein rechnen.
#[must_use]
pub fn scan_hardware(cmd: &dyn CommandRunner, fs: &dyn FsProbe, os: &dyn OsProbe) -> HardwareScan {
    let platform = os.platform();
    let arch = os.arch();
    let release = os.release();
    let os_type = os.os_type();
    let os_name = match platform.as_str() {
        "win32" => format!("Windows {release}"),
        "darwin" => format!("macOS {release}"),
        _ => format!("{os_type} {release}"),
    };
    let cpu_models = os.cpu_models();
    let cpu_model = cpu_models
        .iter()
        .find(|model| !model.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| "Unbekannte CPU".to_string());
    let cpu_cores = cpu_models.len();
    let total_mem_bytes = os.total_mem_bytes();
    let free_mem_bytes = os.free_mem_bytes();

    let detected = match detect(cmd, fs, os) {
        Ok(detected) => detected,
        Err(err) => DetectedInfo {
            gpus: Vec::new(),
            npus: Vec::new(),
            notes: vec![HardwareNote::text(format!(
                "Hardware-Erkennung teilweise fehlgeschlagen: {}",
                err.message()
            ))],
            has_rocm: false,
            vulkan_devices: Vec::new(),
            has_npu: false,
            unified_memory: None,
            memory_bytes: None,
        },
    };

    let unified_memory = detected.unified_memory;
    let memory_bytes = detected.memory_bytes;

    let mut scan = HardwareScan {
        platform: platform.clone(),
        arch: arch.clone(),
        os_version: release,
        os_name,
        cpu_model,
        cpu_cores,
        total_mem_bytes,
        free_mem_bytes,
        gpus: detected.gpus,
        npus: detected.npus,
        notes: detected.notes,
        has_rocm: detected.has_rocm,
        vulkan_devices: detected.vulkan_devices,
        has_npu: detected.has_npu,
        total_mem_gb: bytes_to_gb(total_mem_bytes),
        free_mem_gb: bytes_to_gb(free_mem_bytes),
        recommendation: BackendRecommendation {
            primary: "",
            candidates: Vec::new(),
        },
        model_budget_gb: 0.0,
        model_budget_source: String::new(),
        unified_memory,
        memory_bytes,
    };

    for gpu in &mut scan.gpus {
        gpu.vram_gb = gpu.vram_bytes.filter(|bytes| *bytes != 0).map(bytes_to_gb);
        gpu.vram_label = gpu
            .vram_bytes
            .filter(|bytes| *bytes != 0)
            .and_then(|bytes| format_bytes(Some(bytes as f64)));
    }

    let summary = HardwareSummary {
        gpu_vendors: scan.gpus.iter().map(|gpu| gpu.vendor.clone()).collect(),
        npu_vendors: scan.npus.iter().map(|npu| npu.vendor.clone()).collect(),
        has_rocm: scan.has_rocm,
    };
    scan.recommendation = recommend_backend(&summary, &platform, &arch);

    // Realistisches Modell-Budget in GB
    let discrete_gpu = largest_by_vram(
        scan.gpus
            .iter()
            .filter(|gpu| gpu.discrete && gpu.vram_bytes.is_some_and(|bytes| bytes != 0)),
    );
    let any_gpu = largest_by_vram(
        scan.gpus
            .iter()
            .filter(|gpu| gpu.vram_bytes.is_some_and(|bytes| bytes != 0)),
    );
    let ram_budget = round_tenth((total_mem_bytes as f64 / BYTES_PER_GB) * 0.55);
    if let Some(gpu) = discrete_gpu {
        scan.model_budget_gb = gpu.vram_bytes.map_or(0.0, bytes_to_gb);
        scan.model_budget_source = format!("VRAM: {}", gpu.name);
    } else if scan.gpus.iter().any(|gpu| !gpu.discrete) {
        // iGPU-only-System: VRAM ist geteilter Speicher -> RAM-Budget mit
        // klarem Hinweis
        scan.model_budget_gb = ram_budget;
        scan.model_budget_source = "RAM (integrierte GPU, geteilter Speicher)".to_string();
    } else if let Some(gpu) = any_gpu {
        scan.model_budget_gb = gpu.vram_bytes.map_or(0.0, bytes_to_gb);
        scan.model_budget_source = format!("VRAM: {}", gpu.name);
    } else {
        scan.model_budget_gb = ram_budget;
        scan.model_budget_source = "RAM (kein VRAM erkannt)".to_string();
    }

    scan
}

/// Erkennung auf dem laufenden System (reale Sonden).
#[must_use]
pub fn scan_hardware_on_this_host() -> HardwareScan {
    scan_hardware(&SystemCommandRunner::default(), &SystemFs, &SystemOsProbe)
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
    fn f5_explicit_vram_from_name_beats_the_table() {
        // Explizite GB-Angabe im Gerätenamen hat Vorrang vor VRAM_NAMES: die
        // 16-GB-Variante der RTX 4060 Ti wäre aus der Tabelle 8 GB.
        assert_eq!(
            estimate_vram_from_name("NVIDIA GeForce RTX 4060 Ti"),
            Some(8)
        );
        assert_eq!(
            estimate_vram_from_name("NVIDIA GeForce RTX 4060 Ti 16GB"),
            Some(16)
        );
        assert_eq!(
            estimate_vram_from_name("NVIDIA GeForce RTX 4070 12GB"),
            Some(12)
        );
        // RX 7600 (Tabelle 8 GB) als 16-GB-Karte meldet ihren echten Speicher.
        assert_eq!(
            estimate_vram_from_name("AMD Radeon RX 7600 XT 16GB"),
            Some(16)
        );
        // Die explizite Angabe schlägt auch die Mobil-Tabelle.
        assert_eq!(
            estimate_vram_from_name("NVIDIA GeForce RTX 4060 Ti Laptop GPU 16GB"),
            Some(16)
        );
        // Gegenprobe: integrierte Grafik bleibt None — der iGPU-Zweig läuft VOR
        // der expliziten Angabe (Reihenfolge in estimate_vram_from_name).
        assert_eq!(estimate_vram_from_name("AMD Radeon Graphics 16GB"), None);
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

#[cfg(test)]
mod scan_tests {
    use super::*;
    use std::collections::HashMap;

    const GB: u64 = 1024 * 1024 * 1024;

    const SMI_RTX_4090: &str = "NVIDIA GeForce RTX 4090, 24564, 24000, 550.54.14, 8.9";

    const LSPCI_APU_UND_DGPU: &str = "0c:00.0 VGA compatible controller [0300]: \
Advanced Micro Devices, Inc. [AMD/ATI] Phoenix1 [Radeon 780M] [1002:15bf] (rev c1)\n\
03:00.0 VGA compatible controller [0300]: \
Advanced Micro Devices, Inc. [AMD/ATI] Navi 31 [Radeon RX 7900 XT] [1002:744c] (rev c8)";

    const LSPCI_RTX_4090: &str = "01:00.0 VGA compatible controller [0300]: \
NVIDIA Corporation AD102 [GeForce RTX 4090] [10de:2684] (rev a1)";

    /* --------------------------- Test-Doubles --------------------------- */

    /// Kommandoausgaben je Kommandozeile; fehlende Einträge sind „nicht
    /// installiert“ (`None`).
    struct FakeCommands {
        answers: Vec<(String, Option<String>)>,
        /// Treffer auch, wenn der Schlüssel irgendwo in der Kommandozeile
        /// steht — nötig für PowerShell-Skripte, deren Volltext als Argument
        /// ankommt.
        fragments: bool,
    }

    impl FakeCommands {
        fn new(answers: &[(&str, Option<&str>)]) -> Self {
            Self {
                answers: answers
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), value.map(str::to_string)))
                    .collect(),
                fragments: false,
            }
        }

        fn by_fragment(answers: &[(&str, Option<&str>)]) -> Self {
            Self {
                fragments: true,
                ..Self::new(answers)
            }
        }
    }

    impl CommandRunner for FakeCommands {
        fn run(&self, cmd: &str, args: &[&str]) -> Option<String> {
            let full = if args.is_empty() {
                cmd.to_string()
            } else {
                format!("{cmd} {}", args.join(" "))
            };
            let exact = self
                .answers
                .iter()
                .find(|(key, _)| *key == cmd || *key == full);
            if let Some((_, out)) = exact {
                return out.clone();
            }
            if self.fragments {
                return self
                    .answers
                    .iter()
                    .find(|(key, _)| full.contains(key.as_str()))
                    .and_then(|(_, out)| out.clone());
            }
            None
        }
    }

    #[derive(Default)]
    struct FakeFs {
        files: HashMap<String, String>,
        dirs: HashMap<String, Vec<String>>,
        links: HashMap<String, String>,
    }

    impl FakeFs {
        fn file(mut self, path: &str, content: &str) -> Self {
            self.files.insert(path.to_string(), content.to_string());
            self
        }

        fn dir(mut self, path: &str, entries: &[&str]) -> Self {
            self.dirs.insert(
                path.to_string(),
                entries.iter().map(|e| (*e).to_string()).collect(),
            );
            self
        }

        fn link(mut self, path: &str, target: &str) -> Self {
            self.links.insert(path.to_string(), target.to_string());
            self
        }
    }

    impl FsProbe for FakeFs {
        fn read_trimmed(&self, path: &str) -> Option<String> {
            self.files.get(path).map(|s| s.trim().to_string())
        }

        fn read_dir(&self, path: &str) -> Vec<String> {
            self.dirs.get(path).cloned().unwrap_or_default()
        }

        fn realpath(&self, path: &str) -> Option<String> {
            self.links.get(path).cloned()
        }
    }

    /// APU (iGPU, `0c:00.0`) plus diskrete Radeon (`03:00.0`) — derselbe
    /// Vendor, damit ein Vendor-Vergleich die Karten verwechseln würde.
    fn apu_plus_dgpu() -> FakeFs {
        FakeFs::default()
            .dir(
                "/sys/class/drm",
                &["card0", "card1", "card0-DP-1", "renderD128"],
            )
            .link(
                "/sys/class/drm/card0/device",
                "/sys/devices/pci0000:00/0000:0c:00.0",
            )
            .link(
                "/sys/class/drm/card1/device",
                "/sys/devices/pci0000:00/0000:00:03.1/0000:03:00.0",
            )
            .file(
                "/sys/class/drm/card0/device/mem_info_vram_total",
                "1073741824",
            )
            .file(
                "/sys/class/drm/card1/device/mem_info_vram_total",
                "21474836480",
            )
    }

    struct FakeOs {
        platform: String,
        arch: String,
        release: String,
        os_type: String,
        cpus: Vec<String>,
        total: u64,
        free: u64,
    }

    impl FakeOs {
        fn linux(total: u64, free: u64) -> Self {
            Self {
                platform: "linux".to_string(),
                arch: "x64".to_string(),
                release: "6.8.0-155-generic".to_string(),
                os_type: "Linux".to_string(),
                cpus: vec!["AMD Ryzen 7 7800X3D 8-Core Processor".to_string(); 16],
                total,
                free,
            }
        }

        fn platform(mut self, platform: &str, os_type: &str) -> Self {
            self.platform = platform.to_string();
            self.os_type = os_type.to_string();
            self
        }

        fn arch(mut self, arch: &str) -> Self {
            self.arch = arch.to_string();
            self
        }
    }

    impl OsProbe for FakeOs {
        fn platform(&self) -> String {
            self.platform.clone()
        }
        fn arch(&self) -> String {
            self.arch.clone()
        }
        fn release(&self) -> String {
            self.release.clone()
        }
        fn os_type(&self) -> String {
            self.os_type.clone()
        }
        fn cpu_models(&self) -> Vec<String> {
            self.cpus.clone()
        }
        fn total_mem_bytes(&self) -> u64 {
            self.total
        }
        fn free_mem_bytes(&self) -> u64 {
            self.free
        }
    }

    /* --------------------------- detect_linux --------------------------- */

    #[test]
    fn linux_erkennt_nvidia_aus_smi_und_ueberspringt_das_lspci_duplikat() {
        let cmd = FakeCommands::new(&[
            ("nvidia-smi", Some(SMI_RTX_4090)),
            ("lspci", Some(LSPCI_RTX_4090)),
        ]);
        let detected = detect_linux(&cmd, &FakeFs::default());

        assert_eq!(detected.gpus.len(), 1, "lspci-Duplikat wird verworfen");
        let gpu = &detected.gpus[0];
        assert_eq!(gpu.vendor, "NVIDIA");
        assert_eq!(gpu.name, "NVIDIA GeForce RTX 4090");
        assert_eq!(gpu.vram_bytes, Some(24_564 * 1024 * 1024));
        assert_eq!(gpu.vram_free_bytes, Some(24_000 * 1024 * 1024));
        assert_eq!(gpu.driver.as_deref(), Some("550.54.14"));
        assert_eq!(gpu.compute_cap.as_deref(), Some("8.9"));
        assert_eq!(gpu.source, "nvidia-smi");
        assert!(gpu.discrete);
        assert_eq!(gpu.backends, vec!["cuda".to_string(), "vulkan".to_string()]);
    }

    #[test]
    fn detect_linux_ordnet_sysfs_vram_ueber_die_pci_adresse_zu() {
        let commands = FakeCommands::new(&[("lspci", Some(LSPCI_APU_UND_DGPU))]);
        let detected = detect_linux(&commands, &apu_plus_dgpu());

        assert_eq!(detected.gpus.len(), 2);
        let apu = &detected.gpus[0];
        assert_eq!(apu.vendor, "AMD");
        assert!(!apu.discrete, "Radeon 780M ist eine APU");
        assert_eq!(apu.vram_bytes, Some(GB), "iGPU bekommt den VRAM von card0");
        let dgpu = &detected.gpus[1];
        assert!(dgpu.name.contains("Radeon RX 7900 XT"));
        assert!(dgpu.discrete);
        assert_eq!(
            dgpu.vram_bytes,
            Some(20 * GB),
            "dGPU bekommt nicht den VRAM der iGPU"
        );
    }

    #[test]
    fn linux_meldet_virtuelle_gpukarten_als_notiz_mit_schluessel() {
        let line = "0b:00.0 VGA compatible controller [0300]: \
VMware SVGA II Adapter [15ad:0405]";
        let commands = FakeCommands::new(&[("lspci", Some(line))]);
        let detected = detect_linux(&commands, &FakeFs::default());

        assert!(detected.gpus.is_empty(), "VM-Grafik ist keine nutzbare GPU");
        assert_eq!(
            detected.notes,
            vec![HardwareNote::key(
                "hw.note.virtualGpu",
                vec![("name", "VMware SVGA II Adapter".to_string())]
            )]
        );
    }

    #[test]
    fn linux_erkennt_npu_ueber_die_accelerator_klasse() {
        let line = "00:0b.0 Processing accelerators [1200]: \
Intel Corporation Meteor Lake NPU [8086:7d1d]";
        let commands = FakeCommands::new(&[("lspci", Some(line))]);
        let detected = detect_linux(&commands, &FakeFs::default());

        assert!(detected.gpus.is_empty());
        assert_eq!(detected.npus.len(), 1);
        let npu = &detected.npus[0];
        assert_eq!(npu.vendor, "Intel");
        assert_eq!(npu.name, "Intel Corporation Meteor Lake NPU");
        assert_eq!(npu.pci_id.as_deref(), Some("8086:7d1d"));
        assert_eq!(npu.usable_by, "openvino");
        assert!(npu.status.is_none(), "Linux-NPUs tragen keinen Status");
        assert!(detected.has_npu);
    }

    #[test]
    fn linux_meldet_accel_devices_als_npu_hinweis() {
        let fs = FakeFs::default().dir("/dev/accel", &["accel0", "accel1"]);
        let detected = detect_linux(&FakeCommands::new(&[]), &fs);

        assert!(detected.npus.is_empty());
        assert!(detected.has_npu, "/dev/accel genügt für hasNpu");
        assert_eq!(
            detected.notes,
            vec![HardwareNote::key(
                "hw.note.accelDevice",
                vec![("list", "accel0, accel1".to_string())]
            )]
        );
    }

    #[test]
    fn linux_erkennt_rocm_und_vulkan_geraete() {
        let vulkan = "==========\nVULKANINFO\n==========\n\n\
GPU0:\n\tdeviceName        = AMD Radeon RX 7900 XT (RADV NAVI31)\n";
        let commands = FakeCommands::new(&[
            ("rocminfo", Some("ROCk module is loaded\n")),
            ("vulkaninfo", Some(vulkan)),
        ]);
        let detected = detect_linux(&commands, &FakeFs::default());

        assert!(detected.has_rocm);
        assert_eq!(
            detected.vulkan_devices,
            vec!["AMD Radeon RX 7900 XT (RADV NAVI31)".to_string()]
        );
    }

    #[test]
    fn linux_rocm_smi_mit_exit_null_zaehlt_als_rocm() {
        // rocminfo fehlt, rocm-smi liefert leere Ausgabe: `ok` ist wahr,
        // aber `rocminfo` ohne Ausgabe zählt nicht als Runtime.
        let commands = FakeCommands::new(&[("rocminfo", Some("")), ("rocm-smi", Some(""))]);
        let detected = detect_linux(&commands, &FakeFs::default());
        assert!(detected.has_rocm, "rocm-smi mit Exit 0 genügt");
    }

    /* ------------------------ scan_hardware + Budget ------------------------ */

    fn scan_with(answers: &[(&str, Option<&str>)], fs: &FakeFs, total_mem: u64) -> HardwareScan {
        scan_hardware(
            &FakeCommands::new(answers),
            fs,
            &FakeOs::linux(total_mem, 3_500_000_000),
        )
    }

    #[test]
    fn budget_mit_diskreter_gpu_nutzt_deren_vram() {
        let scan = scan_with(
            &[("lspci", Some(LSPCI_APU_UND_DGPU))],
            &apu_plus_dgpu(),
            16 * GB,
        );

        assert_eq!(scan.gpus.len(), 2);
        assert_eq!(scan.model_budget_gb, 20.0);
        assert_eq!(
            scan.model_budget_source,
            "VRAM: Advanced Micro Devices, Inc. [AMD/ATI] Navi 31 [Radeon RX 7900 XT]"
        );
        assert_eq!(scan.recommendation.primary, "linux-vulkan");
    }

    #[test]
    fn budget_mit_der_groessten_diskreten_karte() {
        // Zwei diskrete Karten: die mit mehr VRAM gewinnt (sort[0] im Original).
        let lspci = "01:00.0 VGA compatible controller [0300]: \
NVIDIA Corporation GA104 [GeForce RTX 3070 Ti] [10de:2482] (rev a1)\n\
02:00.0 VGA compatible controller [0300]: \
NVIDIA Corporation AD102 [GeForce RTX 4090] [10de:2684] (rev a1)";
        let fs = FakeFs::default()
            .dir("/sys/class/drm", &["card0", "card1"])
            .link("/sys/class/drm/card0/device", "/sys/devices/0000:01:00.0")
            .link("/sys/class/drm/card1/device", "/sys/devices/0000:02:00.0")
            .file(
                "/sys/class/drm/card0/device/mem_info_vram_total",
                "8589934592",
            )
            .file(
                "/sys/class/drm/card1/device/mem_info_vram_total",
                "25769803776",
            );
        let scan = scan_hardware(
            &FakeCommands::new(&[("lspci", Some(lspci))]),
            &fs,
            &FakeOs::linux(32 * GB, GB),
        );

        assert_eq!(scan.model_budget_gb, 24.0);
        assert_eq!(
            scan.model_budget_source,
            "VRAM: NVIDIA Corporation AD102 [GeForce RTX 4090]"
        );
    }

    #[test]
    fn budget_nutzt_bei_nur_igpu_55_prozent_des_rams() {
        let lspci = "0c:00.0 VGA compatible controller [0300]: \
Advanced Micro Devices, Inc. [AMD/ATI] Phoenix1 [Radeon 780M] [1002:15bf] (rev c1)";
        let scan = scan_with(&[("lspci", Some(lspci))], &apu_plus_dgpu(), 16 * GB);

        assert_eq!(scan.gpus.len(), 1, "nur die APU ist im Fixture");
        assert_eq!(scan.model_budget_gb, 8.8);
        assert_eq!(
            scan.model_budget_source,
            "RAM (integrierte GPU, geteilter Speicher)"
        );
    }

    #[test]
    fn budget_ohne_vram_und_ohne_igpu_nutzt_ram_anteil() {
        // Diskrete NVIDIA ohne nvidia-smi und ohne sysfs: kein VRAM bekannt.
        let scan = scan_with(
            &[("lspci", Some(LSPCI_RTX_4090))],
            &FakeFs::default(),
            23_160_000_000,
        );

        assert_eq!(scan.gpus.len(), 1);
        assert!(scan.gpus[0].discrete);
        assert_eq!(scan.gpus[0].vram_bytes, None);
        assert_eq!(
            scan.model_budget_gb, 11.9,
            "21.57 GB * 0.55 = 11.86 -> 11.9"
        );
        assert_eq!(scan.model_budget_source, "RAM (kein VRAM erkannt)");
        assert_eq!(scan.recommendation.primary, "linux-cuda-12.8");
    }

    #[test]
    fn budget_ohne_gpu_nutzt_ram_anteil_und_cpu_empfehlung() {
        let scan = scan_with(&[("lspci", Some(""))], &FakeFs::default(), 16 * GB);

        assert!(scan.gpus.is_empty());
        assert_eq!(scan.model_budget_gb, 8.8);
        assert_eq!(scan.model_budget_source, "RAM (kein VRAM erkannt)");
        assert_eq!(scan.recommendation.primary, "linux-cpu");
    }

    #[test]
    fn scan_rundet_auf_zehn_gb_und_fuellt_vram_felder() {
        let commands = &[
            ("nvidia-smi", Some(SMI_RTX_4090)),
            ("lspci", Some(LSPCI_RTX_4090)),
        ];
        let scan = scan_with(commands, &FakeFs::default(), 23_160_000_000);

        assert_eq!(scan.total_mem_gb, 21.6);
        assert_eq!(scan.free_mem_gb, 3.3);
        assert_eq!(scan.gpus[0].vram_gb, Some(24.0));
        assert_eq!(scan.gpus[0].vram_label.as_deref(), Some("24.0 GB"));
        assert_eq!(scan.model_budget_gb, 24.0);
        assert_eq!(scan.cpu_cores, 16);
        assert_eq!(scan.cpu_model, "AMD Ryzen 7 7800X3D 8-Core Processor");
    }

    #[test]
    fn scan_erzeugt_notiz_wenn_die_plattform_unbekannt_ist() {
        // win32 und darwin haben eigene Pfade; nur fremde Plattformen landen
        // im Fehlerzweig von scan().
        for platform in ["freebsd", "android"] {
            let scan = scan_hardware(
                &FakeCommands::new(&[]),
                &FakeFs::default(),
                &FakeOs::linux(16 * GB, GB).platform(platform, "FreeBSD"),
            );

            assert!(scan.gpus.is_empty());
            assert_eq!(scan.notes.len(), 1);
            let HardwareNote::Text(text) = &scan.notes[0] else {
                panic!("Erkennungsfehler ist Klartext, nicht i18n");
            };
            assert!(
                text.starts_with("Hardware-Erkennung teilweise fehlgeschlagen:"),
                "unerwarteter Hinweis: {text}"
            );
            assert!(text.contains(platform));
            // Der Basisblock bleibt trotzdem gefüllt.
            assert_eq!(scan.platform, platform);
            assert_eq!(scan.cpu_cores, 16);
            assert_eq!(scan.total_mem_gb, 16.0);
            assert_eq!(scan.model_budget_gb, 8.8);
        }
    }

    #[test]
    fn scan_serialisiert_camel_case_und_ganze_zahlen() {
        let commands = &[
            ("nvidia-smi", Some(SMI_RTX_4090)),
            ("lspci", Some(LSPCI_RTX_4090)),
        ];
        let scan = scan_with(commands, &FakeFs::default(), 23_160_000_000);
        let json = serde_json::to_value(&scan).expect("Scan serialisierbar");

        assert_eq!(json["osVersion"], "6.8.0-155-generic");
        assert_eq!(json["totalMemGB"], 21.6);
        assert_eq!(json["gpus"][0]["vramGB"], 24);
        assert_eq!(json["gpus"][0]["vramLabel"], "24.0 GB");
        assert_eq!(json["recommendation"]["primary"], "linux-cuda-12.8");
        assert!(json.get("modelBudgetGB").is_some());

        // Golden-Detail: ganze Zahlen ohne Nachkommastelle wie JSON.stringify.
        let text = serde_json::to_string(&scan).expect("Serialisierung");
        assert!(text.contains("\"vramGB\":24,"), "JSON war: {text}");
        assert!(text.contains("\"modelBudgetGB\":24,"));
    }

    #[test]
    fn notiz_wird_als_schluessel_und_klartext_serialisiert() {
        let schluessel = serde_json::to_value(HardwareNote::key(
            "hw.note.accelDevice",
            vec![("list", "accel0".to_string())],
        ))
        .expect("serialisierbar");
        assert_eq!(schluessel["key"], "hw.note.accelDevice");
        assert_eq!(schluessel["params"]["list"], "accel0");

        let text = serde_json::to_value(HardwareNote::text("kaputt")).expect("serialisierbar");
        assert_eq!(text, serde_json::Value::String("kaputt".to_string()));
    }

    /* --------------------------- detect_windows --------------------------- */

    /// Typische nvidia-smi-Ausgabe unter Windows (`noheader,nounits`, MiB).
    const WIN_SMI_4070TI: &str = "NVIDIA GeForce RTX 4070 Ti, 12282, 11234, 551.86, 8.9";

    /// `Get-CimInstance Win32_VideoController | ConvertTo-Json` mit drei
    /// Controllern: die NVIDIA steht zusätzlich in nvidia-smi, die UHD ist eine
    /// iGPU mit UInt32-AdapterRAM, der Basic-Adapter hat gar keinen VRAM.
    const WIN_GPU_JSON: &str = r#"[
      {"Name":"NVIDIA GeForce RTX 4070 Ti","DriverVersion":"31.0.15.4680","AdapterRAM":4293918720,"VideoProcessor":"NVIDIA GeForce RTX 4070 Ti"},
      {"Name":"Intel(R) UHD Graphics 770","DriverVersion":"31.0.101.5333","AdapterRAM":1073741824,"VideoProcessor":"Intel(R) UHD Graphics Family"},
      {"Name":"Microsoft Basic Display Adapter","DriverVersion":"10.0.19041.1","AdapterRAM":0,"VideoProcessor":"Microsoft Basic Render Driver"}
    ]"#;

    /// `Get-PnpDevice`: ein echter Beschleuniger, ein USB-Gerät mit
    /// NPU-Wortlaut (Rauschen) und ein NPU-Treiber ohne Beschleuniger-Klasse.
    const WIN_NPU_JSON: &str = r#"[
      {"FriendlyName":"Intel(R) AI Boost","Status":"OK","Class":"ComputeAccelerator","InstanceId":"PCI\\VEN_8086&DEV_7D1D"},
      {"FriendlyName":"USB Input Device (NPU helper)","Status":"OK","Class":"USB","InstanceId":"USB\\VID_046D"},
      {"FriendlyName":"Microsoft Hexagon NPU","Status":"OK","Class":"SoftwareDevice","InstanceId":"SWD\\MSHEXAGON"}
    ]"#;

    #[test]
    fn windows_erkennt_nvidia_aus_smi_und_wmi_rest_als_integriert() {
        let cmd = FakeCommands::by_fragment(&[
            ("nvidia-smi", Some(WIN_SMI_4070TI)),
            ("Win32_VideoController", Some(WIN_GPU_JSON)),
        ]);
        let detected = detect_windows(&cmd);

        assert_eq!(detected.gpus.len(), 3, "smi-GPU plus zwei WMI-Controller");
        let nvidia = &detected.gpus[0];
        assert_eq!(nvidia.vendor, "NVIDIA");
        assert_eq!(nvidia.source, "nvidia-smi");
        assert_eq!(nvidia.vram_bytes, Some(12_282 * 1024 * 1024));
        assert_eq!(nvidia.vram_free_bytes, Some(11_234 * 1024 * 1024));
        assert_eq!(nvidia.driver.as_deref(), Some("551.86"));
        assert_eq!(nvidia.compute_cap.as_deref(), Some("8.9"));
        assert!(nvidia.discrete);
        assert!(nvidia.vram_source.is_none(), "smi-GPUs tragen keine Quelle");

        let igpu = detected
            .gpus
            .iter()
            .find(|gpu| gpu.name.contains("UHD Graphics 770"))
            .expect("iGPU aus WMI");
        assert_eq!(igpu.vendor, "Intel");
        assert!(!igpu.discrete, "UHD 770 ist eine iGPU");
        assert_eq!(igpu.vram_bytes, Some(GB), "AdapterRAM als Startwert");
        assert_eq!(igpu.vram_source.as_deref(), Some("wmi"));
        assert_eq!(igpu.vram_approx, Some(true));
        assert_eq!(igpu.driver.as_deref(), Some("31.0.101.5333"));
        assert_eq!(
            igpu.backends,
            vec![
                "vulkan".to_string(),
                "sycl".to_string(),
                "openvino".to_string()
            ]
        );

        let basic = detected
            .gpus
            .iter()
            .find(|gpu| gpu.name.contains("Basic Display"))
            .expect("Basic-Adapter aus WMI");
        assert_eq!(basic.vendor, "Unbekannt");
        assert!(!basic.discrete, "Basic-Display teilt den Hauptspeicher");
        assert_eq!(basic.vram_bytes, None, "AdapterRAM 0 ist kein VRAM");
        assert!(basic.vram_source.is_none());
        assert_eq!(basic.vram_approx, Some(true));

        assert!(!detected.has_rocm);
        assert_eq!(detected.vulkan_devices.len(), 3);
        assert!(detected.notes.is_empty(), "Windows meldet keine Notizen");
    }

    #[test]
    fn windows_nutzt_registry_vram_statt_gekapptem_adapterram() {
        // AdapterRAM ist mit ~4 GB gekappt, die Registry kennt die echten 20 GB.
        let gpu_json = r#"{"Name":"AMD Radeon RX 7900 XT","DriverVersion":"31.0.24033.1003","AdapterRAM":4293918720,"VideoProcessor":"AMD Radeon Graphics Processor (0x744C)"}"#;
        let registry_json = r#"{"DriverDesc":"AMD Radeon RX 7900 XT","Vram":21474836480}"#;
        let cmd = FakeCommands::by_fragment(&[
            ("Win32_VideoController", Some(gpu_json)),
            ("qwMemorySize", Some(registry_json)),
        ]);
        let detected = detect_windows(&cmd);

        assert_eq!(detected.gpus.len(), 1);
        let gpu = &detected.gpus[0];
        assert_eq!(gpu.vendor, "AMD");
        assert!(gpu.discrete);
        assert_eq!(gpu.vram_bytes, Some(20 * GB), "Registry gewinnt");
        assert_eq!(gpu.vram_source.as_deref(), Some("registry"));
        assert_eq!(gpu.vram_approx, Some(false), "Registry-Wert ist exakt");
        assert!(detected.has_rocm, "AMD-GPU zählt als ROCm-Kandidat");
        assert_eq!(
            detected.vulkan_devices,
            vec!["AMD Radeon RX 7900 XT".to_string()]
        );
    }

    #[test]
    fn windows_verwirft_adapterram_am_uint32_maximum_und_schaetzt_aus_dem_namen() {
        let gpu_json = r#"{"Name":"NVIDIA GeForce RTX 4060 Ti","DriverVersion":"551.86","AdapterRAM":4294967295}"#;
        let detected = detect_windows(&FakeCommands::by_fragment(&[(
            "Win32_VideoController",
            Some(gpu_json),
        )]));

        let gpu = &detected.gpus[0];
        assert_eq!(
            gpu.vram_bytes,
            Some(8 * GB),
            "Name-Schätzung ersetzt den unbrauchbaren UInt32-Wert"
        );
        assert_eq!(gpu.vram_source.as_deref(), Some("estimate"));
        assert_eq!(gpu.vram_approx, Some(true));
    }

    #[test]
    fn windows_erkennt_npu_und_verwirft_usb_geraete() {
        let cmd = FakeCommands::by_fragment(&[("Get-PnpDevice", Some(WIN_NPU_JSON))]);
        let detected = detect_windows(&cmd);

        assert_eq!(detected.npus.len(), 2, "USB-Gerät fällt raus");
        let boost = &detected.npus[0];
        assert_eq!(boost.vendor, "Intel");
        assert_eq!(boost.name, "Intel(R) AI Boost");
        assert_eq!(boost.status.as_deref(), Some("OK"));
        assert_eq!(boost.usable_by, "openvino");
        assert!(boost.pci_id.is_none());

        let hexagon = &detected.npus[1];
        assert_eq!(hexagon.usable_by, "experimental");
        assert!(detected.has_npu);
        assert!(detected.gpus.is_empty());
    }

    #[test]
    fn windows_leere_und_kaputte_ausgaben_ergeben_keine_gpus() {
        // Vorhandene, aber unbrauchbare Ausgaben: leere Strings und kaputtes
        // JSON dürfen keine Panik und keine Phantom-GPU erzeugen.
        let broken = FakeCommands::by_fragment(&[
            ("nvidia-smi", Some("")),
            ("Win32_VideoController", Some("kein json")),
            ("qwMemorySize", Some("{kaputt")),
            ("Get-PnpDevice", Some("[]")),
        ]);
        for cmd in [&broken, &FakeCommands::new(&[])] {
            let detected = detect_windows(cmd);
            assert!(detected.gpus.is_empty());
            assert!(detected.npus.is_empty());
            assert!(detected.notes.is_empty());
            assert!(!detected.has_npu);
            assert!(!detected.has_rocm);
            assert!(detected.vulkan_devices.is_empty());
            assert!(detected.unified_memory.is_none());
            assert!(detected.memory_bytes.is_none());
        }
    }

    /* ----------------------------- detect_mac ----------------------------- */

    const MAC_APPLE_SILICON_JSON: &str = r#"{
      "SPDisplaysDataType" : [
        {
          "_name" : "Apple M3 Pro",
          "sppci_model" : "Apple M3 Pro",
          "spdisplays_metal" : "Supported, feature set macOS GPUFamily2 v1",
          "spdisplays_mtlsupport" : "Supported",
          "spdisplays_vram" : "18 GB",
          "spdisplays_vram_shared" : "18 GB"
        }
      ]
    }"#;

    const MAC_INTEL_DGPU_JSON: &str = r#"{
      "SPDisplaysDataType" : [
        {
          "sppci_model" : "AMD Radeon Pro 5500M",
          "spdisplays_mtlsupport" : "Supported",
          "spdisplays_vram" : "4 GB"
        }
      ]
    }"#;

    const MAC_MEM_BYTES: u64 = 19_327_352_832;

    fn mac_commands(arch_mem: u64, displays: &str) -> FakeCommands {
        let mem = format!("{arch_mem}\n");
        FakeCommands::by_fragment(&[
            ("sysctl -n machdep.cpu.brand_string", Some("Apple M3 Pro\n")),
            ("sysctl -n hw.memsize", Some(mem.as_str())),
            ("system_profiler", Some(displays)),
        ])
    }

    fn mac_os(arch: &str) -> FakeOs {
        FakeOs::linux(MAC_MEM_BYTES, GB)
            .platform("darwin", "Darwin")
            .arch(arch)
    }

    #[test]
    fn mac_apple_silicon_nutzt_unified_memory_und_erkennt_metal() {
        let detected = detect_mac(
            &mac_commands(MAC_MEM_BYTES, MAC_APPLE_SILICON_JSON),
            &mac_os("arm64"),
        );

        assert_eq!(detected.gpus.len(), 1);
        let gpu = &detected.gpus[0];
        assert_eq!(gpu.vendor, "Apple");
        assert_eq!(gpu.name, "Apple M3 Pro");
        assert_eq!(gpu.source, "system_profiler");
        assert!(
            !gpu.discrete,
            "Apple Silicon ist Unified Memory, keine diskrete Karte"
        );
        assert_eq!(
            gpu.vram_bytes,
            Some(12_756_052_869),
            "66 % des System-RAM, gerundet wie im Original"
        );
        assert_eq!(gpu.vram_approx, Some(true));
        assert_eq!(gpu.unified_memory, Some(true));
        assert_eq!(gpu.metal, Some(true));
        assert_eq!(gpu.backends, vec!["metal".to_string()]);

        assert_eq!(detected.npus.len(), 1);
        assert_eq!(detected.npus[0].vendor, "Apple");
        assert_eq!(detected.npus[0].name, "Apple Neural Engine (ANE)");
        assert_eq!(detected.npus[0].status.as_deref(), Some("vorhanden"));
        assert_eq!(detected.npus[0].usable_by, "info");
        assert_eq!(
            detected.notes,
            vec![HardwareNote::key("hw.note.appleNeuralEngine", Vec::new())]
        );
        assert!(detected.has_npu);
        assert!(!detected.has_rocm);
        assert!(detected.vulkan_devices.is_empty());
        assert_eq!(detected.unified_memory, Some(true));
        assert_eq!(detected.memory_bytes, Some(MAC_MEM_BYTES));
    }

    #[test]
    fn mac_intel_liest_vram_einer_diskreten_karte_aus_system_profiler() {
        let detected = detect_mac(
            &mac_commands(MAC_MEM_BYTES, MAC_INTEL_DGPU_JSON),
            &mac_os("x64"),
        );

        assert_eq!(detected.gpus.len(), 1);
        let gpu = &detected.gpus[0];
        assert_eq!(gpu.vendor, "AMD");
        assert!(gpu.discrete, "Intel-Macs mit dGPU sind diskret");
        assert_eq!(gpu.vram_bytes, Some(4 * GB));
        assert_eq!(gpu.vram_approx, Some(false));
        assert_eq!(gpu.unified_memory, Some(false));
        assert_eq!(gpu.metal, Some(true));
        assert!(detected.npus.is_empty());
        assert!(detected.notes.is_empty(), "kein ANE ohne Apple Silicon");
        assert!(!detected.has_npu);
        assert_eq!(detected.unified_memory, Some(false));
        assert_eq!(detected.memory_bytes, Some(MAC_MEM_BYTES));
    }

    #[test]
    fn mac_apple_silicon_ohne_system_profiler_faellt_auf_sysctl_zurueck() {
        let cmd = FakeCommands::by_fragment(&[
            ("sysctl -n machdep.cpu.brand_string", Some("Apple M2\n")),
            ("sysctl -n hw.memsize", Some("17179869184\n")),
            ("system_profiler", Some("")),
        ]);
        let detected = detect_mac(&cmd, &mac_os("arm64"));

        assert_eq!(detected.gpus.len(), 1, "Ersatz-GPU aus sysctl");
        let gpu = &detected.gpus[0];
        assert_eq!(gpu.name, "Apple M2 (GPU)");
        assert_eq!(gpu.source, "sysctl");
        assert_eq!(gpu.vram_bytes, Some(11_338_713_661));
        assert_eq!(gpu.vram_approx, Some(true));
        assert_eq!(gpu.unified_memory, Some(true));
        assert_eq!(gpu.metal, Some(true));
        assert!(detected.has_npu);
        assert_eq!(detected.memory_bytes, Some(17_179_869_184));
    }

    #[test]
    fn mac_kaputtes_json_ergibt_auf_intel_keine_gpu() {
        let cmd = FakeCommands::by_fragment(&[
            ("sysctl -n hw.memsize", Some("17179869184\n")),
            ("system_profiler", Some("kein json")),
        ]);
        let detected = detect_mac(&cmd, &mac_os("x64"));

        assert!(detected.gpus.is_empty());
        assert!(detected.npus.is_empty());
        assert!(detected.notes.is_empty());
        assert!(!detected.has_npu);
        assert_eq!(detected.unified_memory, Some(false));
        assert_eq!(
            detected.memory_bytes,
            Some(17_179_869_184),
            "sysctl-Wert gewinnt gegen os.totalmem()"
        );
    }

    /* ------------------- scan_hardware über die Plattform-Weiche ------------------- */

    #[test]
    fn scan_windows_nimmt_das_registry_budget_und_empfiehlt_vulkan() {
        let gpu_json = r#"[
          {"Name":"AMD Radeon RX 7900 XT","DriverVersion":"31.0.24033.1003","AdapterRAM":4293918720},
          {"Name":"Intel(R) UHD Graphics 770","DriverVersion":"31.0.101.5333","AdapterRAM":1073741824}
        ]"#;
        let registry_json = r#"{"DriverDesc":"AMD Radeon RX 7900 XT","Vram":21474836480}"#;
        let cmd = FakeCommands::by_fragment(&[
            ("Win32_VideoController", Some(gpu_json)),
            ("qwMemorySize", Some(registry_json)),
        ]);
        let scan = scan_hardware(
            &cmd,
            &FakeFs::default(),
            &FakeOs::linux(32 * GB, 8 * GB).platform("win32", "Windows_NT"),
        );

        assert_eq!(scan.platform, "win32");
        assert!(scan.os_name.starts_with("Windows "));
        assert_eq!(scan.gpus.len(), 2);
        assert_eq!(scan.model_budget_gb, 20.0, "Registry-VRAM der 7900 XT");
        assert_eq!(scan.model_budget_source, "VRAM: AMD Radeon RX 7900 XT");
        assert_eq!(scan.recommendation.primary, "win-vulkan");
        assert!(scan.unified_memory.is_none());
        assert!(scan.memory_bytes.is_none());

        let dgpu = scan
            .gpus
            .iter()
            .find(|gpu| gpu.name.contains("7900 XT"))
            .expect("dGPU");
        let json = serde_json::to_value(dgpu).expect("serialisierbar");
        assert_eq!(json["vramSource"], "registry");
        assert_eq!(json["vramApprox"], false);
        let scan_json = serde_json::to_value(&scan).expect("serialisierbar");
        assert!(
            scan_json.get("unifiedMemory").is_none(),
            "Windows liefert kein unifiedMemory: {scan_json}"
        );
    }

    #[test]
    fn windows_verwirft_wmi_eintraege_die_nvidia_smi_schon_meldet() {
        // 1:1 wie im Original: sobald nvidia-smi eine Karte meldet, fallen ALLE
        // WMI-Controller mit demselben ersten Wort ("NVIDIA") raus — auch eine
        // zweite, von smi nicht gesehene Karte.
        let gpu_json = r#"[
          {"Name":"NVIDIA GeForce RTX 4070 Ti","DriverVersion":"31.0.15.4680","AdapterRAM":4293918720},
          {"Name":"NVIDIA GeForce RTX 4060 Ti","DriverVersion":"31.0.15.4680","AdapterRAM":4293918720}
        ]"#;
        let cmd = FakeCommands::by_fragment(&[
            ("nvidia-smi", Some(WIN_SMI_4070TI)),
            ("Win32_VideoController", Some(gpu_json)),
        ]);
        let detected = detect_windows(&cmd);

        assert_eq!(detected.gpus.len(), 1, "nur die smi-GPU bleibt");
        assert_eq!(detected.gpus[0].source, "nvidia-smi");

        // Ohne smi bleiben beide WMI-Karten erhalten.
        let without_smi = detect_windows(&FakeCommands::by_fragment(&[(
            "Win32_VideoController",
            Some(gpu_json),
        )]));
        assert_eq!(without_smi.gpus.len(), 2);
    }

    #[test]
    fn scan_mac_setzt_unified_memory_und_memory_bytes() {
        let scan = scan_hardware(
            &mac_commands(MAC_MEM_BYTES, MAC_APPLE_SILICON_JSON),
            &FakeFs::default(),
            &mac_os("arm64"),
        );

        assert_eq!(scan.platform, "darwin");
        assert_eq!(scan.recommendation.primary, "macos-arm64");
        assert_eq!(scan.unified_memory, Some(true));
        assert_eq!(scan.memory_bytes, Some(MAC_MEM_BYTES));
        assert_eq!(scan.total_mem_gb, 18.0);
        assert_eq!(scan.model_budget_gb, 9.9, "iGPU-only: 18 GB * 0.55 = 9.9");
        assert_eq!(
            scan.model_budget_source,
            "RAM (integrierte GPU, geteilter Speicher)"
        );

        let json = serde_json::to_value(&scan).expect("serialisierbar");
        assert_eq!(json["unifiedMemory"], true);
        assert_eq!(json["memoryBytes"], MAC_MEM_BYTES);
        assert_eq!(json["gpus"][0]["unifiedMemory"], true);
        assert_eq!(json["gpus"][0]["metal"], true);
        assert_eq!(json["gpus"][0]["vramApprox"], true);
    }

    #[test]
    fn scan_mac_intel_empfiehlt_den_x64_build() {
        let scan = scan_hardware(
            &mac_commands(MAC_MEM_BYTES, MAC_INTEL_DGPU_JSON),
            &FakeFs::default(),
            &mac_os("x64"),
        );

        assert_eq!(scan.recommendation.primary, "macos-x64");
        assert_eq!(scan.model_budget_gb, 4.0, "4-GB-dGPU bestimmt das Budget");
        assert_eq!(scan.model_budget_source, "VRAM: AMD Radeon Pro 5500M");
        assert_eq!(scan.unified_memory, Some(false));
    }

    /* ------------------------- reale Sonden ------------------------- */

    #[test]
    fn system_runner_gibt_erfolgreiche_ausgabe_zurueck() {
        let out = SystemCommandRunner::default().run("sh", &["-c", "printf hallo"]);
        assert_eq!(out.as_deref(), Some("hallo"));
    }

    #[test]
    fn system_runner_schluckt_fehler() {
        let runner = SystemCommandRunner::default();
        assert_eq!(runner.run("sh", &["-c", "exit 3"]), None);
        assert_eq!(runner.run("modelharbor-gibt-es-nicht", &[]), None);
    }

    #[test]
    fn system_runner_bricht_bei_zeitueberschreitung_ab() {
        let runner = SystemCommandRunner::new(Duration::from_millis(200));
        let started = Instant::now();
        assert_eq!(runner.run("sh", &["-c", "sleep 3"]), None);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "Timeout greift nicht: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn echte_sonde_auf_dieser_maschine_funktioniert() {
        let scan = scan_hardware_on_this_host();
        assert_eq!(scan.platform, platform_name());
        assert_eq!(scan.arch, arch_name());
        assert!(scan.cpu_cores >= 1);
        assert!(scan.total_mem_bytes > 0, "Speichergröße muss lesbar sein");
        assert!(scan.total_mem_gb > 0.0);
        assert!(scan.model_budget_gb > 0.0);
        assert!(!scan.recommendation.candidates.is_empty());
    }
}
