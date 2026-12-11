//! Model-specific load/runtime settings (LM-Studio style).
//!
//! Core feature: separate quantization for K and V cache. llama.cpp supports
//! --cache-type-k / --cache-type-v; quantized V cache requires Flash-Attention.
//!
//! Only OVERRIDES from defaults are stored: missing value = global setting or llama.cpp default.
//! Pure logic + file persistence, no Electron — directly testable.

use crate::kv::{is_quantized, kv_factor, CACHE_TYPES, DEFAULT_CACHE};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Value ranges: [min, max]. Everything outside is clamped, not discarded.
pub struct Limits;

impl Limits {
    pub const CTX: (f64, f64) = (512.0, 1048576.0);
    pub const GPU_LAYERS: (i64, i64) = (0, 999);
    pub const BATCH_SIZE: (i64, i64) = (32, 8192);
    pub const UBATCH_SIZE: (i64, i64) = (16, 8192);
    pub const THREADS: (i64, i64) = (1, 256);
    pub const ROPE_FREQ_BASE: (f64, f64) = (0.0, 10000000.0);
    pub const ROPE_FREQ_SCALE: (f64, f64) = (0.0, 128.0);
}

/// Boolean keys that can be overridden.
pub const BOOL_KEYS: &[&str] = &["flashAttn", "mlock", "noMmap"];

/// Numeric keys with limits.
pub const NUM_KEYS: &[&str] = &[
    "ctx",
    "gpuLayers",
    "batchSize",
    "ubatchSize",
    "threads",
    "ropeFreqBase",
    "ropeFreqScale",
];

/// Keys that allow decimal values (RoPE scaling is often 0.5/0.25).
pub const FLOAT_KEYS: &[&str] = &["ropeFreqBase", "ropeFreqScale"];

/// Cache type keys.
pub const CACHE_KEYS: &[&str] = &["cacheTypeK", "cacheTypeV"];

/// Backend override per model: 'auto' (= from setting/recommendation) or a
/// backend ID (e.g. 'win-prism-vulkan'). Stored as string, not validated —
/// the caller checks validity against installed backends.
pub const BACKEND_KEYS: &[&str] = &["backend"];

/// All overridable keys.
pub const ALL_KEYS: &[&str] = &[
    "ctx",
    "gpuLayers",
    "batchSize",
    "ubatchSize",
    "threads",
    "ropeFreqBase",
    "ropeFreqScale",
    "flashAttn",
    "mlock",
    "noMmap",
    "cacheTypeK",
    "cacheTypeV",
    "backend",
];

/// Stable key per model: model ID without extra folder prefix.
/// Settings stay attached to the model, not the folder index.
pub fn model_key(model: &str) -> String {
    // Strip /^ext\d+:/ prefix (e.g. "ext0:", "ext7:")
    let bytes = model.as_bytes();
    if bytes.len() > 4 && bytes[0] == b'e' && bytes[1] == b'x' && bytes[2] == b't' {
        let mut i = 3;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i > 3 && i < bytes.len() && bytes[i] == b':' {
            return model[i + 1..].to_string();
        }
    }
    model.to_string()
}

/// Clamp integer value to [min, max], round if needed.
/// Returns None for non-finite values.
fn clamp_int(value: f64, (min, max): (f64, f64), round: bool) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let clamped = value.clamp(min, max);
    Some(if round { clamped.round() } else { clamped })
}

/// Store numbers the way JS does: integral values as integers, fractional
/// values as floats (JSON.stringify(1000000) -> "1000000", 0.5 -> "0.5").
fn number_json(value: f64) -> serde_json::Value {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        serde_json::json!(value as i64)
    } else {
        serde_json::json!(value)
    }
}

/// Bool parser for patch values. Renderer forms and stored JSON may provide
/// bools as 'false' / '0' — `!!value` would make those `true` and give
/// llama.cpp wrong flags (--mlock, --no-mmap).
/// Unknown values return None (= no override).
pub fn parse_bool(value: &serde_json::Value) -> Option<bool> {
    match value {
        serde_json::Value::Bool(b) => Some(*b),
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(1) => Some(true),
            Some(0) => Some(false),
            _ => None,
        },
        serde_json::Value::String(s) => {
            let trimmed = s.trim().to_lowercase();
            match trimmed.as_str() {
                "1" | "true" => Some(true),
                "0" | "false" => Some(false),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Validated override set. Unknown keys are dropped, numbers clamped,
/// cache types checked against whitelist, empty values removed.
/// `ubatchSize` must not be larger than `batchSize`.
pub fn normalize(patch: &serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();

    let obj = match patch.as_object() {
        Some(o) => o,
        None => return out,
    };

    // Numeric keys
    for key in NUM_KEYS {
        if let Some(v) = obj.get(*key) {
            if v.is_null() || v.as_str() == Some("") {
                continue;
            }
            let num = v.as_f64().unwrap_or(f64::NAN);
            let (min, max) = match *key {
                "ctx" => Limits::CTX,
                "gpuLayers" => (Limits::GPU_LAYERS.0 as f64, Limits::GPU_LAYERS.1 as f64),
                "batchSize" => (Limits::BATCH_SIZE.0 as f64, Limits::BATCH_SIZE.1 as f64),
                "ubatchSize" => (Limits::UBATCH_SIZE.0 as f64, Limits::UBATCH_SIZE.1 as f64),
                "threads" => (Limits::THREADS.0 as f64, Limits::THREADS.1 as f64),
                "ropeFreqBase" => Limits::ROPE_FREQ_BASE,
                "ropeFreqScale" => Limits::ROPE_FREQ_SCALE,
                _ => continue,
            };
            let round = !FLOAT_KEYS.contains(key);
            if let Some(clamped) = clamp_int(num, (min, max), round) {
                out.insert(key.to_string(), number_json(clamped));
            }
        }
    }

    // Boolean keys
    for key in BOOL_KEYS {
        if let Some(v) = obj.get(*key) {
            if v.is_null() || v.as_str() == Some("") {
                continue;
            }
            if let Some(flag) = parse_bool(v) {
                out.insert(key.to_string(), serde_json::json!(flag));
            }
        }
    }

    // Cache type keys
    for key in CACHE_KEYS {
        if let Some(v) = obj.get(*key) {
            if v.is_null() || v.as_str() == Some("") {
                continue;
            }
            if let Some(s) = v.as_str() {
                if CACHE_TYPES.contains(&s) {
                    out.insert(key.to_string(), serde_json::json!(s));
                }
            }
        }
    }

    // Backend override: string ('auto' or backend ID). Empty/null = no override.
    if let Some(v) = obj.get("backend") {
        if !v.is_null() {
            if let Some(s) = v.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    out.insert("backend".to_string(), serde_json::json!(trimmed));
                }
            }
        }
    }

    // ubatchSize must not exceed batchSize
    if let (Some(batch), Some(ubatch)) = (out.get("batchSize"), out.get("ubatchSize")) {
        if let (Some(b), Some(u)) = (batch.as_f64(), ubatch.as_f64()) {
            if u > b {
                out.insert("ubatchSize".to_string(), number_json(b));
            }
        }
    }

    out
}

/// Resolved settings with all three levels merged.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Resolved {
    pub ctx: f64,
    pub gpu_layers: i64,
    pub threads: Option<i64>,
    pub flash_attn: Option<bool>,
    pub cache_type_k: String,
    pub cache_type_v: String,
    pub batch_size: Option<i64>,
    pub ubatch_size: Option<i64>,
    pub mlock: bool,
    pub no_mmap: bool,
    pub rope_freq_base: Option<f64>,
    pub rope_freq_scale: Option<f64>,
    pub backend: Option<String>,
    pub notes: Vec<String>,
    pub customized: bool,
}

/// Effective values: global (settings) < model-specific < explicit call.
/// All three levels go through `normalize`, so global values are validated too
/// and the precedence rule applies to EVERY key.
/// `flashAttn: null` means "auto" (llama.cpp decides).
/// Rule: quantized V cache forces Flash-Attention, otherwise llama-server won't start.
pub fn resolve(
    global: &serde_json::Value,
    model: &serde_json::Value,
    call: &serde_json::Value,
) -> Resolved {
    let g = normalize(global);
    let m = normalize(model);
    let c = normalize(call);

    let pick = |key: &str, fallback: serde_json::Value| -> serde_json::Value {
        c.get(key)
            .or_else(|| m.get(key))
            .or_else(|| g.get(key))
            .cloned()
            .unwrap_or(fallback)
    };

    let cache_type_k = pick("cacheTypeK", serde_json::json!(DEFAULT_CACHE));
    let cache_type_v = pick("cacheTypeV", serde_json::json!(DEFAULT_CACHE));
    let mut flash_attn = pick("flashAttn", serde_json::Value::Null);
    let mut notes = Vec::new();

    let cache_k_str = cache_type_k.as_str().unwrap_or(DEFAULT_CACHE);
    let cache_v_str = cache_type_v.as_str().unwrap_or(DEFAULT_CACHE);

    if is_quantized(Some(cache_v_str)) && flash_attn.as_bool() != Some(true) {
        flash_attn = serde_json::json!(true);
        notes.push("vCacheNeedsFlashAttn".to_string());
    }

    let batch_size = pick("batchSize", serde_json::Value::Null);
    let mut ubatch_size = pick("ubatchSize", serde_json::Value::Null);

    if let (Some(b), Some(u)) = (batch_size.as_i64(), ubatch_size.as_i64()) {
        if u > b {
            ubatch_size = serde_json::json!(b);
        }
    }

    Resolved {
        ctx: pick("ctx", serde_json::json!(8192))
            .as_f64()
            .unwrap_or(8192.0),
        gpu_layers: pick("gpuLayers", serde_json::json!(999))
            .as_i64()
            .unwrap_or(999),
        threads: pick("threads", serde_json::Value::Null).as_i64(),
        flash_attn: flash_attn.as_bool(),
        cache_type_k: cache_k_str.to_string(),
        cache_type_v: cache_v_str.to_string(),
        batch_size: batch_size.as_i64(),
        ubatch_size: ubatch_size.as_i64(),
        mlock: pick("mlock", serde_json::json!(false))
            .as_bool()
            .unwrap_or(false),
        no_mmap: pick("noMmap", serde_json::json!(false))
            .as_bool()
            .unwrap_or(false),
        rope_freq_base: pick("ropeFreqBase", serde_json::Value::Null).as_f64(),
        rope_freq_scale: pick("ropeFreqScale", serde_json::Value::Null).as_f64(),
        backend: pick("backend", serde_json::Value::Null)
            .as_str()
            .map(|s| s.to_string()),
        notes,
        customized: !m.is_empty(),
    }
}

/// llama.cpp flags for effective values (only set options).
pub fn llama_args(r: &Resolved, prism: bool) -> Vec<String> {
    let mut args = Vec::new();

    match r.flash_attn {
        Some(true) => args.extend(["--flash-attn".to_string(), "on".to_string()]),
        Some(false) => args.extend(["--flash-attn".to_string(), "off".to_string()]),
        None => args.extend(["--flash-attn".to_string(), "auto".to_string()]),
    }

    args.extend(["--cache-type-k".to_string(), r.cache_type_k.clone()]);
    args.extend(["--cache-type-v".to_string(), r.cache_type_v.clone()]);

    if let Some(b) = r.batch_size {
        args.extend(["--batch-size".to_string(), b.to_string()]);
    }
    if let Some(u) = r.ubatch_size {
        args.extend(["--ubatch-size".to_string(), u.to_string()]);
    }

    // PrismML fork: --mlock/--no-mmap removed, replaced by --load-mode.
    // Regular llama.cpp doesn't understand --load-mode, so depends on backend.
    if prism {
        // --load-mode: auto | none | mmap | mlock | mmap+mlock | dio
        if r.no_mmap {
            args.extend(["--load-mode".to_string(), "none".to_string()]);
        } else if r.mlock {
            args.extend(["--load-mode".to_string(), "mlock".to_string()]);
        }
    } else {
        if r.mlock {
            args.push("--mlock".to_string());
        }
        if r.no_mmap {
            args.push("--no-mmap".to_string());
        }
    }

    if let Some(rb) = r.rope_freq_base {
        args.extend(["--rope-freq-base".to_string(), rb.to_string()]);
    }
    if let Some(rs) = r.rope_freq_scale {
        args.extend(["--rope-freq-scale".to_string(), rs.to_string()]);
    }

    args
}

/// Short summary for UI/badge, e.g. "K q4_0 · V q8_0 · FA".
pub fn summary(r: &Resolved) -> String {
    let mut bits = Vec::new();

    if r.cache_type_k != DEFAULT_CACHE {
        bits.push(format!("K {}", r.cache_type_k));
    }
    if r.cache_type_v != DEFAULT_CACHE {
        bits.push(format!("V {}", r.cache_type_v));
    }
    if r.flash_attn == Some(true) {
        bits.push("FA".to_string());
    }
    if r.flash_attn == Some(false) {
        bits.push("FA off".to_string());
    }
    if r.ctx > 0.0 {
        bits.push(format!("ctx {}", r.ctx));
    }
    if r.gpu_layers != 999 {
        bits.push(format!("ngl {}", r.gpu_layers));
    }

    bits.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalize_clamps_numbers_and_drops_unknown() {
        let patch = json!({
            "ctx": 99999999,
            "gpuLayers": -5,
            "threads": 0,
            "bogus": "x",
            "sampling": { "temp": 1 }
        });
        let out = normalize(&patch);
        assert_eq!(out["ctx"], json!(1048576));
        assert_eq!(out["gpuLayers"], json!(0));
        assert_eq!(out["threads"], json!(1));
        assert!(out.get("bogus").is_none());
        assert!(out.get("sampling").is_none());
    }

    #[test]
    fn normalize_empty_values_create_no_overrides() {
        assert!(normalize(&json!({ "ctx": "", "gpuLayers": null })).is_empty());
        assert!(normalize(&json!(null)).is_empty());
        assert!(normalize(&json!("quatsch")).is_empty());
    }

    #[test]
    fn normalize_cache_types_only_from_whitelist() {
        assert_eq!(
            normalize(&json!({ "cacheTypeK": "q4_0" }))["cacheTypeK"],
            json!("q4_0")
        );
        assert_eq!(
            normalize(&json!({ "cacheTypeV": "iq4_nl" }))["cacheTypeV"],
            json!("iq4_nl")
        );
        assert!(normalize(&json!({ "cacheTypeK": "q2_k" }))
            .get("cacheTypeK")
            .is_none());
        assert!(normalize(&json!({ "cacheTypeV": "../../etc" }))
            .get("cacheTypeV")
            .is_none());
        for c in CACHE_TYPES {
            assert_eq!(
                normalize(&json!({ "cacheTypeK": c }))["cacheTypeK"],
                json!(c)
            );
        }
    }

    #[test]
    fn normalize_ubatch_not_larger_than_batch() {
        assert_eq!(
            normalize(&json!({ "batchSize": 512, "ubatchSize": 2048 }))["ubatchSize"],
            json!(512)
        );
        assert_eq!(
            normalize(&json!({ "batchSize": 512, "ubatchSize": 128 }))["ubatchSize"],
            json!(128)
        );
    }

    #[test]
    fn normalize_rope_scaling_keeps_decimals() {
        assert_eq!(
            normalize(&json!({ "ropeFreqScale": 0.5 }))["ropeFreqScale"],
            json!(0.5)
        );
        assert_eq!(
            normalize(&json!({ "ropeFreqScale": 0.25 }))["ropeFreqScale"],
            json!(0.25)
        );
        assert_eq!(
            normalize(&json!({ "ropeFreqBase": 1000000 }))["ropeFreqBase"],
            json!(1000000)
        );
    }

    #[test]
    fn resolve_precedence_global_model_call() {
        let r = resolve(
            &json!({ "ctx": 8192, "gpuLayers": 999 }),
            &json!({ "ctx": 16384, "cacheTypeK": "q8_0" }),
            &json!({ "ctx": 32768 }),
        );
        assert_eq!(r.ctx, 32768.0);
        assert_eq!(r.gpu_layers, 999);
        assert_eq!(r.cache_type_k, "q8_0");
        assert_eq!(r.cache_type_v, "f16");
    }

    #[test]
    fn resolve_without_overrides_uses_global() {
        let r = resolve(
            &json!({ "ctx": 4096, "gpuLayers": 20 }),
            &json!({}),
            &json!({}),
        );
        assert_eq!(r.ctx, 4096.0);
        assert_eq!(r.gpu_layers, 20);
        assert_eq!(r.flash_attn, None);
        assert!(!r.customized);
    }

    #[test]
    fn resolve_quantized_v_cache_forces_flash_attn() {
        let r = resolve(
            &json!({}),
            &json!({ "cacheTypeV": "q4_0", "flashAttn": false }),
            &json!({}),
        );
        assert_eq!(r.flash_attn, Some(true));
        assert!(r.notes.contains(&"vCacheNeedsFlashAttn".to_string()));
    }

    #[test]
    fn resolve_quantized_k_cache_works_without_flash_attn() {
        let r = resolve(
            &json!({}),
            &json!({ "cacheTypeK": "q8_0", "flashAttn": false }),
            &json!({}),
        );
        assert_eq!(r.flash_attn, Some(false));
        assert!(r.notes.is_empty());
    }

    #[test]
    fn resolve_explicit_flash_attn_preserved_when_v_unquantized() {
        assert_eq!(
            resolve(&json!({}), &json!({ "flashAttn": true }), &json!({})).flash_attn,
            Some(true)
        );
        assert_eq!(
            resolve(&json!({}), &json!({ "flashAttn": false }), &json!({})).flash_attn,
            Some(false)
        );
        assert_eq!(resolve(&json!({}), &json!({}), &json!({})).flash_attn, None);
    }

    #[test]
    fn llama_args_k_and_v_separate_flash_attn_on_off_auto() {
        let r = resolve(
            &json!({}),
            &json!({ "cacheTypeK": "q4_0", "cacheTypeV": "q8_0" }),
            &json!({}),
        );
        let args = llama_args(&r, false);
        let idx = args.iter().position(|a| a == "--cache-type-k").unwrap();
        assert_eq!(args[idx + 1], "q4_0");
        let idx = args.iter().position(|a| a == "--cache-type-v").unwrap();
        assert_eq!(args[idx + 1], "q8_0");
        let idx = args.iter().position(|a| a == "--flash-attn").unwrap();
        assert_eq!(args[idx + 1], "on"); // V quantized -> FA on

        let auto_args = llama_args(&resolve(&json!({}), &json!({}), &json!({})), false);
        let idx = auto_args.iter().position(|a| a == "--flash-attn").unwrap();
        assert_eq!(auto_args[idx + 1], "auto");

        let off = llama_args(
            &resolve(
                &json!({}),
                &json!({ "flashAttn": false, "cacheTypeK": "q8_0" }),
                &json!({}),
            ),
            false,
        );
        let idx = off.iter().position(|a| a == "--flash-attn").unwrap();
        assert_eq!(off[idx + 1], "off");
    }

    #[test]
    fn llama_args_batch_mlock_nommap_rope_only_when_set() {
        let plain = llama_args(&resolve(&json!({}), &json!({}), &json!({})), false);
        for flag in [
            "--batch-size",
            "--ubatch-size",
            "--mlock",
            "--no-mmap",
            "--rope-freq-base",
            "--rope-freq-scale",
        ] {
            assert!(
                !plain.contains(&flag.to_string()),
                "{} must not appear without override",
                flag
            );
        }

        let args = llama_args(
            &resolve(
                &json!({}),
                &json!({
                    "batchSize": 1024,
                    "ubatchSize": 256,
                    "mlock": true,
                    "noMmap": true,
                    "ropeFreqBase": 500000,
                    "ropeFreqScale": 0.5
                }),
                &json!({}),
            ),
            false,
        );
        let idx = args.iter().position(|a| a == "--batch-size").unwrap();
        assert_eq!(args[idx + 1], "1024");
        let idx = args.iter().position(|a| a == "--ubatch-size").unwrap();
        assert_eq!(args[idx + 1], "256");
        assert!(args.contains(&"--mlock".to_string()) && args.contains(&"--no-mmap".to_string()));
    }

    #[test]
    fn llama_args_prism_backend_uses_load_mode() {
        let r = resolve(
            &json!({}),
            &json!({ "mlock": true, "noMmap": false }),
            &json!({}),
        );
        let prism = llama_args(&r, true);
        assert!(
            !prism.contains(&"--mlock".to_string()),
            "no --mlock for PrismML fork"
        );
        assert!(
            prism.contains(&"--load-mode".to_string()),
            "--load-mode is set"
        );
        let idx = prism.iter().position(|a| a == "--load-mode").unwrap();
        assert_eq!(prism[idx + 1], "mlock");

        let nm = resolve(
            &json!({}),
            &json!({ "mlock": false, "noMmap": true }),
            &json!({}),
        );
        let prism_no = llama_args(&nm, true);
        let idx = prism_no.iter().position(|a| a == "--load-mode").unwrap();
        assert_eq!(prism_no[idx + 1], "none");

        // Regular llama.cpp keeps --mlock/--no-mmap
        let reg = llama_args(
            &resolve(
                &json!({}),
                &json!({ "mlock": true, "noMmap": true }),
                &json!({}),
            ),
            false,
        );
        assert!(reg.contains(&"--mlock".to_string()) && reg.contains(&"--no-mmap".to_string()));
        assert!(
            !reg.contains(&"--load-mode".to_string()),
            "regular llama.cpp doesn't know --load-mode"
        );
    }

    #[test]
    fn normalize_resolve_backend_override_stored_and_resolved() {
        let clean = normalize(&json!({ "ctx": 16384, "backend": "win-prism-vulkan" }));
        assert_eq!(clean["backend"], json!("win-prism-vulkan"));
        assert_eq!(clean["ctx"], json!(16384));

        // 'auto' is accepted (only '', null, undefined = no override)
        let auto = normalize(&json!({ "backend": "auto" }));
        assert_eq!(auto["backend"], json!("auto"));

        // resolve: model backend wins over global
        let r = resolve(
            &json!({}),
            &json!({ "backend": "win-prism-vulkan" }),
            &json!({}),
        );
        assert_eq!(r.backend, Some("win-prism-vulkan".to_string()));

        // resolve without override -> None
        let none = resolve(&json!({}), &json!({}), &json!({}));
        assert_eq!(none.backend, None);
    }

    #[test]
    fn model_key_strips_prefix_and_keeps_settings_on_model() {
        assert_eq!(
            model_key("ext0:lmstudio-community/Qwen3/Qwen3-Q4_K_M.gguf"),
            "lmstudio-community/Qwen3/Qwen3-Q4_K_M.gguf"
        );
        assert_eq!(
            model_key("ext7:lmstudio-community/Qwen3/Qwen3-Q4_K_M.gguf"),
            model_key("ext0:lmstudio-community/Qwen3/Qwen3-Q4_K_M.gguf")
        );
        assert_eq!(
            model_key("owner__model-GGUF/model-Q4_K_M.gguf"),
            "owner__model-GGUF/model-Q4_K_M.gguf"
        );
        assert_eq!(model_key(""), "");
    }

    #[test]
    fn parse_bool_accepts_string_and_number_variants() {
        for v in [
            json!(true),
            json!(1),
            json!("1"),
            json!("true"),
            json!("TRUE"),
            json!(" true "),
        ] {
            assert_eq!(parse_bool(&v), Some(true), "parse_bool({:?})", v);
        }
        for v in [
            json!(false),
            json!(0),
            json!("0"),
            json!("false"),
            json!("FALSE"),
            json!(" false "),
        ] {
            assert_eq!(parse_bool(&v), Some(false), "parse_bool({:?})", v);
        }
        for v in [
            json!(""),
            json!("bogus"),
            json!("yes"),
            json!("2"),
            json!(2),
        ] {
            assert_eq!(parse_bool(&v), None, "parse_bool({:?})", v);
        }
        assert_eq!(parse_bool(&json!(null)), None);
    }

    #[test]
    fn normalize_doesnt_flip_string_bools_to_true() {
        let falsch = normalize(&json!({ "mlock": "false", "noMmap": "0", "flashAttn": "false" }));
        assert_eq!(falsch["mlock"], json!(false));
        assert_eq!(falsch["noMmap"], json!(false));
        assert_eq!(falsch["flashAttn"], json!(false));

        let wahr = normalize(&json!({ "mlock": true, "noMmap": "1", "flashAttn": "true" }));
        assert_eq!(wahr["mlock"], json!(true));
        assert_eq!(wahr["noMmap"], json!(true));
        assert_eq!(wahr["flashAttn"], json!(true));

        assert!(normalize(&json!({ "mlock": "vielleicht", "noMmap": "yes" })).is_empty());
    }

    #[test]
    fn llama_args_no_mlock_nommap_for_disabled_string_bools() {
        let args = llama_args(
            &resolve(
                &json!({}),
                &json!({ "mlock": "false", "noMmap": "0" }),
                &json!({}),
            ),
            false,
        );
        assert!(!args.contains(&"--mlock".to_string()), "kein --mlock");
        assert!(!args.contains(&"--no-mmap".to_string()), "kein --no-mmap");

        let an = llama_args(
            &resolve(
                &json!({}),
                &json!({ "mlock": "true", "noMmap": "1" }),
                &json!({}),
            ),
            false,
        );
        assert!(an.contains(&"--mlock".to_string()) && an.contains(&"--no-mmap".to_string()));
    }

    #[test]
    fn resolve_precedence_mlock_nommap_batchsize() {
        let global =
            json!({ "mlock": true, "noMmap": true, "batchSize": 1024, "threads": 8, "ctx": 4096 });

        let nur_global = resolve(&global, &json!({}), &json!({}));
        assert_eq!(nur_global.mlock, true, "mlock aus global");
        assert_eq!(nur_global.no_mmap, true, "noMmap aus global");
        assert_eq!(nur_global.batch_size, Some(1024), "batchSize aus global");
        assert_eq!(nur_global.threads, Some(8));
        assert_eq!(nur_global.ctx, 4096.0);

        let modell = resolve(
            &global,
            &json!({ "mlock": false, "noMmap": "false", "batchSize": 512, "threads": 4 }),
            &json!({}),
        );
        assert_eq!(modell.mlock, false);
        assert_eq!(modell.no_mmap, false);
        assert_eq!(modell.batch_size, Some(512));
        assert_eq!(modell.threads, Some(4));

        let aufruf = resolve(
            &global,
            &json!({ "mlock": false, "batchSize": 512 }),
            &json!({ "mlock": true, "noMmap": false, "batchSize": 256 }),
        );
        assert_eq!(aufruf.mlock, true);
        assert_eq!(aufruf.no_mmap, false);
        assert_eq!(aufruf.batch_size, Some(256));
    }

    #[test]
    fn resolve_global_values_validated_like_model_values() {
        let r = resolve(
            &json!({ "ctx": 10, "gpuLayers": 5000, "batchSize": 1, "mlock": "x", "threads": 0 }),
            &json!({}),
            &json!({}),
        );
        assert_eq!(r.ctx, 512.0, "ctx wird auf das Minimum geklemmt");
        assert_eq!(r.gpu_layers, 999);
        assert_eq!(r.batch_size, Some(32));
        assert_eq!(
            r.threads,
            Some(1),
            "threads=0 wird auf das Minimum geklemmt, nicht verworfen"
        );
        assert_eq!(
            r.mlock, false,
            "unbekannter Bool faellt auf den Standard zurueck"
        );
    }

    #[test]
    fn normalize_nan_infinity_create_no_override_unknown_cache_falls_to_f16() {
        // NaN/Infinity sind kein gueltiges JSON; aequivalent: Strings, die keine Zahl sind, fallen raus.
        assert!(normalize(&json!({ "ctx": "not-a-number", "gpuLayers": "also-not" })).is_empty());

        let r = resolve(
            &json!({ "ctx": "not-a-number" }),
            &json!({ "cacheTypeK": "bogus", "cacheTypeV": "q8_0" }),
            &json!({}),
        );
        assert_eq!(r.ctx, 8192.0, "NaN im globalen Wert wird ignoriert");
        assert_eq!(
            r.cache_type_k, "f16",
            "unbekannter Cache-Typ wird verworfen"
        );
        assert_eq!(r.cache_type_v, "q8_0");
        assert!(r.notes.contains(&"vCacheNeedsFlashAttn".to_string()));
    }

    #[test]
    fn resolve_rope_frequencies_keep_decimals() {
        let out = normalize(&json!({ "ropeFreqBase": 1000000.5, "ropeFreqScale": 0.25 }));
        assert_eq!(out["ropeFreqBase"], json!(1000000.5));
        assert_eq!(out["ropeFreqScale"], json!(0.25));
        let _ = resolve(&json!({}), &json!(out), &json!({}));
    }

    #[test]
    fn summary_mentions_only_deviations_from_default() {
        assert_eq!(
            summary(&resolve(&json!({}), &json!({}), &json!({}))),
            "ctx 8192"
        );
        let s = summary(&resolve(
            &json!({}),
            &json!({ "cacheTypeK": "q4_0", "cacheTypeV": "q8_0", "ctx": 16384, "gpuLayers": 20 }),
            &json!({}),
        ));
        assert!(
            s.contains("K q4_0")
                && s.contains("V q8_0")
                && s.contains("FA")
                && s.contains("ctx 16384")
                && s.contains("ngl 20")
        );
    }
}
