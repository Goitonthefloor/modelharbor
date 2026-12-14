//! Per-model load/runtime settings (LM-Studio style).
//!
//! The core is a separate quantisation for the K and V cache: llama.cpp takes
//! `--cache-type-k` / `--cache-type-v`, and a quantised V cache needs flash
//! attention. Only *deviations* from the defaults are stored as overrides —
//! a missing value means "use the global setting, else the llama.cpp default".
//! Pure logic plus file persistence, no UI — ported 1:1 from
//! `electron/model-settings.js`.
//!
//! Inputs stay `serde_json::Value` on purpose: the JS module accepts whatever
//! the renderer forms hand it (numbers, numeric strings, `'false'`, `null`,
//! arrays) and normalises that into a typed override set. Keeping the raw
//! shape lets the port reproduce the same accept/reject matrix.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kv;

pub use crate::kv::{CACHE_TYPES, DEFAULT_CACHE};

/// Allowed ranges `[min, max]`. Values outside are clamped, never dropped.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub ctx: (f64, f64),
    pub gpu_layers: (f64, f64),
    pub batch_size: (f64, f64),
    pub ubatch_size: (f64, f64),
    pub threads: (f64, f64),
    pub rope_freq_base: (f64, f64),
    pub rope_freq_scale: (f64, f64),
    /// MoE expert offload: 0 = llama.cpp default, >0 = first N layers on the CPU.
    pub n_cpu_moe: (f64, f64),
}

pub const LIMITS: Limits = Limits {
    ctx: (512.0, 1_048_576.0),
    gpu_layers: (0.0, 999.0),
    batch_size: (32.0, 8192.0),
    ubatch_size: (16.0, 8192.0),
    threads: (1.0, 256.0),
    rope_freq_base: (0.0, 10_000_000.0),
    rope_freq_scale: (0.0, 128.0),
    n_cpu_moe: (0.0, 999.0),
};

/// Adapters are passed as one `--lora` flag per file, so the limit is a count.
pub const LORA_MAX: usize = 8;
/// Strength range for adapters, clamped like every other override.
pub const LORA_SCALE: (f64, f64) = (0.0, 8.0);

const BOOL_KEYS: [&str; 3] = ["flashAttn", "mlock", "noMmap"];
const CACHE_KEYS: [&str; 2] = ["cacheTypeK", "cacheTypeV"];

/// One LoRA adapter file plus its strength.
///
/// `scale` is serialised without a trailing `.0` for integral values, so the
/// stored JSON matches `JSON.stringify` (`1`, not `1.0`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoraAdapter {
    pub path: String,
    #[serde(serialize_with = "ser_scale")]
    pub scale: f64,
}

fn ser_scale<S: serde::Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 && value.abs() < 9.007e15 {
        serializer.serialize_i64(*value as i64)
    } else {
        serializer.serialize_f64(*value)
    }
}

/// Validates an adapter list from the renderer or the stored file.
///
/// A comma would split llama.cpp's adapter list, so such paths are dropped —
/// the flags are built as one `--lora <path>` per entry and must stay
/// unambiguous. A missing or non-finite strength means 1.0. Non-string paths
/// are dropped — the renderer only ever sends strings.
pub fn normalize_lora_adapters(value: &Value) -> Vec<LoraAdapter> {
    let mut out = Vec::new();
    let Value::Array(items) = value else {
        return out;
    };
    for entry in items {
        let Value::Object(map) = entry else { continue };
        let path = match entry.get("path") {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(other) if !other.is_null() => match other.as_str() {
                Some(s) => s.trim().to_string(),
                None => continue,
            },
            _ => String::new(),
        };
        if path.is_empty() || path.contains(',') {
            continue;
        }
        let scale = match map.get("scale").and_then(to_number) {
            Some(n) if n.is_finite() => n.clamp(LORA_SCALE.0, LORA_SCALE.1),
            _ => 1.0,
        };
        out.push(LoraAdapter { path, scale });
        if out.len() >= LORA_MAX {
            break;
        }
    }
    out
}

/// One model's overrides. Every field is optional: `None` = no override.
///
/// `flash_attn: None` means "auto" (llama.cpp decides), which is why it is not
/// a plain `bool`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Overrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ctx: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_layers: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ubatch_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rope_freq_base: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rope_freq_scale: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flash_attn: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mlock: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_mmap: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_type_k: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_type_v: Option<String>,
    /// Fixed backend for this model: `"auto"` or a backend id. Not validated
    /// here — the caller checks it against the installed backends.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// First N MoE expert layers on the CPU (`--n-cpu-moe`); `None`/0 = off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n_cpu_moe: Option<i64>,
    /// LoRA adapters for this model. `None` = no override, `Some(vec![])` = explicitly none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lora_adapters: Option<Vec<LoraAdapter>>,
}

impl Overrides {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Effective values after merging global, per-model and per-call overrides.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub ctx: i64,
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
    pub n_cpu_moe: Option<i64>,
    pub lora_adapters: Vec<LoraAdapter>,
    pub notes: Vec<String>,
    pub customized: bool,
}

/// Stable key per model: the model id without the extra-folder prefix, so
/// settings survive a reordering of the extra folders — they belong to the
/// model, not to the folder index.
pub fn model_key(model: &Value) -> String {
    let raw = match model {
        Value::String(s) => s.clone(),
        Value::Object(map) => {
            let id = map.get("id").and_then(Value::as_str).unwrap_or("");
            if !id.is_empty() {
                id.to_string()
            } else {
                let repo = map.get("repo").and_then(Value::as_str).unwrap_or("");
                let file = map.get("file").and_then(Value::as_str).unwrap_or("");
                format!("{repo}/{file}")
            }
        }
        _ => String::new(),
    };
    strip_ext_prefix(&raw)
}

/// Removes a leading `ext<digits>:` marker (the extra-folder index).
fn strip_ext_prefix(raw: &str) -> String {
    let rest = match raw.strip_prefix("ext") {
        Some(rest) => rest,
        None => return raw.to_string(),
    };
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && rest[digits..].starts_with(':') {
        rest[digits + 1..].to_string()
    } else {
        raw.to_string()
    }
}

/// Number parsing with JS `Number()` semantics for the shapes we accept.
fn to_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                Some(0.0)
            } else {
                t.parse::<f64>().ok()
            }
        }
        _ => None,
    }
}

fn clamp(value: &Value, (min, max): (f64, f64), round: bool) -> Option<f64> {
    let n = to_number(value)?;
    if !n.is_finite() {
        return None;
    }
    let c = n.max(min).min(max);
    Some(if round { c.round() } else { c })
}

fn clamp_int(value: &Value, range: (f64, f64), round: bool) -> Option<i64> {
    clamp(value, range, round).map(|c| c as i64)
}

/// Bool parser for override values. Renderer forms and the stored JSON file
/// hand over booleans as `'false'` / `'0'` too — a `!!value` would turn those
/// into `true` and give llama.cpp the wrong flags (`--mlock`, `--no-mmap`).
/// Unknown values yield `None` (= no override).
pub fn parse_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => match n.as_f64() {
            Some(1.0) => Some(true),
            Some(0.0) => Some(false),
            _ => None,
        },
        Value::String(s) => match s.trim().to_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// True when the override slot holds nothing at all (missing, `null` or `''`).
fn is_unset(value: Option<&Value>) -> bool {
    match value {
        None => true,
        Some(Value::Null) => true,
        Some(Value::String(s)) if s.is_empty() => true,
        _ => false,
    }
}

/// Validates one override set: unknown keys are dropped, numbers clamped,
/// cache types checked against the whitelist, empty values removed.
/// `ubatchSize` may not exceed `batchSize`.
pub fn normalize(patch: &Value) -> Overrides {
    let mut out = Overrides::default();
    let map = match patch {
        Value::Object(map) => map,
        _ => return out,
    };
    let get = |key: &str| map.get(key);

    let set_num = |slot: &mut Option<i64>, key: &str, range: (f64, f64), round: bool| {
        if let Some(v) = get(key) {
            if is_unset(Some(v)) {
                return;
            }
            *slot = clamp_int(v, range, round);
        }
    };
    set_num(&mut out.ctx, "ctx", LIMITS.ctx, true);
    set_num(&mut out.gpu_layers, "gpuLayers", LIMITS.gpu_layers, true);
    set_num(&mut out.batch_size, "batchSize", LIMITS.batch_size, true);
    set_num(&mut out.ubatch_size, "ubatchSize", LIMITS.ubatch_size, true);
    set_num(&mut out.threads, "threads", LIMITS.threads, true);

    // RoPE scaling is often 0.5 / 0.25 — these keep their decimals.
    if let Some(v) = get("ropeFreqBase").filter(|v| !is_unset(Some(v))) {
        out.rope_freq_base = clamp(v, LIMITS.rope_freq_base, false);
    }
    if let Some(v) = get("ropeFreqScale").filter(|v| !is_unset(Some(v))) {
        out.rope_freq_scale = clamp(v, LIMITS.rope_freq_scale, false);
    }

    for key in BOOL_KEYS {
        let Some(v) = get(key) else { continue };
        if is_unset(Some(v)) {
            continue;
        }
        let flag = parse_bool(v);
        match key {
            "flashAttn" => out.flash_attn = flag,
            "mlock" => out.mlock = flag,
            _ => out.no_mmap = flag,
        }
    }

    for key in CACHE_KEYS {
        let Some(v) = get(key) else { continue };
        if is_unset(Some(v)) {
            continue;
        }
        let text = match v {
            Value::String(s) => s.clone(),
            other => match other.as_str() {
                Some(s) => s.to_string(),
                None => continue, // numbers/objects are not cache types
            },
        };
        if CACHE_TYPES.contains(&text.as_str()) {
            if key == "cacheTypeK" {
                out.cache_type_k = Some(text);
            } else {
                out.cache_type_v = Some(text);
            }
        }
    }

    if let Some(v) = get("backend") {
        if !is_unset(Some(v)) {
            if let Some(s) = v.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    out.backend = Some(trimmed.to_string());
                }
            }
        }
    }

    // MoE expert offload; 0 is a valid value (llama.cpp default) but never an
    // empty override — it is stored and resolved like any other number.
    set_num(&mut out.n_cpu_moe, "nCpuMoe", LIMITS.n_cpu_moe, true);

    // Adapters replace the whole list (no merge): an empty array means "none".
    if let Some(v) = get("loraAdapters") {
        if !is_unset(Some(v)) {
            out.lora_adapters = Some(normalize_lora_adapters(v));
        }
    }

    if let (Some(batch), Some(ubatch)) = (out.batch_size, out.ubatch_size) {
        if ubatch > batch {
            out.ubatch_size = Some(batch);
        }
    }
    out
}

/// Effective values: global (settings) < per-model < explicit call.
///
/// All three layers go through [`normalize`], so global values are validated
/// too and the precedence rule holds for EVERY key. `flash_attn: None` means
/// "auto". A quantised V cache forces flash attention, otherwise llama-server
/// refuses to start.
pub fn resolve(global: &Value, model: &Value, call: &Value) -> Resolved {
    let g = normalize(global);
    let m = normalize(model);
    let c = normalize(call);

    macro_rules! pick {
        ($field:ident, $fallback:expr) => {
            c.$field
                .clone()
                .or_else(|| m.$field.clone())
                .or_else(|| g.$field.clone())
                .unwrap_or($fallback)
        };
    }

    // For fields that stay optional all the way to `Resolved`.
    macro_rules! pick_opt {
        ($field:ident) => {
            c.$field
                .clone()
                .or_else(|| m.$field.clone())
                .or_else(|| g.$field.clone())
        };
    }

    let cache_type_k = pick!(cache_type_k, DEFAULT_CACHE.to_string());
    let cache_type_v = pick!(cache_type_v, DEFAULT_CACHE.to_string());
    let mut flash_attn = pick_opt!(flash_attn);
    let mut notes: Vec<String> = Vec::new();
    if kv::is_quantized(Some(&cache_type_v)) && flash_attn != Some(true) {
        flash_attn = Some(true);
        notes.push("vCacheNeedsFlashAttn".to_string());
    }

    let batch_size = pick_opt!(batch_size);
    let mut ubatch_size = pick_opt!(ubatch_size);
    if let (Some(batch), Some(ubatch)) = (batch_size, ubatch_size) {
        if ubatch > batch {
            ubatch_size = Some(batch);
        }
    }

    Resolved {
        ctx: pick!(ctx, 8192),
        gpu_layers: pick!(gpu_layers, 999),
        threads: pick_opt!(threads),
        flash_attn,
        cache_type_k,
        cache_type_v,
        batch_size,
        ubatch_size,
        mlock: pick!(mlock, false),
        no_mmap: pick!(no_mmap, false),
        rope_freq_base: pick_opt!(rope_freq_base),
        rope_freq_scale: pick_opt!(rope_freq_scale),
        backend: pick_opt!(backend),
        n_cpu_moe: pick_opt!(n_cpu_moe),
        lora_adapters: pick!(lora_adapters, Vec::new()),
        notes,
        customized: !m.is_empty(),
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LlamaArgsOptions {
    /// PrismML fork: `--mlock`/`--no-mmap` are gone, replaced by `--load-mode`.
    pub prism: bool,
}

/// llama.cpp flags for the effective values (only the options actually set).
pub fn llama_args(r: &Resolved, opts: LlamaArgsOptions) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut push = |s: &str| args.push(s.to_string());

    match r.flash_attn {
        Some(true) => {
            push("--flash-attn");
            push("on");
        }
        Some(false) => {
            push("--flash-attn");
            push("off");
        }
        None => {
            push("--flash-attn");
            push("auto");
        }
    }
    push("--cache-type-k");
    push(if r.cache_type_k.is_empty() {
        DEFAULT_CACHE
    } else {
        &r.cache_type_k
    });
    push("--cache-type-v");
    push(if r.cache_type_v.is_empty() {
        DEFAULT_CACHE
    } else {
        &r.cache_type_v
    });
    if let Some(batch) = r.batch_size {
        push("--batch-size");
        push(&batch.to_string());
    }
    if let Some(ubatch) = r.ubatch_size {
        push("--ubatch-size");
        push(&ubatch.to_string());
    }
    if opts.prism {
        // --load-mode: auto | none | mmap | mlock | mmap+mlock | dio
        if r.no_mmap {
            push("--load-mode");
            push("none");
        } else if r.mlock {
            push("--load-mode");
            push("mlock");
        }
    } else {
        if r.mlock {
            push("--mlock");
        }
        if r.no_mmap {
            push("--no-mmap");
        }
    }
    if let Some(base) = r.rope_freq_base {
        push("--rope-freq-base");
        push(&base.to_string());
    }
    if let Some(scale) = r.rope_freq_scale {
        push("--rope-freq-scale");
        push(&scale.to_string());
    }
    // One `--lora <path>` per adapter. Deliberately NOT `--lora-scaled`: its
    // parser splits `FNAME:SCALE` at the colon and demands exactly two parts,
    // so a Windows path (`C:\...`) breaks the server start. The strength is
    // applied afterwards via `POST /lora-adapters` ([`lora_scale_payload`]).
    for adapter in &r.lora_adapters {
        push("--lora");
        push(&adapter.path);
    }
    // MoE expert offload: first N expert layers stay in RAM instead of VRAM.
    if let Some(n) = r.n_cpu_moe {
        if n > 0 {
            push("--n-cpu-moe");
            push(&n.to_string());
        }
    }
    args
}

/// Payload for `POST /lora-adapters`: `[{ id, scale }]`.
///
/// llama-server resets every adapter that is missing from the body, so the
/// list must always be complete and in argv order. `None` without adapters.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoraScale {
    pub id: usize,
    #[serde(serialize_with = "ser_scale")]
    pub scale: f64,
}

pub fn lora_scale_payload(r: &Resolved) -> Option<Vec<LoraScale>> {
    if r.lora_adapters.is_empty() {
        return None;
    }
    Some(
        r.lora_adapters
            .iter()
            .enumerate()
            .map(|(id, adapter)| LoraScale {
                id,
                scale: adapter.scale,
            })
            .collect(),
    )
}

/// Short label for the UI badge, e.g. `K q4_0 · V q8_0 · FA`.
pub fn summary(r: &Resolved) -> String {
    let mut bits: Vec<String> = Vec::new();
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
    if r.ctx != 0 {
        bits.push(format!("ctx {}", r.ctx));
    }
    if r.gpu_layers != 999 {
        bits.push(format!("ngl {}", r.gpu_layers));
    }
    if !r.lora_adapters.is_empty() {
        bits.push(format!("LoRA {}", r.lora_adapters.len()));
    }
    if let Some(n) = r.n_cpu_moe {
        if n > 0 {
            bits.push(format!("MoE {n}"));
        }
    }
    bits.join(" · ")
}

/* --------------------------- Persistence --------------------------- */

/// Reads the override store. A broken or unexpected file is treated as empty,
/// and every entry is re-validated — hand-edited junk never reaches llama.cpp.
pub fn read_store(path: impl AsRef<Path>) -> BTreeMap<String, Overrides> {
    let mut out = BTreeMap::new();
    let Ok(raw) = fs::read_to_string(path) else {
        return out;
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
        return out;
    };
    for (key, value) in map {
        let clean = normalize(&value);
        if !clean.is_empty() {
            out.insert(key, clean);
        }
    }
    out
}

pub fn write_store(
    path: impl AsRef<Path>,
    data: &BTreeMap<String, Overrides>,
) -> std::io::Result<()> {
    let path = path.as_ref();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string_pretty(data).map_err(std::io::Error::other)?;
    fs::write(path, json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn tsv(args: &[String], flag: &str) -> Option<String> {
        let pos = args.iter().position(|a| a == flag)?;
        args.get(pos + 1).cloned()
    }

    fn tmp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mh-ms-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /* --------------------------- validation --------------------------- */

    #[test]
    fn normalize_clamps_numbers_and_drops_unknown() {
        let out = normalize(&json!({
            "ctx": 99999999, "gpuLayers": -5, "threads": 0,
            "bogus": "x", "sampling": { "temp": 1 }
        }));
        assert_eq!(out.ctx, Some(LIMITS.ctx.1 as i64));
        assert_eq!(out.gpu_layers, Some(0));
        assert_eq!(out.threads, Some(1));
    }

    #[test]
    fn normalize_empty_values_create_no_overrides() {
        assert_eq!(
            normalize(&json!({ "ctx": "", "gpuLayers": null })),
            Overrides::default()
        );
        assert_eq!(normalize(&Value::Null), Overrides::default());
        assert_eq!(normalize(&json!("quatsch")), Overrides::default());
    }

    #[test]
    fn normalize_cache_types_only_from_whitelist() {
        assert_eq!(
            normalize(&json!({ "cacheTypeK": "q4_0" })).cache_type_k,
            Some("q4_0".into())
        );
        assert_eq!(
            normalize(&json!({ "cacheTypeV": "iq4_nl" })).cache_type_v,
            Some("iq4_nl".into())
        );
        assert_eq!(
            normalize(&json!({ "cacheTypeK": "q2_k" })).cache_type_k,
            None
        );
        assert_eq!(
            normalize(&json!({ "cacheTypeV": "../../etc" })).cache_type_v,
            None
        );
        for c in CACHE_TYPES {
            assert_eq!(
                normalize(&json!({ "cacheTypeK": c })).cache_type_k,
                Some(c.to_string())
            );
        }
    }

    #[test]
    fn normalize_ubatch_never_exceeds_batch() {
        assert_eq!(
            normalize(&json!({ "batchSize": 512, "ubatchSize": 2048 })).ubatch_size,
            Some(512)
        );
        assert_eq!(
            normalize(&json!({ "batchSize": 512, "ubatchSize": 128 })).ubatch_size,
            Some(128)
        );
    }

    #[test]
    fn normalize_rope_keeps_decimals() {
        assert_eq!(
            normalize(&json!({ "ropeFreqScale": 0.5 })).rope_freq_scale,
            Some(0.5)
        );
        assert_eq!(
            normalize(&json!({ "ropeFreqScale": 0.25 })).rope_freq_scale,
            Some(0.25)
        );
        assert_eq!(
            normalize(&json!({ "ropeFreqBase": 1000000 })).rope_freq_base,
            Some(1000000.0)
        );
    }

    /* --------------------------- precedence --------------------------- */

    #[test]
    fn resolve_prefers_call_over_model_over_global() {
        let r = resolve(
            &json!({ "ctx": 8192, "gpuLayers": 999 }),
            &json!({ "ctx": 16384, "cacheTypeK": "q8_0" }),
            &json!({ "ctx": 32768 }),
        );
        assert_eq!(r.ctx, 32768);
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
        assert_eq!(r.ctx, 4096);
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
    fn resolve_keeps_explicit_flash_attn_when_v_is_unquantized() {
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

    /* --------------------------- llama.cpp flags --------------------------- */

    #[test]
    fn llama_args_splits_kv_and_flash_attn() {
        let args = llama_args(
            &resolve(
                &json!({}),
                &json!({ "cacheTypeK": "q4_0", "cacheTypeV": "q8_0" }),
                &json!({}),
            ),
            LlamaArgsOptions::default(),
        );
        assert_eq!(tsv(&args, "--cache-type-k").as_deref(), Some("q4_0"));
        assert_eq!(tsv(&args, "--cache-type-v").as_deref(), Some("q8_0"));
        // quantised V -> FA on
        assert_eq!(tsv(&args, "--flash-attn").as_deref(), Some("on"));

        let auto = llama_args(
            &resolve(&json!({}), &json!({}), &json!({})),
            LlamaArgsOptions::default(),
        );
        assert_eq!(tsv(&auto, "--flash-attn").as_deref(), Some("auto"));

        let off = llama_args(
            &resolve(
                &json!({}),
                &json!({ "flashAttn": false, "cacheTypeK": "q8_0" }),
                &json!({}),
            ),
            LlamaArgsOptions::default(),
        );
        assert_eq!(tsv(&off, "--flash-attn").as_deref(), Some("off"));
    }

    #[test]
    fn llama_args_emit_optional_flags_only_when_set() {
        let plain = llama_args(
            &resolve(&json!({}), &json!({}), &json!({})),
            LlamaArgsOptions::default(),
        );
        for flag in [
            "--batch-size",
            "--ubatch-size",
            "--mlock",
            "--no-mmap",
            "--rope-freq-base",
            "--rope-freq-scale",
        ] {
            assert!(
                !plain.iter().any(|a| a == flag),
                "{flag} must not appear without an override"
            );
        }
        let args = llama_args(
            &resolve(
                &json!({}),
                &json!({
                    "batchSize": 1024, "ubatchSize": 256, "mlock": true, "noMmap": true,
                    "ropeFreqBase": 500000, "ropeFreqScale": 0.5
                }),
                &json!({}),
            ),
            LlamaArgsOptions::default(),
        );
        assert_eq!(tsv(&args, "--batch-size").as_deref(), Some("1024"));
        assert_eq!(tsv(&args, "--ubatch-size").as_deref(), Some("256"));
        assert!(args.iter().any(|a| a == "--mlock"));
        assert!(args.iter().any(|a| a == "--no-mmap"));
        assert_eq!(tsv(&args, "--rope-freq-base").as_deref(), Some("500000"));
        assert_eq!(tsv(&args, "--rope-freq-scale").as_deref(), Some("0.5"));
    }

    #[test]
    fn llama_args_prism_uses_load_mode() {
        let r = resolve(
            &json!({}),
            &json!({ "mlock": true, "noMmap": false }),
            &json!({}),
        );
        let prism = llama_args(&r, LlamaArgsOptions { prism: true });
        assert!(!prism.iter().any(|a| a == "--mlock"));
        assert_eq!(tsv(&prism, "--load-mode").as_deref(), Some("mlock"));

        let nm = resolve(
            &json!({}),
            &json!({ "mlock": false, "noMmap": true }),
            &json!({}),
        );
        let prism_no = llama_args(&nm, LlamaArgsOptions { prism: true });
        assert_eq!(tsv(&prism_no, "--load-mode").as_deref(), Some("none"));

        // regular llama.cpp keeps --mlock/--no-mmap and knows no --load-mode
        let reg = llama_args(
            &resolve(
                &json!({}),
                &json!({ "mlock": true, "noMmap": true }),
                &json!({}),
            ),
            LlamaArgsOptions::default(),
        );
        assert!(reg.iter().any(|a| a == "--mlock"));
        assert!(reg.iter().any(|a| a == "--no-mmap"));
        assert!(!reg.iter().any(|a| a == "--load-mode"));
    }

    #[test]
    fn backend_override_is_stored_and_resolved() {
        let clean = normalize(&json!({ "ctx": 16384, "backend": "win-prism-vulkan" }));
        assert_eq!(clean.backend.as_deref(), Some("win-prism-vulkan"));
        assert_eq!(clean.ctx, Some(16384));

        // 'auto' is kept — only '', null, undefined mean "no override"
        assert_eq!(
            normalize(&json!({ "backend": "auto" })).backend.as_deref(),
            Some("auto")
        );

        // model beats global
        let r = resolve(
            &json!({}),
            &json!({ "backend": "win-prism-vulkan" }),
            &json!({}),
        );
        assert_eq!(r.backend.as_deref(), Some("win-prism-vulkan"));

        assert_eq!(resolve(&json!({}), &json!({}), &json!({})).backend, None);
    }

    /* --------------------------- keys & persistence --------------------------- */

    #[test]
    fn model_key_strips_extra_folder_prefix() {
        let expected = "lmstudio-community/Qwen3/Qwen3-Q4_K_M.gguf";
        assert_eq!(
            model_key(&json!("ext0:lmstudio-community/Qwen3/Qwen3-Q4_K_M.gguf")),
            expected
        );
        assert_eq!(
            model_key(&json!("ext7:lmstudio-community/Qwen3/Qwen3-Q4_K_M.gguf")),
            model_key(&json!("ext0:lmstudio-community/Qwen3/Qwen3-Q4_K_M.gguf"))
        );
        assert_eq!(
            model_key(&json!("owner__model-GGUF/model-Q4_K_M.gguf")),
            "owner__model-GGUF/model-Q4_K_M.gguf"
        );
        assert_eq!(model_key(&json!({ "id": "ext2:a/b.gguf" })), "a/b.gguf");
        assert_eq!(
            model_key(&json!({ "repo": "a/b", "file": "m.gguf" })),
            "a/b/m.gguf"
        );
        assert_eq!(model_key(&Value::Null), "");
    }

    #[test]
    fn persistence_roundtrip_and_empty_store() {
        let dir = tmp_dir("roundtrip");
        let file = dir.join("model-settings.json");
        let mut data = BTreeMap::new();
        data.insert(
            "a/b.gguf".to_string(),
            normalize(&json!({ "ctx": 16384, "cacheTypeK": "q8_0" })),
        );
        write_store(&file, &data).unwrap();
        let loaded = read_store(&file);
        assert_eq!(loaded, data);

        write_store(&file, &BTreeMap::new()).unwrap();
        assert!(read_store(&file).is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn persistence_survives_broken_file_and_bad_values() {
        let dir = tmp_dir("broken");
        let file = dir.join("model-settings.json");

        fs::write(&file, "{kaputt").unwrap();
        assert!(read_store(&file).is_empty());

        let raw = serde_json::json!({
            "a/b": { "ctx": "x", "cacheTypeK": "q2_k", "gpuLayers": 5000 },
            "c/d": [1, 2]
        });
        fs::write(&file, serde_json::to_string(&raw).unwrap()).unwrap();
        let loaded = read_store(&file);
        assert_eq!(loaded.get("a/b").and_then(|o| o.gpu_layers), Some(999));
        assert_eq!(loaded.get("a/b").and_then(|o| o.ctx), None);
        assert!(!loaded.contains_key("c/d"));

        assert!(read_store(dir.join("gibts-nicht.json")).is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn summary_names_only_deviations_from_default() {
        assert_eq!(
            summary(&resolve(&json!({}), &json!({}), &json!({}))),
            "ctx 8192"
        );
        let s = summary(&resolve(
            &json!({}),
            &json!({ "cacheTypeK": "q4_0", "cacheTypeV": "q8_0", "ctx": 16384, "gpuLayers": 20 }),
            &json!({}),
        ));
        for needle in ["K q4_0", "V q8_0", "FA", "ctx 16384", "ngl 20"] {
            assert!(
                s.contains(needle),
                "summary {s:?} muss {needle:?} enthalten"
            );
        }
    }

    /* --------------------------- F3: string booleans --------------------------- */

    #[test]
    fn f3_parse_bool_accepts_bool_number_and_string_forms() {
        for v in [
            json!(true),
            json!(1),
            json!("1"),
            json!("true"),
            json!("TRUE"),
            json!(" true "),
        ] {
            assert_eq!(parse_bool(&v), Some(true), "parse_bool({v})");
        }
        for v in [
            json!(false),
            json!(0),
            json!("0"),
            json!("false"),
            json!("FALSE"),
            json!(" false "),
        ] {
            assert_eq!(parse_bool(&v), Some(false), "parse_bool({v})");
        }
        // unknown values are rejected: no override instead of a wrong flag
        for v in [
            json!(""),
            json!("bogus"),
            json!("yes"),
            json!("2"),
            json!(-1),
            Value::Null,
            json!({}),
            json!([]),
        ] {
            assert_eq!(parse_bool(&v), None, "parse_bool({v})");
        }
    }

    #[test]
    fn f3_normalize_does_not_flip_string_bools_to_true() {
        let falsch = normalize(&json!({ "mlock": "false", "noMmap": "0", "flashAttn": "false" }));
        assert_eq!(falsch.mlock, Some(false));
        assert_eq!(falsch.no_mmap, Some(false));
        assert_eq!(falsch.flash_attn, Some(false));

        let wahr = normalize(&json!({ "mlock": true, "noMmap": "1", "flashAttn": "true" }));
        assert_eq!(wahr.mlock, Some(true));
        assert_eq!(wahr.no_mmap, Some(true));
        assert_eq!(wahr.flash_attn, Some(true));

        assert_eq!(
            normalize(&json!({ "mlock": "vielleicht", "noMmap": "yes" })),
            Overrides::default()
        );
    }

    #[test]
    fn f3_llama_args_skip_flags_for_disabled_string_bools() {
        let args = llama_args(
            &resolve(
                &json!({}),
                &json!({ "mlock": "false", "noMmap": "0" }),
                &json!({}),
            ),
            LlamaArgsOptions::default(),
        );
        assert!(!args.iter().any(|a| a == "--mlock"));
        assert!(!args.iter().any(|a| a == "--no-mmap"));

        let an = llama_args(
            &resolve(
                &json!({}),
                &json!({ "mlock": "true", "noMmap": "1" }),
                &json!({}),
            ),
            LlamaArgsOptions::default(),
        );
        assert!(an.iter().any(|a| a == "--mlock"));
        assert!(an.iter().any(|a| a == "--no-mmap"));
    }

    #[test]
    fn f3_precedence_covers_mlock_nommap_and_batch() {
        let global =
            json!({ "mlock": true, "noMmap": true, "batchSize": 1024, "threads": 8, "ctx": 4096 });
        let only_global = resolve(&global, &json!({}), &json!({}));
        assert!(only_global.mlock);
        assert!(only_global.no_mmap);
        assert_eq!(only_global.batch_size, Some(1024));
        assert_eq!(only_global.threads, Some(8));
        assert_eq!(only_global.ctx, 4096);

        let model = resolve(
            &global,
            &json!({ "mlock": false, "noMmap": "false", "batchSize": 512, "threads": 4 }),
            &json!({}),
        );
        assert!(!model.mlock);
        assert!(!model.no_mmap);
        assert_eq!(model.batch_size, Some(512));
        assert_eq!(model.threads, Some(4));

        let call = resolve(
            &global,
            &json!({ "mlock": false, "batchSize": 512 }),
            &json!({ "mlock": true, "noMmap": false, "batchSize": 256 }),
        );
        assert!(call.mlock);
        assert!(!call.no_mmap);
        assert_eq!(call.batch_size, Some(256));

        let empty = resolve(&json!({}), &json!({}), &json!({}));
        assert!(!empty.mlock);
        assert!(!empty.no_mmap);
        assert_eq!(empty.batch_size, None);
    }

    #[test]
    fn f3_global_values_are_validated_too() {
        let r = resolve(
            &json!({ "ctx": 10, "gpuLayers": 5000, "batchSize": 1, "mlock": "bogus", "threads": 0 }),
            &json!({}),
            &json!({}),
        );
        assert_eq!(r.ctx, LIMITS.ctx.0 as i64, "ctx clamped to the minimum");
        assert_eq!(r.gpu_layers, 999);
        assert_eq!(r.batch_size, Some(LIMITS.batch_size.0 as i64));
        assert_eq!(
            r.threads,
            Some(1),
            "threads=0 clamps to the minimum, not dropped"
        );
        assert!(!r.mlock, "unknown bool falls back to the default");
    }

    /* --------------------------- F3: edge cases --------------------------- */

    #[test]
    fn f3_non_finite_numbers_create_no_override() {
        // JSON has no NaN/Infinity: the renderer sends them as null, which
        // normalize already treats as "no value".
        assert_eq!(
            normalize(&json!({ "ctx": null, "gpuLayers": null, "batchSize": "keine Zahl" })),
            Overrides::default()
        );
        let r = resolve(
            &json!({ "ctx": null }),
            &json!({ "cacheTypeK": "bogus", "cacheTypeV": "q8_0" }),
            &json!({}),
        );
        assert_eq!(r.ctx, 8192, "a null global value is ignored");
        assert_eq!(r.cache_type_k, "f16", "unknown cache type is dropped");
        assert_eq!(r.cache_type_v, "q8_0");
        assert!(r.notes.contains(&"vCacheNeedsFlashAttn".to_string()));
    }

    #[test]
    fn f3_rope_frequencies_keep_their_decimals() {
        let out = normalize(&json!({ "ropeFreqBase": 1000000.5, "ropeFreqScale": 0.25 }));
        assert_eq!(out.rope_freq_base, Some(1000000.5), "no rounding loss");
        assert_eq!(out.rope_freq_scale, Some(0.25));
        assert_eq!(
            resolve(
                &json!({}),
                &json!({ "ropeFreqBase": 1000000.5 }),
                &json!({})
            )
            .rope_freq_base,
            Some(1000000.5)
        );
    }

    /* --------------------------- LoRA / MoE --------------------------- */

    #[test]
    fn normalize_lora_drops_commas_clamps_scale_and_caps_the_list() {
        let out = normalize_lora_adapters(&json!([
            { "path": "  /loras/a.gguf  ", "scale": 0.75 },
            { "path": "/loras/komma,im,pfad.gguf" },
            { "path": "" },
            { "nonsense": true },
            { "path": "/loras/b.gguf", "scale": 99 },
            { "path": "/loras/c.gguf", "scale": -4 }
        ]));
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].path, "/loras/a.gguf");
        assert_eq!(out[0].scale, 0.75);
        assert_eq!(out[1].path, "/loras/b.gguf");
        assert_eq!(out[1].scale, LORA_SCALE.1);
        assert_eq!(out[2].scale, LORA_SCALE.0);

        let many: Vec<Value> = (0..LORA_MAX + 5)
            .map(|i| json!({ "path": format!("/loras/l{i}.gguf") }))
            .collect();
        let capped = normalize_lora_adapters(&Value::Array(many));
        assert_eq!(capped.len(), LORA_MAX);
        assert_eq!(capped[0].scale, 1.0, "missing strength means 1.0");

        assert!(normalize_lora_adapters(&Value::Null).is_empty());
        assert!(normalize_lora_adapters(&json!("a.gguf")).is_empty());
    }

    #[test]
    fn llama_args_uses_one_lora_flag_per_adapter_and_never_lora_scaled() {
        let r = resolve(
            &json!({}),
            &json!({ "loraAdapters": [
                { "path": "C:\\models\\lora-a.gguf", "scale": 0.5 },
                { "path": "/loras/b.gguf" }
            ] }),
            &json!({}),
        );
        let args = llama_args(&r, LlamaArgsOptions::default());
        assert!(
            !args.iter().any(|a| a == "--lora-scaled"),
            "--lora-scaled splits Windows paths at the colon"
        );
        assert_eq!(args.iter().filter(|a| *a == "--lora").count(), 2);
        let first = args.iter().position(|a| a == "--lora").expect("--lora");
        assert_eq!(args[first + 1], "C:\\models\\lora-a.gguf");
        assert_eq!(args[first + 3], "/loras/b.gguf");

        let plain = llama_args(
            &resolve(&json!({}), &json!({}), &json!({})),
            LlamaArgsOptions::default(),
        );
        assert!(!plain.iter().any(|a| a == "--lora"));
    }

    #[test]
    fn llama_args_n_cpu_moe_only_when_it_actually_offloads() {
        let off = llama_args(
            &resolve(&json!({}), &json!({ "nCpuMoe": 0 }), &json!({})),
            LlamaArgsOptions::default(),
        );
        assert!(!off.iter().any(|a| a == "--n-cpu-moe"), "0 means off");

        let args = llama_args(
            &resolve(&json!({}), &json!({ "nCpuMoe": 12 }), &json!({})),
            LlamaArgsOptions::default(),
        );
        assert_eq!(tsv(&args, "--n-cpu-moe").as_deref(), Some("12"));
        assert_eq!(normalize(&json!({ "nCpuMoe": 5000 })).n_cpu_moe, Some(999));
    }

    #[test]
    fn lora_scale_payload_covers_the_whole_list_in_argv_order() {
        let r = resolve(
            &json!({}),
            &json!({ "loraAdapters": [
                { "path": "/a.gguf", "scale": 0.5 },
                { "path": "/b.gguf", "scale": 2 }
            ] }),
            &json!({}),
        );
        let payload = lora_scale_payload(&r).expect("payload");
        assert_eq!(payload.len(), 2);
        assert_eq!(payload[0].id, 0);
        assert_eq!(payload[0].scale, 0.5);
        assert_eq!(payload[1].id, 1);
        assert_eq!(payload[1].scale, 2.0);
        let json = serde_json::to_value(&payload).expect("json");
        assert_eq!(
            json,
            json!([{ "id": 0, "scale": 0.5 }, { "id": 1, "scale": 2 }])
        );

        assert!(lora_scale_payload(&resolve(&json!({}), &json!({}), &json!({}))).is_none());
    }

    #[test]
    fn llama_args_from_call_layer_wins_over_model_layer() {
        let r = resolve(
            &json!({}),
            &json!({ "loraAdapters": [{ "path": "/model.gguf" }], "nCpuMoe": 4 }),
            &json!({ "loraAdapters": [{ "path": "/call.gguf" }], "nCpuMoe": 9 }),
        );
        let args = llama_args(&r, LlamaArgsOptions::default());
        assert!(args.iter().any(|a| a == "/call.gguf"));
        assert!(!args.iter().any(|a| a == "/model.gguf"));
        assert_eq!(tsv(&args, "--n-cpu-moe").as_deref(), Some("9"));
    }

    #[test]
    fn stored_lora_scale_serialises_like_json_stringify() {
        let clean = normalize(&json!({ "loraAdapters": [{ "path": "/a.gguf", "scale": 1 }] }));
        let json = serde_json::to_string(&clean).expect("json");
        assert!(json.contains("\"scale\":1}"), "{json}");
        assert!(json.contains("\"loraAdapters\""));
        // Roundtrip keeps the adapters
        let back: Overrides = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, clean);
    }

    #[test]
    fn summary_mentions_lora_count_and_moe_offload() {
        let r = resolve(
            &json!({}),
            &json!({ "loraAdapters": [{ "path": "/a.gguf" }], "nCpuMoe": 6 }),
            &json!({}),
        );
        let s = summary(&r);
        assert!(s.contains("LoRA 1"), "{s}");
        assert!(s.contains("MoE 6"), "{s}");
    }
}
