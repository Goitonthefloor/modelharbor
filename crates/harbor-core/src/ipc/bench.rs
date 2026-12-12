//! Benchmark channels — 1:1 port of `bench:list|add|remove|clear`
//! (`main.js` 595–598).
//!
//! Persistence is [`crate::benchmarks`] (own `benchmarks.json` in the user
//! data directory, newest first, capped at
//! [`crate::benchmarks::MAX_ENTRIES`]); this module is only the channel layer:
//! the payload coercion the JS handlers did inline (`entry || {}`,
//! `String(id || '')`) and the renderer-facing JSON.
//!
//! The directory is a parameter — the shell passes `app.getPath('userData')`
//! in, tests pass a scratch directory.
//!
//! **Documented deviations from the JS coercion:**
//!
//! * a non-object `entry` becomes an empty [`Entry`], which is what
//!   `benchmarks.add(dir, 'abc')` produced in JS (`undefined` for every field,
//!   `[]` for `results`);
//! * numeric *strings* (`genTps: "12.5"`) are treated as absent instead of
//!   being run through `Number(…)`. The renderer sends numbers; the port does
//!   not reimplement JS coercion for a case the UI never produces.

use std::path::Path;

use serde_json::{Map, Value};

use crate::benchmarks::{self, Entry};

use super::ErrorEnvelope;

/// `bench:list` — the whole history, newest first.
///
/// A missing, unreadable or broken file reads as `[]` (fail-open, like
/// `benchmarks.list`), so the channel has no error branch — exactly as in the
/// JS original.
#[must_use]
pub fn bench_list(dir: &Path) -> Value {
    entries_value(&benchmarks::list(dir))
}

/// `bench:add` — append one measurement and return the new history.
///
/// `payload` is the raw `ipcRenderer.invoke` argument: `null` or a missing
/// payload counts as `entry || {}`.
pub fn bench_add(dir: &Path, payload: &Value) -> Result<Value, ErrorEnvelope> {
    let saved = benchmarks::add(dir, entry_from_payload(payload))
        .map_err(|source| ErrorEnvelope::io(&source))?;
    Ok(entries_value(&saved))
}

/// `bench:remove` — drop one entry by id and return the remaining history.
///
/// `id` goes through the same `String(id || '')` conversion the JS handler
/// used, so a missing id removes nothing instead of erroring.
pub fn bench_remove(dir: &Path, id: &Value) -> Result<Value, ErrorEnvelope> {
    let saved =
        benchmarks::remove(dir, &id_text(id)).map_err(|source| ErrorEnvelope::io(&source))?;
    Ok(entries_value(&saved))
}

/// `bench:clear` — drop the whole history and return the empty list.
pub fn bench_clear(dir: &Path) -> Result<Value, ErrorEnvelope> {
    let saved = benchmarks::clear(dir).map_err(|source| ErrorEnvelope::io(&source))?;
    Ok(entries_value(&saved))
}

/* --------------------------- payload plumbing --------------------------- */

fn entries_value(entries: &[Entry]) -> Value {
    // `Entry` is plain strings, numbers and JSON — serialising cannot fail;
    // the fallback keeps the channel's signature infallible.
    serde_json::to_value(entries).unwrap_or_else(|_| Value::Array(Vec::new()))
}

fn string_field(object: &Map<String, Value>, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn number_field(object: &Map<String, Value>, key: &str) -> f64 {
    object.get(key).and_then(Value::as_f64).unwrap_or_default()
}

/// `benchmarks.add`'s `entry || {}` plus the per-field defaults of
/// `benchmarks.js`: unknown or mistyped fields fall back to the empty value.
fn entry_from_payload(payload: &Value) -> Entry {
    let Value::Object(object) = payload else {
        return Entry::default();
    };
    Entry {
        id: string_field(object, "id"),
        at: string_field(object, "at"),
        model: string_field(object, "model"),
        model_id: string_field(object, "modelId"),
        backend: string_field(object, "backend"),
        engine: string_field(object, "engine"),
        gen_tps: number_field(object, "genTps"),
        prefill_tps: number_field(object, "prefillTps"),
        ttft_ms: number_field(object, "ttftMs"),
        results: object
            .get("results")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    }
}

/// `String(id || '')` from the JS handler.
fn id_text(id: &Value) -> String {
    match id {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        // `null`, arrays and objects are falsy or meaningless as an id.
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Throwaway data directory per test; tests run in parallel.
    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mh-ipc-bench-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ids(value: &Value) -> Vec<String> {
        value
            .as_array()
            .expect("Kanal liefert ein Array")
            .iter()
            .map(|entry| entry["id"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    /* -------------------------------- list -------------------------------- */

    #[test]
    fn leere_historie_liefert_leere_liste() {
        let dir = scratch("list-empty");
        assert_eq!(bench_list(&dir), json!([]), "keine Datei → leere Liste");
    }

    #[test]
    fn kaputte_historie_liefert_leere_liste_statt_fehler() {
        let dir = scratch("list-broken");
        fs::write(benchmarks::file_path(&dir), "{ kein json").unwrap();
        assert_eq!(bench_list(&dir), json!([]), "kaputte Datei → leere Liste");

        fs::write(
            benchmarks::file_path(&dir),
            json!({ "not": "an array" }).to_string(),
        )
        .unwrap();
        assert_eq!(
            bench_list(&dir),
            json!([]),
            "Objekt statt Liste → leere Liste"
        );
    }

    /* --------------------------------- add -------------------------------- */

    #[test]
    fn add_und_list_roundtrip_in_renderer_form() {
        let dir = scratch("add-roundtrip");
        let saved = bench_add(
            &dir,
            &json!({
                "model": "probe.gguf",
                "modelId": "probe",
                "backend": "cuda",
                "engine": "llama.cpp",
                "genTps": 12.5,
                "prefillTps": 40,
                "ttftMs": 120,
                "results": [{ "prompt": "hallo", "tps": 12.5 }],
            }),
        )
        .unwrap();

        assert_eq!(ids(&saved).len(), 1, "Verlauf kommt als Liste zurück");
        let entry = &saved[0];
        assert_eq!(entry["model"], json!("probe.gguf"));
        assert_eq!(entry["modelId"], json!("probe"), "camelCase wie im JSON");
        assert_eq!(entry["genTps"], json!(12.5));
        assert_eq!(entry["prefillTps"], json!(40), "ganze Zahl ohne .0");
        assert_eq!(entry["results"][0]["prompt"], json!("hallo"));
        assert!(entry["id"]
            .as_str()
            .unwrap_or_default()
            .starts_with("bench-"));
        assert_eq!(
            bench_list(&dir),
            saved,
            "was geschrieben wurde, liest zurück"
        );
    }

    #[test]
    fn add_ohne_payload_fuellt_die_defaults_wie_entry_oder_leerobjekt() {
        let dir = scratch("add-null");
        let saved = bench_add(&dir, &Value::Null).unwrap();
        let entry = &saved[0];
        assert_eq!(entry["model"], json!(""));
        assert_eq!(entry["modelId"], json!(""));
        assert_eq!(entry["genTps"], json!(0));
        assert_eq!(entry["ttftMs"], json!(0));
        assert_eq!(entry["results"], json!([]));
        assert!(
            entry["at"].as_str().unwrap_or_default().ends_with('Z'),
            "at bekommt den ISO-Zeitstempel: {}",
            entry["at"]
        );
    }

    #[test]
    fn add_mit_nicht_objekt_gilt_als_leerer_eintrag() {
        let dir = scratch("add-scalar");
        // In JS lief `benchmarks.add(dir, 'abc')` durch: jedes Feld ist
        // `undefined`, `results` bleibt leer.
        let saved = bench_add(&dir, &json!("abc")).unwrap();
        assert_eq!(saved[0]["model"], json!(""));
        assert_eq!(saved[0]["results"], json!([]));
        assert_eq!(ids(&saved).len(), 1);
    }

    #[test]
    fn add_uebernimmt_gegebene_id_und_zeitpunkt() {
        let dir = scratch("add-given-id");
        let saved = bench_add(
            &dir,
            &json!({ "id": "bench-eigene", "at": "2026-12-12T10:00:00.000Z", "model": "m" }),
        )
        .unwrap();
        assert_eq!(saved[0]["id"], json!("bench-eigene"));
        assert_eq!(saved[0]["at"], json!("2026-12-12T10:00:00.000Z"));
    }

    /* -------------------------------- remove ------------------------------ */

    #[test]
    fn remove_entfernt_genau_die_genannte_id() {
        let dir = scratch("remove-one");
        bench_add(&dir, &json!({ "id": "a", "model": "erster" })).unwrap();
        bench_add(&dir, &json!({ "id": "b", "model": "zweiter" })).unwrap();

        let rest = bench_remove(&dir, &json!("b")).unwrap();
        assert_eq!(ids(&rest), ["a"], "nur b entfernt, neuester zuerst");
        assert_eq!(rest[0]["model"], json!("erster"));
        assert_eq!(bench_list(&dir), rest, "Löschung ist persistiert");
    }

    #[test]
    fn remove_unbekannte_id_laesst_die_historie_unveraendert() {
        let dir = scratch("remove-unknown");
        bench_add(&dir, &json!({ "id": "a" })).unwrap();
        let before = bench_list(&dir);

        let after = bench_remove(&dir, &json!("gibt-es-nicht")).unwrap();
        assert_eq!(after, before, "unbekannte id ändert nichts");
        assert_eq!(ids(&after), ["a"]);
    }

    #[test]
    fn remove_ohne_id_entfernt_nichts_und_meldet_keinen_fehler() {
        let dir = scratch("remove-null-id");
        bench_add(&dir, &json!({ "id": "a" })).unwrap();
        // JS: `String(id || '')` → der leere String trifft keine id.
        assert_eq!(ids(&bench_remove(&dir, &Value::Null).unwrap()), ["a"]);
    }

    #[test]
    fn remove_nimmt_ids_auch_als_zahl_wie_string_id_in_js() {
        let dir = scratch("remove-number");
        bench_add(&dir, &json!({ "id": "7" })).unwrap();
        assert!(
            bench_remove(&dir, &json!(7))
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty(),
            "Zahl 7 wird zu \"7\" gecastet"
        );
    }

    /* -------------------------------- clear ------------------------------- */

    #[test]
    fn clear_leert_die_historie() {
        let dir = scratch("clear");
        bench_add(&dir, &json!({ "id": "a" })).unwrap();
        bench_add(&dir, &json!({ "id": "b" })).unwrap();

        assert_eq!(bench_clear(&dir).unwrap(), json!([]));
        assert_eq!(bench_list(&dir), json!([]), "Datei bleibt leer zurück");
        // Leeren ist idempotent.
        assert_eq!(bench_clear(&dir).unwrap(), json!([]));
    }

    /* ------------------------------ Fehlerpfad ---------------------------- */

    #[test]
    fn schreibfehler_werden_als_io_envelope_gemeldet() {
        // Das Datenverzeichnis ist hier eine Datei — `create_dir_all` scheitert,
        // genau der Fall, in dem das JS-Promise mit EACCES/ENOTDIR rejectete.
        let dir = scratch("io-error").join("blockiert");
        fs::write(&dir, b"kein Verzeichnis").unwrap();

        let add = bench_add(&dir, &json!({ "model": "x" })).unwrap_err();
        assert_eq!(add.code, "io");
        assert!(!add.message.is_empty(), "OS-Meldung bleibt erhalten");

        assert_eq!(bench_remove(&dir, &json!("a")).unwrap_err().code, "io");
        assert_eq!(bench_clear(&dir).unwrap_err().code, "io");
        // Lesen bleibt fail-open, auch wenn der Pfad kein Verzeichnis ist.
        assert_eq!(bench_list(&dir), json!([]));
    }
}
