//! Sicheres Entpacken von Backend-Archiven — Port von `extractArchiveSafe`,
//! `extractZipSafe` und `assertTarBudget` aus `electron/backends.js`.
//!
//! Ein Archiv kommt von einem fremden Server; jeder Eintragsname ist damit
//! feindliche Eingabe. Drei Zusagen gelten hier hart:
//!
//! 1. **Containment** — es wird nur unterhalb des Zielordners geschrieben.
//!    Absolute Namen, `..`-Komponenten und Laufwerks-Präfixe sind Fehler, keine
//!    Warnung.
//! 2. **Budgets** — Gesamtgröße und Eintragszahl sind begrenzt, damit ein
//!    komprimierter Sprengsatz (Zip-Bomb) die Platte nicht füllt. Bei ZIP wird
//!    doppelt geprüft: gegen die deklarierte Größe *und* gegen die tatsächlich
//!    geschriebenen Bytes — ein Header, der lügt, kommt so nicht durch.
//! 3. **Keine Sonderdateien** — ZIP-Symlinks werden abgelehnt; tar-Links nur,
//!    wenn sie relativ sind und im Zielordner bleiben. Geräte, FIFOs und
//!    Hardlinks sind immer Fehler.
//!
//! ## Abgleich mit `test/zip-security.test.js`
//!
//! | JS-Zusicherung | Rust-Test |
//! | --- | --- |
//! | `extractZipSafe entpackt normale Dateien und Verzeichnisse` | `zip_extracts_regular_files` |
//! | dito, Verzeichniseinträge (`name/`) ohne Datei | `zip_creates_directories_for_directory_entries` |
//! | `lehnt Pfad-Traversal (../) ab` | `zip_rejects_traversal_and_absolute` |
//! | `lehnt absolute Pfade ab` | `zip_rejects_traversal_and_absolute` |
//! | `lehnt Symlink-Einträge ab` (Meldung enthält „Symlink") | `zip_rejects_symlink_entries` (`ArchiveError::Symlink`, Key `error.archiveSymlink`) |
//! | `lehnt doppelte Slashes mit Aufstieg ab` | `zip_rejects_double_slash_traversal` |
//!
//! Zusätzlich abgesichert, weil das Original es nur der Bibliothek überlässt:
//! nur `Stored`/`Deflate` erlaubt (`zip_allows_deflate_and_rejects_unknown_method`),
//! Budgets (`zip_enforces_byte_budget_even_with_lying_header`,
//! `zip_enforces_entry_budget`), leere Pfadsegmente (`zip_rejects_empty_path_segments`),
//! Ausführbar-Bit statt setuid
//! (`zip_preserves_executable_bit`), kaputte Archive als `Err` statt Panic
//! (`corrupt_archives_are_errors_not_panics`) und die Endungs-Auswahl
//! (`zip_extract_dispatches_on_extension`).
//!
//! Abweichung zum JS: dort setzt erst `installBackend` per Namens-Heuristik
//! (`llama-*`, `.so`) `0o755`. Hier übernimmt [`extract_zip`] das Ausführbar-Bit
//! des Eintrags selbst (nur `0o111`, nie setuid/setgid/sticky) — dieselbe
//! Endwirkung, aber ohne Namensraten. tar-Modi bleiben wie im Original beim
//! Standard-Umask (`preserve_permissions(false)`).

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;

/// 16 GiB entpackt — echte CUDA/ROCm-Builds passen, Sprengsätze nicht.
pub const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// Backend-Archive haben ein paar hundert Einträge, nie 20 000.
pub const MAX_ENTRIES: u64 = 20_000;

/// Grenzen für ein einzelnes Archiv.
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub max_total_bytes: u64,
    pub max_entries: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Budget {
            max_total_bytes: MAX_TOTAL_BYTES,
            max_entries: MAX_ENTRIES,
        }
    }
}

impl Budget {
    pub fn new(max_total_bytes: u64, max_entries: u64) -> Self {
        Budget {
            max_total_bytes,
            max_entries,
        }
    }
}

/// Fehler beim Entpacken. Trägt einen i18n-Key plus die Werte, die der Key
/// einsetzt — keine fertigen Anzeigetexte.
#[derive(Debug)]
pub enum ArchiveError {
    /// `error.archiveTooLarge` mit `{limit}`
    TooLarge { limit: String },
    /// `error.archiveTooManyEntries` mit `{max}`
    TooManyEntries { max: u64 },
    /// `error.archiveUnsupportedMethod` mit `{method}`
    UnsupportedMethod { method: u16 },
    /// `error.archiveUnsupported` mit `{name}`
    Unsupported { name: String },
    /// `error.archiveSymlink` mit `{entry}`
    Symlink { entry: String },
    /// `error.archiveEntryType` mit `{entry}` — Gerät, FIFO, Hardlink, …
    EntryType { entry: String },
    /// `error.archivePathEscape` mit `{entry}`
    Escape { entry: String },
    /// `error.archiveFailed` mit `{reason}`
    Io(io::Error),
}

impl ArchiveError {
    /// i18n-Key für die Oberfläche.
    pub fn key(&self) -> &'static str {
        match self {
            ArchiveError::TooLarge { .. } => "error.archiveTooLarge",
            ArchiveError::TooManyEntries { .. } => "error.archiveTooManyEntries",
            ArchiveError::UnsupportedMethod { .. } => "error.archiveUnsupportedMethod",
            ArchiveError::Unsupported { .. } => "error.archiveUnsupported",
            ArchiveError::Symlink { .. } => "error.archiveSymlink",
            ArchiveError::EntryType { .. } => "error.archiveEntryType",
            ArchiveError::Escape { .. } => "error.archivePathEscape",
            ArchiveError::Io(_) => "error.archiveFailed",
        }
    }

    /// Parameter für die Übersetzung; nur die, die der Key verlangt.
    pub fn detail(&self) -> Vec<(&'static str, String)> {
        match self {
            ArchiveError::TooLarge { limit } => vec![("limit", limit.clone())],
            ArchiveError::TooManyEntries { max } => vec![("max", max.to_string())],
            ArchiveError::UnsupportedMethod { method } => vec![("method", method.to_string())],
            ArchiveError::Unsupported { name } => vec![("name", name.clone())],
            ArchiveError::Symlink { entry } | ArchiveError::EntryType { entry } => {
                vec![("entry", entry.clone())]
            }
            ArchiveError::Escape { entry } => vec![("entry", entry.clone())],
            ArchiveError::Io(err) => vec![("reason", err.to_string())],
        }
    }

    fn too_large(budget: &Budget) -> Self {
        // Wie im JS: gerundeter GB-Wert im Textbaustein.
        ArchiveError::TooLarge {
            limit: format!(
                "{} GB",
                (budget.max_total_bytes as f64 / 1_073_741_824.0).round() as u64
            ),
        }
    }
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.key())?;
        for (name, value) in self.detail() {
            write!(f, " {}={}", name, value)?;
        }
        Ok(())
    }
}

impl std::error::Error for ArchiveError {}

impl From<io::Error> for ArchiveError {
    fn from(err: io::Error) -> Self {
        ArchiveError::Io(err)
    }
}

/// Das entpackte Ergebnis — Zielordner plus die Bytes, die wirklich auf Platte
/// gelandet sind (nützlich für Logs und Tests).
#[derive(Debug, Clone)]
pub struct Extracted {
    pub dir: PathBuf,
    pub bytes: u64,
    pub entries: u64,
}

/// Entpackt `.zip`, `.tar`, `.tar.gz` oder `.tgz` nach `target`. Andere Endungen
/// sind ein Fehler — geraten wird nicht.
pub fn extract(archive: &Path, target: &Path, budget: Budget) -> Result<Extracted, ArchiveError> {
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.ends_with(".zip") {
        return extract_zip(archive, target, budget);
    }
    if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        return extract_tar_gz(archive, target, budget);
    }
    if name.ends_with(".tar") {
        return extract_tar(archive, target, budget);
    }
    Err(ArchiveError::Unsupported {
        name: archive
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    })
}

/// ZIP entpacken. Zählt selbst mit, statt dem Header zu glauben.
pub fn extract_zip(
    archive: &Path,
    target: &Path,
    budget: Budget,
) -> Result<Extracted, ArchiveError> {
    let file = File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file).map_err(map_zip)?;
    let root = prepare_target(target)?;

    let declared_entries = zip.len() as u64;
    if declared_entries > budget.max_entries {
        return Err(ArchiveError::TooManyEntries {
            max: budget.max_entries,
        });
    }

    let mut written = 0u64;
    let mut entries = 0u64;
    for index in 0..zip.len() {
        // Metadaten aus `by_index_raw`: `by_index` baut sofort den Dekompressor
        // und bricht bei einer fremden Methode (z. B. Bzip2) mit einem
        // generischen Zip-Fehler ab — dann lässt sich die Methode nicht mehr
        // benennen und die Meldung wäre „Archiv kaputt" statt
        // `error.archiveUnsupportedMethod`.
        let (name, unix_mode, method, declared, is_dir) = {
            let meta = zip.by_index_raw(index).map_err(map_zip)?;
            (
                meta.name().to_string(),
                meta.unix_mode(),
                meta.compression(),
                meta.size(),
                meta.is_dir(),
            )
        };
        entries += 1;

        // Symlinks sind im ZIP-Port nicht erlaubt (wie im JS).
        if is_symlink_mode(unix_mode) {
            return Err(ArchiveError::Symlink { entry: name });
        }
        let dest = join_within(&root, &name)?;

        if is_dir {
            fs::create_dir_all(&dest)?;
            continue;
        }

        // Nur Store (0) und Deflate (8) — alles andere (Bzip2, AES, …) ablehnen.
        if !matches!(
            method,
            zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
        ) {
            return Err(ArchiveError::UnsupportedMethod {
                method: compression_id(method),
            });
        }
        // Billige Prüfung gegen die deklarierte Größe …
        if written.saturating_add(declared) > budget.max_total_bytes {
            return Err(ArchiveError::too_large(&budget));
        }

        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut entry = zip.by_index(index).map_err(map_zip)?;
        // … und die harte Prüfung gegen die Bytes, die tatsächlich ankommen.
        let bytes = copy_limited(&mut entry, &dest, written, &budget)?;
        written += bytes;
        apply_entry_mode(&dest, unix_mode);
    }

    Ok(Extracted {
        dir: target.to_path_buf(),
        bytes: written,
        entries,
    })
}

/// tar entpacken: erst Budget aus den Headern, dann Eintrag für Eintrag.
pub fn extract_tar(
    archive: &Path,
    target: &Path,
    budget: Budget,
) -> Result<Extracted, ArchiveError> {
    let (_total, count) = assert_tar_budget(archive, budget)?;
    unpack_tar(File::open(archive)?, target, budget, count)
}

/// gzip-tar entpacken (`.tar.gz`, `.tgz`) — dieselben Zusagen wie [`extract_tar`].
///
/// Die Dekompression ist ein reiner Reader davor: Budget, Containment und die
/// link-Regeln laufen unverändert über den entpackten Strom. Backend- und
/// uv-Archive kommen auf Linux/macOS als `.tar.gz`; ohne diesen Schritt würde
/// der tar-Header über komprimierte Bytes gelesen und das Archiv als kaputt
/// gemeldet. Zwei Durchläufe wie im Original (`assertTarBudget` prüft vor dem
/// Entpacken) — der Budget-Check liest dabei seinen eigenen Decoder.
pub fn extract_tar_gz(
    archive: &Path,
    target: &Path,
    budget: Budget,
) -> Result<Extracted, ArchiveError> {
    let (_total, count) = assert_tar_budget_gz(archive, budget)?;
    unpack_tar(GzDecoder::new(File::open(archive)?), target, budget, count)
}

fn unpack_tar<R: Read>(
    reader: R,
    target: &Path,
    budget: Budget,
    count: u64,
) -> Result<Extracted, ArchiveError> {
    let root = prepare_target(target)?;

    let mut builder = tar::Archive::new(reader);
    builder.set_preserve_permissions(false);
    builder.set_unpack_xattrs(false);
    builder.set_overwrite(true);

    let mut written = 0u64;
    for entry in builder.entries().map_err(map_tar)? {
        let mut entry = entry.map_err(map_tar)?;
        let header = entry.header().clone();
        let entry_type = header.entry_type();
        let name = entry
            .path()
            .map(|p| p.to_string_lossy().into_owned())
            .map_err(map_tar)?;
        let dest = join_within(&root, &name)?;

        if entry_type.is_dir() {
            fs::create_dir_all(&dest)?;
            continue;
        }
        if !entry_type.is_file() {
            if entry_type.is_symlink() || entry_type.is_hard_link() {
                check_tar_link(&root, &dest, &entry, &name)?;
                if entry_type.is_hard_link() {
                    // Hardlinks auf Dateien im Archiv wären zulässig, wir lehnen
                    // sie trotzdem ab: kein Backend-Archiv braucht sie.
                    return Err(ArchiveError::EntryType { entry: name });
                } else {
                    create_tar_symlink(&root, &dest, &entry, &name)?;
                    continue;
                }
            }
            return Err(ArchiveError::EntryType { entry: name });
        }

        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = copy_limited(&mut entry, &dest, written, &budget)?;
        written += bytes;
    }

    Ok(Extracted {
        dir: target.to_path_buf(),
        bytes: written,
        entries: count,
    })
}

/// Prüft ein tar-Archiv, ohne etwas zu schreiben: Summe der Header-Größen ist
/// die tatsächlich entpackte Größe, weil tar pro Eintrag genau so viele Bytes
/// schreibt. Zähler statt Liste — konstanter Speicher auch bei vielen Einträgen.
pub fn assert_tar_budget(archive: &Path, budget: Budget) -> Result<(u64, u64), ArchiveError> {
    budget_reader(File::open(archive)?, budget)
}

/// Wie [`assert_tar_budget`], aber für ein gzip-tar-Archiv.
pub fn assert_tar_budget_gz(archive: &Path, budget: Budget) -> Result<(u64, u64), ArchiveError> {
    budget_reader(GzDecoder::new(File::open(archive)?), budget)
}

fn budget_reader<R: Read>(reader: R, budget: Budget) -> Result<(u64, u64), ArchiveError> {
    let mut builder = tar::Archive::new(reader);
    let mut total: u64 = 0;
    let mut count: u64 = 0;
    for entry in builder.entries().map_err(map_tar)? {
        let entry = entry.map_err(map_tar)?;
        count += 1;
        if count > budget.max_entries {
            return Err(ArchiveError::TooManyEntries {
                max: budget.max_entries,
            });
        }
        total = total.saturating_add(entry.size());
        if total > budget.max_total_bytes {
            return Err(ArchiveError::too_large(&budget));
        }
    }
    Ok((total, count))
}

/// Legt den Zielordner an und gibt ihn kanonisiert zurück, damit der
/// Containment-Vergleich nicht über relative Pfade läuft.
fn prepare_target(target: &Path) -> Result<PathBuf, ArchiveError> {
    fs::create_dir_all(target)?;
    Ok(fs::canonicalize(target)?)
}

/// Baut `root` + `name` und lehnt alles ab, was den Ordner verlassen würde:
/// absolute Pfade, Laufwerks-Präfixe, `..` und leere Segmente.
fn join_within(root: &Path, name: &str) -> Result<PathBuf, ArchiveError> {
    let escape = || ArchiveError::Escape {
        entry: name.to_string(),
    };
    let raw = name.replace('\\', "/");
    // Absolute Pfade ("/etc/passwd") und Laufwerks-Präfixe ("C:/...") sind tabu —
    // sonst würde ein führendes Leersegment den Pfad stillschweigend relativ machen.
    if raw.starts_with('/') {
        return Err(escape());
    }
    let first = raw.split('/').next().unwrap_or("");
    let head = first.as_bytes();
    if head.len() >= 2 && head[0].is_ascii_alphabetic() && head[1] == b':' {
        return Err(escape());
    }
    let mut dest = root.to_path_buf();
    for part in raw.trim_end_matches('/').split('/') {
        if part.is_empty() {
            return Err(escape());
        }
        if part == "." {
            continue;
        }
        if part == ".." {
            return Err(escape());
        }
        let candidate = Path::new(part);
        let mut components = candidate.components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(seg)), None) => dest.push(seg),
            _ => return Err(escape()),
        }
    }
    if dest == root {
        return Err(escape());
    }
    Ok(dest)
}

/// Kopiert höchstens bis zum Budget und meldet, wie viele Bytes geschrieben
/// wurden. Bricht mit `TooLarge` ab, sobald das Budget überschritten wird —
/// unabhängig davon, was der Archiv-Header behauptet.
fn copy_limited<R: Read>(
    source: &mut R,
    dest: &Path,
    already_written: u64,
    budget: &Budget,
) -> Result<u64, ArchiveError> {
    let mut out = File::create(dest)?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut written = 0u64;
    loop {
        let read = source.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        written += read as u64;
        if already_written.saturating_add(written) > budget.max_total_bytes {
            return Err(ArchiveError::too_large(budget));
        }
        out.write_all(&buffer[..read])?;
    }
    out.flush()?;
    Ok(written)
}

fn is_symlink_mode(mode: Option<u32>) -> bool {
    matches!(mode, Some(m) if (m & 0o170000) == 0o120000)
}

/// Übernimmt aus dem ZIP-Eintrag nur das Ausführbar-Bit, nie setuid/setgid/
/// sticky (0o7000) oder Gruppen-/Welt-Schreibrecht. Ein `bin/llama-server`
/// mit Modus `0o100755` ist damit sofort startbar, ein Archiv mit `0o104755`
/// bekommt kein setuid. Auf Nicht-Unix gibt es keine POSIX-Bits — dort wird
/// später per `grant_executable` anhand des Namens entschieden.
#[cfg(unix)]
fn apply_entry_mode(dest: &Path, mode: Option<u32>) {
    use std::os::unix::fs::PermissionsExt;
    let executable = matches!(mode, Some(m) if m & 0o111 != 0);
    let perms = if executable { 0o755 } else { 0o644 };
    // Best effort wie im Original: ein chmod-Fehler soll das Entpacken nicht
    // abbrechen (die Datei ist geschrieben, das Bit ist Komfort).
    let _ = fs::set_permissions(dest, fs::Permissions::from_mode(perms));
}

#[cfg(not(unix))]
fn apply_entry_mode(_dest: &Path, _mode: Option<u32>) {}

#[allow(deprecated)]
fn compression_id(method: zip::CompressionMethod) -> u16 {
    match method {
        zip::CompressionMethod::Stored => 0,
        zip::CompressionMethod::Deflated => 8,
        zip::CompressionMethod::Unsupported(id) => id,
        _ => 0xffff,
    }
}

/// tar-Link prüfen: nur relative Ziele, die im Zielordner bleiben. Geprüft wird
/// gegen den Ordner der Link-Datei, so wie das Dateisystem den Link auflösen
/// würde.
fn check_tar_link<R: Read>(
    root: &Path,
    dest: &Path,
    entry: &tar::Entry<'_, R>,
    name: &str,
) -> Result<(), ArchiveError> {
    let link = entry
        .link_name()
        .map_err(map_tar)?
        .ok_or_else(|| ArchiveError::EntryType {
            entry: name.to_string(),
        })?;
    if link.is_absolute() {
        return Err(ArchiveError::Escape {
            entry: name.to_string(),
        });
    }
    let base = dest.parent().unwrap_or(root);
    let mut resolved = base.to_path_buf();
    for part in link.components() {
        match part {
            Component::Normal(seg) => resolved.push(seg),
            Component::CurDir => {}
            Component::ParentDir => {
                if !resolved.pop() || !resolved.starts_with(root) {
                    return Err(ArchiveError::Escape {
                        entry: name.to_string(),
                    });
                }
            }
            _ => {
                return Err(ArchiveError::Escape {
                    entry: name.to_string(),
                })
            }
        }
    }
    if !resolved.starts_with(root) {
        return Err(ArchiveError::Escape {
            entry: name.to_string(),
        });
    }
    Ok(())
}

#[cfg(unix)]
fn create_tar_symlink<R: Read>(
    _root: &Path,
    dest: &Path,
    entry: &tar::Entry<'_, R>,
    name: &str,
) -> Result<(), ArchiveError> {
    let link = entry
        .link_name()
        .map_err(map_tar)?
        .ok_or_else(|| ArchiveError::EntryType {
            entry: name.to_string(),
        })?;
    std::os::unix::fs::symlink(link, dest)?;
    Ok(())
}

#[cfg(not(unix))]
fn create_tar_symlink<R: Read>(
    _root: &Path,
    _dest: &Path,
    _entry: &tar::Entry<'_, R>,
    name: &str,
) -> Result<(), ArchiveError> {
    Err(ArchiveError::EntryType {
        entry: name.to_string(),
    })
}

fn map_zip(err: zip::result::ZipError) -> ArchiveError {
    ArchiveError::Io(io::Error::new(io::ErrorKind::InvalidData, err))
}

fn map_tar(err: io::Error) -> ArchiveError {
    ArchiveError::Io(err)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// Minimaler ZIP-Builder (Store), damit die Tests ohne Fixture-Dateien
    /// auskommen und jede Header-Lüge selbst gesetzt werden kann.
    ///
    /// `pub(crate)`, weil der No-Panic-Harness (`crate::no_panic`) dieselben
    /// Basis-Archive mutiert — eine zweite Kopie des Builders würde mit jedem
    /// neuen Test auseinanderlaufen.
    pub(crate) fn build_zip(entries: &[(&str, &[u8], u32, u16, u32)]) -> Vec<u8> {
        // Tuple: Name, Inhalt (roh), Unix-Modus, Methode, deklarierte Größe
        let mut out: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        let mut offset: u32 = 0;
        for &(name, raw, mode, method, declared) in entries {
            let data: Vec<u8> = if method == 8 {
                let mut enc = flate2_stored(raw);
                enc.shrink_to_fit();
                enc
            } else {
                raw.to_vec()
            };
            let crc = crc32(raw);
            let name_bytes = name.as_bytes();

            let mut lfh = Vec::with_capacity(30);
            lfh.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            lfh.extend_from_slice(&20u16.to_le_bytes());
            lfh.extend_from_slice(&0u16.to_le_bytes());
            lfh.extend_from_slice(&method.to_le_bytes());
            lfh.extend_from_slice(&0u32.to_le_bytes());
            lfh.extend_from_slice(&crc.to_le_bytes());
            lfh.extend_from_slice(&(data.len() as u32).to_le_bytes());
            lfh.extend_from_slice(&declared.to_le_bytes());
            lfh.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            lfh.extend_from_slice(&0u16.to_le_bytes());

            out.extend_from_slice(&lfh);
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&data);

            let mut cd = Vec::with_capacity(46);
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&0x031eu16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&declared.to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            // extra len, comment len, disk start, internal attrs
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            // external attrs (4 Byte): untere 16 Bit DOS-Attribute, obere 16 Unix-Modus.
            cd.extend_from_slice(&(mode << 16).to_le_bytes());
            cd.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(&cd);
            central.extend_from_slice(name_bytes);

            offset += (30 + name_bytes.len() + data.len()) as u32;
        }
        let central_offset = offset;
        let central_size = central.len() as u32;
        out.extend_from_slice(&central);

        let mut eocd = Vec::with_capacity(22);
        eocd.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        eocd.extend_from_slice(&0u16.to_le_bytes());
        eocd.extend_from_slice(&0u16.to_le_bytes());
        eocd.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        eocd.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        eocd.extend_from_slice(&central_size.to_le_bytes());
        eocd.extend_from_slice(&central_offset.to_le_bytes());
        eocd.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&eocd);
        out
    }

    /// Store-"Deflate": kein Kompressor im Test nötig, wenn wir Methode 0 nutzen.
    /// Für Methode 8 bauen wir echtes Deflate über flate2 (kommt mit zip).
    fn flate2_stored(raw: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        let mut enc =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(raw).unwrap();
        enc.finish().unwrap()
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for byte in data {
            crc ^= *byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    0xedb8_8320 ^ (crc >> 1)
                } else {
                    crc >> 1
                };
            }
        }
        crc ^ 0xffff_ffff
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let mut name = String::from("mh-archive-");
        name.push_str(tag);
        name.push('-');
        let mut bytes = [0u8; 6];
        getrandom::getrandom(&mut bytes).expect("random");
        for b in bytes {
            name.push(char::from(b'a' + (b % 26)));
        }
        let dir = std::env::temp_dir().join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_zip(dir: &Path, entries: &[(&str, &[u8], u32, u16, u32)]) -> PathBuf {
        let path = dir.join("test.zip");
        let bytes = build_zip(entries);
        let mut f = File::create(&path).unwrap();
        f.write_all(&bytes).unwrap();
        path
    }

    #[test]
    fn zip_extracts_regular_files() {
        let dir = temp_dir("ok");
        let zip_path = write_zip(
            &dir,
            &[
                ("bin/llama-server", b"#!/bin/sh\n", 0o100755, 0, 12),
                ("lib/libfoo.so", b"ELF", 0o100644, 0, 3),
                ("docs/readme.txt", b"ok", 0o100644, 0, 2),
            ],
        );
        let out = dir.join("out");
        let result = extract_zip(&zip_path, &out, Budget::default()).unwrap();
        assert_eq!(result.dir, out);
        assert_eq!(
            fs::read_to_string(out.join("bin/llama-server")).unwrap(),
            "#!/bin/sh\n"
        );
        assert_eq!(
            fs::read_to_string(out.join("lib/libfoo.so")).unwrap(),
            "ELF"
        );
        assert_eq!(
            fs::read_to_string(out.join("docs/readme.txt")).unwrap(),
            "ok"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn zip_rejects_traversal_and_absolute() {
        let dir = temp_dir("trav");
        for name in ["../evil.txt", "a/../../evil.txt", "/tmp/evil-abs.txt"] {
            let zip_path = write_zip(&dir, &[(name, b"pwn", 0o100644, 0, 3)]);
            let out = dir.join("out");
            let err = extract_zip(&zip_path, &out, Budget::default()).unwrap_err();
            assert!(
                matches!(err, ArchiveError::Escape { .. } | ArchiveError::Io(_)),
                "unerwarteter Fehler für {}: {:?}",
                name,
                err
            );
            assert!(!dir.join("evil.txt").exists(), "nichts außerhalb angelegt");
            // Erst prüfen, dann schreiben: der abgelehnte Eintrag hinterlässt im
            // Ziel weder Datei noch Elternordner.
            assert_eq!(
                fs::read_dir(&out).expect("Zielordner").count(),
                0,
                "keine Teil-Extraktion von {}",
                name
            );
            fs::remove_file(&zip_path).ok();
        }
        fs::remove_dir_all(&dir).ok();
    }

    /// `a//../../evil.txt` (doppelte Slashes + Aufstieg) — im JS-Test der fünfte
    /// Fall. Leere Segmente sind hier ein Escape, kein stilles Normalisieren.
    #[test]
    fn zip_rejects_double_slash_traversal() {
        let dir = temp_dir("dotslash");
        let out = dir.join("out");
        for name in [
            "a//../../evil.txt",
            "a//b/../../../evil.txt",
            "a/./../../evil.txt",
            "//evil.txt",
        ] {
            let zip_path = write_zip(
                &dir,
                &[
                    ("ok.txt", b"safe", 0o100644, 0, 4),
                    (name, b"pwn", 0o100644, 0, 3),
                ],
            );
            let err = extract_zip(&zip_path, &out, Budget::default()).unwrap_err();
            assert!(
                matches!(err, ArchiveError::Escape { .. }),
                "{}: {:?}",
                name,
                err
            );
            assert!(!dir.join("evil.txt").exists(), "{}: nichts außerhalb", name);
            assert!(!out.join("evil.txt").exists(), "{}: nichts im Ziel", name);
            assert!(
                !out.join("a").exists(),
                "{}: kein Teil-Verzeichnis des abgelehnten Eintrags",
                name
            );
            fs::remove_file(&zip_path).ok();
        }
        fs::remove_dir_all(&dir).ok();
    }

    /// Leere Segmente sind ein Fehler, kein stilles Normalisieren — sonst hinge
    /// die Containment-Prüfung daran, dass `Path::push` doppelte Trenner selbst
    /// wegwischt.
    #[test]
    fn zip_rejects_empty_path_segments() {
        let dir = temp_dir("emptyseg");
        for name in ["a//b.txt", "a//b/", "a//b//c", "//a"] {
            let zip_path = write_zip(&dir, &[(name, b"x", 0o100644, 0, 1)]);
            let err = extract_zip(&zip_path, &dir.join("out"), Budget::default()).unwrap_err();
            assert!(
                matches!(err, ArchiveError::Escape { .. }),
                "{}: {:?}",
                name,
                err
            );
            fs::remove_file(&zip_path).ok();
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn zip_creates_directories_for_directory_entries() {
        let dir = temp_dir("diritem");
        let zip_path = write_zip(
            &dir,
            &[
                ("bin/", b"", 0o040755, 0, 0),
                ("bin/llama-server", b"#!/bin/sh\n", 0o100755, 0, 10),
            ],
        );
        let out = dir.join("out");
        let result = extract_zip(&zip_path, &out, Budget::default()).unwrap();
        assert_eq!(result.entries, 2);
        let bin = out.join("bin");
        assert!(bin.is_dir(), "Verzeichniseintrag legt ein Verzeichnis an");
        assert!(
            fs::metadata(&bin).unwrap().is_dir(),
            "und keine Datei gleichen Namens"
        );
        assert_eq!(
            fs::read_to_string(bin.join("llama-server")).unwrap(),
            "#!/bin/sh\n"
        );
        fs::remove_dir_all(&dir).ok();
    }

    /// `0o100755` bleibt ausführbar; privilegierte Bits aus dem Archiv werden
    /// nicht übernommen. Auf Nicht-Unix gibt es keine POSIX-Bits — der Test
    /// läuft dort nicht (Skip ist dokumentiert, nicht still).
    #[cfg(unix)]
    #[test]
    fn zip_preserves_executable_bit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("mode");
        let zip_path = write_zip(
            &dir,
            &[
                ("bin/llama-server", b"#!/bin/sh\n", 0o100755, 0, 12),
                ("docs/readme.txt", b"ok", 0o100644, 0, 2),
                ("setuid.bin", b"x", 0o104755, 0, 1),
            ],
        );
        let out = dir.join("out");
        extract_zip(&zip_path, &out, Budget::default()).unwrap();
        let mode_of =
            |name: &str| fs::metadata(out.join(name)).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode_of("bin/llama-server"), 0o755, "ausführbar");
        assert_eq!(mode_of("docs/readme.txt"), 0o644, "normale Datei");
        assert_eq!(mode_of("setuid.bin"), 0o755, "setuid wird nicht übernommen");
        fs::remove_dir_all(&dir).ok();
    }

    #[cfg(not(unix))]
    #[test]
    fn zip_preserves_executable_bit() {
        // Auf Windows gibt es keine POSIX-Modi; dort setzt `grant_executable`
        // in `backend_install` die Ausführbarkeit nach dem Entpacken.
    }

    #[test]
    fn zip_rejects_symlink_entries() {
        let dir = temp_dir("link");
        let zip_path = write_zip(&dir, &[("link", b"/etc/passwd", 0o120777, 0, 11)]);
        let out = dir.join("out");
        let err = extract_zip(&zip_path, &out, Budget::default()).unwrap_err();
        // Erkennbare Symlink-Semantik, nicht „irgendein Fehler": das JS prüft
        // auf /Symlink/ in der Meldung, hier ist es die Fehlervariante plus Key.
        match &err {
            ArchiveError::Symlink { entry } => assert_eq!(entry, "link"),
            other => panic!("Symlink erwartet, bekam {:?}", other),
        }
        assert_eq!(err.key(), "error.archiveSymlink");
        assert_eq!(err.detail(), vec![("entry", "link".to_string())]);
        assert!(!out.join("link").exists(), "kein Link angelegt");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn zip_enforces_byte_budget_even_with_lying_header() {
        let dir = temp_dir("bomb");
        // 4 KiB Nutzlast, Header behauptet 10 Bytes.
        let payload = vec![b'A'; 4096];
        let zip_path = write_zip(&dir, &[("bomb.bin", payload.as_slice(), 0o100644, 0, 10)]);
        let out = dir.join("out");
        let err = extract_zip(&zip_path, &out, Budget::new(1024, 100)).unwrap_err();
        assert!(matches!(err, ArchiveError::TooLarge { .. }), "{:?}", err);
        let written = fs::metadata(out.join("bomb.bin"))
            .map(|m| m.len())
            .unwrap_or(0);
        assert!(
            written <= 1024,
            "nicht mehr als das Budget geschrieben ({written})"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn zip_enforces_entry_budget() {
        let dir = temp_dir("entries");
        let zip_path = write_zip(
            &dir,
            &[
                ("a.txt", b"a", 0o100644, 0, 1),
                ("b.txt", b"b", 0o100644, 0, 1),
                ("c.txt", b"c", 0o100644, 0, 1),
                ("d.txt", b"d", 0o100644, 0, 1),
            ],
        );
        let out = dir.join("out");
        let err = extract_zip(&zip_path, &out, Budget::new(1 << 20, 3)).unwrap_err();
        assert!(
            matches!(err, ArchiveError::TooManyEntries { max: 3 }),
            "{:?}",
            err
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn zip_allows_deflate_and_rejects_unknown_method() {
        let dir = temp_dir("method");
        let raw = b"deflate me please, this compresses fine";
        let zip_path = write_zip(
            &dir,
            &[("d.txt", raw.as_slice(), 0o100644, 8, raw.len() as u32)],
        );
        let out = dir.join("deflated");
        extract_zip(&zip_path, &out, Budget::default()).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("d.txt")).unwrap(),
            "deflate me please, this compresses fine"
        );
        fs::remove_file(&zip_path).ok();

        // Methode 12 (bzip2) steht nicht im Feature-Set und muss abgelehnt werden —
        // das JS-Äquivalent „nur Store (0) und Deflate (8)".
        let zip_path = write_zip(&dir, &[("x.txt", b"x", 0o100644, 12, 1)]);
        let err = extract_zip(&zip_path, &dir.join("other"), Budget::default()).unwrap_err();
        assert!(
            matches!(err, ArchiveError::UnsupportedMethod { method: 12 }),
            "{:?}",
            err
        );
        assert_eq!(err.key(), "error.archiveUnsupportedMethod");
        // Nichts vom abgelehnten Eintrag im Ziel.
        assert!(!dir.join("other").join("x.txt").exists());
        fs::remove_dir_all(&dir).ok();
    }

    /// Kaputte Archive liefern `Err`, niemals Panic — der Produktionspfad hat
    /// auf Eingabedaten kein `unwrap`/`expect`.
    #[test]
    fn corrupt_archives_are_errors_not_panics() {
        let dir = temp_dir("corrupt");
        let out = dir.join("out");

        // ZIP ohne EOCD: abgeschnitten mitten im Zentralverzeichnis.
        let mut bytes = build_zip(&[("a.txt", b"a", 0o100644, 0, 1)]);
        let keep = bytes.len() - 12;
        bytes.truncate(keep);
        let truncated = dir.join("truncated.zip");
        fs::write(&truncated, &bytes).unwrap();
        let err = extract_zip(&truncated, &out, Budget::default()).unwrap_err();
        assert!(matches!(err, ArchiveError::Io(_)), "{:?}", err);

        // Keine ZIP-Signatur.
        let junk_zip = dir.join("junk.zip");
        fs::write(&junk_zip, [0x41u8; 128]).unwrap();
        assert!(extract_zip(&junk_zip, &out, Budget::default()).is_err());

        // tar mit kaputten Headern (Checksumme stimmt nicht).
        let junk_tar = dir.join("junk.tar");
        fs::write(&junk_tar, [0x42u8; 640]).unwrap();
        assert!(extract_tar(&junk_tar, &out, Budget::default()).is_err());

        // gzip, das kein gzip ist.
        let junk_tgz = dir.join("junk.tar.gz");
        fs::write(&junk_tgz, b"definitely not gzip").unwrap();
        assert!(extract(&junk_tgz, &out, Budget::default()).is_err());

        fs::remove_dir_all(&dir).ok();
    }

    /// Roh-Header bauen: `Builder::append_data` validiert den Namen und verweigert
    /// deshalb absichtlich bösartige Einträge (`..`, absolut) — die wollen wir aber
    /// genau testen. Darum schreiben wir den Namen direkt ins GNU-Header-Feld.
    pub(crate) fn build_tar(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_entry_type(tar::EntryType::Regular);
            {
                let bytes = name.as_bytes();
                assert!(
                    bytes.len() <= 100,
                    "Testname passt nicht in das Header-Feld"
                );
                let gnu = header.as_gnu_mut().expect("GNU-Header");
                gnu.name[..bytes.len()].copy_from_slice(bytes);
            }
            header.set_cksum();
            builder.append(&header, *data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    #[test]
    fn tar_budget_counts_headers() {
        let dir = temp_dir("tarbudget");
        let path = dir.join("a.tar");
        fs::write(
            &path,
            build_tar(&[("a.bin", &[0u8; 600]), ("b.bin", &[0u8; 600])]),
        )
        .unwrap();
        let (total, count) = assert_tar_budget(&path, Budget::default()).unwrap();
        assert_eq!(count, 2);
        assert_eq!(total, 1200);
        assert!(matches!(
            assert_tar_budget(&path, Budget::new(1000, 100)).unwrap_err(),
            ArchiveError::TooLarge { .. }
        ));
        assert!(matches!(
            assert_tar_budget(&path, Budget::new(1 << 20, 1)).unwrap_err(),
            ArchiveError::TooManyEntries { max: 1 }
        ));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tar_extracts_and_rejects_escape() {
        let dir = temp_dir("tarx");
        let ok = dir.join("ok.tar");
        fs::write(&ok, build_tar(&[("bin/x", b"data")])).unwrap();
        let out = dir.join("out");
        let result = extract_tar(&ok, &out, Budget::default()).unwrap();
        assert_eq!(result.bytes, 4);
        assert_eq!(fs::read_to_string(out.join("bin/x")).unwrap(), "data");

        let evil = dir.join("evil.tar");
        fs::write(&evil, build_tar(&[("../evil.txt", b"pwn")])).unwrap();
        let err = extract_tar(&evil, &dir.join("out2"), Budget::default()).unwrap_err();
        assert!(matches!(err, ArchiveError::Escape { .. }), "{:?}", err);
        assert!(!dir.join("evil.txt").exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tar_gz_wird_entpackt() {
        let dir = temp_dir("targz");
        let tar_bytes = build_tar(&[("pkg/llama-server", b"binary"), ("pkg/readme.txt", b"hi")]);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&tar_bytes).unwrap();
        let gz = encoder.finish().unwrap();
        let path = dir.join("pkg.tar.gz");
        fs::write(&path, &gz).unwrap();

        let out = dir.join("out");
        let result = extract(&path, &out, Budget::default()).expect("gzip-tar entpacken");
        assert_eq!(result.entries, 2);
        assert_eq!(result.bytes, b"binary".len() as u64 + 2);
        assert_eq!(fs::read(out.join("pkg/llama-server")).unwrap(), b"binary");

        // Budget gilt auch für den entpackten Strom.
        let (total, count) = assert_tar_budget_gz(&path, Budget::default()).unwrap();
        assert_eq!((total, count), (result.bytes, 2));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tgz_wird_wie_tar_gz_behandelt() {
        let dir = temp_dir("tgz");
        let tar_bytes = build_tar(&[("uv", b"#!bin")]);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&tar_bytes).unwrap();
        let path = dir.join("uv.tgz");
        fs::write(&path, encoder.finish().unwrap()).unwrap();

        let out = dir.join("out");
        extract(&path, &out, Budget::default()).expect("tgz entpacken");
        assert!(out.join("uv").is_file());
        fs::remove_dir_all(&dir).ok();
    }

    /// Endungs-Auswahl wie `extractArchiveSafe` im JS: `.zip`, `.tar`, `.tgz`,
    /// `.tar.gz` (case-insensitiv, weil das Original `toLowerCase()` nutzt).
    /// Alles andere wird abgelehnt, nicht geraten.
    #[test]
    fn zip_extract_dispatches_on_extension() {
        let dir = temp_dir("extract");
        let zip_bytes = build_zip(&[("a.txt", b"a", 0o100644, 0, 1)]);
        let tar_bytes = build_tar(&[("b.txt", b"b")]);
        let gz_bytes = {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(&tar_bytes).unwrap();
            enc.finish().unwrap()
        };

        for (name, bytes, inner, content) in [
            ("pkg.zip", zip_bytes, "a.txt", "a"),
            (
                "PKG.ZIP",
                build_zip(&[("a.txt", b"a", 0o100644, 0, 1)]),
                "a.txt",
                "a",
            ),
            ("pkg.tar", tar_bytes, "b.txt", "b"),
            ("pkg.tar.gz", gz_bytes.clone(), "b.txt", "b"),
            ("pkg.TGZ", gz_bytes, "b.txt", "b"),
        ] {
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            let target = dir.join(format!("out-{}", name.replace('.', "-")));
            extract(&path, &target, Budget::default())
                .unwrap_or_else(|e| panic!("{}: {:?}", name, e));
            assert_eq!(
                fs::read_to_string(target.join(inner)).unwrap(),
                content,
                "{} wurde entpackt",
                name
            );
        }

        for name in ["thing.7z", "pkg.tar.xz", "pkg.zip.bak", "pkg"] {
            let path = dir.join(name);
            fs::write(&path, b"nope").unwrap();
            let err = extract(&path, &dir.join("bad"), Budget::default()).unwrap_err();
            assert!(
                matches!(err, ArchiveError::Unsupported { .. }),
                "{}: {:?}",
                name,
                err
            );
            assert_eq!(err.key(), "error.archiveUnsupported");
        }

        fs::remove_dir_all(&dir).ok();
    }
}
