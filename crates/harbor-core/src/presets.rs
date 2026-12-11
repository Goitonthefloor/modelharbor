//! Sampling presets, ported 1:1 from `electron/presets.js`.
//!
//! A preset is a named bundle of llama-server sampling flags plus an optional
//! system prompt. `sampling_args` turns the sampling part into the flag/value
//! list that ends up on the llama-server command line; the flag order is
//! deterministic and mirrors the JS original so the produced argv stays
//! byte-identical.

use serde::{Deserialize, Serialize};

/// Sampling configuration. Every field is optional because presets only set
/// the knobs they actually care about; the arg builder fills the documented
/// defaults where the JS original did (`?? 1.75` and friends).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sampling {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_k: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_n_sigma: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat_penalty: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat_last_n: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_penalty: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dry_multiplier: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dry_base: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dry_allowed_length: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dry_penalty_last_n: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xtc_probability: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xtc_threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub samplers: Option<String>,
}

/// A sampling preset as shown in the UI.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub description: &'static str,
    pub sampling: Sampling,
    pub system_prompt: &'static str,
}

/// The four built-in presets, in the same order as `electron/presets.js`.
pub fn presets() -> Vec<Preset> {
    vec![
        Preset {
            id: "balanced",
            name: "Balanced",
            icon: "⚖️",
            description: "Standard für Alltag, Fragen und Erklärungen. Guter Mix aus Fakten und Formulierung.",
            sampling: Sampling {
                temp: Some(0.7),
                top_k: Some(40),
                top_p: Some(0.92),
                min_p: Some(0.05),
                repeat_penalty: Some(1.1),
                repeat_last_n: Some(64),
                presence_penalty: Some(0.0),
                frequency_penalty: Some(0.0),
                dry_multiplier: Some(0.0),
                xtc_probability: Some(0.0),
                seed: Some(-1),
                samplers: Some("penalties;dry;top_k;top_p;min_p;temperature".to_string()),
                ..Sampling::default()
            },
            system_prompt: "",
        },
        Preset {
            id: "creative",
            name: "Kreativ",
            icon: "🎨",
            description:
                "Mehr Vielfalt und überraschende Formulierungen — für Geschichten, Ideen, Brainstorming.",
            sampling: Sampling {
                temp: Some(1.05),
                top_k: Some(80),
                top_p: Some(0.96),
                min_p: Some(0.02),
                repeat_penalty: Some(1.03),
                repeat_last_n: Some(128),
                presence_penalty: Some(0.1),
                frequency_penalty: Some(0.05),
                dry_multiplier: Some(0.8),
                dry_base: Some(1.75),
                dry_allowed_length: Some(2),
                dry_penalty_last_n: Some(128),
                xtc_probability: Some(0.4),
                xtc_threshold: Some(0.15),
                seed: Some(-1),
                samplers: Some("penalties;dry;top_k;top_p;min_p;xtc;temperature".to_string()),
                ..Sampling::default()
            },
            system_prompt: "",
        },
        Preset {
            id: "deterministic",
            name: "Deterministisch",
            icon: "🎯",
            description: "Greedy-Decoding: gleiche Frage → gleiche Antwort. Für Fakten, Extraktion, Tests.",
            sampling: Sampling {
                temp: Some(0.0),
                top_k: Some(1),
                top_p: Some(1.0),
                min_p: Some(0.0),
                repeat_penalty: Some(1.0),
                repeat_last_n: Some(64),
                presence_penalty: Some(0.0),
                frequency_penalty: Some(0.0),
                dry_multiplier: Some(0.0),
                xtc_probability: Some(0.0),
                seed: Some(42),
                samplers: Some("top_k;temperature".to_string()),
                ..Sampling::default()
            },
            system_prompt: "Antworte präzise, sachlich und ohne Ausschmückung.",
        },
        Preset {
            id: "code",
            name: "Code / Reasoning",
            icon: "💻",
            description:
                "Kühles Sampling mit Wiederholungsbremse — für Programmierung, Mathe und Logik.",
            sampling: Sampling {
                temp: Some(0.2),
                top_k: Some(20),
                top_p: Some(0.95),
                min_p: Some(0.05),
                repeat_penalty: Some(1.05),
                repeat_last_n: Some(256),
                presence_penalty: Some(0.0),
                frequency_penalty: Some(0.0),
                dry_multiplier: Some(0.5),
                dry_base: Some(1.75),
                dry_allowed_length: Some(2),
                dry_penalty_last_n: Some(256),
                xtc_probability: Some(0.0),
                seed: Some(-1),
                samplers: Some("penalties;dry;top_k;top_p;min_p;temperature".to_string()),
                ..Sampling::default()
            },
            system_prompt:
                "Du bist ein präziser Programmier- und Analyseassistent. Gib vollständigen, lauffähigen Code aus und erkläre knapp.",
        },
    ]
}

/// Look a preset up by id; unknown ids fall back to the first preset, exactly
/// like `getPreset` in the JS original.
pub fn get_preset(id: &str) -> Preset {
    let mut all = presets();
    let index = all.iter().position(|preset| preset.id == id).unwrap_or(0);
    all.remove(index)
}

/// `sampling` → llama-server argv fragment.
///
/// Values are rendered with `f64::to_string`, which matches `String(value)` for
/// every number these presets use (integral values lose the `.0`, `0.92` stays
/// `0.92`). Exponential ranges (`1e-7` → `0.0000001`) are not reachable from a
/// preset, so no JS number formatter is needed here.
pub fn sampling_args(sampling: &Sampling) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();

    fn push<T: ToString>(args: &mut Vec<String>, flag: &str, value: Option<T>) {
        if let Some(value) = value {
            args.push(flag.to_string());
            args.push(value.to_string());
        }
    }

    push(&mut args, "--temp", sampling.temp);
    push(&mut args, "--top-k", sampling.top_k);
    push(&mut args, "--top-p", sampling.top_p);
    push(&mut args, "--min-p", sampling.min_p);
    push(&mut args, "--top-n-sigma", sampling.top_n_sigma);
    push(&mut args, "--repeat-penalty", sampling.repeat_penalty);
    push(&mut args, "--repeat-last-n", sampling.repeat_last_n);
    push(&mut args, "--presence-penalty", sampling.presence_penalty);
    push(&mut args, "--frequency-penalty", sampling.frequency_penalty);

    // DRY only kicks in when the multiplier is non-zero; the sub-knobs then
    // fall back to the llama.cpp defaults.
    if sampling.dry_multiplier.is_some_and(|value| value != 0.0) {
        push(&mut args, "--dry-multiplier", sampling.dry_multiplier);
        push(
            &mut args,
            "--dry-base",
            Some(sampling.dry_base.unwrap_or(1.75)),
        );
        push(
            &mut args,
            "--dry-allowed-length",
            Some(sampling.dry_allowed_length.unwrap_or(2)),
        );
        push(
            &mut args,
            "--dry-penalty-last-n",
            Some(sampling.dry_penalty_last_n.unwrap_or(64)),
        );
    }

    if sampling.xtc_probability.is_some_and(|value| value != 0.0) {
        push(&mut args, "--xtc-probability", sampling.xtc_probability);
        push(
            &mut args,
            "--xtc-threshold",
            Some(sampling.xtc_threshold.unwrap_or(0.1)),
        );
    }

    if let Some(samplers) = sampling.samplers.as_deref() {
        if !samplers.is_empty() {
            args.push("--samplers".to_string());
            args.push(samplers.to_string());
        }
    }

    push(&mut args, "--seed", Some(sampling.seed.unwrap_or(-1)));

    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value_of<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|index| args.get(index + 1))
            .map(String::as_str)
    }

    #[test]
    fn all_four_presets_exist_with_complete_sampling() {
        let mut ids: Vec<&str> = presets().iter().map(|preset| preset.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["balanced", "code", "creative", "deterministic"]);

        for preset in presets() {
            assert!(!preset.name.is_empty(), "{} braucht einen Namen", preset.id);
            assert!(
                !preset.description.is_empty(),
                "{} braucht eine Beschreibung",
                preset.id
            );
            assert!(
                preset.sampling.temp.is_some(),
                "{} braucht eine Temperatur",
                preset.id
            );
        }
    }

    #[test]
    fn deterministic_preset_uses_temp_0_top_k_1_and_fixed_seed() {
        let args = sampling_args(&get_preset("deterministic").sampling);
        assert_eq!(value_of(&args, "--temp"), Some("0"));
        assert_eq!(value_of(&args, "--top-k"), Some("1"));
        assert_eq!(value_of(&args, "--seed"), Some("42"));
        assert_eq!(value_of(&args, "--samplers"), Some("top_k;temperature"));
    }

    #[test]
    fn creative_preset_enables_dry_and_xtc() {
        let args = sampling_args(&get_preset("creative").sampling);
        assert!(args.iter().any(|arg| arg == "--dry-multiplier"));
        assert!(args.iter().any(|arg| arg == "--xtc-probability"));
        assert!(args.iter().any(|arg| arg == "--temp"));
        assert_eq!(value_of(&args, "--dry-base"), Some("1.75"));
        assert_eq!(value_of(&args, "--xtc-threshold"), Some("0.15"));
    }

    #[test]
    fn balanced_preset_omits_dry_and_xtc_flags() {
        let args = sampling_args(&get_preset("balanced").sampling);
        assert!(!args.iter().any(|arg| arg == "--dry-multiplier"));
        assert!(!args.iter().any(|arg| arg == "--dry-base"));
        assert!(!args.iter().any(|arg| arg == "--xtc-probability"));
        assert!(!args.iter().any(|arg| arg == "--top-n-sigma"));
        // Empty samplers string is skipped, like the JS `if (sampling.samplers)`.
        let mut empty = Sampling {
            samplers: Some(String::new()),
            ..Sampling::default()
        };
        assert!(!sampling_args(&empty).iter().any(|arg| arg == "--samplers"));
        empty.samplers = None;
        assert!(!sampling_args(&empty).iter().any(|arg| arg == "--samplers"));
    }

    #[test]
    fn code_preset_uses_long_repeat_window() {
        let args = sampling_args(&get_preset("code").sampling);
        assert_eq!(value_of(&args, "--repeat-last-n"), Some("256"));
        assert_eq!(value_of(&args, "--dry-penalty-last-n"), Some("256"));
        assert_eq!(value_of(&args, "--temp"), Some("0.2"));
    }

    #[test]
    fn unknown_preset_falls_back_to_balanced() {
        assert_eq!(get_preset("gibt-es-nicht").id, "balanced");
        assert_eq!(get_preset("").id, "balanced");
    }

    #[test]
    fn numbers_are_formatted_like_javascript() {
        // JS String(1) === "1", String(1.0) === "1", String(0) === "0"
        let args = sampling_args(&get_preset("deterministic").sampling);
        assert_eq!(value_of(&args, "--top-p"), Some("1"));
        assert_eq!(value_of(&args, "--min-p"), Some("0"));
        assert_eq!(value_of(&args, "--repeat-penalty"), Some("1"));
        let creative = sampling_args(&get_preset("creative").sampling);
        assert_eq!(value_of(&creative, "--temp"), Some("1.05"));
        assert_eq!(value_of(&creative, "--top-p"), Some("0.96"));
    }

    #[test]
    fn seed_defaults_to_minus_one_when_unset() {
        let args = sampling_args(&Sampling::default());
        assert_eq!(value_of(&args, "--seed"), Some("-1"));
        // Nothing else was configured, so only the seed pair is emitted.
        assert_eq!(args, ["--seed", "-1"]);
    }

    #[test]
    fn dry_defaults_apply_when_only_multiplier_is_set() {
        let args = sampling_args(&Sampling {
            dry_multiplier: Some(0.5),
            ..Sampling::default()
        });
        assert_eq!(value_of(&args, "--dry-base"), Some("1.75"));
        assert_eq!(value_of(&args, "--dry-allowed-length"), Some("2"));
        assert_eq!(value_of(&args, "--dry-penalty-last-n"), Some("64"));
    }

    #[test]
    fn xtc_default_threshold_applies_when_probability_is_set() {
        let args = sampling_args(&Sampling {
            xtc_probability: Some(0.4),
            ..Sampling::default()
        });
        assert_eq!(value_of(&args, "--xtc-threshold"), Some("0.1"));
    }
}
