//! `logger.js` — optionales, rotierendes Debug-Log.
//!
//! Standardmaessig inaktiv: Erst `configure(debug, dir)` schaltet das Schreiben
//! ein. Dann landet jede Zeile zusaetzlich zur Konsole in
//!
//! ```text
//! <dir>/logs/modelharbor-debug.log   (bei > 150 KB -> .old)
//! ```
//!
//! Zwei Verhaltensdetails sind bewusst 1:1 uebernommen:
//!
//! * Rotation passiert **nicht nur beim Start**, sondern auch mitten im Betrieb,
//!   sobald der gezaehlte Schreibstand das Limit ueberschreitet.
//! * Es werden niemals Secrets/Tokens/API-Keys geloggt — das Modul schreibt
//!   ausschliesslich, was ihm uebergeben wird.
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::benchmarks::iso_from_millis;

/// Grenze aus `logger.js`: 150 KB.
pub const MAX_LOG_BYTES: u64 = 150 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    /// Kleinbuchstabe wie in JS (`level`), fuer die Konsolenzeile.
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }
}

/// Ein Logger mit eigenem Zustand; die App haelt einen, Tests beliebig viele.
pub struct Logger {
    debug_enabled: bool,
    log_path: Option<PathBuf>,
    written: u64,
    /// `console.log`-Spiegel aus JS; in Tests abschaltbar.
    console: bool,
}

impl Default for Logger {
    fn default() -> Self {
        Self::new()
    }
}

impl Logger {
    pub fn new() -> Self {
        Logger {
            debug_enabled: false,
            log_path: None,
            written: 0,
            console: true,
        }
    }

    pub fn with_console(mut self, on: bool) -> Self {
        self.console = on;
        self
    }

    /// Aktiviert/konfiguriert das Logging; restart-fest (Groesse der vorhandenen
    /// Datei wird als Schreibstand uebernommen).
    pub fn configure(&mut self, debug: bool, dir: Option<&Path>) -> &mut Self {
        self.debug_enabled = debug;
        self.log_path = dir.map(|d| d.join("logs").join("modelharbor-debug.log"));
        self.written = self.size();
        if self.log_path.is_some() {
            self.rotate();
        }
        self
    }

    pub fn debug_enabled(&self) -> bool {
        self.debug_enabled
    }

    pub fn log_path(&self) -> Option<&Path> {
        self.log_path.as_deref()
    }

    fn size(&self) -> u64 {
        match &self.log_path {
            Some(path) => fs::metadata(path).map(|m| m.len()).unwrap_or(0),
            None => 0,
        }
    }

    fn rotate(&mut self) {
        if let Some(path) = &self.log_path {
            let oversized = fs::metadata(path)
                .map(|m| m.len() > MAX_LOG_BYTES)
                .unwrap_or(false);
            if oversized {
                let mut old = path.clone().into_os_string();
                old.push(".old");
                if fs::rename(path, PathBuf::from(old)).is_ok() {
                    self.written = 0;
                }
            }
        }
    }

    fn write(&mut self, level: Level, msg: &str) {
        let ts = iso_now();
        let line = format!("[{ts}] {} {msg}\n", level.as_str().to_uppercase());

        // Konsole nur im Debug-Modus und nur fuer relevante Stufen.
        if self.debug_enabled && self.console && matches!(level, Level::Debug | Level::Error) {
            eprintln!("[{ts} {}] {msg}", level.as_str());
        }

        if !self.debug_enabled {
            return;
        }
        let Some(path) = self.log_path.clone() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let appended = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut file| file.write_all(line.as_bytes()));
        if appended.is_err() {
            return;
        }
        // Auch waehrend der Laufzeit rotieren, nicht nur beim App-Start — sonst
        // waechst die Datei in einer langen Sitzung unbegrenzt.
        self.written += line.len() as u64;
        if self.written > MAX_LOG_BYTES {
            self.rotate();
        }
    }

    pub fn debug(&mut self, msg: &str) {
        if self.debug_enabled {
            self.write(Level::Debug, msg);
        }
    }

    pub fn info(&mut self, msg: &str) {
        if self.debug_enabled {
            self.write(Level::Info, msg);
        }
    }

    pub fn warn(&mut self, msg: &str) {
        if self.debug_enabled {
            self.write(Level::Warn, msg);
        }
    }

    /// Wie `error(msg, err)` in JS: ein `detail` (Stack/Meldung) wird mit
    /// ` :: ` angehaengt.
    pub fn error(&mut self, msg: &str, detail: Option<&str>) {
        if !self.debug_enabled {
            return;
        }
        let line = match detail {
            Some(detail) => format!("{msg} :: {detail}"),
            None => msg.to_string(),
        };
        self.write(Level::Error, &line);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Frisches Arbeitsverzeichnis pro Test unter `target/test-tmp`.
    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn rotation_happens_while_running_not_only_at_start() {
        // 1:1 der JS-Fall: 1200 Zeilen a 200 Zeichen (~240 KB) sprengen 150 KB.
        let dir = scratch("logging-runtime-rotation");
        let log_path = dir.join("logs").join("modelharbor-debug.log");
        let line = "x".repeat(200);
        let mut logger = Logger::new().with_console(false);
        logger.configure(true, Some(&dir));
        for _ in 0..1200 {
            logger.debug(&line);
        }
        let mut old = log_path.clone().into_os_string();
        old.push(".old");
        assert!(
            PathBuf::from(&old).exists(),
            "Rotation muss eine .old-Datei erzeugen"
        );
        let size = fs::metadata(&log_path).map(|m| m.len()).unwrap_or(u64::MAX);
        assert!(
            size <= MAX_LOG_BYTES,
            "aktuelle Logdatei bleibt unter dem Limit, war {size}"
        );
        logger.configure(false, None);
    }

    #[test]
    fn nothing_is_written_while_debug_is_off() {
        let dir = scratch("logging-off");
        let mut logger = Logger::new().with_console(false);
        logger.configure(false, Some(&dir));
        logger.debug("geheim");
        logger.info("geheim");
        logger.warn("geheim");
        logger.error("geheim", Some("stack"));
        assert!(!dir.join("logs").exists(), "ohne Debug-Modus kein Logfile");
    }

    #[test]
    fn configure_rotates_an_oversized_file_right_away() {
        let dir = scratch("logging-config-rotation");
        let log_path = dir.join("logs").join("modelharbor-debug.log");
        fs::create_dir_all(log_path.parent().unwrap()).expect("logs dir");
        fs::write(&log_path, vec![b'x'; MAX_LOG_BYTES as usize + 1]).expect("vorbefuellen");

        let mut logger = Logger::new().with_console(false);
        logger.configure(true, Some(&dir));

        let mut old = log_path.clone().into_os_string();
        old.push(".old");
        assert!(
            PathBuf::from(&old).exists(),
            "grosse Datei wird beim Start weggeraeumt"
        );
        assert!(
            !log_path.exists(),
            "die neue Datei entsteht erst beim ersten Schreiben"
        );
    }

    #[test]
    fn existing_size_counts_towards_the_limit() {
        // Kurz unter dem Limit: schon wenige Zeilen muessen die Rotation ausloesen.
        let dir = scratch("logging-existing-size");
        let log_path = dir.join("logs").join("modelharbor-debug.log");
        fs::create_dir_all(log_path.parent().unwrap()).expect("logs dir");
        fs::write(&log_path, vec![b'x'; MAX_LOG_BYTES as usize - 10]).expect("vorbefuellen");

        let mut logger = Logger::new().with_console(false);
        logger.configure(true, Some(&dir));
        logger.debug("x");

        let mut old = log_path.clone().into_os_string();
        old.push(".old");
        assert!(PathBuf::from(&old).exists(), "Rotation bei laufender Datei");
    }

    #[test]
    fn error_appends_the_detail_after_a_separator() {
        let dir = scratch("logging-error-detail");
        let log_path = dir.join("logs").join("modelharbor-debug.log");
        let mut logger = Logger::new().with_console(false);
        logger.configure(true, Some(&dir));
        logger.error("Download kaputt", Some("Error: ECONNRESET"));
        let text = read(&log_path);
        assert!(
            text.contains("] ERROR Download kaputt :: Error: ECONNRESET\n"),
            "Zeile war: {text}"
        );
    }

    #[test]
    fn levels_are_written_uppercase_with_iso_timestamp() {
        let dir = scratch("logging-levels");
        let log_path = dir.join("logs").join("modelharbor-debug.log");
        let mut logger = Logger::new().with_console(false);
        logger.configure(true, Some(&dir));
        logger.info("start");
        logger.warn("vorsicht");
        let lines: Vec<String> = read(&log_path).lines().map(str::to_string).collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("] INFO start"), "war: {}", lines[0]);
        assert!(lines[1].contains("] WARN vorsicht"), "war: {}", lines[1]);
        // Zeitstempelformat: [2026-12-11T19:53:12.774Z] — 24 Zeichen wie `toISOString()`.
        let ts = lines[0]
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .map(|(ts, _)| ts.to_string())
            .expect("Timestamp in eckigen Klammern");
        assert_eq!(ts.len(), 24, "ISO mit Millisekunden: {ts}");
        assert!(ts.ends_with('Z'), "UTC-Kennung fehlt: {ts}");
        assert_eq!(ts.as_bytes()[19], b'.', "Millisekunden fehlen: {ts}");
    }

    #[test]
    fn reconfigure_without_dir_stops_writing() {
        let dir = scratch("logging-reconfigure");
        let log_path = dir.join("logs").join("modelharbor-debug.log");
        let mut logger = Logger::new().with_console(false);
        logger.configure(true, Some(&dir));
        logger.info("erste");
        logger.configure(false, None);
        logger.info("zweite");
        let text = read(&log_path);
        assert!(text.contains("erste"));
        assert!(
            !text.contains("zweite"),
            "nach dem Abschalten keine Zeile mehr"
        );
    }
}
