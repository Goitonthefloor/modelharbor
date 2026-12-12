//! Preset channel — 1:1 port of `handle('presets:list', …)` (`main.js` 325).
//!
//! The JS handler returned the module constant `PRESETS` untouched: no IO, no
//! state, no error branch. The data itself lives in [`crate::presets`]; this
//! module is only the renderer-facing shape.
//!
//! Field names arrive camelCase (`systemPrompt`, `repeatPenalty`, …) because
//! [`crate::presets::Preset`] and [`crate::presets::Sampling`] carry
//! `rename_all = "camelCase"` — exactly the keys `ui/app.js` reads.

use serde_json::Value;

use crate::presets;

/// `presets:list`: the four built-in presets as the renderer-facing array.
///
/// Infallible, like the original. Serialising a [`presets::Preset`] cannot
/// fail — it holds only `&'static str`, `String` and numbers — so the
/// fallback is defensive only: an empty array, the same shape a reader of a
/// broken file gets from [`crate::benchmarks::list`].
#[must_use]
pub fn presets_list() -> Value {
    serde_json::to_value(presets::presets()).unwrap_or_else(|_| Value::Array(Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn presets_liste_liefert_alle_vier_presets_in_js_reihenfolge() {
        let list = presets_list();
        let items = list.as_array().expect("presets:list liefert ein Array");
        assert_eq!(items.len(), 4, "vier eingebaute Presets");

        let ids: Vec<&str> = items
            .iter()
            .map(|item| item["id"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            ids,
            ["balanced", "creative", "deterministic", "code"],
            "Reihenfolge wie in presets.js"
        );
    }

    #[test]
    fn presets_liste_traegt_die_renderer_schluessel_nicht_die_snake_case_form() {
        let first = &presets_list()[0];
        assert_eq!(first["name"], json!("Balanced"));
        assert_eq!(first["icon"], json!("⚖️"));
        assert!(first["description"].is_string());
        // `systemPrompt` ist der Schlüssel aus presets.js, `system_prompt`
        // darf nicht durchrutschen.
        assert!(first.get("systemPrompt").is_some(), "camelCase-Feld fehlt");
        assert!(first.get("system_prompt").is_none(), "snake_case leckt");

        let sampling = &first["sampling"];
        assert_eq!(sampling["temp"], json!(0.7));
        assert_eq!(sampling["topK"], json!(40));
        assert_eq!(sampling["repeatPenalty"], json!(1.1));
        assert!(sampling.get("repeat_penalty").is_none());
        assert_eq!(
            sampling["samplers"],
            json!("penalties;dry;top_k;top_p;min_p;temperature")
        );
    }

    #[test]
    fn unbekannte_preset_id_faellt_auf_balanced_zurueck() {
        // Der Fehlerpfad des Kanals: `presets:list` kennt keinen — die Liste
        // ist konstant. Die Auflösung einer unbekannten id passiert in
        // `presets.rs` und fällt dort auf das erste Preset zurück.
        assert_eq!(presets::get_preset("gibt-es-nicht").id, "balanced");
    }
}
