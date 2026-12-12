//! Backend-Katalog und -Verwaltung — Port von `electron/backends.js`.
//!
//! Die Tabelle ist bewusst statisch: Backend-IDs sind die einzige Sache, die
//! aus dem Renderer in Dateisystempfade fließt. Eine feste Allowlist schließt
//! `..`, Pfadteile und Präfix-Kollisionen strukturell aus — genau wie im
//! Electron-Code, nur ohne die Laufzeitprüfung `hasOwnProperty`.
//!
//! Anzeigetexte (`label`, `note`) stehen hier als Metadaten, nicht als
//! Verdict-Logik. Fehlerkennungen bleiben dagegen i18n-Keys.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hardware::HardwareScan;
use crate::hf::{self, HfError};
use crate::paths::{self, PathError};
use crate::updater::{self, Asset};

/// Zielplattform eines Backends, in der Schreibweise der Node-`process.platform`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Win32,
    Linux,
    Darwin,
    /// Gilt für jedes Betriebssystem (bisher nur ONNX Runtime).
    Any,
}

impl Platform {
    /// Wert, wie ihn `process.platform` liefern würde.
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Win32 => "win32",
            Platform::Linux => "linux",
            Platform::Darwin => "darwin",
            Platform::Any => "any",
        }
    }

    /// Liest den Plattform-Namen aus `process.platform` bzw.
    /// `hardware::HardwareState::platform`. Unbekannte Systeme liefern `None`;
    /// dann passt kein LLM-Backend (ONNX läuft überall).
    #[must_use]
    pub fn from_node_name(name: &str) -> Option<Platform> {
        match name {
            "win32" => Some(Platform::Win32),
            "linux" => Some(Platform::Linux),
            "darwin" => Some(Platform::Darwin),
            "any" => Some(Platform::Any),
            _ => None,
        }
    }
}

/// Zielarchitektur eines Backends, in der Schreibweise von `process.arch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X64,
    Arm64,
    Any,
}

impl Arch {
    /// Wert, wie ihn `process.arch` liefern würde.
    pub fn as_str(self) -> &'static str {
        match self {
            Arch::X64 => "x64",
            Arch::Arm64 => "arm64",
            Arch::Any => "any",
        }
    }

    /// Architektur aus dem Electron-Namen (`x64`, `arm64`). Unbekannt ⇒ `None`;
    /// dann passt kein LLM-Backend (ONNX läuft überall).
    #[must_use]
    pub fn from_node_name(name: &str) -> Option<Arch> {
        match name {
            "x64" => Some(Arch::X64),
            "arm64" => Some(Arch::Arm64),
            "any" => Some(Arch::Any),
            _ => None,
        }
    }
}

/// Eine Asset-Regel: welches Release-Paket gehört zu diesem Backend?
#[derive(Debug, Clone, Copy)]
pub struct AssetRule {
    /// Regex-Quelle, ohne Delimiter, ohne Flags; wird case-insensitiv angewandt.
    pub pattern: &'static str,
    /// Fehlt ein Pflicht-Asset, ist das Release für dieses Backend unbrauchbar.
    pub required: bool,
}

/// Ein installierbares Backend.
#[derive(Debug, Clone, Copy)]
pub struct BackendDef {
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    pub platform: Platform,
    pub arch: Arch,
    pub assets: &'static [AssetRule],
    /// Vom Hersteller als experimentell markiert (ROCm, SYCL, OpenVINO …).
    pub experimental: bool,
    /// Kann eine NPU ansprechen (OpenVINO, ONNX Runtime).
    pub npu: bool,
    /// PrismML-Fork von llama.cpp (Bonsai/Q2_0/PTQ1_0).
    pub prism: bool,
    /// Über die Python-Runtime installiert statt als Archiv entpackt.
    pub onnx: bool,
}

const fn asset(pattern: &'static str, required: bool) -> AssetRule {
    AssetRule { pattern, required }
}

/// Alle bekannten Backends — 1:1 aus `electron/backends.js`.
pub static BACKENDS: &[BackendDef] = &[
    BackendDef {
        id: "win-cuda-12.4",
        label: "NVIDIA CUDA 12.4",
        note: "Schnellster Weg für NVIDIA auf Windows. Benötigt aktuellen NVIDIA-Treiber.",
        platform: Platform::Win32,
        arch: Arch::X64,
        assets: &[
            asset(r"^llama-.*-bin-win-cuda-12\.4-x64\.zip$", true),
            asset(r"^cudart-llama.*-bin-win-cuda-12\.4-x64\.zip$", false),
        ],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "win-cuda-13.5",
        label: "NVIDIA CUDA 13.5",
        note: "Neueste CUDA-Version — nur mit sehr aktuellem Treiber sinnvoll.",
        platform: Platform::Win32,
        arch: Arch::X64,
        assets: &[
            asset(r"^llama-.*-bin-win-cuda-13\.5-x64\.zip$", true),
            asset(r"^cudart-llama.*-bin-win-cuda-13\.5-x64\.zip$", false),
        ],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "win-vulkan",
        label: "Vulkan (NVIDIA/AMD/Intel)",
        note: "Universell für alle GPUs, kleiner Download. Etwas langsamer als CUDA/ROCm.",
        platform: Platform::Win32,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-win-vulkan-x64\.zip$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "win-rocm",
        label: "AMD ROCm/HIP (experimentell)",
        note: "AMD-Beschleunigung unter Windows. Treiberkompatibilität ist heikel — Vulkan ist der sichere Weg.",
        platform: Platform::Win32,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-win-rocm-.*-x64\.zip$", true)],
        experimental: true,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "win-sycl",
        label: "Intel SYCL / oneAPI (experimentell)",
        note: "Für Intel Arc / integrierte Intel-GPUs. Benötigt Intel-Treiber.",
        platform: Platform::Win32,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-win-sycl-x64\.zip$", true)],
        experimental: true,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "win-openvino",
        label: "Intel OpenVINO / NPU (experimentell)",
        note: "Kann die Intel-NPU (Core Ultra) nutzen. Nur kleine Modelle, experimentell.",
        platform: Platform::Win32,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-win-openvino-.*-x64\.zip$", true)],
        experimental: true,
        npu: true,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "win-cpu-x64",
        label: "CPU (x64)",
        note: "Läuft immer, auch ohne GPU. Langsam, aber zuverlässig.",
        platform: Platform::Win32,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-win-cpu-x64\.zip$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "win-cpu-arm64",
        label: "CPU (ARM64)",
        note: "Für Windows on ARM.",
        platform: Platform::Win32,
        arch: Arch::Arm64,
        assets: &[asset(r"^llama-.*-bin-win-cpu-arm64\.zip$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "win-vulkan-arm64",
        label: "Vulkan (ARM64)",
        note: "Für Windows-on-ARM-Geräte mit Adreno/Qualcomm-GPU.",
        platform: Platform::Win32,
        arch: Arch::Arm64,
        assets: &[asset(r"^llama-.*-bin-win-vulkan-arm64\.zip$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "win-cuda-13.5-arm64",
        label: "NVIDIA CUDA 13.5 (ARM64)",
        note: "NVIDIA auf Windows ARM64.",
        platform: Platform::Win32,
        arch: Arch::Arm64,
        assets: &[asset(r"^llama-.*-bin-win-cuda-13\.5-arm64\.zip$", true)],
        experimental: true,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "linux-cuda-12.8",
        label: "NVIDIA CUDA 12.8",
        note: "Schnellster Weg für NVIDIA unter Linux.",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[
            asset(r"^llama-.*-bin-ubuntu-cuda-12\.8-x64\.tar\.gz$", true),
            asset(r"^cudart-llama.*-bin-ubuntu-cuda-12\.8-x64\.tar\.gz$", false),
        ],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "linux-vulkan",
        label: "Vulkan (NVIDIA/AMD/Intel)",
        note: "Universell, kleiner Download, treiberunabhängig.",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-ubuntu-vulkan-x64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "linux-rocm",
        label: "AMD ROCm/HIP",
        note: "AMD-Beschleunigung unter Linux. Benötigt ROCm-Runtime/Treiber.",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-ubuntu-rocm-.*-x64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "linux-sycl-fp16",
        label: "Intel SYCL / oneAPI (experimentell)",
        note: "Für Intel Arc unter Linux. Benötigt oneAPI-Runtime.",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-ubuntu-sycl-fp16-x64\.tar\.gz$", true)],
        experimental: true,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "linux-openvino",
        label: "Intel OpenVINO / NPU (experimentell)",
        note: "Kann die Intel-NPU nutzen. Nur kleine Modelle, experimentell.",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-ubuntu-openvino-.*-x64\.tar\.gz$", true)],
        experimental: true,
        npu: true,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "linux-cpu",
        label: "CPU (x64)",
        note: "Läuft immer, auch ohne GPU.",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-ubuntu-x64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "linux-cpu-arm64",
        label: "CPU (ARM64)",
        note: "Für ARM64-Linux (Raspberry Pi, Jetson, Server).",
        platform: Platform::Linux,
        arch: Arch::Arm64,
        assets: &[asset(r"^llama-.*-bin-ubuntu-arm64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "linux-vulkan-arm64",
        label: "Vulkan (ARM64)",
        note: "Vulkan auf ARM64.",
        platform: Platform::Linux,
        arch: Arch::Arm64,
        assets: &[asset(r"^llama-.*-bin-ubuntu-vulkan-arm64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "macos-arm64",
        label: "macOS Apple Silicon (Metal)",
        note: "Metal-Backend für M1/M2/M3/M4 — GPU und Unified Memory werden genutzt.",
        platform: Platform::Darwin,
        arch: Arch::Arm64,
        assets: &[asset(r"^llama-.*-bin-macos-arm64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "macos-x64",
        label: "macOS Intel (CPU)",
        note: "Für Intel-Macs. Metal-Unterstützung ist dort eingeschränkt.",
        platform: Platform::Darwin,
        arch: Arch::X64,
        assets: &[asset(r"^llama-.*-bin-macos-x64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: false,
        onnx: false,
    },
    BackendDef {
        id: "onnx",
        label: "ONNX Runtime (NPU)",
        note: "ONNXRuntime GenAI für ONNX-/NPU-Modelle (AMD Ryzen AI, Intel OpenVINO, DirectML, CPU). Braucht Python 3.10–3.12 im System.",
        platform: Platform::Any,
        arch: Arch::Any,
        assets: &[],
        experimental: true,
        npu: true,
        prism: false,
        onnx: true,
    },
    BackendDef {
        id: "linux-prism-cuda-12.4",
        label: "NVIDIA CUDA 12.4 (PrismML)",
        note: "PrismML CUDA 12.4 für Bonsai-Modelle. Schnellster Weg für NVIDIA Linux.",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[asset(r"^llama-prism-b.*-bin-linux-cuda-12\.4-x64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: true,
        onnx: false,
    },
    BackendDef {
        id: "linux-prism-cuda-12.8",
        label: "NVIDIA CUDA 12.8 (PrismML)",
        note: "PrismML CUDA 12.8 für Bonsai-Modelle.",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[asset(r"^llama-prism-b.*-bin-linux-cuda-12\.8-x64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: true,
        onnx: false,
    },
    BackendDef {
        id: "linux-prism-cuda-13.3",
        label: "NVIDIA CUDA 13.3 (PrismML)",
        note: "PrismML CUDA 13.3 für Bonsai-Modelle (neueste CUDA).",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[asset(r"^llama-prism-b.*-bin-linux-cuda-13\.3-x64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: true,
        onnx: false,
    },
    BackendDef {
        id: "linux-prism-vulkan",
        label: "Vulkan (PrismML)",
        note: "PrismML Vulkan — universell, treiberunabhängig.",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[asset(r"^llama-prism-b.*-bin-ubuntu-vulkan-x64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: true,
        onnx: false,
    },
    BackendDef {
        id: "linux-prism-cpu",
        label: "CPU (x64) (PrismML)",
        note: "PrismML CPU — läuft immer.",
        platform: Platform::Linux,
        arch: Arch::X64,
        assets: &[asset(r"^llama-prism-b.*-bin-ubuntu-x64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: true,
        onnx: false,
    },
    BackendDef {
        id: "win-prism-vulkan",
        label: "Vulkan (PrismML)",
        note: "PrismML Vulkan für Windows.",
        platform: Platform::Win32,
        arch: Arch::X64,
        assets: &[asset(r"^llama-prism-b.*-bin-win-vulkan-x64\.zip$", true)],
        experimental: false,
        npu: false,
        prism: true,
        onnx: false,
    },
    BackendDef {
        id: "win-prism-cpu",
        label: "CPU (x64) (PrismML)",
        note: "PrismML CPU für Windows.",
        platform: Platform::Win32,
        arch: Arch::X64,
        assets: &[asset(r"^llama-prism-b.*-bin-win-cpu-x64\.zip$", true)],
        experimental: false,
        npu: false,
        prism: true,
        onnx: false,
    },
    BackendDef {
        id: "macos-prism-arm64",
        label: "macOS Apple Silicon Metal (PrismML)",
        note: "PrismML Metal für M1/M2/M3/M4.",
        platform: Platform::Darwin,
        arch: Arch::Arm64,
        assets: &[asset(r"^llama-prism-b.*-bin-macos-arm64\.tar\.gz$", true)],
        experimental: false,
        npu: false,
        prism: true,
        onnx: false,
    },
];

/// Schlägt ein Backend über seine ID nach. Die ID ist der einzige Schlüssel,
/// der aus dem Renderer kommt — deshalb gibt es keinen anderen Zugang.
pub fn find(id: &str) -> Option<&'static BackendDef> {
    BACKENDS.iter().find(|def| def.id == id)
}

/// Ist die ID bekannt? Kurzform für Aufrufer, die nur ablehnen wollen.
pub fn is_known(id: &str) -> bool {
    find(id).is_some()
}

impl BackendDef {
    /// Gilt dieses Backend für die übergebene Plattform/Architektur?
    /// ONNX Runtime ignoriert beides, weil es über Python läuft.
    pub fn fits(&self, platform: Platform, arch: Arch) -> bool {
        if self.onnx {
            return true;
        }
        self.platform == platform && self.arch == arch
    }

    /// Kompiliert die Asset-Regeln einmal. Der Aufrufer hält das Ergebnis,
    /// damit eine Release-Prüfung nicht pro Datei einen Regex neu baut.
    pub fn compiled_assets(&self) -> Result<Vec<(Regex, bool)>, BackendError> {
        self.assets
            .iter()
            .map(|rule| {
                Regex::new(&format!("(?i){}", rule.pattern))
                    .map(|re| (re, rule.required))
                    .map_err(|err| BackendError::BadPattern {
                        pattern: rule.pattern,
                        reason: err.to_string(),
                    })
            })
            .collect()
    }

    /// Verzeichnis, in dem dieses Backend installiert wird.
    pub fn install_dir(&self, install_root: impl AsRef<Path>) -> Result<PathBuf, BackendError> {
        paths::child_path(install_root, Some(self.id)).map_err(BackendError::InvalidPath)
    }
}

/// Ein Asset aus einem Release, das zu einer Regel passt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAsset<'a> {
    pub name: &'a str,
    pub required: bool,
    /// Die Regel, die gegriffen hat (Regex-Quelle) — nützlich für Logs.
    pub pattern: &'static str,
}

/// Sucht für jede Regel des Backends das passende Release-Asset.
///
/// Reihenfolge und Semantik wie `resolveAssets` aus `backends.js`: pro Regel
/// das ERSTE passende Asset; ein fehlendes Pflicht-Asset bricht ab, ein
/// fehlendes optionales wird still übersprungen.
pub fn resolve_assets<'a>(
    def: &'static BackendDef,
    tag: &str,
    names: &'a [String],
) -> Result<Vec<ResolvedAsset<'a>>, BackendError> {
    let mut out = Vec::new();
    for (rule, (re, required)) in def.assets.iter().zip(def.compiled_assets()?) {
        match names.iter().find(|name| re.is_match(name)) {
            Some(name) => out.push(ResolvedAsset {
                name,
                required,
                pattern: rule.pattern,
            }),
            None if required => {
                return Err(BackendError::AssetMissing {
                    label: def.label,
                    tag: tag.to_string(),
                    pattern: rule.pattern,
                })
            }
            None => {}
        }
    }
    Ok(out)
}

/// Entfernt das Installationsverzeichnis eines bekannten Backends.
///
/// Die `backend_id` kommt ungeprüft von außen. Zwei Hürden stehen davor:
/// die statische Allowlist (unbekannte IDs werden nie zu Pfaden) und ein
/// zusätzlicher Trenner-Check als Schutz, falls die Liste je aus Daten
/// geladen wird. Ein nicht vorhandenes Verzeichnis ist kein Fehler — wie
/// `fs.rm(..., { force: true })` im Electron-Code.
pub fn remove(install_root: impl AsRef<Path>, backend_id: &str) -> Result<PathBuf, BackendError> {
    let def = find(backend_id).ok_or_else(|| BackendError::Unknown {
        id: backend_id.to_string(),
    })?;
    if backend_id.contains('/') || backend_id.contains('\\') || backend_id.starts_with("..") {
        return Err(BackendError::InvalidPath(PathError::Invalid));
    }
    let dir = def.install_dir(install_root)?;
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => Ok(dir),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(dir),
        Err(err) => Err(BackendError::Io(err)),
    }
}

/* ------------------------- Installierte Backends ------------------------- */

/// Dateiname des Manifests, das die Installation in jedes Backend-Verzeichnis legt.
pub const MANIFEST_FILE: &str = "modelharbor-backend.json";

/// Ein installiertes Backend — das Manifest aus [`MANIFEST_FILE`].
///
/// Feldnamen und JSON-Form sind die des Electron-Codes (`camelCase`), damit
/// beide Implementierungen dieselben Dateien lesen und schreiben können.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledBackend {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub release: String,
    #[serde(default)]
    pub release_url: String,
    #[serde(default)]
    pub installed_at: String,
    #[serde(default)]
    pub dir: String,
    pub server_path: String,
    #[serde(default)]
    pub assets: Vec<String>,
    #[serde(default)]
    pub experimental: bool,
    #[serde(default)]
    pub npu: bool,
    /// Trägt nur das ONNX-Manifest.
    #[serde(default)]
    pub onnx: bool,
}

/// Listet die installierten Backends unter `install_root`, sortiert nach ID.
///
/// Wie im Original gilt nur ein Manifest, dessen `serverPath` wirklich existiert;
/// defektes JSON und Verzeichnisse ohne Manifest werden still übersprungen.
/// Anders als dort wird ein Lesefehler auf dem Wurzelverzeichnis nur bei
/// `NotFound` verschluckt (dann ist nichts installiert) — alles andere ist ein
/// echter Fehler und wird gemeldet, statt „nichts installiert“ zu behaupten.
pub fn list_installed(
    install_root: impl AsRef<Path>,
) -> Result<Vec<InstalledBackend>, BackendError> {
    let root = install_root.as_ref();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(BackendError::Io(err)),
    };
    let mut out = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { continue };
        if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            continue;
        }
        // `.tmp` ist das Entpack-Staging der Installation, kein Backend.
        if entry.file_name() == ".tmp" {
            continue;
        }
        let manifest_path = entry.path().join(MANIFEST_FILE);
        let Ok(raw) = std::fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<InstalledBackend>(&raw) else {
            continue;
        };
        if manifest.id.is_empty() || !Path::new(&manifest.server_path).exists() {
            continue;
        }
        out.push(manifest);
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/* ------------------------------- Releases ------------------------------- */

/// Release-Liste des regulären llama.cpp (mehrere Builds, nicht `latest`).
pub const LLAMA_RELEASES_API: &str = "https://api.github.com/repos/ggml-org/llama.cpp/releases";
/// Release-Liste des PrismML-Forks.
pub const PRISM_RELEASES_API: &str = "https://api.github.com/repos/prismml-eng/llama.cpp/releases";

/// Wie viele Releases je Liste abgefragt werden (JS: `per_page`).
pub const LLAMA_PER_PAGE: usize = 25;
pub const PRISM_PER_PAGE: usize = 10;

/// Ein Build gilt erst ab dieser Asset-Zahl als echter Binär-Build; die
/// `latest`-Releases der llama.cpp-Repo enthalten teils nur Tags.
const MIN_LLAMA_ASSETS: usize = 5;
const MIN_PRISM_ASSETS: usize = 3;

/// Cache-Dauer der Release-Listen (JS: 30 bzw. 10 Minuten).
pub const RELEASE_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
pub const PRISM_RELEASE_CACHE_TTL: Duration = Duration::from_secs(10 * 60);

/// Welche Release-Liste gemeint ist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseKind {
    Llama,
    Prism,
}

impl ReleaseKind {
    fn is_prism(self) -> bool {
        matches!(self, ReleaseKind::Prism)
    }

    /// Mindestzahl an Assets, ab der ein Release als Build gilt.
    fn min_assets(self) -> usize {
        match self {
            ReleaseKind::Llama => MIN_LLAMA_ASSETS,
            ReleaseKind::Prism => MIN_PRISM_ASSETS,
        }
    }

    /// `error.noReleaseList` bzw. `error.noPrismReleaseList`.
    fn list_key(self) -> &'static str {
        match self {
            ReleaseKind::Llama => "error.noReleaseList",
            ReleaseKind::Prism => "error.noPrismReleaseList",
        }
    }

    /// `error.noLlamaBuild` bzw. `error.noPrismReleaseBuild`.
    fn build_key(self) -> &'static str {
        match self {
            ReleaseKind::Llama => "error.noLlamaBuild",
            ReleaseKind::Prism => "error.noPrismReleaseBuild",
        }
    }

    fn per_page(self) -> usize {
        match self {
            ReleaseKind::Llama => LLAMA_PER_PAGE,
            ReleaseKind::Prism => PRISM_PER_PAGE,
        }
    }

    fn ttl(self) -> Duration {
        match self {
            ReleaseKind::Llama => RELEASE_CACHE_TTL,
            ReleaseKind::Prism => PRISM_RELEASE_CACHE_TTL,
        }
    }

    fn cache(self) -> &'static Mutex<Option<CachedRelease>> {
        static LLAMA: OnceLock<Mutex<Option<CachedRelease>>> = OnceLock::new();
        static PRISM: OnceLock<Mutex<Option<CachedRelease>>> = OnceLock::new();
        match self {
            ReleaseKind::Llama => LLAMA.get_or_init(|| Mutex::new(None)),
            ReleaseKind::Prism => PRISM.get_or_init(|| Mutex::new(None)),
        }
    }
}

/// Ein Release mit den Binär-Assets eines Backend-Builds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendRelease {
    pub tag: String,
    pub published_at: Option<String>,
    pub html_url: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone)]
struct CachedRelease {
    fetched_at: Instant,
    api: String,
    release: BackendRelease,
}

/// Fehler beim Holen einer Release-Liste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseError {
    /// Die Antwort war keine Liste: `error.noReleaseList` / `error.noPrismReleaseList`.
    NotAList { prism: bool },
    /// Kein Build mit genügend Binär-Assets:
    /// `error.noLlamaBuild` / `error.noPrismReleaseBuild`.
    NoBuild { prism: bool },
    /// GitHub antwortete mit einem anderen Status: `error.downloadFailedHttp` + `{status}`.
    Http { status: u16 },
    /// Zeitlimit überschritten: `error.githubTimeout`.
    Timeout,
    /// Kein JSON: `error.githubInvalidJson`.
    InvalidJson,
    /// Transportfehler (DNS, TLS, Verbindung).
    ///
    /// Das Original reicht hier die rohe Node-Meldung durch; im Port bleibt nur
    /// der i18n-Key — dieselbe Kennung, die [`crate::hf::HfError`] benutzt.
    Network(String),
}

impl ReleaseError {
    /// i18n-Key der Meldung.
    #[must_use]
    pub fn key(&self) -> &'static str {
        match self {
            ReleaseError::NotAList { prism } => {
                if *prism {
                    ReleaseKind::Prism.list_key()
                } else {
                    ReleaseKind::Llama.list_key()
                }
            }
            ReleaseError::NoBuild { prism } => {
                if *prism {
                    ReleaseKind::Prism.build_key()
                } else {
                    ReleaseKind::Llama.build_key()
                }
            }
            ReleaseError::Http { .. } => "error.downloadFailedHttp",
            ReleaseError::Timeout => "error.githubTimeout",
            ReleaseError::InvalidJson => "error.githubInvalidJson",
            ReleaseError::Network(_) => "error.hfNetwork",
        }
    }

    /// Platzhalter für den i18n-Text; `None`, wenn der Key keinen braucht.
    #[must_use]
    pub fn params(&self) -> Option<Value> {
        match self {
            ReleaseError::Http { status } => Some(serde_json::json!({ "status": status })),
            ReleaseError::Network(detail) => Some(serde_json::json!({ "detail": detail })),
            _ => None,
        }
    }

    /// Kurzform der Variante, damit Tests die Art des Fehlers prüfen können.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            ReleaseError::NotAList { .. } => "not-a-list",
            ReleaseError::NoBuild { .. } => "no-build",
            ReleaseError::Http { .. } => "http",
            ReleaseError::Timeout => "timeout",
            ReleaseError::InvalidJson => "invalid-json",
            ReleaseError::Network(_) => "network",
        }
    }
}

impl fmt::Display for ReleaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.key())?;
        if let Some(Value::Object(params)) = self.params() {
            for (name, value) in params {
                write!(f, " {name}={value}")?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for ReleaseError {}

/// Übernimmt die Asset-Fehler des gemeinsamen HTTP-Helfers.
fn release_error(err: HfError) -> ReleaseError {
    match err {
        HfError::Timeout => ReleaseError::Timeout,
        HfError::InvalidResponse => ReleaseError::InvalidJson,
        HfError::Http(status) => ReleaseError::Http { status },
        HfError::Restricted => ReleaseError::Http { status: 401 },
        HfError::Network(detail) => ReleaseError::Network(detail),
    }
}

/// Zeitstempel eines Release; fehlt er, ist der Wert leer.
fn published_at_of(release: &Value) -> &str {
    release["published_at"].as_str().unwrap_or("")
}

/// Wählt aus einer Release-Liste den neuesten Build mit echten Binär-Assets.
///
/// GitHub liefert `published_at` als RFC-3339-Zeitstempel in UTC (`…Z`); für
/// dieses Format ist der lexikografische Vergleich chronologisch. Ein fehlender
/// Zeitstempel sortiert ans Ende statt den Vergleich unbrauchbar zu machen.
pub fn parse_releases(data: &Value, kind: ReleaseKind) -> Result<BackendRelease, ReleaseError> {
    let prism = kind.is_prism();
    let list = data.as_array().ok_or(ReleaseError::NotAList { prism })?;
    let min = kind.min_assets();
    let mut builds: Vec<&Value> = list
        .iter()
        .filter(|release| {
            release["assets"]
                .as_array()
                .is_some_and(|assets| assets.len() >= min)
        })
        .collect();
    builds.sort_by(|a, b| published_at_of(b).cmp(published_at_of(a)));
    let newest = builds.first().ok_or(ReleaseError::NoBuild { prism })?;

    let assets = newest["assets"]
        .as_array()
        .map(|assets| {
            assets
                .iter()
                .map(|asset| Asset {
                    name: asset["name"].as_str().unwrap_or("").to_string(),
                    url: asset["browser_download_url"]
                        .as_str()
                        .unwrap_or("")
                        .to_string(),
                    size: asset["size"].as_u64().unwrap_or(0),
                    sha256: updater::digest_of(asset),
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    Ok(BackendRelease {
        tag: builds[0]["tag_name"].as_str().unwrap_or("").to_string(),
        published_at: newest["published_at"].as_str().map(str::to_string),
        html_url: newest["html_url"].as_str().unwrap_or("").to_string(),
        assets,
    })
}

/// Holt die neueste Binär-Release des regulären llama.cpp.
///
/// `api` ist die volle Release-URL (Tests zeigen sie auf einen lokalen Server).
/// Das Ergebnis wird wie im Original 30 Minuten lang wiederverwendet.
pub async fn latest_release(
    client: &reqwest::Client,
    api: &str,
) -> Result<BackendRelease, ReleaseError> {
    fetch_release(client, api, ReleaseKind::Llama).await
}

/// Holt die neueste Binär-Release des PrismML-Forks (Cache: 10 Minuten).
pub async fn latest_prism_release(
    client: &reqwest::Client,
    api: &str,
) -> Result<BackendRelease, ReleaseError> {
    fetch_release(client, api, ReleaseKind::Prism).await
}

fn releases_url(api: &str, per_page: usize) -> String {
    let separator = if api.contains('?') { '&' } else { '?' };
    format!(
        "{}{separator}per_page={per_page}",
        api.trim_end_matches('/')
    )
}

async fn fetch_release(
    client: &reqwest::Client,
    api: &str,
    kind: ReleaseKind,
) -> Result<BackendRelease, ReleaseError> {
    let key = api.trim_end_matches('/');
    if let Some(cached) = kind
        .cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        if cached.api == key && cached.fetched_at.elapsed() < kind.ttl() {
            return Ok(cached.release.clone());
        }
    }
    let data = hf::get_json(client, &releases_url(key, kind.per_page()))
        .await
        .map_err(release_error)?;
    let release = parse_releases(&data, kind)?;
    let mut slot = kind.cache().lock().unwrap_or_else(|e| e.into_inner());
    *slot = Some(CachedRelease {
        fetched_at: Instant::now(),
        api: key.to_string(),
        release: release.clone(),
    });
    Ok(release)
}

/// Verwirft die zwischengespeicherten Release-Listen.
pub fn clear_release_cache() {
    for kind in [ReleaseKind::Llama, ReleaseKind::Prism] {
        *kind.cache().lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Ein Release-Asset, das zu einer Asset-Regel passt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedReleaseAsset<'a> {
    pub asset: &'a Asset,
    pub required: bool,
    pub pattern: &'static str,
}

/// Wie [`resolve_assets`], aber gegen die Asset-Liste einer Release — liefert
/// die vollen Assets (URL/Größe/Digest) für Download und Anzeige.
pub fn resolve_release_assets<'a>(
    def: &'static BackendDef,
    release: &'a BackendRelease,
) -> Result<Vec<ResolvedReleaseAsset<'a>>, BackendError> {
    let mut out = Vec::new();
    for (rule, (re, required)) in def.assets.iter().zip(def.compiled_assets()?) {
        match release.assets.iter().find(|asset| re.is_match(&asset.name)) {
            Some(asset) => out.push(ResolvedReleaseAsset {
                asset,
                required,
                pattern: rule.pattern,
            }),
            None if required => {
                return Err(BackendError::AssetMissing {
                    label: def.label,
                    tag: release.tag.clone(),
                    pattern: rule.pattern,
                })
            }
            None => {}
        }
    }
    Ok(out)
}

/* -------------------- Verfügbare Backends für die Oberfläche -------------------- */

/// Ein Asset, wie es die Oberfläche in der Backend-Karte anzeigt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AvailableAsset {
    pub name: String,
    pub size: u64,
    pub required: bool,
}

/// Ein Backend, das auf dieser Maschine installierbar ist.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableBackend {
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    /// i18n-Key des Hinweistexts (`backendNote.<id>`); die Übersetzung liefert
    /// die Oberfläche, `note` bleibt der deutsche Originaltext.
    pub note_key: String,
    pub experimental: bool,
    pub npu: bool,
    pub prism: bool,
    /// Liegt ein gültiges Manifest im Installationsordner?
    pub installed: bool,
    pub size_bytes: u64,
    pub size_label: Option<String>,
    pub assets: Vec<AvailableAsset>,
    /// Ist das die Empfehlung der Hardware-Erkennung?
    pub recommended: bool,
    /// Position in der Empfehlungsliste; 99 heißt „kein Kandidat".
    pub rank: u32,
    pub reason: Option<String>,
}

/// Welche Backends passen zu dieser Hardware — inklusive Asset-Prüfung und
/// Installiert-Status.
///
/// Semantik wie `availableBackends` aus `backends.js`: nur Backends für
/// `hw.platform`/`hw.arch` (ONNX überall), nur solche, deren Pflicht-Assets im
/// jeweiligen Release liegen (PrismML-Backends lesen aus dem PrismML-Release),
/// sortiert nach der Rangfolge der Empfehlung. Fehlt das benötigte Release,
/// fällt das Backend weg — genau wie ein fehlendes Pflicht-Asset.
#[must_use]
pub fn available_backends(
    hw: &HardwareScan,
    installed: &[InstalledBackend],
    release: Option<&BackendRelease>,
    prism_release: Option<&BackendRelease>,
) -> Vec<AvailableBackend> {
    let platform = Platform::from_node_name(&hw.platform);
    let arch = Arch::from_node_name(&hw.arch);
    // Letzter Kandidat je ID gewinnt — wie die Map aus `backends.js`.
    let mut ranks: HashMap<&'static str, (u32, &'static str)> = HashMap::new();
    for (index, candidate) in hw.recommendation.candidates.iter().enumerate() {
        ranks.insert(candidate.id, (index as u32, candidate.reason));
    }

    let mut out = Vec::new();
    for def in BACKENDS {
        if !def.onnx && (Some(def.platform) != platform || Some(def.arch) != arch) {
            continue;
        }
        let (size_bytes, assets) = if def.onnx {
            (0, Vec::new())
        } else {
            let release = if def.prism { prism_release } else { release };
            let Some(release) = release else { continue };
            let Ok(resolved) = resolve_release_assets(def, release) else {
                continue;
            };
            let size = resolved.iter().map(|item| item.asset.size).sum();
            let assets = resolved
                .iter()
                .map(|item| AvailableAsset {
                    name: item.asset.name.clone(),
                    size: item.asset.size,
                    required: item.required,
                })
                .collect();
            (size, assets)
        };
        let (rank, reason) = match ranks.get(def.id) {
            Some((rank, reason)) => (*rank, Some((*reason).to_string())),
            None => (99, None),
        };
        out.push(AvailableBackend {
            id: def.id,
            label: def.label,
            note: def.note,
            note_key: format!("backendNote.{}", def.id),
            experimental: def.experimental,
            npu: def.npu,
            prism: def.prism,
            installed: installed.iter().any(|entry| entry.id == def.id),
            size_bytes,
            size_label: if size_bytes == 0 {
                None
            } else {
                Some(format!("{:.0} MB", size_bytes as f64 / 1_048_576.0))
            },
            assets,
            recommended: hw.recommendation.primary == def.id,
            rank,
            reason,
        });
    }
    out.sort_by_key(|backend| backend.rank);
    out
}

/// Fehler bei Backend-Auswahl und -Installation. Gründe sind i18n-Keys.
#[derive(Debug)]
pub enum BackendError {
    /// `error.backendUnknown` mit `{id}`
    Unknown { id: String },
    /// `error.invalidPath` — Pfad liegt außerhalb des Installationsordners
    InvalidPath(PathError),
    /// `error.assetMissing` mit `{label}`, `{tag}`, `{match}`
    AssetMissing {
        label: &'static str,
        tag: String,
        pattern: &'static str,
    },
    /// `error.assetPattern` — nur bei kaputter Regel im Code, nie zur Laufzeit
    BadPattern {
        pattern: &'static str,
        reason: String,
    },
    /// `error.removeFailed`
    Io(io::Error),
}

impl BackendError {
    /// i18n-Key für die Oberfläche.
    pub fn key(&self) -> &'static str {
        match self {
            BackendError::Unknown { .. } => "error.backendUnknown",
            BackendError::InvalidPath(_) => "error.invalidPath",
            BackendError::AssetMissing { .. } => "error.assetMissing",
            BackendError::BadPattern { .. } => "error.assetPattern",
            BackendError::Io(_) => "error.removeFailed",
        }
    }

    /// Parameter für die Übersetzung; nur die, die der Key verlangt.
    pub fn detail(&self) -> Vec<(&'static str, String)> {
        match self {
            BackendError::Unknown { id } => vec![("id", id.clone())],
            BackendError::AssetMissing {
                label,
                tag,
                pattern,
            } => vec![
                ("label", (*label).to_string()),
                ("tag", tag.clone()),
                ("match", (*pattern).to_string()),
            ],
            BackendError::InvalidPath(err) => vec![("reason", err.to_string())],
            BackendError::BadPattern { pattern, reason } => {
                vec![
                    ("match", (*pattern).to_string()),
                    ("reason", reason.clone()),
                ]
            }
            BackendError::Io(err) => vec![("reason", err.to_string())],
        }
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.key())?;
        for (name, value) in self.detail() {
            write!(f, " {name}={value}")?;
        }
        Ok(())
    }
}

impl std::error::Error for BackendError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from("target/test-tmp").join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("Scratch-Verzeichnis");
        dir
    }

    #[test]
    fn every_backend_id_is_unique() {
        let mut seen = std::collections::HashSet::new();
        for def in BACKENDS {
            assert!(seen.insert(def.id), "doppelte ID: {}", def.id);
        }
    }

    #[test]
    fn onnx_has_no_asset_rules_and_fits_everywhere() {
        let onnx = find("onnx").expect("onnx");
        assert!(onnx.onnx && onnx.npu && onnx.experimental);
        assert!(onnx.assets.is_empty());
        assert!(onnx.fits(Platform::Linux, Arch::Arm64));
        assert!(onnx.fits(Platform::Win32, Arch::X64));
    }

    #[test]
    fn known_backend_fits_only_its_own_platform() {
        let linux = find("linux-cpu").expect("linux-cpu");
        assert!(linux.fits(Platform::Linux, Arch::X64));
        assert!(!linux.fits(Platform::Win32, Arch::X64));
        assert!(!linux.fits(Platform::Linux, Arch::Arm64));
    }

    #[test]
    fn cudart_asset_matches_with_and_without_build_number() {
        // Fixtures aus test/unit.test.js
        let cases = [
            (
                "win-cuda-12.4",
                [
                    "cudart-llama-bin-win-cuda-12.4-x64.zip",
                    "cudart-llama-b12374-bin-win-cuda-12.4-x64.zip",
                ],
            ),
            (
                "win-cuda-13.5",
                [
                    "cudart-llama-bin-win-cuda-13.5-x64.zip",
                    "cudart-llama-b12374-bin-win-cuda-13.5-x64.zip",
                ],
            ),
            (
                "linux-cuda-12.8",
                [
                    "cudart-llama-bin-ubuntu-cuda-12.8-x64.tar.gz",
                    "cudart-llama-b12374-bin-ubuntu-cuda-12.8-x64.tar.gz",
                ],
            ),
        ];
        for (id, names) in cases {
            let def = find(id).expect("Backend");
            let rules = def.compiled_assets().expect("Regex");
            let (re, required) = rules
                .iter()
                .find(|(re, _)| re.as_str().contains("cudart"))
                .expect("cudart-Regel");
            assert!(!*required, "{id}: cudart ist optional");
            for name in names {
                assert!(re.is_match(name), "{id} erkennt {name} nicht");
            }
        }
    }

    #[test]
    fn cudart_rule_does_not_confuse_other_packages() {
        let def = find("win-cuda-12.4").expect("win-cuda-12.4");
        let rules = def.compiled_assets().expect("Regex");
        let (re, _) = rules
            .iter()
            .find(|(re, _)| re.as_str().contains("cudart"))
            .expect("cudart-Regel");
        assert!(!re.is_match("cudart-llama-bin-win-cuda-13.5-x64.zip"));
        assert!(!re.is_match("llama-b12374-bin-win-cuda-12.4-x64.zip"));
    }

    #[test]
    fn prism_patterns_stay_separate_from_plain_llama_cpp() {
        let prism = find("linux-prism-vulkan").expect("linux-prism-vulkan");
        let rules = prism.compiled_assets().expect("Regex");
        let (re, _) = rules.first().expect("Regel");
        assert!(re.is_match("llama-prism-b5000-bin-ubuntu-vulkan-x64.tar.gz"));
        assert!(!re.is_match("llama-b5000-bin-ubuntu-vulkan-x64.tar.gz"));
    }

    #[test]
    fn resolve_assets_collects_required_and_optional() {
        let def = find("win-cuda-12.4").expect("win-cuda-12.4");
        let names = vec![
            "llama-b12374-bin-win-cuda-12.4-x64.zip".to_string(),
            "cudart-llama-b12374-bin-win-cuda-12.4-x64.zip".to_string(),
            "irgendwas-anderes.txt".to_string(),
        ];
        let resolved = resolve_assets(def, "b12374", &names).expect("Assets");
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].name, names[0].as_str());
        assert!(resolved[0].required);
        assert_eq!(resolved[1].name, names[1].as_str());
        assert!(!resolved[1].required);
    }

    #[test]
    fn resolve_assets_skips_a_missing_optional_asset() {
        let def = find("win-cuda-12.4").expect("win-cuda-12.4");
        let names = vec!["llama-b1-bin-win-cuda-12.4-x64.zip".to_string()];
        let resolved = resolve_assets(def, "b1", &names).expect("Assets");
        assert_eq!(resolved.len(), 1);
        assert!(resolved[0].required);
    }

    #[test]
    fn resolve_assets_fails_when_a_required_asset_is_missing() {
        let def = find("linux-cpu").expect("linux-cpu");
        let names = vec!["llama-b1-bin-ubuntu-vulkan-x64.tar.gz".to_string()];
        let err = resolve_assets(def, "b1", &names).expect_err("muss fehlschlagen");
        assert_eq!(err.key(), "error.assetMissing");
        let detail = err.detail();
        assert!(detail.iter().any(|(k, v)| *k == "tag" && v == "b1"));
        assert!(detail.iter().any(|(k, _)| *k == "label"));
    }

    #[test]
    fn remove_deletes_only_the_backend_directory() {
        let root = scratch("backend-remove");
        fs::create_dir_all(root.join("linux-cpu")).expect("Backend-Ordner");
        fs::write(root.join("linux-cpu").join("llama-server"), b"x").expect("Datei");
        fs::create_dir_all(root.join("linux-vulkan")).expect("Nachbar");
        fs::write(root.join("note.txt"), b"bleibt").expect("Datei");

        let dir = remove(&root, "linux-cpu").expect("remove");
        assert!(dir.ends_with("linux-cpu"));
        assert!(dir.starts_with(fs::canonicalize(&root).expect("Pfad")));
        assert!(!root.join("linux-cpu").exists());
        assert!(root.join("linux-vulkan").exists(), "Nachbar bleibt");
        assert!(root.join("note.txt").exists(), "Install-Root bleibt");
    }

    #[test]
    fn remove_is_silent_for_a_missing_directory() {
        let root = scratch("backend-remove-missing");
        remove(&root, "linux-cpu").expect("nicht vorhanden ist okay");
        assert!(root.exists());
    }

    #[test]
    fn remove_rejects_unknown_and_traversal_ids() {
        let root = scratch("backend-remove-hostile");
        fs::create_dir_all(root.join("linux-cpu")).expect("Backend-Ordner");
        fs::write(root.join("opfer.txt"), b"bleibt").expect("Datei");
        let hostile = [
            "",
            ".",
            "..",
            "../..",
            "../../etc",
            "onnx/../../etc",
            "unbekannt",
        ];
        for id in hostile {
            let err = remove(&root, id).expect_err("muss abgelehnt werden");
            assert_eq!(err.key(), "error.backendUnknown", "ID {id:?}");
        }
        assert!(root.join("linux-cpu").exists());
        assert!(root.join("opfer.txt").exists());
    }

    /// `download-security.test.js`: `../<nachbar>` zielt auf ein Verzeichnis
    /// NEBEN dem Install-Root — das darf weder gelöscht werden noch darf der
    /// Aufruf irgendetwas innerhalb des Roots entfernen.
    #[test]
    fn remove_rejects_traversal_into_a_neighbour_directory() {
        let base = scratch("backend-remove-neighbour");
        let root = base.join("backends");
        let victim = base.join("backends-evil");
        fs::create_dir_all(root.join("onnx")).expect("Backend-Ordner");
        fs::create_dir_all(&victim).expect("Nachbarverzeichnis");
        fs::write(victim.join("wichtig.txt"), b"darf nicht geloescht werden").expect("Datei");

        let err = remove(&root, "../backends-evil").expect_err("muss abgelehnt werden");
        assert_eq!(err.key(), "error.backendUnknown");
        assert!(
            victim.join("wichtig.txt").exists(),
            "Nachbarverzeichnis bleibt unangetastet"
        );
        assert!(root.join("onnx").exists(), "Install-Root bleibt bestehen");
    }

    #[test]
    fn install_dir_stays_below_the_root() {
        let def = find("linux-cpu").expect("linux-cpu");
        let dir = def.install_dir("/srv/harbor/backends").expect("Pfad");
        assert!(dir.ends_with("linux-cpu"));
        assert!(dir.starts_with("/srv/harbor/backends"));
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;

    use crate::hardware::{BackendCandidate, BackendRecommendation};

    /// Ein Release-Fixture in der Form der GitHub-API.
    fn release_json(tag: &str, published: &str, assets: &[&str]) -> Value {
        let assets: Vec<Value> = assets
            .iter()
            .enumerate()
            .map(|(index, name)| {
                serde_json::json!({
                    "name": name,
                    "browser_download_url": format!("https://example.test/{tag}/{name}"),
                    "size": 1_000_000 + index as u64,
                    "digest": "sha256:abcdef0123456789",
                })
            })
            .collect();
        serde_json::json!({
            "tag_name": tag,
            "published_at": published,
            "html_url": format!("https://example.test/{tag}"),
            "assets": assets,
        })
    }

    /// Assets des regulären llama.cpp-Builds für Linux x64.
    fn linux_x64_assets() -> Vec<&'static str> {
        vec![
            "llama-b8998-bin-ubuntu-cuda-12.8-x64.tar.gz",
            "cudart-llama-b8998-bin-ubuntu-cuda-12.8-x64.tar.gz",
            "llama-b8998-bin-ubuntu-vulkan-x64.tar.gz",
            "llama-b8998-bin-ubuntu-rocm-6.4-x64.tar.gz",
            "llama-b8998-bin-ubuntu-sycl-fp16-x64.tar.gz",
            "llama-b8998-bin-ubuntu-openvino-2025-x64.tar.gz",
            "llama-b8998-bin-ubuntu-x64.tar.gz",
        ]
    }

    /// Assets des PrismML-Builds für Linux x64.
    fn linux_prism_assets() -> Vec<&'static str> {
        vec![
            "llama-prism-b5000-bin-linux-cuda-12.4-x64.tar.gz",
            "llama-prism-b5000-bin-linux-cuda-12.8-x64.tar.gz",
            "llama-prism-b5000-bin-linux-cuda-13.3-x64.tar.gz",
            "llama-prism-b5000-bin-ubuntu-vulkan-x64.tar.gz",
            "llama-prism-b5000-bin-ubuntu-x64.tar.gz",
        ]
    }

    fn release_of(assets: &[&str], kind: ReleaseKind, tag: &str) -> BackendRelease {
        let list = serde_json::json!([release_json(tag, "2026-12-05T10:00:00Z", assets)]);
        parse_releases(&list, kind).expect("Fixture-Release")
    }

    fn linux_releases() -> (BackendRelease, BackendRelease) {
        (
            release_of(&linux_x64_assets(), ReleaseKind::Llama, "b8998"),
            release_of(&linux_prism_assets(), ReleaseKind::Prism, "b5000"),
        )
    }

    fn scan(
        platform: &str,
        arch: &str,
        primary: &'static str,
        candidates: &[(&'static str, &'static str)],
    ) -> HardwareScan {
        HardwareScan {
            platform: platform.to_string(),
            arch: arch.to_string(),
            os_version: String::new(),
            os_name: String::new(),
            cpu_model: String::new(),
            cpu_cores: 8,
            total_mem_bytes: 16 << 30,
            free_mem_bytes: 8 << 30,
            gpus: Vec::new(),
            npus: Vec::new(),
            notes: Vec::new(),
            has_rocm: false,
            vulkan_devices: Vec::new(),
            has_npu: false,
            total_mem_gb: 16.0,
            free_mem_gb: 8.0,
            recommendation: BackendRecommendation {
                primary,
                candidates: candidates
                    .iter()
                    .enumerate()
                    .map(|(index, (id, reason))| BackendCandidate {
                        id,
                        reason,
                        priority: 100 - index as u32,
                        experimental: false,
                    })
                    .collect(),
            },
            model_budget_gb: 12.0,
            model_budget_source: "vram".to_string(),
            unified_memory: None,
            memory_bytes: None,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new("target/test-tmp").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("Scratch-Verzeichnis");
        dir
    }

    fn installed(id: &str) -> InstalledBackend {
        InstalledBackend {
            id: id.to_string(),
            label: String::new(),
            release: "b8998".to_string(),
            release_url: String::new(),
            installed_at: String::new(),
            dir: format!("/srv/harbor/backends/{id}"),
            server_path: format!("/srv/harbor/backends/{id}/llama-server"),
            assets: Vec::new(),
            experimental: false,
            npu: false,
            onnx: false,
        }
    }

    fn ids(list: &[AvailableBackend]) -> Vec<&'static str> {
        list.iter().map(|backend| backend.id).collect()
    }

    /* ----------------------------- Releases ----------------------------- */

    #[test]
    fn latest_release_ueberspringt_releases_ohne_binaer_assets() {
        let list = serde_json::json!([
            // Neuester Tag, aber nur Ankündigung ohne Binärdateien.
            release_json("b9000", "2026-12-10T10:00:00Z", &["notes.txt"]),
            release_json("b8998", "2026-12-05T10:00:00Z", &linux_x64_assets()),
            // Älter als b8998, aber mit mehr Assets.
            release_json("b8997", "2026-12-01T10:00:00Z", &linux_x64_assets()),
        ]);
        let release = parse_releases(&list, ReleaseKind::Llama).expect("Release");
        assert_eq!(release.tag, "b8998");
    }

    #[test]
    fn latest_release_liefert_tag_zeitstempel_url_und_assets() {
        let (release, _) = linux_releases();
        assert_eq!(release.tag, "b8998");
        assert_eq!(
            release.published_at.as_deref(),
            Some("2026-12-05T10:00:00Z")
        );
        assert_eq!(release.html_url, "https://example.test/b8998");
        let first = &release.assets[0];
        assert_eq!(first.name, "llama-b8998-bin-ubuntu-cuda-12.8-x64.tar.gz");
        assert_eq!(
            first.url,
            "https://example.test/b8998/llama-b8998-bin-ubuntu-cuda-12.8-x64.tar.gz"
        );
        assert_eq!(first.size, 1_000_000);
        assert_eq!(first.sha256.as_deref(), Some("abcdef0123456789"));
        assert_eq!(release.assets.len(), linux_x64_assets().len());
    }

    #[test]
    fn latest_release_lehnt_eine_nicht_liste_ab() {
        let err = parse_releases(
            &serde_json::json!({ "message": "Not Found" }),
            ReleaseKind::Llama,
        )
        .expect_err("keine Liste");
        assert_eq!(err.kind(), "not-a-list");
        assert_eq!(err.key(), "error.noReleaseList");
    }

    #[test]
    fn latest_release_meldet_fehlenden_binaer_build() {
        let list = serde_json::json!([
            release_json("b9000", "2026-12-10T10:00:00Z", &["notes.txt"]),
            release_json("b8999", "2026-12-09T10:00:00Z", &["a.zip", "b.zip"]),
        ]);
        let err = parse_releases(&list, ReleaseKind::Llama).expect_err("kein Build");
        assert_eq!(err.kind(), "no-build");
        assert_eq!(err.key(), "error.noLlamaBuild");
    }

    #[test]
    fn prism_release_reicht_schon_drei_assets() {
        let assets = [
            "llama-prism-b5000-bin-ubuntu-vulkan-x64.tar.gz",
            "llama-prism-b5000-bin-ubuntu-x64.tar.gz",
            "llama-prism-b5000-bin-linux-cuda-12.4-x64.tar.gz",
        ];
        let list = serde_json::json!([
            release_json("b5000", "2026-12-06T10:00:00Z", &assets),
            // Zwei Assets wären für llama.cpp zu wenig, für PrismML auch.
            release_json("b4999", "2026-12-09T10:00:00Z", &["a.tar.gz", "b.tar.gz"]),
        ]);
        let release = parse_releases(&list, ReleaseKind::Prism).expect("Prism-Release");
        assert_eq!(release.tag, "b5000");
        assert_eq!(release.assets.len(), 3);
    }

    #[test]
    fn prism_release_meldet_eigene_fehlerkeys() {
        let not_a_list =
            parse_releases(&serde_json::json!([]), ReleaseKind::Prism).expect_err("leere Liste");
        assert_eq!(not_a_list.key(), "error.noPrismReleaseBuild");

        let err =
            parse_releases(&serde_json::json!({}), ReleaseKind::Prism).expect_err("keine Liste");
        assert_eq!(err.key(), "error.noPrismReleaseList");
    }

    /* ----------------------- Verfügbare Backends ----------------------- */

    #[test]
    fn available_backends_linux_x64_listet_nur_passende_backends() {
        let (release, prism) = linux_releases();
        let hw = scan(
            "linux",
            "x64",
            "linux-vulkan",
            &[
                ("linux-vulkan", "reason.linux.amdVulkan"),
                ("linux-cpu", "reason.linux.cpuFallback"),
            ],
        );
        let list = available_backends(
            &hw,
            &[installed("linux-vulkan")],
            Some(&release),
            Some(&prism),
        );
        let shown = ids(&list);
        for id in [
            "linux-cuda-12.8",
            "linux-vulkan",
            "linux-rocm",
            "linux-sycl-fp16",
            "linux-openvino",
            "linux-cpu",
            "onnx",
            "linux-prism-vulkan",
        ] {
            assert!(shown.contains(&id), "{id} fehlt in {shown:?}");
        }
        for id in ["win-vulkan", "win-cpu-x64", "macos-arm64", "macos-x64"] {
            assert!(!shown.contains(&id), "{id} gehört nicht nach Linux");
        }
        assert!(!shown.contains(&"linux-cpu-arm64"), "x64 statt arm64");
    }

    #[test]
    fn available_backends_sortiert_nach_rang_der_empfehlung() {
        let (release, prism) = linux_releases();
        let hw = scan(
            "linux",
            "x64",
            "linux-vulkan",
            &[
                ("linux-vulkan", "reason.linux.amdVulkan"),
                ("linux-cpu", "reason.linux.cpuFallback"),
            ],
        );
        let list = available_backends(&hw, &[], Some(&release), Some(&prism));
        // Exakt die Reihenfolge, die das JS-Original liefert (geprüft mit
        // electron/backends.js gegen dieselben Fixtures): erst die Ränge der
        // Empfehlung, dann der Rest in der Reihenfolge der BACKENDS-Tabelle.
        assert_eq!(
            ids(&list),
            vec![
                "linux-vulkan",
                "linux-cpu",
                "linux-cuda-12.8",
                "linux-rocm",
                "linux-sycl-fp16",
                "linux-openvino",
                "onnx",
                "linux-prism-cuda-12.4",
                "linux-prism-cuda-12.8",
                "linux-prism-cuda-13.3",
                "linux-prism-vulkan",
                "linux-prism-cpu",
            ]
        );
        assert_eq!(list[0].id, "linux-vulkan");
        assert!(list[0].recommended);
        assert_eq!(list[0].rank, 0);
        assert_eq!(list[0].reason.as_deref(), Some("reason.linux.amdVulkan"));
        assert_eq!(list[1].id, "linux-cpu");
        assert_eq!(list[1].rank, 1);
        assert!(!list[1].recommended);
        // Backends ohne Kandidat landen hinten und tragen keinen Grund.
        let tail = list.last().expect("Backends");
        assert_eq!(tail.rank, 99);
        assert!(tail.reason.is_none());
    }

    #[test]
    fn available_backends_markiert_installierte_backends() {
        let (release, prism) = linux_releases();
        let hw = scan("linux", "x64", "linux-vulkan", &[]);
        let list = available_backends(
            &hw,
            &[installed("linux-vulkan")],
            Some(&release),
            Some(&prism),
        );
        let vulkan = list
            .iter()
            .find(|backend| backend.id == "linux-vulkan")
            .expect("linux-vulkan");
        assert!(vulkan.installed);
        let cpu = list
            .iter()
            .find(|backend| backend.id == "linux-cpu")
            .expect("linux-cpu");
        assert!(!cpu.installed);
    }

    #[test]
    fn available_backends_ueberspringt_backends_ohne_pflicht_asset() {
        let assets: Vec<&str> = linux_x64_assets()
            .into_iter()
            .filter(|name| !name.contains("rocm"))
            .collect();
        let (_, prism) = linux_releases();
        let release = release_of(&assets, ReleaseKind::Llama, "b8998");
        let hw = scan("linux", "x64", "linux-vulkan", &[]);
        let list = available_backends(&hw, &[], Some(&release), Some(&prism));
        assert!(!ids(&list).contains(&"linux-rocm"), "ROCm hat kein Asset");
        assert!(ids(&list).contains(&"linux-vulkan"));
    }

    #[test]
    fn available_backends_zeigt_groesse_und_assets() {
        let (release, prism) = linux_releases();
        let hw = scan("linux", "x64", "linux-vulkan", &[]);
        let list = available_backends(&hw, &[], Some(&release), Some(&prism));
        let vulkan = list
            .iter()
            .find(|backend| backend.id == "linux-vulkan")
            .expect("linux-vulkan");
        assert_eq!(vulkan.size_bytes, 1_000_002);
        assert_eq!(vulkan.size_label.as_deref(), Some("1 MB"));
        assert_eq!(vulkan.assets.len(), 1);
        assert!(vulkan.assets[0].required);
        // CUDA hat zusätzlich das optionale cudart-Paket.
        let cuda = list
            .iter()
            .find(|backend| backend.id == "linux-cuda-12.8")
            .expect("linux-cuda-12.8");
        assert_eq!(cuda.assets.len(), 2);
        assert!(!cuda.assets[1].required);
        assert_eq!(cuda.note_key, "backendNote.linux-cuda-12.8");

        // ONNX kommt ohne Release-Assets aus.
        let onnx = list
            .iter()
            .find(|backend| backend.id == "onnx")
            .expect("onnx");
        assert_eq!(onnx.size_bytes, 0);
        assert!(onnx.size_label.is_none());
        assert!(onnx.assets.is_empty());
    }

    #[test]
    fn available_backends_win32_arm64_zeigt_arm_builds() {
        let assets = [
            "llama-b8998-bin-win-cpu-arm64.zip",
            "llama-b8998-bin-win-vulkan-arm64.zip",
            "llama-b8998-bin-win-cuda-13.5-arm64.zip",
            "llama-b8998-bin-win-cpu-x64.zip",
            "llama-b8998-bin-win-vulkan-x64.zip",
        ];
        let release = release_of(&assets, ReleaseKind::Llama, "b8998");
        let hw = scan(
            "win32",
            "arm64",
            "win-cpu-arm64",
            &[("win-cpu-arm64", "reason.win.armCpu")],
        );
        let list = available_backends(&hw, &[], Some(&release), None);
        assert_eq!(
            ids(&list),
            vec![
                "win-cpu-arm64",
                "win-vulkan-arm64",
                "win-cuda-13.5-arm64",
                "onnx"
            ]
        );
        assert!(list[0].recommended);
    }

    #[test]
    fn available_backends_ohne_prism_release_zeigt_keine_prism_builds() {
        let (release, _) = linux_releases();
        let hw = scan("linux", "x64", "linux-vulkan", &[]);
        let list = available_backends(&hw, &[], Some(&release), None);
        assert!(list.iter().all(|backend| !backend.prism));
        assert!(!ids(&list).contains(&"linux-prism-vulkan"));
    }

    #[test]
    fn available_backends_unbekannte_plattform_bietet_nur_onnx() {
        let (release, prism) = linux_releases();
        let hw = scan("freebsd", "x64", "linux-vulkan", &[]);
        let list = available_backends(&hw, &[], Some(&release), Some(&prism));
        assert_eq!(ids(&list), vec!["onnx"]);
    }

    /* -------------------------- Installierte -------------------------- */

    fn write_manifest(root: &Path, dir: &str, json: &str) -> PathBuf {
        let dir = root.join(dir);
        std::fs::create_dir_all(&dir).expect("Backend-Ordner");
        std::fs::write(dir.join(MANIFEST_FILE), json).expect("Manifest");
        dir
    }

    fn manifest_json(id: &str, server_path: &Path) -> String {
        serde_json::json!({
            "id": id,
            "label": "irgendwas",
            "release": "b8998",
            "releaseUrl": "https://example.test/b8998",
            "installedAt": "2026-12-12T10:00:00.000Z",
            "dir": "/srv/harbor/backends/x",
            "serverPath": server_path.to_string_lossy(),
            "assets": ["llama-b8998-bin-ubuntu-x64.tar.gz"],
            "experimental": false,
            "npu": false,
        })
        .to_string()
    }

    #[test]
    fn list_installed_liest_gueltige_manifests_sortiert() {
        let root = scratch("backends-list-installed");
        for id in ["linux-vulkan", "linux-cpu"] {
            let dir = write_manifest(&root, id, "{}");
            let server = dir.join("llama-server");
            std::fs::write(&server, b"x").expect("Binary");
            std::fs::write(dir.join(MANIFEST_FILE), manifest_json(id, &server)).expect("Manifest");
        }
        let list = list_installed(&root).expect("Liste");
        assert_eq!(
            list.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
            vec!["linux-cpu", "linux-vulkan"]
        );
        assert_eq!(list[0].release, "b8998");
        assert_eq!(list[0].release_url, "https://example.test/b8998");
        assert_eq!(list[0].installed_at, "2026-12-12T10:00:00.000Z");
        assert!(!list[0].onnx);
    }

    #[test]
    fn list_installed_ueberspringt_defekte_manifests() {
        let root = scratch("backends-list-broken");
        write_manifest(&root, "linux-vulkan", "{ kaputt");
        // Manifest ohne ID ist nicht zuordenbar.
        write_manifest(&root, "linux-cpu", r#"{"id":"","serverPath":"/bin/sh"}"#);
        // Verzeichnis ganz ohne Manifest.
        std::fs::create_dir_all(root.join("linux-rocm")).expect("Ordner");
        // `.tmp` ist Staging, kein Backend.
        write_manifest(
            &root,
            ".tmp",
            r#"{"id":"linux-vulkan","serverPath":"/bin/sh"}"#,
        );

        let list = list_installed(&root).expect("Liste");
        assert!(list.is_empty(), "{list:?}");
    }

    #[test]
    fn list_installed_verlangt_einen_vorhandenen_server_pfad() {
        let root = scratch("backends-list-server-missing");
        let dir = write_manifest(
            &root,
            "linux-vulkan",
            &manifest_json("linux-vulkan", Path::new("/srv/harbor/fehlt/llama-server")),
        );
        assert!(list_installed(&root).expect("Liste").is_empty());

        // Sobald die Datei existiert, zählt das Manifest.
        let server = dir.join("llama-server");
        std::fs::write(&server, b"x").expect("Binary");
        std::fs::write(
            dir.join(MANIFEST_FILE),
            manifest_json("linux-vulkan", &server),
        )
        .expect("Manifest");
        assert_eq!(list_installed(&root).expect("Liste").len(), 1);
    }

    #[test]
    fn list_installed_liest_das_onnx_manifest() {
        let root = scratch("backends-list-onnx");
        let dir = write_manifest(&root, "onnx", "{}");
        let python = dir.join("python3");
        std::fs::write(&python, b"x").expect("Binary");
        let manifest = serde_json::json!({
            "id": "onnx",
            "label": "ONNX Runtime (NPU)",
            "installedAt": "2026-12-12T10:00:00.000Z",
            "dir": dir.to_string_lossy(),
            "serverPath": python.to_string_lossy(),
            "onnx": true,
            "experimental": true,
            "npu": true,
        });
        std::fs::write(dir.join(MANIFEST_FILE), manifest.to_string()).expect("Manifest");

        let list = list_installed(&root).expect("Liste");
        assert_eq!(list.len(), 1);
        assert!(list[0].onnx);
        assert!(list[0].npu);
        assert!(list[0].release.is_empty(), "ONNX kennt kein Release");
    }

    #[test]
    fn list_installed_ohne_ordner_ist_leer() {
        let root = PathBuf::from("target/test-tmp/gibt-es-nicht");
        let _ = std::fs::remove_dir_all(&root);
        assert!(list_installed(&root).expect("leer").is_empty());
    }

    #[test]
    fn list_installed_meldet_einen_unlesbaren_ordner() {
        let root = scratch("backends-list-not-a-dir");
        let file = root.join("kein-ordner");
        std::fs::write(&file, b"x").expect("Datei");
        let err = list_installed(&file).expect_err("kein Verzeichnis");
        assert_eq!(err.key(), "error.removeFailed");
    }

    #[test]
    fn resolve_release_assets_liefert_url_und_groesse() {
        let (release, _) = linux_releases();
        let def = find("linux-cuda-12.8").expect("linux-cuda-12.8");
        let resolved = resolve_release_assets(def, &release).expect("Assets");
        assert_eq!(resolved.len(), 2);
        assert!(resolved[0].required);
        assert!(resolved[0].asset.url.contains("cuda-12.8"));
        assert!(!resolved[1].required, "cudart ist optional");

        // Ein Release ohne ROCm-Paket: das Pflicht-Asset fehlt.
        let without_rocm = BackendRelease {
            tag: "b8998".to_string(),
            published_at: None,
            html_url: String::new(),
            assets: vec![Asset {
                name: "llama-b8998-bin-ubuntu-x64.tar.gz".to_string(),
                url: "https://example.test/b8998/cpu.tar.gz".to_string(),
                size: 1,
                sha256: None,
            }],
        };
        let err = resolve_release_assets(find("linux-rocm").expect("rocm"), &without_rocm)
            .expect_err("ROCm fehlt");
        assert_eq!(err.key(), "error.assetMissing");
    }
    /* --------------------------- HTTP-Pfad --------------------------- */

    /// Startet einen HTTP-Server für genau `requests` Anfragen und liefert die
    /// Basis-URL. `handler` bekommt die Request-Zeile (Pfad inkl. Query).
    async fn serve<F>(requests: usize, handler: F) -> String
    where
        F: Fn(&str) -> (u16, String) + Send + Sync + 'static,
    {
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            for _ in 0..requests {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut buffer = [0u8; 8192];
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                let target = request
                    .lines()
                    .next()
                    .and_then(|line| line.split(' ').nth(1))
                    .unwrap_or("/")
                    .to_string();
                let (status, body) = handler(&target);
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        format!("http://{addr}/releases")
    }

    #[tokio::test]
    async fn latest_release_holt_die_liste_ueber_http() {
        let body = serde_json::json!([release_json(
            "b8998",
            "2026-12-05T10:00:00Z",
            &linux_x64_assets()
        )])
        .to_string();
        let api = serve(1, move |_| (200, body.clone())).await;
        let release = latest_release(&crate::download::client(), &api)
            .await
            .expect("Release");
        assert_eq!(release.tag, "b8998");
        assert_eq!(release.assets.len(), linux_x64_assets().len());
    }

    #[tokio::test]
    async fn latest_release_fragt_per_page_25_ab() {
        // Der Server beantwortet nur eine Anfrage und schließt danach; ein
        // zweiter Abruf wäre ein Fehler — der Cache muss greifen.
        let body = serde_json::json!([release_json(
            "b8998",
            "2026-12-05T10:00:00Z",
            &linux_x64_assets()
        )])
        .to_string();
        let api = serve(1, move |target| {
            assert!(target.contains("per_page=25"), "Query war {target}");
            (200, body.clone())
        })
        .await;
        let client = crate::download::client();
        let first = latest_release(&client, &api).await.expect("erster Abruf");
        let second = latest_release(&client, &api).await.expect("aus dem Cache");
        assert_eq!(first, second);
    }

    #[tokio::test]
    async fn latest_prism_release_fragt_per_page_10_ab() {
        let body = serde_json::json!([release_json(
            "b5000",
            "2026-12-05T10:00:00Z",
            &linux_prism_assets()
        )])
        .to_string();
        let api = serve(1, move |target| {
            assert!(target.contains("per_page=10"), "Query war {target}");
            (200, body.clone())
        })
        .await;
        let release = latest_prism_release(&crate::download::client(), &api)
            .await
            .expect("Prism-Release");
        assert_eq!(release.tag, "b5000");
    }

    #[tokio::test]
    async fn latest_release_meldet_einen_http_fehler() {
        let api = serve(1, |_| (500, "{}".to_string())).await;
        let err = latest_release(&crate::download::client(), &api)
            .await
            .expect_err("HTTP 500");
        assert_eq!(err.kind(), "http");
        assert_eq!(err.key(), "error.downloadFailedHttp");
        assert_eq!(err.params(), Some(serde_json::json!({ "status": 500 })));
    }

    #[tokio::test]
    async fn latest_release_meldet_ungueltiges_json() {
        let api = serve(1, |_| (200, "kein json".to_string())).await;
        let err = latest_release(&crate::download::client(), &api)
            .await
            .expect_err("kein JSON");
        assert_eq!(err.kind(), "invalid-json");
        assert_eq!(err.key(), "error.githubInvalidJson");
    }
}
