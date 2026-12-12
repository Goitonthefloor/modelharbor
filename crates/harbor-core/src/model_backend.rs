//! Backend pro Modell — Port von `ui/model-backend.js`.
//!
//! Eine Quelle für die Startlogik und die Badges der Oberfläche: GGUF-Modelle
//! laufen immer über llama.cpp, ONNX-Modelle immer über OnnxRuntime-GenAI.
//! Welches llama.cpp-Backend startet, hängt von den installierten Backends und
//! der Hardware-Empfehlung ab — nicht von der Datei.
//!
//! Die Reihenfolge in [`pick`] ist bewusst exakt die des Originals: ONNX-Modell
//! → ausschließlich `onnx`; PrismML-Modell → ausschließlich ein `-prism-`-Backend
//! (sonst `None`); sonst das empfohlene Backend, sonst das erste installierte
//! llama.cpp-Backend.

use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use crate::backends::InstalledBackend;

/// Backend-ID der Python-Runtime für ONNX-Modelle.
pub const ONNX_ID: &str = "onnx";

/// Kurzname je Backend-ID für Badges (der Label der Manifeste ist zu lang).
pub static SHORT_NAMES: &[(&str, &str)] = &[
    ("onnx", "ONNX"),
    ("win-cuda-12.4", "CUDA 12.4"),
    ("win-cuda-13.5", "CUDA 13.5"),
    ("win-cuda-13.5-arm64", "CUDA 13.5"),
    ("linux-cuda-12.8", "CUDA 12.8"),
    ("win-vulkan", "Vulkan"),
    ("win-vulkan-arm64", "Vulkan"),
    ("linux-vulkan", "Vulkan"),
    ("linux-vulkan-arm64", "Vulkan"),
    ("win-rocm", "ROCm"),
    ("linux-rocm", "ROCm"),
    ("win-sycl", "SYCL"),
    ("linux-sycl-fp16", "SYCL"),
    ("win-openvino", "OpenVINO"),
    ("linux-openvino", "OpenVINO"),
    ("win-cpu-x64", "CPU"),
    ("win-cpu-arm64", "CPU"),
    ("linux-cpu", "CPU"),
    ("linux-cpu-arm64", "CPU"),
    ("macos-arm64", "Metal"),
    ("macos-x64", "CPU"),
];

/// Kurzname aus der ID, sonst aus dem Label.
///
/// Fallback wie im Original: Label am ersten `(` abschneiden, danach am ersten
/// `" / "`, dann trimmen — `Vulkan (NVIDIA/AMD/Intel)` wird zu `Vulkan`.
#[must_use]
pub fn short_name(id: &str, label: &str) -> String {
    if let Some((_, short)) = SHORT_NAMES.iter().find(|(key, _)| *key == id) {
        return (*short).to_string();
    }
    // JS: `String(label || id || '')` — ein leerer Label fällt auf die ID zurück,
    // ein Label aus Leerzeichen nicht (der wird erst danach getrimmt).
    let text = if label.is_empty() { id } else { label };
    let text = text.trim();
    if text.is_empty() {
        return String::new();
    }
    let head = text.split('(').next().unwrap_or(text);
    head.split(" / ").next().unwrap_or(head).trim().to_string()
}

/// Ist das ein llama.cpp-Backend (also alles außer ONNX)?
#[must_use]
pub fn is_llama_backend(id: &str) -> bool {
    id != ONNX_ID
}

fn prism_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)prism|bonsai|ptq1_0|pq2_0|\bq2_0\b").expect("Prism-Muster ist gueltig")
    })
}

/// Erkennt, ob ein Modell das PrismML-llama.cpp (ggml-org/llama.cpp Fork) braucht:
/// Bonsai-Modelle mit Q2_0/PQ2_0/PTQ1_0-Quantisierung. Das reguläre llama.cpp kann
/// diese Formate nicht laden — der Serverprozess beendet sich sonst sofort.
#[must_use]
pub fn is_prism_model(model_path: &str) -> bool {
    prism_pattern().is_match(model_path)
}

/// Eingaben der Backend-Wahl. `primary` ist die Empfehlung der Hardware-Erkennung.
#[derive(Debug, Clone, Copy, Default)]
pub struct PickOptions<'a> {
    pub primary: Option<&'a str>,
    pub is_onnx: bool,
    pub model_path: Option<&'a str>,
}

/// Backend, das für dieses Modell tatsächlich startet.
///
/// `installed` sind die Manifeste aus [`crate::backends::list_installed`].
/// Rückgabe `None` heißt: das nötige Backend fehlt.
#[must_use]
pub fn pick<'a>(
    installed: &'a [InstalledBackend],
    opts: PickOptions<'_>,
) -> Option<&'a InstalledBackend> {
    if opts.is_onnx {
        return installed.iter().find(|b| b.id == ONNX_ID);
    }
    let llama: Vec<&InstalledBackend> = installed
        .iter()
        .filter(|b| is_llama_backend(&b.id))
        .collect();
    if is_prism_model(opts.model_path.unwrap_or("")) {
        // PrismML-Modell: zwingend ein '-prism-'-Backend (der reguläre llama.cpp
        // crasht sonst beim Laden der Bonsai-Quantisierung).
        return llama.into_iter().find(|b| b.id.contains("-prism-"));
    }
    llama
        .iter()
        .copied()
        .find(|b| Some(b.id.as_str()) == opts.primary)
        .or_else(|| llama.first().copied())
}

/// Anzeige-Daten für ein Modell. Sprachfrei — Texte baut der Renderer aus i18n.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendDescription {
    /// `onnx` oder `llama`.
    pub kind: &'static str,
    /// `onnxruntime-genai` oder `llama.cpp`.
    pub engine: &'static str,
    pub backend_id: Option<String>,
    pub backend_label: Option<String>,
    pub backend_short: Option<String>,
    /// Kein passendes Backend installiert.
    pub missing: bool,
}

/// Baut die Anzeige-Daten aus den installierten Backends.
///
/// Wie im Original reicht `describe` den Modellpfad NICHT an [`pick`] weiter —
/// PrismML-Modelle werden hier daher nicht gesondert behandelt.
#[must_use]
pub fn describe(installed: &[InstalledBackend], opts: PickOptions<'_>) -> BackendDescription {
    let backend = pick(
        installed,
        PickOptions {
            primary: opts.primary,
            is_onnx: opts.is_onnx,
            model_path: None,
        },
    );
    BackendDescription {
        kind: if opts.is_onnx { "onnx" } else { "llama" },
        engine: if opts.is_onnx {
            "onnxruntime-genai"
        } else {
            "llama.cpp"
        },
        backend_id: backend.map(|b| b.id.clone()),
        backend_label: backend.map(|b| {
            if b.label.is_empty() {
                b.id.clone()
            } else {
                b.label.clone()
            }
        }),
        backend_short: backend.map(|b| short_name(&b.id, &b.label)),
        missing: backend.is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str, label: &str) -> InstalledBackend {
        InstalledBackend {
            id: id.to_string(),
            label: label.to_string(),
            release: String::new(),
            release_url: String::new(),
            installed_at: String::new(),
            dir: format!("/srv/harbor/backends/{id}"),
            server_path: format!("/srv/harbor/backends/{id}/llama-server"),
            assets: Vec::new(),
            experimental: false,
            npu: false,
            onnx: id == ONNX_ID,
        }
    }

    fn installed() -> Vec<InstalledBackend> {
        vec![
            manifest("onnx", "ONNX Runtime (NPU)"),
            manifest("linux-vulkan", "Vulkan (NVIDIA/AMD/Intel)"),
            manifest("linux-prism-vulkan", "Vulkan (PrismML)"),
            manifest("linux-cpu", "CPU (x64)"),
        ]
    }

    #[test]
    fn onnx_modell_bekommt_ausschliesslich_das_onnx_backend() {
        let list = installed();
        let picked = pick(
            &list,
            PickOptions {
                primary: Some("linux-vulkan"),
                is_onnx: true,
                model_path: Some("/models/qwen/onnx"),
            },
        )
        .expect("onnx");
        assert_eq!(picked.id, "onnx");
    }

    #[test]
    fn onnx_modell_ohne_onnx_installation_hat_kein_backend() {
        let list = vec![manifest("linux-vulkan", "Vulkan (NVIDIA/AMD/Intel)")];
        let picked = pick(
            &list,
            PickOptions {
                is_onnx: true,
                ..PickOptions::default()
            },
        );
        assert!(picked.is_none());
    }

    #[test]
    fn gguf_modell_ohne_llama_backend_hat_kein_backend() {
        let list = vec![manifest("onnx", "ONNX Runtime (NPU)")];
        let picked = pick(&list, PickOptions::default());
        assert!(picked.is_none(), "ONNX ist kein llama.cpp-Backend");
    }

    #[test]
    fn ohne_jede_installation_ist_die_wahl_leer() {
        assert!(pick(&[], PickOptions::default()).is_none());
        assert!(pick(
            &[],
            PickOptions {
                is_onnx: true,
                ..PickOptions::default()
            },
        )
        .is_none());
    }

    #[test]
    fn prism_modell_ignoriert_die_empfehlung() {
        let list = installed();
        let picked = pick(
            &list,
            PickOptions {
                primary: Some("linux-vulkan"),
                is_onnx: false,
                model_path: Some("/models/prism-ml/Ternary-Bonsai-2.5-27B-PTQ1_0.gguf"),
            },
        )
        .expect("prism");
        assert_eq!(picked.id, "linux-prism-vulkan");
    }

    #[test]
    fn prism_modell_ohne_prism_backend_hat_kein_backend() {
        let list = vec![
            manifest("linux-vulkan", "Vulkan (NVIDIA/AMD/Intel)"),
            manifest("linux-cpu", "CPU (x64)"),
        ];
        for path in [
            "Ternary-Bonsai-2.5-27B-PQ2_0.gguf",
            "Ternary-Bonsai-2.5-27B-PTQ1_0.gguf",
            "ternary-bonsai-q2_0.gguf",
            "prism-ml/modell.gguf",
        ] {
            let picked = pick(
                &list,
                PickOptions {
                    primary: Some("linux-vulkan"),
                    is_onnx: false,
                    model_path: Some(path),
                },
            );
            assert!(picked.is_none(), "{path} darf nicht auf llama.cpp fallen");
        }
    }

    #[test]
    fn empfohlenes_backend_gewinnt_gegen_das_erste_installierte() {
        let list = installed();
        let picked = pick(
            &list,
            PickOptions {
                primary: Some("linux-cpu"),
                ..PickOptions::default()
            },
        )
        .expect("Empfehlung");
        assert_eq!(picked.id, "linux-cpu");
    }

    #[test]
    fn fehlende_empfehlung_faellt_auf_das_erste_llama_backend_zurueck() {
        let list = installed();
        // "onnx" steht in der Liste vorn, ist aber kein llama.cpp-Backend.
        let picked = pick(
            &list,
            PickOptions {
                primary: Some("win-cuda-12.4"),
                ..PickOptions::default()
            },
        )
        .expect("Fallback");
        assert_eq!(picked.id, "linux-vulkan");
    }

    #[test]
    fn quantisierung_q2_0_wird_als_prism_erkannt() {
        assert!(is_prism_model("Q2_0"));
        assert!(is_prism_model("modell-q2_0.gguf"));
        assert!(!is_prism_model("modell-q4_0.gguf"));
        assert!(!is_prism_model("q2_0x.gguf"), "kein Wortgrenzen-Treffer");
        assert!(!is_prism_model(""));
    }

    #[test]
    fn kurzname_kommt_aus_der_tabelle() {
        assert_eq!(
            short_name("linux-cuda-12.8", "NVIDIA CUDA 12.8"),
            "CUDA 12.8"
        );
        assert_eq!(short_name("win-cuda-13.5-arm64", ""), "CUDA 13.5");
        assert_eq!(
            short_name("macos-arm64", "macOS Apple Silicon (Metal)"),
            "Metal"
        );
    }

    #[test]
    fn kurzname_schneidet_label_am_klammer_und_schraegstrich_ab() {
        assert_eq!(
            short_name("unbekannt", "Vulkan (NVIDIA/AMD/Intel)"),
            "Vulkan"
        );
        assert_eq!(short_name("unbekannt", "ROCm / HIP"), "ROCm");
        assert_eq!(
            short_name("win-vulkan", "Vulkan (NVIDIA/AMD/Intel)"),
            "Vulkan"
        );
    }

    #[test]
    fn kurzname_ohne_id_und_label_ist_leer() {
        assert_eq!(short_name("", ""), "");
        assert_eq!(short_name("", "   "), "");
    }

    #[test]
    fn kurzname_faellt_ohne_tabelle_auf_die_id_zurueck() {
        assert_eq!(short_name("sonder-backend", ""), "sonder-backend");
    }

    #[test]
    fn beschreibung_ist_sprachfrei_und_nennt_backend() {
        let list = installed();
        let llama = describe(
            &list,
            PickOptions {
                primary: Some("linux-vulkan"),
                ..PickOptions::default()
            },
        );
        assert_eq!(llama.kind, "llama");
        assert_eq!(llama.engine, "llama.cpp");
        assert_eq!(llama.backend_id.as_deref(), Some("linux-vulkan"));
        assert_eq!(
            llama.backend_label.as_deref(),
            Some("Vulkan (NVIDIA/AMD/Intel)")
        );
        assert_eq!(llama.backend_short.as_deref(), Some("Vulkan"));
        assert!(!llama.missing);
    }

    #[test]
    fn beschreibung_meldet_fehlendes_backend() {
        let llama = describe(&[], PickOptions::default());
        assert_eq!(llama.kind, "llama");
        assert_eq!(llama.engine, "llama.cpp");
        assert!(llama.backend_id.is_none());
        assert!(llama.backend_label.is_none());
        assert!(llama.backend_short.is_none());
        assert!(llama.missing);
    }

    #[test]
    fn beschreibung_zeigt_onnx_engine_fuer_onnx_modelle() {
        let llama = describe(
            &installed(),
            PickOptions {
                is_onnx: true,
                ..PickOptions::default()
            },
        );
        assert_eq!(llama.kind, "onnx");
        assert_eq!(llama.engine, "onnxruntime-genai");
        assert_eq!(llama.backend_id.as_deref(), Some("onnx"));
        assert_eq!(llama.backend_short.as_deref(), Some("ONNX"));
    }
}
