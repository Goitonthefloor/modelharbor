//! Fenster-/IPC-Guard: Ist eine URL die eigene App-Datei?
//!
//! Portiert 1:1 aus `electron/window-guard.js`. Die dortige Begründung gilt
//! hier unverändert: Electron führt das Preload-Skript bei JEDER Navigation
//! erneut aus. Ohne diese Grenze bekäme ein fremdes Dokument (Datei-Drop,
//! Link, Renderer-Schwachstelle) die komplette `window.api`-Brücke. Deshalb
//! prüft sowohl `will-navigate` als auch jeder IPC-Handler seinen Absender mit
//! genau dieser Funktion.
//!
//! Verglichen werden AUFGELÖSTE Dateipfade, nicht String-Präfixe — kodierte
//! Pfade (Leerzeichen, Umlaute), `..`-Segmente und eine Fremddatei mit
//! gleichem Namenspräfix (`ui-evil/index.html`) fallen damit korrekt durch.
//! Jeder Fehler (kaputte Prozent-Kodierung, fremder Host, Nicht-`file:`-URL)
//! ist `false`, nie ein Panic und nie „im Zweifel erlaubt“.
//!
//! Die Electron-Verdrahtung (`will-navigate`, `senderFrame.url`) bleibt bei
//! der Shell — hier steht nur die reine Entscheidung.

use std::path::{Path, PathBuf};

/// Warum eine URL keine App-URL ist. Nur intern: nach außen ist jeder Fehler
/// `false`, weil ein Guard keine Diagnose braucht, sondern eine Entscheidung.
#[derive(Debug, PartialEq, Eq)]
enum FileUrlError {
    /// Kein `file:`-Schema (auch `FILE:` zählt nicht — das JS prüft
    /// `url.startsWith('file:')` vor dem Parsen, also exakt klein).
    NotFile,
    /// Host weder leer noch `localhost`: ein fremder Rechner (UNC/Netzlaufwerk).
    ForeignHost,
    /// Kodierter Trenner (`%2F`/`%5C`) oder kaputte Prozent-Kodierung.
    BadPath,
    /// Pfad ließ sich nicht in ein `PathBuf` wandeln.
    NotPath,
}

/// Ist `url` die eigene App-Datei? `app_file` ist der absolute Pfad der
/// `ui/index.html`.
pub fn is_app_url(url: &str, app_file: &str) -> bool {
    if !url.starts_with("file:") {
        return false;
    }
    let Ok(path) = file_url_to_path(url) else {
        return false;
    };
    let Ok(target) = crate::paths::resolve(&path) else {
        return false;
    };
    match crate::paths::resolve(Path::new(app_file)) {
        Ok(app) => app == target,
        Err(_) => false,
    }
}

/// Wie [`is_app_url`], aber für Werte aus JSON/IPC: alles, was kein String ist
/// (Zahl, Objekt, `null`, fehlendes Feld), ist keine App-URL.
pub fn is_app_url_value(url: &serde_json::Value, app_file: &str) -> bool {
    match url.as_str() {
        Some(text) => is_app_url(text, app_file),
        None => false,
    }
}

/// `fileURLToPath` aus Node nachgebildet: Schema prüfen, Host prüfen,
/// Query/Fragment verwerfen, Prozent-Kodierung auflösen, Pfad absolut machen.
///
/// Bewusst kein voller URL-Parser: gebraucht wird nur der `file:`-Zweig, und
/// jede Abweichung von Node wäre hier eine Sicherheitslücke, keine Bequemlichkeit.
fn file_url_to_path(url: &str) -> Result<PathBuf, FileUrlError> {
    let rest = url.strip_prefix("file:").ok_or(FileUrlError::NotFile)?;

    // Autorität gibt es nur nach `//`. Alles danach bis zum ersten `/` ist der
    // Host; `file:/x` und `file:x` haben keinen.
    let (host, rest) = match rest.strip_prefix("//") {
        Some(after) => {
            let end = after.find('/').unwrap_or(after.len());
            (&after[..end], &after[end..])
        }
        None => ("", rest),
    };
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        return Err(FileUrlError::ForeignHost);
    }

    // Query und Fragment schneidet der URL-Parser VOR dem Dekodieren ab, ein
    // kodiertes `%3F` bleibt also Teil des Pfads.
    let rest = match rest.find(['?', '#']) {
        Some(i) => &rest[..i],
        None => rest,
    };

    // Der URL-Parser löst gegen `file:///` auf, ein fehlender Schrägstrich wird
    // dadurch vorangestellt (`file:tmp/x` → `/tmp/x`).
    let raw = if rest.starts_with('/') {
        rest.to_string()
    } else {
        format!("/{rest}")
    };

    let decoded = percent_decode(&raw)?;

    // Auf Windows ist `file:///C:/x` der Pfad `C:\x`; der führende Schrägstrich
    // vor dem Laufwerksbuchstaben fällt weg (Node: `ERR_INVALID_FILE_URL_PATH`
    // gilt dort nur für den umgekehrten Fall fehlender Laufwerksangabe).
    #[cfg(windows)]
    let decoded = {
        let bytes = decoded.as_bytes();
        let drive = bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && (bytes[2] == b':' || bytes[2] == b'|');
        if drive {
            decoded[1..].to_string()
        } else {
            decoded
        }
    };

    Ok(PathBuf::from(collapse_separators(&decoded)))
}

/// Prozent-Kodierung auflösen. Kodierte Trenner sind ein Fehler — sonst
/// könnte `..%2F..` die Pfadauflösung umgehen, weil der Trenner erst NACH dem
/// Präfixvergleich entstünde. Ungültige Escapes sind ebenfalls ein Fehler
/// (Node: `URIError: URI malformed`).
fn percent_decode(input: &str) -> Result<String, FileUrlError> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let hi = *bytes.get(i + 1).ok_or(FileUrlError::BadPath)?;
        let lo = *bytes.get(i + 2).ok_or(FileUrlError::BadPath)?;
        let value = (hex_value(hi).ok_or(FileUrlError::BadPath)? << 4)
            | hex_value(lo).ok_or(FileUrlError::BadPath)?;
        if value == b'/' || value == b'\\' {
            return Err(FileUrlError::BadPath);
        }
        out.push(value);
        i += 3;
    }
    String::from_utf8(out).map_err(|_| FileUrlError::NotPath)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Mehrfache Trenner zusammenfassen — `path.resolve` in Node tut dasselbe
/// (`//tmp/x` und `/tmp/x` sind derselbe Pfad), `std::path::absolute` nicht.
fn collapse_separators(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_was_sep = false;
    for ch in input.chars() {
        let is_sep = ch == '/' || (cfg!(windows) && ch == '\\');
        if is_sep {
            if last_was_sep {
                continue;
            }
            last_was_sep = true;
            out.push(if cfg!(windows) { '\\' } else { '/' });
        } else {
            last_was_sep = false;
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const APP: &str = "/tmp/mh-nav/ui/index.html";

    #[test]
    fn is_app_url_akzeptiert_die_eigene_datei() {
        assert!(is_app_url("file:///tmp/mh-nav/ui/index.html", APP));
        // `pathToFileURL` kodiert nichts an diesem Pfad, aber `file:` ohne
        // Autorität und mit einfachem Schrägstrich ist derselbe Pfad.
        assert!(is_app_url("file:/tmp/mh-nav/ui/index.html", APP));
        // Trailing slash: `path.resolve` verwirft ihn, also derselbe Pfad.
        assert!(is_app_url("file:///tmp/mh-nav/ui/index.html/", APP));
        // Doppelter Trenner wird zusammengefasst (Node: `path.resolve`).
        assert!(is_app_url("file:///tmp//mh-nav/ui/index.html", APP));
        assert!(is_app_url("file:////tmp/mh-nav/ui/index.html", APP));
        // `..`-Segmente, die wieder bei der App landen, sind kein Ausbruch.
        assert!(is_app_url("file:///tmp/mh-nav/ui/../ui/index.html", APP));
        assert!(is_app_url(
            "file:///tmp/mh-nav/ui/%2e%2e/ui/index.html",
            APP
        ));
    }

    #[test]
    fn is_app_url_loest_prozent_kodierung_auf() {
        // Kodierte Zeichen im Dateinamen (Node: `fileURLToPath` dekodiert).
        assert!(is_app_url("file:///tmp/mh-nav/ui/%69ndex.html", APP));
        assert!(is_app_url(
            "file:///tmp/mh-n%C3%A4v/ui/index.html",
            "/tmp/mh-näv/ui/index.html"
        ));
        assert!(is_app_url(
            "file:///tmp/mit%20leerzeichen/ui/index.html",
            "/tmp/mit leerzeichen/ui/index.html"
        ));
        // `%2e%2e` zählt als `..` und darf NICHT zur App führen.
        assert!(!is_app_url("file:///tmp/mh-nav/ui/%2e%2e/evil.html", APP));
    }

    #[test]
    fn is_app_url_lehnt_ausbruch_und_praefix_kollision_ab() {
        // `..`-Ausbruch über die eigentliche App-Ebene hinaus.
        assert!(!is_app_url("file:///tmp/mh-nav/ui/../evil.html", APP));
        assert!(!is_app_url("file:///tmp/mh-nav/ui/../../etc/passwd", APP));
        // Fremde Datei mit gleichem Namenspräfix (String-Präfix würde greifen).
        assert!(!is_app_url("file:///tmp/mh-nav/ui-evil/index.html", APP));
        assert!(!is_app_url("file:///tmp/mh-nav/ui/evil.html", APP));
        assert!(!is_app_url("file:///tmp/mh-nav/evil.html", APP));
        // Kodierter Trenner: erst nach dem Dekodieren entstünde ein `..`-Sprung.
        assert!(!is_app_url("file:///tmp/mh-nav/ui/..%2Fevil.html", APP));
        assert!(!is_app_url("file:///tmp/mh-nav/ui/index.html%2F", APP));
    }

    #[test]
    fn is_app_url_lehnt_fremde_schemata_und_hosts_ab() {
        for url in [
            "http://127.0.0.1:8080/",
            "https://example.invalid/index.html",
            "about:blank",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "",
            "FILE:///tmp/mh-nav/ui/index.html",
            // Fremder Host = fremder Rechner (UNC), nie die eigene Datei.
            "file://evilhost/tmp/mh-nav/ui/index.html",
            "file:///tmp/mh-nav/%zz.html",
            "file://",
            "file:///",
        ] {
            assert!(!is_app_url(url, APP), "abgelehnt: {url:?}");
        }
        // `localhost` ist der einzige erlaubte Host.
        assert!(is_app_url("file://localhost/tmp/mh-nav/ui/index.html", APP));
    }

    #[test]
    fn is_app_url_value_lehnt_nicht_strings_ab() {
        assert!(is_app_url_value(
            &json!("file:///tmp/mh-nav/ui/index.html"),
            APP
        ));
        for value in [json!(42), json!(null), json!({}), json!([APP]), json!(true)] {
            assert!(!is_app_url_value(&value, APP), "abgelehnt: {value:?}");
        }
        // Ohne App-Pfad (leer) gibt es nichts, womit etwas übereinstimmen könnte.
        assert!(!is_app_url("file:///tmp/mh-nav/ui/index.html", "   "));
    }

    #[test]
    fn file_url_to_path_behaelt_query_nicht_im_pfad() {
        assert_eq!(
            file_url_to_path("file:///tmp/a/index.html?x=1#y").unwrap(),
            PathBuf::from("/tmp/a/index.html")
        );
        // Kodiertes `%3F` ist Teil des Pfads, kein Query-Start.
        assert_eq!(
            file_url_to_path("file:///tmp/a%3Fb.html").unwrap(),
            PathBuf::from("/tmp/a?b.html")
        );
    }
}
