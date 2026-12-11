//! Backend-Katalog und -Verwaltung — Port von `electron/backends.js`.
//!
//! Die Tabelle ist bewusst statisch: Backend-IDs sind die einzige Sache, die
//! aus dem Renderer in Dateisystempfade fließt. Eine feste Allowlist schließt
//! `..`, Pfadteile und Präfix-Kollisionen strukturell aus — genau wie im
//! Electron-Code, nur ohne die Laufzeitprüfung `hasOwnProperty`.
//!
//! Anzeigetexte (`label`, `note`) stehen hier als Metadaten, nicht als
//! Verdict-Logik. Fehlerkennungen bleiben dagegen i18n-Keys.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use regex::Regex;

use crate::paths::{self, PathError};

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

    #[test]
    fn install_dir_stays_below_the_root() {
        let def = find("linux-cpu").expect("linux-cpu");
        let dir = def.install_dir("/srv/harbor/backends").expect("Pfad");
        assert!(dir.ends_with("linux-cpu"));
        assert!(dir.starts_with("/srv/harbor/backends"));
    }
}
