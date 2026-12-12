//! attachments.rs — Anhänge für den Chat einlesen.
//!
//! Port von `electron/attachments.js` (1:1). Zwei Sorten: Text (Charts, Code,
//! CSV, DOCX) wird zu reinem Text, den der Prompt mitbekommt; Bilder werden
//! als dataURL durchgereicht und gehen als `image_url` an den Server. Ob ein
//! Modell Bilder sehen kann, entscheidet der Vision-Projektor (mmproj) — das
//! prüft der Server, nicht dieses Modul.
//!
//! **PDF: bewusst Electron-only** (`extractPdfText` bleibt im JS). Das JS nutzt
//! dafür `pdfjs-dist` (legacy build, ohne Worker); ein Rust-Äquivalent mit
//! derselben Textsemantik gibt es im Dependency-Set nicht. `pdf-extract`
//! (0.12, 62 transitive Crates, Lizenzen durchweg permissiv) wurde geprüft und
//! **verworfen**:
//!
//! * **Andere Textreihenfolge.** Auf denselben Test-PDFs liefert `pdfjs-dist`
//!   „Rechnungsdatum: 5. März 2026“, `pdf-extract` „Rechnu ngsda tu m: 5 . Mä rz
//!   2 0 2 6“ — Kern-/Sperrungsartefakte, die still im Prompt landen. Ein
//!   anderer Extraktor ist keine 1:1-Portierung, sondern ein zweites Verhalten.
//! * **Kein Dekompressionsbudget.** `pdf-extract` entpackt Streams ohne
//!   Obergrenze; eine 408-KB-Datei mit einem 400-MiB-Flate-Stream beendet den
//!   Prozess per `abort` (nicht fangbar). In einem IPC-Handler einer langlebigen
//!   App ist das ein Absturz, kein Fehler — und ohne Eingriff in die Crate lässt
//!   sich kein Limit davorlegen, weil sie intern erneut entpackt.
//!
//! `read_attachment` lehnt PDFs deshalb mit klarer Meldung ab
//! ([`AttachmentError::PdfUnsupported`]), statt still leeren oder entstellten
//! Text zu liefern. `ipc::models::attachments_read` gibt das als
//! `{ name, error }` zurück, die übrigen Anhänge bleiben unberührt. Die Shell
//! (Phase 5) muss das durchreichen: `.pdf` nicht in den Dialogfiltern anbieten
//! ([`dialog_filters`]) oder die Ablehnung sichtbar anzeigen. PDF-Text im
//! Tauri-Build braucht einen eigenen Extraktor (z. B. pdfjs als JS-Sidecar),
//! nicht dieses Modul.
//!
//! Semantik wie im JS-Original:
//!
//! * Endung entscheidet über die Art (`kind_of`); alles Unbekannte wird
//!   abgelehnt, nicht geraten.
//! * Größenlimits: 64 MiB je Datei, 16 MiB je Bild, 120 000 Zeichen Text.
//! * Text wird BOM-erkannt dekodiert (UTF-8, UTF-16LE/BE); sieht der Puffer
//!   binär aus (NUL oder > 10 % Steuerzeichen in den ersten 8 KiB), wird die
//!   Datei abgelehnt.
//! * DOCX wird als ZIP gelesen (`word/document.xml`), das XML zu Text
//!   reduziert. Ein ZIP-Eintrag über 64 MiB wird abgelehnt (Budget, nicht
//!   Vertrauen in den Header).

use std::fmt;
use std::fs;
use std::io::{self, Cursor, Read};
use std::path::Path;
use std::sync::OnceLock;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use regex::Regex;
use serde::Serialize;

/// Maximale Dateigröße für Text-Anhänge (64 MiB).
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Maximale Dateigröße für Bild-Anhänge (16 MiB).
pub const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
/// Maximale Zeichenzahl, die ein Text-Anhang an den Prompt weitergibt.
pub const MAX_TEXT_CHARS: usize = 120_000;

/// Obergrenze für einen einzelnen ZIP-Eintrag (wie im JS hart kodiert).
const MAX_ZIP_ENTRY_BYTES: u64 = 64 * 1024 * 1024;

/// Text-Endungen in der Einfügereihenfolge des JS-`Set` (relevant für
/// `dialog_filters`; `supported_extensions` sortiert selbst).
const TEXT_EXT: [&str; 50] = [
    ".txt",
    ".md",
    ".markdown",
    ".csv",
    ".tsv",
    ".json",
    ".jsonl",
    ".yaml",
    ".yml",
    ".xml",
    ".html",
    ".htm",
    ".log",
    ".ini",
    ".cfg",
    ".conf",
    ".toml",
    ".env",
    ".srt",
    ".vtt",
    ".js",
    ".mjs",
    ".cjs",
    ".ts",
    ".jsx",
    ".tsx",
    ".py",
    ".gd",
    ".c",
    ".h",
    ".cpp",
    ".hpp",
    ".cs",
    ".java",
    ".rs",
    ".go",
    ".rb",
    ".php",
    ".sh",
    ".bash",
    ".ps1",
    ".sql",
    ".css",
    ".scss",
    ".lua",
    ".swift",
    ".kt",
    ".patch",
    ".diff",
    ".tex",
];

/// Bild-Endungen in der Einfügereihenfolge des JS-`Set`.
const IMAGE_EXT: [&str; 6] = [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"];

/// Art des Anhangs, abgeleitet aus der Dateiendung.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Image,
    Text,
    Pdf,
    Docx,
}

impl AttachmentKind {
    /// Wert des `kind`-Feldes im Ergebnis (wie `kindOf()` im JS).
    pub fn as_str(self) -> &'static str {
        match self {
            AttachmentKind::Image => "image",
            AttachmentKind::Text => "text",
            AttachmentKind::Pdf => "pdf",
            AttachmentKind::Docx => "docx",
        }
    }
}

/// Fehler beim Einlesen eines Anhangs.
///
/// Die Meldungen entsprechen 1:1 den `Error`-Texten aus `attachments.js`, weil
/// der Electron-Handler `e.message` unverändert an die Oberfläche gibt.
#[derive(Debug)]
pub enum AttachmentError {
    /// Endung wird nicht unterstützt; `ext` ist leer, wenn keine Endung da ist.
    Unsupported { ext: String },
    /// Pfad ist keine reguläre Datei (Verzeichnis, Gerät, …).
    NotAFile,
    /// Datei überschreitet das Größenlimit (MiB, gerundet wie `Math.round`).
    TooLarge { size_mb: u64, limit_mb: u64 },
    /// Puffer sieht binär aus, ist also kein Text.
    Binary,
    /// PDF-Textextraktion bleibt Electron-only (`pdfjs-dist`, siehe Moduldoc).
    PdfUnsupported,
    /// ZIP-Fehler: kaputter Container, fehlender oder zu großer Eintrag.
    Zip(String),
    /// Dateisystemfehler.
    Io(io::Error),
}

impl AttachmentError {
    fn zip<E: fmt::Display>(err: E) -> Self {
        AttachmentError::Zip(err.to_string())
    }
}

impl fmt::Display for AttachmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AttachmentError::Unsupported { ext } => {
                let ext = if ext.is_empty() { "ohne Endung" } else { ext };
                write!(f, "Nicht unterstützt: {ext}")
            }
            AttachmentError::NotAFile => f.write_str("Kein reguläre Datei"),
            AttachmentError::TooLarge { size_mb, limit_mb } => {
                write!(f, "Datei zu groß ({size_mb} MB, max {limit_mb} MB)")
            }
            AttachmentError::Binary => f.write_str("Datei ist binär, kein Text"),
            AttachmentError::PdfUnsupported => {
                f.write_str("PDF-Anhänge werden von dieser Version noch nicht unterstützt")
            }
            AttachmentError::Zip(message) => f.write_str(message),
            AttachmentError::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for AttachmentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            AttachmentError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for AttachmentError {
    fn from(err: io::Error) -> Self {
        AttachmentError::Io(err)
    }
}

/// Gekürzter Text mit Metriken; `total`/`dropped` zählen UTF-16-Einheiten
/// (`String.length` im JS).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TruncatedText {
    pub text: String,
    pub truncated: bool,
    pub total: usize,
    pub dropped: usize,
}

/// Ergebnis eines Text-Anhangs (Feldnamen wie im JS-Objekt).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextAttachment {
    pub name: String,
    pub ext: String,
    pub kind: String,
    pub bytes: u64,
    pub text: String,
    pub chars: usize,
    pub total_chars: usize,
    pub truncated: bool,
    pub dropped: usize,
}

/// Ergebnis eines Bild-Anhangs; `data_url` ist der fertige `image_url`-Wert.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageAttachment {
    pub name: String,
    pub ext: String,
    pub kind: String,
    pub bytes: u64,
    pub mime: String,
    pub data_url: String,
}

/// Anhang, wie ihn der Renderer erhält.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Attachment {
    Text(TextAttachment),
    Image(ImageAttachment),
}

/// Optionen für [`read_attachment`]; `max_chars` von 0 oder `None` heißt
/// Standardlimit (JS: `opts.maxChars || MAX_TEXT_CHARS`).
#[derive(Debug, Clone, Copy, Default)]
pub struct AttachmentOptions {
    pub max_chars: Option<usize>,
}

/// Ein Datei-Dialog-Filter (Form von Electron `showOpenDialog.filters`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DialogFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

/// Endung kleingeschrieben inklusive Punkt; leer, wenn es keine gibt
/// (`path.extname(...).toLowerCase()`, führender Punkt zählt nicht als Endung).
fn extension_lower(file_path: &Path) -> String {
    file_path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{}", ext.to_lowercase()))
        .unwrap_or_default()
}

/// Art des Anhangs anhand der Endung; `None` für Unbekanntes.
pub fn kind_of(file_path: &Path) -> Option<AttachmentKind> {
    let ext = extension_lower(file_path);
    if IMAGE_EXT.contains(&ext.as_str()) {
        return Some(AttachmentKind::Image);
    }
    if ext == ".pdf" {
        return Some(AttachmentKind::Pdf);
    }
    if ext == ".docx" {
        return Some(AttachmentKind::Docx);
    }
    if TEXT_EXT.contains(&ext.as_str()) {
        return Some(AttachmentKind::Text);
    }
    None
}

/// Endungen, die der Datei-Dialog anbietet (mit Punkt, sortiert).
pub fn supported_extensions() -> Vec<String> {
    let mut all: Vec<String> = TEXT_EXT
        .iter()
        .chain(IMAGE_EXT.iter())
        .copied()
        .map(str::to_string)
        .collect();
    all.push(".pdf".to_string());
    all.push(".docx".to_string());
    all.sort();
    all
}

/// Sieht der Puffer nach Binärdaten aus? NUL-Byte oder viele Steuerzeichen in
/// den ersten 8 KiB (mehr als 10 %).
pub fn looks_binary(buf: &[u8]) -> bool {
    let n = buf.len().min(8192);
    let mut ctrl = 0usize;
    for &b in &buf[..n] {
        if b == 0 {
            return true;
        }
        // Erlaubt sind Tab (0x09), LF (0x0A), CR (0x0D) und alles ab 0x0F.
        if b < 0x09 || (b > 0x0e && b < 0x20) {
            ctrl += 1;
        }
    }
    n > 0 && ctrl as f64 / n as f64 > 0.1
}

fn utf16_le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

fn utf16_be(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Text mit BOM-Erkennung dekodieren (UTF-8, UTF-16LE/BE).
///
/// Ein ungerades UTF-16-Ende wird verworfen (Node ignoriert das letzte Byte
/// beim `utf16le`-Dekodieren; `swap16()` im BE-Zweig würde werfen — hier wird
/// bewusst robust gelesen statt einen Client-Fehler zu werfen).
pub fn decode_text(buf: &[u8]) -> String {
    if buf.len() >= 2 && buf[0] == 0xff && buf[1] == 0xfe {
        return utf16_le(&buf[2..]);
    }
    if buf.len() >= 2 && buf[0] == 0xfe && buf[1] == 0xff {
        return utf16_be(&buf[2..]);
    }
    if buf.len() >= 3 && buf[0] == 0xef && buf[1] == 0xbb && buf[2] == 0xbf {
        return String::from_utf8_lossy(&buf[3..]).into_owned();
    }
    String::from_utf8_lossy(buf).into_owned()
}

/// Text hart auf `limit` UTF-16-Einheiten kürzen und melden, wie viel wegfiel.
///
/// Der Schnitt liegt auf einer Zeichengrenze: ein Surrogatpaar wird nie
/// zerteilt (JS würde dort ein Waisen-Surrogat erzeugen). `dropped` zählt die
/// tatsächlich entfernten UTF-16-Einheiten, nicht `total - limit`.
pub fn truncate_text(text: &str, limit: usize) -> TruncatedText {
    let total = text.encode_utf16().count();
    if total <= limit {
        return TruncatedText {
            text: text.to_string(),
            truncated: false,
            total,
            dropped: 0,
        };
    }
    let mut units = 0usize;
    let mut end = 0usize;
    for (idx, ch) in text.char_indices() {
        let width = ch.len_utf16();
        if units + width > limit {
            break;
        }
        units += width;
        end = idx + ch.len_utf8();
    }
    TruncatedText {
        text: text[..end].to_string(),
        truncated: true,
        total,
        dropped: total - units,
    }
}

struct OfficeRules {
    tab: Regex,
    br: Regex,
    cr: Regex,
    paragraph: Regex,
    tag: Regex,
    numeric_entity: Regex,
    line_break: Regex,
    trailing_space: Regex,
    blank_lines: Regex,
}

fn office_rules() -> &'static OfficeRules {
    static RULES: OnceLock<OfficeRules> = OnceLock::new();
    RULES.get_or_init(|| OfficeRules {
        tab: Regex::new(r"<w:tab[^>]*/>").expect("Tab-Muster"),
        br: Regex::new(r"<w:br[^>]*/>").expect("Zeilenumbruch-Muster"),
        cr: Regex::new(r"<w:cr[^>]*/>").expect("CR-Muster"),
        paragraph: Regex::new(r"</w:p>").expect("Absatz-Muster"),
        tag: Regex::new(r"<[^>]+>").expect("Tag-Muster"),
        // ASCII-Ziffern wie im JS (`\d` wäre in Rust Unicode-weit).
        numeric_entity: Regex::new(r"&#([0-9]+);").expect("Entity-Muster"),
        line_break: Regex::new(r"\r\n?").expect("CRLF-Muster"),
        trailing_space: Regex::new(r"[ \t]+\n").expect("Leerzeichen-Muster"),
        blank_lines: Regex::new(r"\n{3,}").expect("Leerzeilen-Muster"),
    })
}

/// Rohes XML eines Office-Dokuments zu Text (Absätze, Tabs, Entities).
///
/// Reihenfolge der Ersetzungen entspricht `officeXmlToText` im JS: erst
/// Struktur-Tags, dann Entities (`&amp;` zuletzt, damit `&amp;lt;` nicht
/// doppelt dekodiert wird), dann Whitespace-Normalisierung.
pub fn office_xml_to_text(xml: &str) -> String {
    let rules = office_rules();
    let mut out = xml.to_string();
    out = rules.tab.replace_all(&out, "\t").into_owned();
    out = rules.br.replace_all(&out, "\n").into_owned();
    out = rules.cr.replace_all(&out, "\n").into_owned();
    out = rules.paragraph.replace_all(&out, "\n").into_owned();
    out = rules.tag.replace_all(&out, "").into_owned();
    out = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'");
    out = rules
        .numeric_entity
        .replace_all(&out, |caps: &regex::Captures<'_>| {
            let digits = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let value: u32 = digits.parse().unwrap_or(0);
            match char::from_u32(value % 0x10000) {
                Some(ch) => ch.to_string(),
                // Waisen-Surrogat: ein Rust-String kann das nicht tragen.
                None => "\u{fffd}".to_string(),
            }
        })
        .into_owned();
    out = out.replace("&amp;", "&");
    out = rules.line_break.replace_all(&out, "\n").into_owned();
    out = rules.trailing_space.replace_all(&out, "\n").into_owned();
    out = rules.blank_lines.replace_all(&out, "\n\n").into_owned();
    out.trim().to_string()
}

/// Eintrag `name` aus einem ZIP-Puffer als UTF-8-String lesen.
///
/// Wie im JS wird der erste passende Eintrag genommen und vor dem Lesen die
/// deklarierte Größe geprüft. Zusätzlich zählt der tatsächlich gelesene Puffer
/// gegen dasselbe Budget — ein lügender Header läuft so nicht durch.
pub fn read_zip_entry(buf: &[u8], name: &str) -> Result<String, AttachmentError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(buf)).map_err(AttachmentError::zip)?;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(AttachmentError::zip)?;
        if entry.name() != name {
            continue;
        }
        if entry.size() > MAX_ZIP_ENTRY_BYTES {
            return Err(AttachmentError::Zip("Eintrag zu groß".to_string()));
        }
        let mut bytes = Vec::new();
        entry
            .take(MAX_ZIP_ENTRY_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(AttachmentError::zip)?;
        if bytes.len() as u64 > MAX_ZIP_ENTRY_BYTES {
            return Err(AttachmentError::Zip("Eintrag zu groß".to_string()));
        }
        return Ok(String::from_utf8_lossy(&bytes).into_owned());
    }
    Err(AttachmentError::Zip(format!("Eintrag {name} fehlt")))
}

/// MIME-Typ für eine Bild-Endung; unbekannt fällt auf `image/png` zurück.
fn mime_for(ext: &str) -> &'static str {
    match ext {
        ".png" => "image/png",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".webp" => "image/webp",
        ".gif" => "image/gif",
        ".bmp" => "image/bmp",
        _ => "image/png",
    }
}

fn round_mb(bytes: u64) -> u64 {
    (bytes as f64 / 1024.0 / 1024.0).round() as u64
}

/// Datei lesen und in einen Anhang verwandeln.
pub fn read_attachment(
    file_path: &Path,
    opts: AttachmentOptions,
) -> Result<Attachment, AttachmentError> {
    let kind = kind_of(file_path).ok_or_else(|| AttachmentError::Unsupported {
        ext: extension_lower(file_path),
    })?;

    let meta = fs::metadata(file_path)?;
    if !meta.is_file() {
        return Err(AttachmentError::NotAFile);
    }
    let limit = if kind == AttachmentKind::Image {
        MAX_IMAGE_BYTES
    } else {
        MAX_FILE_BYTES
    };
    if meta.len() > limit {
        return Err(AttachmentError::TooLarge {
            size_mb: round_mb(meta.len()),
            limit_mb: round_mb(limit),
        });
    }

    let name = file_path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = extension_lower(file_path);
    let buf = fs::read(file_path)?;
    let file_bytes = buf.len() as u64;

    if kind == AttachmentKind::Image {
        let mime = mime_for(&ext);
        return Ok(Attachment::Image(ImageAttachment {
            name,
            ext,
            kind: kind.as_str().to_string(),
            bytes: file_bytes,
            mime: mime.to_string(),
            data_url: format!("data:{mime};base64,{}", BASE64.encode(&buf)),
        }));
    }

    let raw = match kind {
        AttachmentKind::Text => {
            if looks_binary(&buf) {
                return Err(AttachmentError::Binary);
            }
            decode_text(&buf)
        }
        AttachmentKind::Pdf => return Err(AttachmentError::PdfUnsupported),
        AttachmentKind::Docx => office_xml_to_text(&read_zip_entry(&buf, "word/document.xml")?),
        AttachmentKind::Image => unreachable!("Bilder sind oben bereits zurückgegeben"),
    };

    let char_limit = opts
        .max_chars
        .filter(|value| *value > 0)
        .unwrap_or(MAX_TEXT_CHARS);
    let truncated = truncate_text(&raw, char_limit);
    let chars = truncated.text.encode_utf16().count();
    Ok(Attachment::Text(TextAttachment {
        name,
        ext,
        kind: kind.as_str().to_string(),
        bytes: file_bytes,
        text: truncated.text,
        chars,
        total_chars: truncated.total,
        truncated: truncated.truncated,
        dropped: truncated.dropped,
    }))
}

/// Datei-Dialog-Filter. `mode` `"images"` zeigt nur Bilder (für Modelle ohne
/// Vision-Projektor ist der Bild-Anhang gesperrt), sonst Dokumente + Bilder.
pub fn dialog_filters(mode: &str) -> Vec<DialogFilter> {
    let docs = DialogFilter {
        name: "Dokumente & Text".to_string(),
        extensions: TEXT_EXT
            .iter()
            .copied()
            .chain([".pdf", ".docx"])
            .map(|ext| ext[1..].to_string())
            .collect(),
    };
    let images = DialogFilter {
        name: "Bilder".to_string(),
        extensions: IMAGE_EXT.iter().map(|ext| ext[1..].to_string()).collect(),
    };
    if mode == "images" {
        vec![images]
    } else {
        vec![docs, images]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    /// Frisches Arbeitsverzeichnis pro Test unter `target/test-tmp`.
    fn temp_dir(tag: &str) -> PathBuf {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("attachments-{tag}"));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).expect("Temp-Verzeichnis");
        base
    }

    fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, bytes).expect("Datei schreiben");
        path
    }

    /// ZIP mit genau einem Eintrag im Speicher bauen.
    fn zip_with(name: &str, content: &[u8]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer
            .start_file(name, options)
            .expect("ZIP-Eintrag beginnen");
        writer.write_all(content).expect("ZIP-Eintrag schreiben");
        writer.finish().expect("ZIP abschließen").into_inner()
    }

    #[test]
    fn kind_of_erkennt_alle_arten_und_lehnt_unbekanntes_ab() {
        assert_eq!(kind_of(Path::new("bild.PNG")), Some(AttachmentKind::Image));
        assert_eq!(kind_of(Path::new("notizen.md")), Some(AttachmentKind::Text));
        assert_eq!(kind_of(Path::new("papier.pdf")), Some(AttachmentKind::Pdf));
        assert_eq!(
            kind_of(Path::new("bericht.docx")),
            Some(AttachmentKind::Docx)
        );
        assert_eq!(kind_of(Path::new("archiv.zip")), None);
        assert_eq!(kind_of(Path::new("ohne_endung")), None);
        assert_eq!(kind_of(Path::new(".bashrc")), None);
    }

    #[test]
    fn unterstuetzte_endungen_enthalten_pdf_docx_und_bilder_sortiert() {
        let list = supported_extensions();
        assert!(list.contains(&".pdf".to_string()));
        assert!(list.contains(&".docx".to_string()));
        assert!(list.contains(&".png".to_string()));
        assert!(list.contains(&".tsx".to_string()));
        // 50 Textendungen + 6 Bildendungen + pdf/docx.
        assert_eq!(list.len(), 58);
        let mut sorted = list.clone();
        sorted.sort();
        assert_eq!(list, sorted);
        // Jede angebotene Endung ist auch erkennbar.
        for ext in &list {
            assert!(
                kind_of(Path::new(&format!("datei{ext}"))).is_some(),
                "Endung nicht erkannt: {ext}"
            );
        }
    }

    #[test]
    fn looks_binary_erkennt_nul_bytes_und_steuerzeichenflut() {
        assert!(!looks_binary(b""));
        assert!(!looks_binary("Hallo Welt\nZeile 2\tTab".as_bytes()));
        assert!(looks_binary(b"Hallo\0Welt"));
        // 20 % Steuerzeichen (0x01) in den ersten 8 KiB ⇒ binär.
        let mut mixed = vec![b'a'; 80];
        mixed.extend_from_slice(&[0x01; 20]);
        assert!(looks_binary(&mixed));
        // Wenige Steuerzeichen unter der 10-%-Schwelle ⇒ kein Binär.
        let mut few = vec![b'a'; 95];
        few.extend_from_slice(&[0x01; 5]);
        assert!(!looks_binary(&few));
        // Nur die ersten 8192 Bytes zählen.
        let mut late = vec![b'a'; 8192];
        late.extend_from_slice(&[0x01; 100]);
        assert!(!looks_binary(&late));
    }

    #[test]
    fn decode_text_erkennt_utf8_und_beide_utf16_boms() {
        assert_eq!(decode_text("Grüße".as_bytes()), "Grüße");

        let mut utf8_bom = vec![0xef, 0xbb, 0xbf];
        utf8_bom.extend_from_slice("Grüße".as_bytes());
        assert_eq!(decode_text(&utf8_bom), "Grüße");

        let mut le = vec![0xff, 0xfe];
        for unit in "Grüße".encode_utf16() {
            le.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_text(&le), "Grüße");

        let mut be = vec![0xfe, 0xff];
        for unit in "Grüße".encode_utf16() {
            be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode_text(&be), "Grüße");
    }

    #[test]
    fn decode_text_ersetzt_kaputte_utf8_bytes() {
        assert_eq!(decode_text(&[b'a', 0xff, b'b']), "a\u{fffd}b");
    }

    #[test]
    fn truncate_text_laesst_kurze_texte_unveraendert() {
        let result = truncate_text("Hallo", 10);
        assert_eq!(result.text, "Hallo");
        assert!(!result.truncated);
        assert_eq!(result.total, 5);
        assert_eq!(result.dropped, 0);
        // Limit genau getroffen ist noch keine Kürzung.
        let exact = truncate_text("Hallo", 5);
        assert!(!exact.truncated);
        assert_eq!(exact.text, "Hallo");
    }

    #[test]
    fn truncate_text_kuerzt_auf_limit_und_meldet_verlust() {
        let result = truncate_text("Hallo Welt", 5);
        assert_eq!(result.text, "Hallo");
        assert!(result.truncated);
        assert_eq!(result.total, 10);
        assert_eq!(result.dropped, 5);
    }

    #[test]
    fn truncate_text_zaehlt_utf16_einheiten_wie_javascript() {
        // "😀" ist in UTF-16 zwei Einheiten; ein Schnitt mitten im Paar wird
        // auf die Zeichengrenze zurückgezogen.
        let result = truncate_text("😀😀", 3);
        assert_eq!(result.text, "😀");
        assert!(result.truncated);
        assert_eq!(result.total, 4);
        assert_eq!(result.dropped, 2);
        // Umlaute sind je eine Einheit.
        let umlaut = truncate_text("äöü", 2);
        assert_eq!(umlaut.text, "äö");
        assert_eq!(umlaut.dropped, 1);
    }

    #[test]
    fn office_xml_uebersetzt_struktur_tabs_und_entities() {
        let xml = "<w:p><w:r><w:t>Hallo</w:t></w:r><w:tab/><w:r><w:t>Welt</w:t></w:r></w:p>\
<w:p><w:r><w:t>&amp;lt;keep</w:t></w:r><w:br/><w:r><w:t>a &amp; b &lt;c&gt; &quot;d&quot; &#65;</w:t></w:r></w:p>";
        let text = office_xml_to_text(xml);
        // `&amp;lt;` wird erst zu `&lt;` — die &lt;-Ersetzung lief vorher,
        // also bleibt es sichtbar als Entities-Quelltext (wie im JS).
        assert_eq!(text, "Hallo\tWelt\n&lt;keep\na & b <c> \"d\" A");
    }

    #[test]
    fn office_xml_normalisiert_whitespace_und_leerzeilen() {
        let xml = "<w:p><w:r><w:t>eins </w:t></w:r></w:p><w:p></w:p><w:p></w:p><w:p><w:r><w:t>zwei</w:t></w:r></w:p>";
        assert_eq!(office_xml_to_text(xml), "eins\n\nzwei");
        assert_eq!(office_xml_to_text("  <w:p/>  "), "");
    }

    #[test]
    fn read_zip_entry_liefert_den_angefragten_eintrag() {
        let buf = zip_with("word/document.xml", b"<w:p>Text</w:p>");
        assert_eq!(
            read_zip_entry(&buf, "word/document.xml").expect("Eintrag"),
            "<w:p>Text</w:p>"
        );
    }

    #[test]
    fn read_zip_entry_meldet_fehlenden_eintrag() {
        let buf = zip_with("word/document.xml", b"x");
        let err = read_zip_entry(&buf, "word/styles.xml").expect_err("fehlt");
        assert_eq!(err.to_string(), "Eintrag word/styles.xml fehlt");
    }

    #[test]
    fn read_zip_entry_lehnt_kaputten_container_ab() {
        let err = read_zip_entry(b"kein zip", "word/document.xml").expect_err("kaputt");
        assert!(matches!(err, AttachmentError::Zip(_)), "{err}");
    }

    #[test]
    fn read_zip_entry_lehnt_zu_grosse_eintraege_ab() {
        let content = vec![b'a'; (MAX_ZIP_ENTRY_BYTES + 1) as usize];
        let buf = zip_with("word/document.xml", &content);
        let err = read_zip_entry(&buf, "word/document.xml").expect_err("zu groß");
        assert_eq!(err.to_string(), "Eintrag zu groß");
    }

    #[test]
    fn read_attachment_liest_textdatei_mit_metriken() {
        let dir = temp_dir("text");
        let path = write_file(&dir, "notizen.txt", "Hallo Welt".as_bytes());
        let attachment = read_attachment(&path, AttachmentOptions::default()).expect("Text");
        let Attachment::Text(text) = attachment else {
            panic!("Text erwartet");
        };
        assert_eq!(text.name, "notizen.txt");
        assert_eq!(text.ext, ".txt");
        assert_eq!(text.kind, "text");
        assert_eq!(text.bytes, 10);
        assert_eq!(text.text, "Hallo Welt");
        assert_eq!(text.chars, 10);
        assert_eq!(text.total_chars, 10);
        assert!(!text.truncated);
        assert_eq!(text.dropped, 0);
    }

    #[test]
    fn read_attachment_kuerzt_text_auf_max_chars() {
        let dir = temp_dir("maxchars");
        let path = write_file(&dir, "notizen.txt", "Hallo Welt".as_bytes());
        let attachment =
            read_attachment(&path, AttachmentOptions { max_chars: Some(4) }).expect("Text");
        let Attachment::Text(text) = attachment else {
            panic!("Text erwartet");
        };
        assert_eq!(text.text, "Hall");
        assert!(text.truncated);
        assert_eq!(text.chars, 4);
        assert_eq!(text.total_chars, 10);
        assert_eq!(text.dropped, 6);
    }

    #[test]
    fn read_attachment_liefert_bild_als_datenurl() {
        let dir = temp_dir("bild");
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        let path = write_file(&dir, "bild.png", &png);
        let attachment = read_attachment(&path, AttachmentOptions::default()).expect("Bild");
        let Attachment::Image(image) = attachment else {
            panic!("Bild erwartet");
        };
        assert_eq!(image.name, "bild.png");
        assert_eq!(image.ext, ".png");
        assert_eq!(image.kind, "image");
        assert_eq!(image.bytes, 8);
        assert_eq!(image.mime, "image/png");
        assert_eq!(image.data_url, "data:image/png;base64,iVBORw0KGgo=");
    }

    #[test]
    fn read_attachment_lehnt_binaerdatei_als_text_ab() {
        let dir = temp_dir("binaer");
        let path = write_file(&dir, "kaputt.txt", b"Text\0mit NUL");
        let err = read_attachment(&path, AttachmentOptions::default()).expect_err("binär");
        assert_eq!(err.to_string(), "Datei ist binär, kein Text");
    }

    #[test]
    fn read_attachment_liest_docx_aus_dem_zip() {
        let dir = temp_dir("docx");
        let xml =
            b"<w:p><w:r><w:t>Bericht</w:t></w:r></w:p><w:p><w:r><w:t>Zeile 2</w:t></w:r></w:p>";
        let path = write_file(&dir, "bericht.docx", &zip_with("word/document.xml", xml));
        let attachment = read_attachment(&path, AttachmentOptions::default()).expect("DOCX");
        let Attachment::Text(text) = attachment else {
            panic!("Text erwartet");
        };
        assert_eq!(text.kind, "docx");
        assert_eq!(text.text, "Bericht\nZeile 2");
        assert_eq!(text.chars, 15);
        assert!(!text.truncated);
    }

    #[test]
    fn read_attachment_lehnt_pdf_mit_klarer_meldung_ab() {
        let dir = temp_dir("pdf");
        let path = write_file(&dir, "papier.pdf", b"%PDF-1.4\n");
        let err = read_attachment(&path, AttachmentOptions::default()).expect_err("PDF");
        assert!(matches!(err, AttachmentError::PdfUnsupported));
        assert!(err.to_string().contains("PDF"));
    }

    #[test]
    fn read_attachment_lehnt_unbekannte_und_fehlende_endung_ab() {
        let dir = temp_dir("unbekannt");
        let path = write_file(&dir, "archiv.zip", b"PK");
        let err = read_attachment(&path, AttachmentOptions::default()).expect_err("unbekannt");
        assert_eq!(err.to_string(), "Nicht unterstützt: .zip");

        let ohne = write_file(&dir, "ohne_endung", b"x");
        let err = read_attachment(&ohne, AttachmentOptions::default()).expect_err("ohne Endung");
        assert_eq!(err.to_string(), "Nicht unterstützt: ohne Endung");
    }

    #[test]
    fn read_attachment_lehnt_verzeichnis_ab() {
        let dir = temp_dir("verzeichnis");
        let sub = dir.join("unterordner.txt");
        fs::create_dir_all(&sub).expect("Verzeichnis");
        let err = read_attachment(&sub, AttachmentOptions::default()).expect_err("Verzeichnis");
        assert_eq!(err.to_string(), "Kein reguläre Datei");
    }

    #[test]
    fn read_attachment_lehnt_zu_grosse_bilder_ab() {
        let dir = temp_dir("zugross");
        let path = dir.join("riesig.png");
        // Sparse-Datei: nur die Größe zählt.
        let file = fs::File::create(&path).expect("Datei");
        file.set_len(MAX_IMAGE_BYTES + 1).expect("Größe setzen");
        let err = read_attachment(&path, AttachmentOptions::default()).expect_err("zu groß");
        assert_eq!(err.to_string(), "Datei zu groß (16 MB, max 16 MB)");
    }

    #[test]
    fn read_attachment_meldet_fehlende_datei_als_io_fehler() {
        let dir = temp_dir("fehlt");
        let err = read_attachment(&dir.join("gibtsnicht.txt"), AttachmentOptions::default())
            .expect_err("fehlt");
        assert!(matches!(err, AttachmentError::Io(_)), "{err}");
    }

    #[test]
    fn dialog_filters_zeigt_je_modus_die_richtigen_endungen() {
        let bilder = dialog_filters("images");
        assert_eq!(bilder.len(), 1);
        assert_eq!(bilder[0].name, "Bilder");
        assert_eq!(
            bilder[0].extensions,
            vec!["png", "jpg", "jpeg", "webp", "gif", "bmp"]
        );

        let beide = dialog_filters("any");
        assert_eq!(beide.len(), 2);
        assert_eq!(beide[0].name, "Dokumente & Text");
        assert_eq!(beide[0].extensions.len(), 52);
        assert_eq!(beide[0].extensions[0], "txt");
        assert_eq!(beide[0].extensions[50], "pdf");
        assert_eq!(beide[0].extensions[51], "docx");
        assert_eq!(beide[1].name, "Bilder");
        // Endungen ohne führenden Punkt, wie im JS (`e.slice(1)`).
        assert!(beide[0].extensions.iter().all(|ext| !ext.starts_with('.')));
    }

    #[test]
    fn anhang_serialisiert_mit_camelcase_feldern() {
        let attachment = Attachment::Text(TextAttachment {
            name: "a.txt".to_string(),
            ext: ".txt".to_string(),
            kind: "text".to_string(),
            bytes: 3,
            text: "abc".to_string(),
            chars: 3,
            total_chars: 3,
            truncated: false,
            dropped: 0,
        });
        let value = serde_json::to_value(&attachment).expect("JSON");
        assert_eq!(value["kind"], "text");
        assert_eq!(value["totalChars"], 3);
        assert!(value.get("dataUrl").is_none());
    }
}
