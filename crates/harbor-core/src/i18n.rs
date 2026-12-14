//! Übersetzungen (de/en) — Port von `ui/i18n.js`.
//!
//! Der Katalog ist eine **Kopie** der JS-Quelle: `scripts/extract-i18n.mjs`
//! schreibt `ui/i18n.js` (`MESSAGES`) nach `assets/i18n.json`; hier wird die
//! Datei per `include_str!` eingebettet und beim ersten Zugriff geparst.
//! Keine Textänderungen, keine zusätzlichen Schlüssel — Abweichungen entstehen
//! nur durch einen neuen Extraktionslauf.
//!
//! Sprache ist bewusst **kein** globaler Zustand (das Original hält `let lang`):
//! jede Funktion bekommt die Sprache als Parameter. Die IPC-Schicht liest sie
//! aus den Einstellungen und reicht sie durch. Unbekannte Sprach-IDs werden wie
//! im Original auf [`DEFAULT_LANG`] normalisiert.
//!
//! Fallback-Kette von [`t`] exakt wie im Original: aktuelle Sprache → `de` →
//! `fallback` → Schlüssel. Katalogeinträge aus dem Bereich „Inhalte aus dem
//! Main-Prozess“ (`modelBlurb.*`, `backendNote.*`) haben nur ein `en`-Feld und
//! fallen unter Deutsch deshalb auf den übergebenen `fallback` zurück.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

/// Eingebetteter Katalog, erzeugt von `scripts/extract-i18n.mjs`.
const CATALOG_JSON: &str = include_str!("../assets/i18n.json");

/// Standardsprache wie im Original (`DEFAULT_LANG = 'de'`).
pub const DEFAULT_LANG: &str = "de";

/// Unterstützte Sprachen (ID, Anzeigename) in der Reihenfolge des Originals.
pub static LANGS: &[(&str, &str)] = &[("de", "Deutsch"), ("en", "English")];

/// Ein Katalogeintrag. In der JS-Quelle fehlt bei den rein englischen
/// Main-Prozess-Texten das `de`-Feld, deshalb beide Seiten optional.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Text {
    /// Deutscher Text, falls vorhanden.
    #[serde(default)]
    pub de: Option<String>,
    /// Englischer Text, falls vorhanden.
    #[serde(default)]
    pub en: Option<String>,
}

/// Der geladene Katalog (Schlüssel → [`Text`]).
///
/// # Panics
/// Panikt, wenn `assets/i18n.json` kein gültiges JSON ist — das kann nur ein
/// kaputter Extraktionslauf verursachen und soll sofort auffallen.
#[must_use]
pub fn catalog() -> &'static HashMap<String, Text> {
    static CELL: OnceLock<HashMap<String, Text>> = OnceLock::new();
    CELL.get_or_init(|| {
        serde_json::from_str(CATALOG_JSON).expect("assets/i18n.json ist gueltiges JSON")
    })
}

/// Alle Katalogschlüssel, alphabetisch sortiert.
#[must_use]
pub fn keys() -> Vec<String> {
    let mut list: Vec<String> = catalog().keys().cloned().collect();
    list.sort();
    list
}

/// Sprach-ID normalisieren: unbekannte Werte werden zu [`DEFAULT_LANG`].
#[must_use]
pub fn normalize_lang(value: &str) -> &'static str {
    LANGS
        .iter()
        .find(|(id, _)| *id == value)
        .map_or(DEFAULT_LANG, |(id, _)| *id)
}

/// BCP-47-Locale für Datums-/Zahlenformatierung (`en` → `en-US`, sonst `de-DE`).
#[must_use]
pub fn locale(lang: &str) -> &'static str {
    if normalize_lang(lang) == "en" {
        "en-US"
    } else {
        "de-DE"
    }
}

/// Ersetzt `{platzhalter}` in `text`.
///
/// Semantik wie im Original (`text.replace(/\{(\w+)\}/g, …)`): nur Namen aus
/// `[A-Za-z0-9_]` gelten als Platzhalter, unbekannte Namen bleiben unverändert
/// stehen, bekannte werden durch ihren Wert ersetzt.
#[must_use]
pub fn interpolate(text: &str, vars: &[(&str, &str)]) -> String {
    fn is_word(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_'
    }

    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let Some(open) = rest.find('{') else {
            out.push_str(rest);
            return out;
        };
        let after = &rest[open + 1..];
        let name_len = after.bytes().take_while(|byte| is_word(*byte)).count();
        let closed = name_len > 0 && after.as_bytes().get(name_len) == Some(&b'}');
        if closed {
            let name = &after[..name_len];
            if let Some((_, value)) = vars.iter().find(|(key, _)| *key == name) {
                out.push_str(&rest[..open]);
                out.push_str(value);
                rest = &after[name_len + 1..];
                continue;
            }
        }
        // Kein bekannter Platzhalter: die öffnende Klammer bleibt Text.
        out.push_str(&rest[..open + 1]);
        rest = after;
    }
}

/// Übersetzt einen Schlüssel: aktuelle Sprache → `de` → `fallback` → `key`.
#[must_use]
pub fn t(lang: &str, key: &str, vars: &[(&str, &str)], fallback: Option<&str>) -> String {
    let text = catalog().get(key).and_then(|entry| {
        let preferred = match normalize_lang(lang) {
            "en" => entry.en.as_deref(),
            _ => None,
        };
        preferred.or(entry.de.as_deref())
    });
    let text = text.map_or_else(
        || fallback.map_or_else(|| key.to_string(), str::to_string),
        str::to_string,
    );
    interpolate(&text, vars)
}

/// [`t`] ohne Platzhalter und ohne Fallback.
#[must_use]
pub fn t_plain(lang: &str, key: &str) -> String {
    t(lang, key, &[], None)
}

/// Kurzbeschreibung eines Modell-Repos (`modelBlurb.<repo>`).
#[must_use]
pub fn model_blurb(lang: &str, repo: &str, fallback: Option<&str>) -> String {
    t(lang, &format!("modelBlurb.{repo}"), &[], fallback)
}

/// Hinweis zu einem Backend (`backendNote.<id>`).
#[must_use]
pub fn backend_note(lang: &str, id: &str, fallback: Option<&str>) -> String {
    t(lang, &format!("backendNote.{id}"), &[], fallback)
}

/// Empfehlungsbegründungen kommen bereits übersetzt aus dem Main-Prozess:
/// `reason || fallback || ''`.
#[must_use]
pub fn reason_text(reason: Option<&str>, fallback: Option<&str>) -> String {
    reason
        .filter(|text| !text.is_empty())
        .or_else(|| fallback.filter(|text| !text.is_empty()))
        .unwrap_or_default()
        .to_string()
}

/// Zahl in der Sprache formatieren wie `toLocaleString` in `de-DE`/`en-US`:
/// Tausenderpunkte/-kommas in Dreiergruppen, Komma/Punkt als Dezimaltrenner,
/// höchstens drei Nachkommastellen (kaufmännisch gerundet), abschließende
/// Nullen entfallen.
#[must_use]
pub fn num(lang: &str, value: f64) -> String {
    let english = normalize_lang(lang) == "en";
    let (decimal_sep, group_sep) = if english { ('.', ',') } else { (',', '.') };

    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-∞"
        } else {
            "∞"
        }
        .to_string();
    }

    let negative = value.is_sign_negative();
    // Rusts Display liefert die kürzeste Darstellung, die den Wert zurückgibt —
    // dieselben Ziffern, die auch `toLocaleString` zugrunde legt — und nie
    // Exponentialschreibweise.
    let digits = format!("{}", value.abs());
    let (int_part, frac_part) = digits.split_once('.').unwrap_or((digits.as_str(), ""));

    let mut int_digits: Vec<u8> = int_part.bytes().collect();
    let mut frac: Vec<u8> = frac_part.bytes().take(3).collect();
    frac.resize(3, b'0');

    if frac_part
        .as_bytes()
        .get(3)
        .is_some_and(|digit| *digit >= b'5')
    {
        let mut pending = true;
        for digit in frac.iter_mut().rev() {
            if !pending {
                break;
            }
            if *digit == b'9' {
                *digit = b'0';
            } else {
                *digit += 1;
                pending = false;
            }
        }
        if pending {
            for index in (0..int_digits.len()).rev() {
                if int_digits[index] == b'9' {
                    int_digits[index] = b'0';
                } else {
                    int_digits[index] += 1;
                    pending = false;
                    break;
                }
            }
            if pending {
                int_digits.insert(0, b'1');
            }
        }
    }
    while frac.last() == Some(&b'0') {
        frac.pop();
    }

    let mut out = String::new();
    if negative {
        out.push('-');
    }
    let total = int_digits.len();
    for (index, digit) in int_digits.iter().enumerate() {
        if index > 0 && (total - index).is_multiple_of(3) {
            out.push(group_sep);
        }
        out.push(char::from(*digit));
    }
    if !frac.is_empty() {
        out.push(decimal_sep);
        out.extend(frac.iter().map(|digit| char::from(*digit)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn katalog_enthaelt_854_schluessel() {
        assert_eq!(
            catalog().len(),
            854,
            "Katalogzahl weicht ab — Katalog neu extrahieren (scripts/extract-i18n.mjs) und Zahl anpassen"
        );
    }

    #[test]
    fn jeder_schluessel_hat_mindestens_eine_sprache_mit_text() {
        for (key, entry) in catalog() {
            assert!(
                entry.de.is_some() || entry.en.is_some(),
                "{key} hat weder de noch en"
            );
            for text in [&entry.de, &entry.en].into_iter().flatten() {
                assert!(!text.is_empty(), "{key} enthaelt leeren Text");
            }
        }
    }

    #[test]
    fn oberflaechenschluessel_haben_deutsch_und_englisch() {
        for (key, entry) in catalog() {
            let main_process = key.starts_with("modelBlurb.") || key.starts_with("backendNote.");
            if main_process {
                continue;
            }
            assert!(entry.de.is_some(), "{key} fehlt auf Deutsch");
            assert!(entry.en.is_some(), "{key} fehlt auf Englisch");
        }
    }

    #[test]
    fn nur_englische_schluessel_sind_die_dokumentierten_main_prozess_texte() {
        let only_en: Vec<&String> = catalog()
            .iter()
            .filter(|(_, entry)| entry.de.is_none())
            .map(|(key, _)| key)
            .collect();
        assert_eq!(
            only_en.len(),
            48,
            "Zahl der rein englischen Schluessel aendert sich"
        );
        for key in only_en {
            assert!(
                key.starts_with("modelBlurb.") || key.starts_with("backendNote."),
                "{key} hat nur Englisch, gehoert aber nicht zu den Main-Prozess-Texten"
            );
        }
    }

    #[test]
    fn t_liefert_deutschen_und_englischen_text() {
        assert_eq!(t_plain("de", "nav.models"), "Modelle");
        assert_eq!(t_plain("en", "nav.models"), "Models");
        assert_eq!(t_plain("de", "common.cancel"), "Abbrechen");
        assert_eq!(t_plain("en", "common.cancel"), "Cancel");
    }

    #[test]
    fn unbekannte_sprache_faellt_auf_deutsch_zurueck() {
        assert_eq!(normalize_lang("fr"), "de");
        assert_eq!(normalize_lang("EN"), "de");
        assert_eq!(t_plain("fr", "nav.models"), "Modelle");
        assert_eq!(normalize_lang("en"), "en");
    }

    #[test]
    fn fehlender_schluessel_nutzt_fallback_sonst_den_schluessel() {
        assert_eq!(t_plain("de", "gibt.es.nicht"), "gibt.es.nicht");
        assert_eq!(
            t("en", "gibt.es.nicht", &[], Some("Ersatztext")),
            "Ersatztext"
        );
        assert_eq!(t("de", "gibt.es.nicht", &[], Some("")), "");
    }

    #[test]
    fn rein_englischer_schluessel_faellt_unter_deutsch_auf_fallback() {
        let key = "modelBlurb.Qwen/Qwen3-8B-GGUF";
        let fallback = "Fallback aus dem Main-Prozess";
        assert_eq!(t("de", key, &[], Some(fallback)), fallback);
        // Ohne Fallback bleibt der Schlüssel stehen — genau wie im Original.
        assert_eq!(t_plain("de", key), key);
        assert_eq!(
            t_plain("en", key),
            "The standard for 12 GB cards. Strong German, good reasoning."
        );
    }

    #[test]
    fn platzhalter_werden_ersetzt() {
        assert_eq!(
            t("de", "common.error", &[("message", "Kaputt")], None),
            "Fehler: Kaputt"
        );
        assert_eq!(
            t("en", "common.error", &[("message", "broken")], None),
            "Error: broken"
        );
        assert_eq!(
            t("de", "download.hub.count", &[("count", "3")], None),
            "3 Downloads"
        );
    }

    #[test]
    fn unbekannter_platzhalter_bleibt_stehen() {
        assert_eq!(interpolate("A {a} B {b}", &[("a", "1")]), "A 1 B {b}");
        assert_eq!(interpolate("kein Platzhalter", &[]), "kein Platzhalter");
        assert_eq!(interpolate("{a}{a}", &[("a", "x")]), "xx");
    }

    #[test]
    fn kaputte_klammern_bleiben_text() {
        assert_eq!(interpolate("{ a}", &[("a", "x")]), "{ a}");
        assert_eq!(interpolate("{a", &[("a", "x")]), "{a");
        assert_eq!(interpolate("{}", &[("", "x")]), "{}");
        assert_eq!(interpolate("}{", &[]), "}{");
        assert_eq!(interpolate("{ä}", &[("ä", "x")]), "{ä}");
    }

    #[test]
    fn locale_ist_bc_47() {
        assert_eq!(locale("de"), "de-DE");
        assert_eq!(locale("en"), "en-US");
        assert_eq!(locale("xx"), "de-DE");
    }

    #[test]
    fn num_formatiert_wie_to_locale_string() {
        // Werte und Erwartungen direkt aus Node (de-DE/en-US) abgeleitet.
        assert_eq!(num("de", 1234.0), "1.234");
        assert_eq!(num("en", 1234.0), "1,234");
        assert_eq!(num("de", 1234567.0), "1.234.567");
        assert_eq!(num("en", 1234567.0), "1,234,567");
        assert_eq!(num("de", 1234.5), "1.234,5");
        assert_eq!(num("en", 1234.5), "1,234.5");
        assert_eq!(num("de", 1234.5678), "1.234,568");
        assert_eq!(num("en", 1234.5678), "1,234.568");
        assert_eq!(num("de", -1234567.891), "-1.234.567,891");
        assert_eq!(num("de", 0.5), "0,5");
        assert_eq!(num("en", 0.5), "0.5");
    }

    #[test]
    fn num_rundet_auf_drei_nachkommastellen() {
        assert_eq!(num("de", 1.0005), "1,001");
        assert_eq!(num("de", 0.0005), "0,001");
        assert_eq!(num("de", 0.0004999), "0");
        assert_eq!(num("de", 0.9999), "1");
        assert_eq!(num("de", 99.9995), "100");
        assert_eq!(num("de", 1e-7), "0");
        assert_eq!(num("en", 2.5), "2.5");
    }

    #[test]
    fn num_behandelt_grosse_und_seltene_werte() {
        assert_eq!(num("de", 1e21), "1.000.000.000.000.000.000.000");
        assert_eq!(
            num("de", 123_456_789_012_345_680_000.0),
            "123.456.789.012.345.680.000"
        );
        assert_eq!(num("de", f64::NAN), "NaN");
        assert_eq!(num("de", f64::INFINITY), "∞");
        assert_eq!(num("en", f64::NEG_INFINITY), "-∞");
        assert_eq!(num("de", -0.0), "-0");
    }

    #[test]
    fn wrapper_liefern_dieselben_texte_wie_t() {
        assert_eq!(
            model_blurb("en", "Qwen/Qwen2.5-0.5B-Instruct-GGUF", None),
            t_plain("en", "modelBlurb.Qwen/Qwen2.5-0.5B-Instruct-GGUF")
        );
        assert_eq!(
            backend_note("en", "linux-vulkan", None),
            "Universal, small download, driver independent."
        );
        assert_eq!(model_blurb("en", "unbekannt/repo", Some("nix")), "nix");
    }

    #[test]
    fn reason_text_reicht_uebersetzten_text_durch() {
        assert_eq!(
            reason_text(Some("NVIDIA erkannt"), Some("Fallback")),
            "NVIDIA erkannt"
        );
        assert_eq!(reason_text(None, Some("Fallback")), "Fallback");
        assert_eq!(reason_text(None, None), "");
        assert_eq!(reason_text(Some(""), Some("")), "");

        // Die Begründungen selbst liegen im Katalog und kommen über t.
        assert_eq!(
            t_plain("de", "reason.linux.nvidiaCuda"),
            reason_text(
                Some("NVIDIA-GPU erkannt — CUDA ist deutlich schneller als Vulkan"),
                None
            )
        );
    }
}
