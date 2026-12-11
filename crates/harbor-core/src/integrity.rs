//! Prüfsummen-Abgleich für heruntergeladene Artefakte.
//!
//! Backend-Archive (GitHub-Release-Assets) werden entpackt und ausgeführt,
//! Modelldateien (HuggingFace) geladen. Ohne Hash-Bindung genügt eine manipulierte
//! Auslieferung (kompromittiertes Release, vorgeschalteter Proxy, Spiegel), um Code
//! im Nutzerkonto auszuführen. Die Dateigröße allein erkennt das nicht.
//!
//! Fail closed: fehlt der erwartete Digest oder weicht er ab, wird die Datei
//! verworfen — nie entpackt, umbenannt oder gestartet.
//!
//! Quellen der Erwartungswerte:
//!  - GitHub-Release-API: `assets[].digest = "sha256:<hex>"`
//!  - HuggingFace-API (`?blobs=true`): `siblings[].lfs.sha256` für LFS-Dateien,
//!    `siblings[].blobId` (Git-Blob-SHA1) für kleine Nicht-LFS-Dateien.
//!
//! Portiert 1:1 aus `electron/integrity.js`; beide Hashes laufen streamend,
//! damit auch GB-große Dateien mit konstantem Speicher geprüft werden.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::Path;

use sha1::Sha1;
use sha2::{Digest, Sha256};

/// Erwartete Digests einer Datei; beide optional, `sha256` hat Vorrang.
#[derive(Debug, Default, Clone, Copy)]
pub struct Expected<'a> {
    pub sha256: Option<&'a str>,
    pub blob_id: Option<&'a str>,
}

/// Fehler aus dem Prüfsummen-Abgleich. `code()` liefert den i18n-Schlüssel.
#[derive(Debug)]
pub enum IntegrityError {
    /// Weder `sha256` noch `blob_id` war verwertbar — Datei wird verworfen.
    DigestMissing { file: String },
    /// Digest weicht ab; die Datei wurde bereits gelöscht.
    DigestMismatch { file: String },
    /// Datei nicht lesbar (z. B. verschwunden).
    Io(io::Error),
}

impl IntegrityError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            IntegrityError::DigestMissing { .. } => "error.digestMissing",
            IntegrityError::DigestMismatch { .. } => "error.digestMismatch",
            IntegrityError::Io(_) => "error.digestIo",
        }
    }
}

impl fmt::Display for IntegrityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IntegrityError::DigestMissing { file } => {
                write!(f, "Keine Prüfsumme für {file} hinterlegt")
            }
            IntegrityError::DigestMismatch { file } => {
                write!(f, "Prüfsumme für {file} stimmt nicht")
            }
            IntegrityError::Io(err) => write!(f, "Datei konnte nicht geprüft werden: {err}"),
        }
    }
}

impl std::error::Error for IntegrityError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            IntegrityError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for IntegrityError {
    fn from(err: io::Error) -> Self {
        IntegrityError::Io(err)
    }
}

const CHUNK: usize = 64 * 1024;

fn hex(bytes: impl AsRef<[u8]>) -> String {
    use fmt::Write as _;
    bytes
        .as_ref()
        .iter()
        .fold(String::with_capacity(64), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

/// `'sha256:<hex>'` oder blankes Hex → lowercase Hex, sonst `None`.
pub fn normalize_sha256(value: Option<&str>) -> Option<String> {
    let lowered = value?.trim().to_lowercase();
    let hex = lowered.strip_prefix("sha256:").unwrap_or(&lowered);
    let valid = hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit());
    valid.then(|| hex.to_string())
}

/// Git-Blob-SHA1 (40 Hex) oder `None`.
pub fn normalize_sha1(value: Option<&str>) -> Option<String> {
    let hex = value?.trim().to_lowercase();
    let valid = hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit());
    valid.then(|| hex.to_string())
}

fn stream_into<D: Digest>(reader: &mut impl Read, hasher: &mut D) -> io::Result<()> {
    let mut buf = vec![0u8; CHUNK];
    loop {
        let read = reader.read(&mut buf)?;
        if read == 0 {
            return Ok(());
        }
        hasher.update(&buf[..read]);
    }
}

/// SHA-256 einer Datei, streamend (konstanter Speicher, auch für GB-Dateien).
pub fn sha256_file(path: impl AsRef<Path>) -> io::Result<String> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut hasher = Sha256::new();
    stream_into(&mut reader, &mut hasher)?;
    Ok(hex(hasher.finalize()))
}

/// Git-Blob-SHA1 einer Datei: `sha1("blob <bytezahl>\0" + inhalt)`.
/// Genau der Wert, den die HuggingFace-API als `blobId` liefert.
pub fn git_blob_sha1_file(path: impl AsRef<Path>) -> io::Result<String> {
    let mut reader = BufReader::new(File::open(path)?);
    let size = reader.get_ref().metadata()?.len();
    let mut hasher = Sha1::new();
    hasher.update(format!("blob {size}\0").as_bytes());
    stream_into(&mut reader, &mut hasher)?;
    Ok(hex(hasher.finalize()))
}

/// Prüft eine vollständig heruntergeladene Datei gegen die erwarteten Digests.
/// Gibt den bestätigten Hash zurück; bei fehlendem oder abweichendem Digest
/// wird die Datei verworfen und ein Fehler zurückgegeben.
pub fn verify_download(
    path: impl AsRef<Path>,
    expected: &Expected<'_>,
    label: &str,
) -> Result<String, IntegrityError> {
    let path = path.as_ref();
    let sha = normalize_sha256(expected.sha256);
    let blob = normalize_sha1(expected.blob_id);
    let Some(want) = sha.clone().or(blob) else {
        return Err(IntegrityError::DigestMissing {
            file: label.to_string(),
        });
    };
    let got = if sha.is_some() {
        sha256_file(path)
    } else {
        git_blob_sha1_file(path)
    }?;
    if got != want {
        // Manipulierte Datei nicht liegen lassen: sonst würde ein Resume sie erneut
        // anbieten und ein späterer Lauf sie ohne Prüfung übernehmen.
        let _ = fs::remove_file(path);
        return Err(IntegrityError::DigestMismatch {
            file: label.to_string(),
        });
    }
    Ok(got)
}

#[cfg(test)]
mod tests {
    use super::*;

    // `printf 'ModelHarbor integrity probe\n'` — 28 Bytes; Werte unabhängig
    // mit sha256sum und `git hash-object` gegengeprüft.
    const PROBE: &str = "ModelHarbor integrity probe\n";
    const PROBE_SHA256: &str = "30d61de894160397611f8b8f8117d0244327ad443ae100568708f4b10067781e";
    const PROBE_BLOB: &str = "14a34c065089b987057734431af6378eb218d0a4";

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "harbor-integrity-{}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst),
            tag
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_probe(dir: &Path, name: &str) -> std::path::PathBuf {
        let file = dir.join(name);
        fs::write(&file, PROBE).unwrap();
        file
    }

    #[test]
    fn normalize_accepts_prefix_and_plain_hex() {
        assert_eq!(
            normalize_sha256(Some(PROBE_SHA256)),
            Some(PROBE_SHA256.into())
        );
        assert_eq!(
            normalize_sha256(Some(&format!("sha256:{PROBE_SHA256}"))),
            Some(PROBE_SHA256.into())
        );
        assert_eq!(
            normalize_sha256(Some(&format!("  SHA256:{}  ", PROBE_SHA256.to_uppercase()))),
            Some(PROBE_SHA256.into())
        );
        assert_eq!(normalize_sha256(Some("sha256:")), None);
        assert_eq!(normalize_sha256(Some(&"g".repeat(64))), None);
        assert_eq!(normalize_sha256(Some(&PROBE_SHA256[..63])), None);
        assert_eq!(normalize_sha256(None), None);
    }

    #[test]
    fn normalize_sha1_requires_forty_hex() {
        assert_eq!(normalize_sha1(Some(PROBE_BLOB)), Some(PROBE_BLOB.into()));
        assert_eq!(
            normalize_sha1(Some(&PROBE_BLOB.to_uppercase())),
            Some(PROBE_BLOB.into())
        );
        assert_eq!(normalize_sha1(Some(&PROBE_BLOB[..39])), None);
        assert_eq!(normalize_sha1(Some(PROBE_SHA256)), None);
        assert_eq!(normalize_sha1(None), None);
    }

    #[test]
    fn hashes_match_known_values() {
        let dir = temp_dir("hashes");
        let file = write_probe(&dir, "probe.txt");
        assert_eq!(sha256_file(&file).unwrap(), PROBE_SHA256);
        assert_eq!(git_blob_sha1_file(&file).unwrap(), PROBE_BLOB);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_download_accepts_matching_sha256() {
        let dir = temp_dir("ok-sha");
        let file = write_probe(&dir, "model.gguf");
        let expected = Expected {
            sha256: Some(&format!("sha256:{PROBE_SHA256}")),
            blob_id: None,
        };
        assert_eq!(
            verify_download(&file, &expected, "model.gguf").unwrap(),
            PROBE_SHA256
        );
        assert!(file.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_download_accepts_matching_blob_id() {
        let dir = temp_dir("ok-blob");
        let file = write_probe(&dir, "model.gguf");
        let expected = Expected {
            sha256: None,
            blob_id: Some(PROBE_BLOB),
        };
        assert_eq!(
            verify_download(&file, &expected, "model.gguf").unwrap(),
            PROBE_BLOB
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_download_prefers_sha256_over_blob_id() {
        let dir = temp_dir("prefer");
        let file = write_probe(&dir, "model.gguf");
        // Falsche blobId, richtiger sha256: sha256 gewinnt, Datei bleibt.
        let expected = Expected {
            sha256: Some(PROBE_SHA256),
            blob_id: Some(&"0".repeat(40)),
        };
        assert_eq!(
            verify_download(&file, &expected, "model.gguf").unwrap(),
            PROBE_SHA256
        );
        assert!(file.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_download_drops_mismatched_file() {
        let dir = temp_dir("mismatch");
        let file = write_probe(&dir, "model.gguf");
        let expected = Expected {
            sha256: Some(&"0".repeat(64)),
            blob_id: None,
        };
        let err = verify_download(&file, &expected, "model.gguf").unwrap_err();
        assert!(matches!(err, IntegrityError::DigestMismatch { .. }));
        assert_eq!(err.code(), "error.digestMismatch");
        assert!(err.to_string().contains("stimmt nicht"));
        assert!(!file.exists(), "manipulierte Datei muss gelöscht werden");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_download_fails_closed_without_digest() {
        let dir = temp_dir("missing");
        let file = write_probe(&dir, "model.gguf");
        for expected in [
            Expected::default(),
            Expected {
                sha256: Some("sha256:"),
                blob_id: Some("nope"),
            },
        ] {
            let err = verify_download(&file, &expected, "model.gguf").unwrap_err();
            assert!(matches!(err, IntegrityError::DigestMissing { .. }));
            assert_eq!(err.code(), "error.digestMissing");
            assert!(err.to_string().contains("Keine Prüfsumme"));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_download_reports_missing_file() {
        let dir = temp_dir("enoent");
        let expected = Expected {
            sha256: Some(PROBE_SHA256),
            blob_id: None,
        };
        let err = verify_download(dir.join("fehlt.gguf"), &expected, "fehlt.gguf").unwrap_err();
        assert!(matches!(err, IntegrityError::Io(_)));
        let _ = fs::remove_dir_all(&dir);
    }
}
