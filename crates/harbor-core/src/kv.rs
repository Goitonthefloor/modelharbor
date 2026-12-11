//! KV-Cache facts: pure functions, used by backend (memory estimation, flags)
//! and UI (live display). One source of truth — ported 1:1 from `ui/kvcache.js`.

/// Cache types supported by llama.cpp (order = selection in the UI).
pub const CACHE_TYPES: [&str; 9] = [
    "f16", "bf16", "f32", "q8_0", "q5_1", "q5_0", "q4_1", "q4_0", "iq4_nl",
];

pub const DEFAULT_CACHE: &str = "f16";

/// Bytes per cache value including block overhead (GGML block sizes).
/// Unknown types fall back to f16 (2 bytes), matching the JS `||` fallback.
pub fn cache_bytes(cache_type: &str) -> f64 {
    match cache_type {
        "f32" => 4.0,
        "f16" | "bf16" => 2.0,
        "q8_0" => 34.0 / 32.0,
        "q5_1" => 24.0 / 32.0,
        "q5_0" => 22.0 / 32.0,
        "q4_1" => 20.0 / 32.0,
        "q4_0" | "iq4_nl" => 18.0 / 32.0,
        _ => 2.0, // any unknown -> f16 fallback
    }
}

/// True when the cache type is a quantized variant (not f16/bf16/f32).
pub fn is_quantized(cache_type: Option<&str>) -> bool {
    match cache_type {
        Some(t) => !t.is_empty() && !matches!(t, "f16" | "bf16" | "f32"),
        None => false,
    }
}

/// Memory factor relative to f16/f16; K and V weighted separately.
pub fn kv_factor(cache_type_k: Option<&str>, cache_type_v: Option<&str>) -> f64 {
    let k = cache_bytes(cache_type_k.unwrap_or(DEFAULT_CACHE));
    let v = cache_bytes(cache_type_v.unwrap_or(DEFAULT_CACHE));
    (k + v) / (2.0 * cache_bytes(DEFAULT_CACHE))
}

/// KV cache requirement in GB. `base_gb` is the f16 estimate of the backend
/// for `base_ctx` tokens; the requirement grows linearly with context length.
/// Mirrors JS `Number(x) || fallback` semantics: NaN/0 -> fallback.
pub fn kv_estimate_gb(
    base_gb: f64,
    base_ctx: f64,
    ctx: f64,
    cache_type_k: Option<&str>,
    cache_type_v: Option<&str>,
) -> f64 {
    let base = if base_gb.is_nan() { 0.0 } else { base_gb };
    let ref_ctx = if base_ctx.is_nan() || base_ctx == 0.0 { 8192.0 } else { base_ctx };
    let want_ctx = if ctx.is_nan() || ctx == 0.0 { 8192.0 } else { ctx };
    base * (want_ctx / ref_ctx) * kv_factor(cache_type_k, cache_type_v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kv_factor_f16_f16_is_one() {
        assert_eq!(kv_factor(Some("f16"), Some("f16")), 1.0);
        assert_eq!(kv_factor(None, None), 1.0);
    }

    #[test]
    fn kv_factor_q4_0_q4_0() {
        assert!((kv_factor(Some("q4_0"), Some("q4_0")) - 0.28125).abs() < 1e-9);
    }

    #[test]
    fn kv_factor_f32_f32_is_two() {
        assert_eq!(kv_factor(Some("f32"), Some("f32")), 2.0);
    }

    #[test]
    fn kv_factor_mixed_k_v_weighted_separately() {
        let mixed = kv_factor(Some("q8_0"), Some("f16"));
        assert!((mixed - (34.0 / 32.0 + 2.0) / 4.0).abs() < 1e-9);
        assert!(mixed > kv_factor(Some("q4_0"), Some("q4_0")));
        assert!(mixed < 1.0);
        // Sum from K and V is symmetric
        assert_eq!(mixed, kv_factor(Some("f16"), Some("q8_0")));
    }

    #[test]
    fn kv_factor_unknown_falls_back_to_f16() {
        assert_eq!(kv_factor(Some("q2_k"), Some("whatever")), 1.0);
    }

    #[test]
    fn kv_estimate_gb_scales_linearly() {
        let base = kv_estimate_gb(2.0, 8192.0, 8192.0, Some("f16"), Some("f16"));
        assert_eq!(base, 2.0);
        assert_eq!(kv_estimate_gb(2.0, 8192.0, 8192.0, None, None), 2.0);
        assert!(
            (kv_estimate_gb(2.0, 8192.0, 8192.0, Some("q4_0"), Some("q4_0"))
                - 0.5625)
                .abs()
                < 1e-9
        );
    }

    #[test]
    fn is_quantized_checks() {
        assert!(is_quantized(Some("q4_0")));
        assert!(is_quantized(Some("iq4_nl")));
        assert!(!is_quantized(Some("f16")));
        assert!(!is_quantized(Some("bf16")));
        assert!(!is_quantized(Some("f32")));
        assert!(!is_quantized(Some("")));
        assert!(!is_quantized(None));
    }

    #[test]
    fn cache_types_list_matches_js() {
        assert_eq!(
            CACHE_TYPES,
            ["f16", "bf16", "f32", "q8_0", "q5_1", "q5_0", "q4_1", "q4_0", "iq4_nl"]
        );
    }
}
