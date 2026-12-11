//! Benchmark history: own JSON file in the user data directory.
//!
//! Deliberately a separate file instead of settings.json — measurement series
//! grow, and would bloat the settings. Capped at [`MAX_ENTRIES`], newest first.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Newest entries kept on disk; older ones are dropped on write.
pub const MAX_ENTRIES: usize = 50;

/// File name inside the data directory.
pub const FILE: &str = "benchmarks.json";

pub fn file_path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// One measurement run. Every field has a default so a hand-edited or older
/// file still parses instead of throwing the whole history away.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub engine: String,
    #[serde(default, serialize_with = "number")]
    pub gen_tps: f64,
    #[serde(default, serialize_with = "number")]
    pub prefill_tps: f64,
    #[serde(default, serialize_with = "number")]
    pub ttft_ms: f64,
    #[serde(default)]
    pub results: Vec<Value>,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            id: String::new(),
            at: String::new(),
            model: String::new(),
            model_id: String::new(),
            backend: String::new(),
            engine: String::new(),
            gen_tps: 0.0,
            prefill_tps: 0.0,
            ttft_ms: 0.0,
            results: Vec::new(),
        }
    }
}

/// Serialize numbers the way JS does: `JSON.stringify(0.0)` is `0`, not `0.0`.
fn number<S: serde::Serializer>(value: &f64, s: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        s.serialize_i64(*value as i64)
    } else {
        s.serialize_f64(*value)
    }
}

/// `Number(x) || 0` semantics: non-finite becomes 0, everything else is kept.
fn num(value: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

/// All entries, newest first. Unreadable or broken file → empty list, no panic.
pub fn list(dir: &Path) -> Vec<Entry> {
    match fs::read_to_string(file_path(dir)) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

/// Persist the entries, keeping at most [`MAX_ENTRIES`]. Returns what was written.
pub fn write(dir: &Path, entries: &[Entry]) -> io::Result<Vec<Entry>> {
    let file = file_path(dir);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let kept: Vec<Entry> = entries.iter().take(MAX_ENTRIES).cloned().collect();
    let json = serde_json::to_string_pretty(&kept)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    fs::write(&file, json)?;
    Ok(kept)
}

/// Append one measurement, filling in id/timestamp/defaults.
pub fn add(dir: &Path, entry: Entry) -> io::Result<Vec<Entry>> {
    let mut current = list(dir);
    let clean = Entry {
        id: if entry.id.is_empty() {
            format!("bench-{}", now_millis())
        } else {
            entry.id
        },
        at: if entry.at.is_empty() {
            iso_now()
        } else {
            entry.at
        },
        model: entry.model,
        model_id: entry.model_id,
        backend: entry.backend,
        engine: entry.engine,
        gen_tps: num(entry.gen_tps),
        prefill_tps: num(entry.prefill_tps),
        ttft_ms: num(entry.ttft_ms),
        results: entry.results,
    };
    current.insert(0, clean);
    write(dir, &current)
}

/// Drop the whole history.
pub fn clear(dir: &Path) -> io::Result<Vec<Entry>> {
    write(dir, &[])
}

/// Drop a single entry by id.
pub fn remove(dir: &Path, id: &str) -> io::Result<Vec<Entry>> {
    let current = list(dir);
    let rest: Vec<Entry> = current.into_iter().filter(|e| e.id != id).collect();
    write(dir, &rest)
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn iso_now() -> String {
    iso_from_millis(now_millis() as i64)
}

/// ISO-8601 UTC with milliseconds, exactly like `new Date().toISOString()`.
pub fn iso_from_millis(millis: i64) -> String {
    let (days, mut rest) = (millis.div_euclid(86_400_000), millis.rem_euclid(86_400_000));
    let ms = rest % 1000;
    rest /= 1000;
    let (hour, minute, second) = (rest / 3600, (rest % 3600) / 60, rest % 60);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year, month, day, hour, minute, second, ms
    )
}

/// Days since 1970-01-01 → (year, month, day). Howard Hinnant's algorithm.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Throwaway directory per test; tests run in parallel.
    fn temp_dir(tag: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "harbor-bench-{}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst),
            tag
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn empty_and_broken_history_reads_as_empty_list() {
        let dir = temp_dir("broken");
        assert!(list(&dir).is_empty(), "fehlende Datei → leere Liste");

        fs::create_dir_all(&dir).unwrap();
        fs::write(file_path(&dir), "{ kein json").unwrap();
        assert!(list(&dir).is_empty(), "kaputte Datei → leere Liste");

        fs::write(file_path(&dir), json!({ "not": "an array" }).to_string()).unwrap();
        assert!(list(&dir).is_empty(), "Objekt statt Liste → leere Liste");
    }

    #[test]
    fn add_list_remove_clear_roundtrip() {
        let dir = temp_dir("roundtrip");
        assert!(list(&dir).is_empty());

        let saved = add(
            &dir,
            Entry {
                model: "probe.gguf".into(),
                gen_tps: 12.5,
                prefill_tps: 40.0,
                ttft_ms: 120.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(saved.len(), 1, "Verlauf kommt als Liste zurück");
        assert!(!saved[0].id.is_empty(), "Eintrag bekommt eine id");

        let entries = list(&dir);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].model, "probe.gguf");
        assert_eq!(entries[0].gen_tps, 12.5);

        remove(&dir, &saved[0].id).unwrap();
        assert!(list(&dir).is_empty());

        add(
            &dir,
            Entry {
                model: "x".into(),
                gen_tps: 1.0,
                ..Default::default()
            },
        )
        .unwrap();
        clear(&dir).unwrap();
        assert!(list(&dir).is_empty());
    }

    #[test]
    fn add_fills_defaults_and_keeps_given_id() {
        let dir = temp_dir("defaults");
        let saved = add(
            &dir,
            Entry {
                id: "bench-eigene".into(),
                at: "2026-12-11T17:00:00.000Z".into(),
                model: "m.gguf".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let e = &saved[0];
        assert_eq!(e.id, "bench-eigene");
        assert_eq!(e.at, "2026-12-11T17:00:00.000Z");
        assert_eq!(e.model_id, "");
        assert_eq!(e.backend, "");
        assert_eq!(e.engine, "");
        assert_eq!(e.gen_tps, 0.0);
        assert_eq!(e.prefill_tps, 0.0);
        assert_eq!(e.ttft_ms, 0.0);
        assert!(e.results.is_empty());

        let fresh = add(&dir, Entry::default()).unwrap();
        assert!(fresh[0].id.starts_with("bench-"));
        assert!(
            fresh[0].id.len() > "bench-".len(),
            "id trägt einen Zeitstempel"
        );
        assert!(
            fresh[0].at.ends_with('Z') && fresh[0].at.len() == 24,
            "at ist ein ISO-String mit Millisekunden: {}",
            fresh[0].at
        );
    }

    #[test]
    fn non_finite_numbers_become_zero() {
        let dir = temp_dir("nan");
        let saved = add(
            &dir,
            Entry {
                gen_tps: f64::NAN,
                prefill_tps: f64::INFINITY,
                ttft_ms: -5.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(saved[0].gen_tps, 0.0);
        assert_eq!(saved[0].prefill_tps, 0.0);
        assert_eq!(saved[0].ttft_ms, -5.0, "negative Werte bleiben wie in JS");
    }

    #[test]
    fn newest_entry_first_and_capped_at_max() {
        let dir = temp_dir("cap");
        for i in 0..(MAX_ENTRIES + 10) {
            add(
                &dir,
                Entry {
                    model: format!("m{}.gguf", i),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let entries = list(&dir);
        assert_eq!(entries.len(), MAX_ENTRIES, "gekappt auf MAX_ENTRIES");
        assert_eq!(entries[0].model, format!("m{}.gguf", MAX_ENTRIES + 9));
        assert_eq!(entries[MAX_ENTRIES - 1].model, "m10.gguf");
    }

    #[test]
    fn integral_numbers_serialize_without_decimal_point() {
        let dir = temp_dir("numberjson");
        add(
            &dir,
            Entry {
                model: "m".into(),
                gen_tps: 40.0,
                prefill_tps: 12.5,
                ..Default::default()
            },
        )
        .unwrap();
        let raw = fs::read_to_string(file_path(&dir)).unwrap();
        assert!(raw.contains("\"genTps\": 40"), "kein 40.0 im JSON: {}", raw);
        assert!(raw.contains("\"prefillTps\": 12.5"));
        assert!(
            raw.contains("\n    \"id\""),
            "pretty printed, zwei Spaces je Ebene"
        );
    }

    #[test]
    fn remove_keeps_other_entries() {
        let dir = temp_dir("remove");
        let a = add(
            &dir,
            Entry {
                id: "a".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let both = add(
            &dir,
            Entry {
                id: "b".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(both.len(), 2);
        assert_eq!(both[0].id, "b", "neuester Eintrag zuerst");

        let rest = remove(&dir, "b").unwrap();
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].id, "a");
        assert!(remove(&dir, "gibt-es-nicht").unwrap().len() == 1);
    }

    #[test]
    fn iso_formatter_matches_javascript() {
        assert_eq!(iso_from_millis(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_from_millis(946_684_800_000), "2000-01-01T00:00:00.000Z");
        assert_eq!(
            iso_from_millis(951_782_400_000),
            "2000-02-29T00:00:00.000Z",
            "2000 ist ein Schaltjahr"
        );
        assert_eq!(
            iso_from_millis(1_707_057_351_123),
            "2024-02-04T14:35:51.123Z"
        );
        assert_eq!(iso_from_millis(-1), "1969-12-31T23:59:59.999Z");
    }
}
