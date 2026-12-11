//! GGUF metadata reader: extracts the native context window from a GGUF file.
//!
//! GGUF stores metadata at the start of the file: magic, version, tensor count,
//! KV count, then key/value pairs. We only look for `<arch>.context_length`
//! (e.g. `llama.context_length`). The parser walks the head of the file and
//! stops as soon as the value is found — tokenizer arrays (several MB) are
//! skipped without being materialised.
//!
//! Ported 1:1 from `electron/gguf-meta.js`.

use std::fmt;
use std::fs;
use std::io::Read;
use std::path::Path;

/// How much of the file head we read at most (8 MiB).
pub const MAX_READ: usize = 8 * 1024 * 1024;
const MAX_KEY_LEN: u64 = 4096;
const MAX_STRING_LEN: u64 = 64 * 1024 * 1024;
const MAX_KV_COUNT: u64 = 100_000;
const MAX_ARRAY_COUNT: u64 = 10_000_000;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

const T_STRING: u32 = 8;
const T_ARRAY: u32 = 9;

#[derive(Debug, PartialEq, Eq)]
pub enum GgufError {
    /// Structure claims more bytes than the buffer holds.
    UnexpectedEof,
    TooShort,
    BadMagic,
    UnsupportedVersion(u32),
    TooManyEntries,
    KeyTooLong,
    StringTooLong,
    ArrayTooLarge,
    NumberTooLarge,
    UnknownValueType(u32),
}

impl fmt::Display for GgufError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof => write!(f, "gguf: unerwartetes Dateiende"),
            Self::TooShort => write!(f, "gguf: zu kurz"),
            Self::BadMagic => write!(f, "gguf: falsches Magic"),
            Self::UnsupportedVersion(v) => write!(f, "gguf: Version {v} nicht unterstützt"),
            Self::TooManyEntries => write!(f, "gguf: zu viele Metadaten-Einträge"),
            Self::KeyTooLong => write!(f, "gguf: Schlüssel zu lang"),
            Self::StringTooLong => write!(f, "gguf: String zu lang"),
            Self::ArrayTooLarge => write!(f, "gguf: Array zu groß"),
            Self::NumberTooLarge => write!(f, "gguf: Zahl zu groß"),
            Self::UnknownValueType(t) => write!(f, "gguf: unbekannter Werttyp {t}"),
        }
    }
}

impl std::error::Error for GgufError {}

/// Result of parsing the metadata block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GgufMeta {
    pub architecture: Option<String>,
    pub context_length: Option<u64>,
    pub version: u32,
}

/// A metadata value we care about; everything else is skipped, not stored.
enum Value {
    Str(String),
    Num(u64),
    Other,
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn need(&self, n: u64) -> Result<(), GgufError> {
        let n = usize::try_from(n).map_err(|_| GgufError::UnexpectedEof)?;
        match self.pos.checked_add(n) {
            Some(end) if end <= self.buf.len() => Ok(()),
            _ => Err(GgufError::UnexpectedEof),
        }
    }

    fn take(&mut self, n: u64) -> Result<&'a [u8], GgufError> {
        self.need(n)?;
        let n = n as usize;
        let slice = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, GgufError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, GgufError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, GgufError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, GgufError> {
        let b = self.take(8)?;
        let v = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
        if v > MAX_SAFE_INTEGER {
            return Err(GgufError::NumberTooLarge);
        }
        Ok(v)
    }

    fn str(&mut self) -> Result<String, GgufError> {
        let len = self.u64()?;
        if len > MAX_STRING_LEN {
            return Err(GgufError::StringTooLong);
        }
        let bytes = self.take(len)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// Read one value: strings and numbers come back, arrays and the rest are skipped.
fn read_value(r: &mut Reader<'_>, ty: u32) -> Result<Value, GgufError> {
    match ty {
        T_STRING => Ok(Value::Str(r.str()?)),
        T_ARRAY => {
            let elem_type = r.u32()?;
            let count = r.u64()?;
            if count > MAX_ARRAY_COUNT {
                return Err(GgufError::ArrayTooLarge);
            }
            // Arrays don't interest us — skip the elements one by one.
            for _ in 0..count {
                read_value(r, elem_type)?;
            }
            Ok(Value::Other)
        }
        // Integer types that can plausibly carry a context length; everything
        // else (signed, float, bool) is skipped — a context window is a positive count.
        0 => Ok(Value::Num(r.u8()? as u64)),
        2 => Ok(Value::Num(r.u16()? as u64)),
        4 => Ok(Value::Num(r.u32()? as u64)),
        10 => Ok(Value::Num(r.u64()?)),
        _ => {
            let size: u64 = match ty {
                1 | 7 => 1,
                3 => 2,
                5 | 6 => 4,
                11 | 12 => 8,
                _ => return Err(GgufError::UnknownValueType(ty)),
            };
            r.take(size)?;
            Ok(Value::Other)
        }
    }
}

/// Parse the metadata block and return architecture plus context window.
///
/// Errors on a broken or truncated structure — the caller swallows that.
pub fn parse_gguf_meta(buf: &[u8]) -> Result<GgufMeta, GgufError> {
    if buf.len() < 24 {
        return Err(GgufError::TooShort);
    }
    if &buf[0..4] != b"GGUF" {
        return Err(GgufError::BadMagic);
    }
    let mut r = Reader::new(buf);
    r.pos = 4;
    let version = r.u32()?;
    if !(2..=3).contains(&version) {
        return Err(GgufError::UnsupportedVersion(version));
    }
    r.u64()?; // tensor_count
    let kv_count = r.u64()?;
    if kv_count > MAX_KV_COUNT {
        return Err(GgufError::TooManyEntries);
    }

    let mut architecture = None;
    let mut context_length = None;
    for _ in 0..kv_count {
        let key_len = r.u64()?;
        if key_len > MAX_KEY_LEN {
            return Err(GgufError::KeyTooLong);
        }
        let key = String::from_utf8_lossy(r.take(key_len)?).into_owned();
        let ty = r.u32()?;
        let value = read_value(&mut r, ty)?;
        if key == "general.architecture" {
            if let Value::Str(s) = &value {
                architecture = Some(s.clone());
            }
        }
        // `<arch>.context_length` — the key always ends with .context_length
        if key.ends_with(".context_length") {
            if let Value::Num(n) = value {
                if n > 0 {
                    context_length = Some(n);
                    break; // found — leave the tokenizer block alone
                }
            }
        }
    }
    Ok(GgufMeta {
        architecture,
        context_length,
        version,
    })
}

/// Read the native context window of a GGUF file.
///
/// Returns `None` when the file isn't GGUF, the value is missing, or the head
/// of the file is too small to hold the metadata.
pub fn read_gguf_context(path: &Path, max_read: usize) -> Option<u64> {
    let mut file = fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let len = size.min(max_read as u64) as usize;
    if len < 24 {
        return None;
    }
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf).ok()?;
    parse_gguf_meta(&buf).ok()?.context_length
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32b(n: u32) -> Vec<u8> {
        n.to_le_bytes().to_vec()
    }
    fn u64b(n: u64) -> Vec<u8> {
        n.to_le_bytes().to_vec()
    }
    fn strb(s: &str) -> Vec<u8> {
        let mut out = u64b(s.len() as u64);
        out.extend_from_slice(s.as_bytes());
        out
    }
    fn kvb(key: &str, ty: u32, value: &[u8]) -> Vec<u8> {
        let mut out = strb(key);
        out.extend_from_slice(&u32b(ty));
        out.extend_from_slice(value);
        out
    }
    fn arr_val(elem_type: u32, items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = u32b(elem_type);
        out.extend_from_slice(&u64b(items.len() as u64));
        for item in items {
            out.extend_from_slice(item);
        }
        out
    }
    fn gguf_buf(pairs: &[Vec<u8>], version: u32) -> Vec<u8> {
        let mut out = b"GGUF".to_vec();
        out.extend_from_slice(&u32b(version));
        out.extend_from_slice(&u64b(0)); // tensor_count
        out.extend_from_slice(&u64b(pairs.len() as u64));
        for p in pairs {
            out.extend_from_slice(p);
        }
        out
    }

    /// Temp dir without external crates: unique name under the scratch tmpdir.
    fn tmp_file(name: &str, content: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mh-gguf-{}-{}",
            std::process::id(),
            name.replace(['/', '.'], "-")
        ));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(name);
        fs::write(&file, content).unwrap();
        file
    }

    #[test]
    fn finds_architecture_and_native_context_window() {
        let buf = gguf_buf(
            &[
                kvb("general.architecture", 8, &strb("llama")),
                kvb("general.name", 8, &strb("Testmodell")),
                kvb("llama.context_length", 4, &u32b(40960)),
                kvb("llama.embedding_length", 4, &u32b(4096)),
            ],
            3,
        );
        let meta = parse_gguf_meta(&buf).unwrap();
        assert_eq!(meta.architecture.as_deref(), Some("llama"));
        assert_eq!(meta.context_length, Some(40960));
        assert_eq!(meta.version, 3);
    }

    #[test]
    fn skips_large_tokenizer_arrays_before_context_window() {
        let tokens: Vec<Vec<u8>> = (0..500).map(|i| strb(&format!("token_{i}"))).collect();
        let scores: Vec<Vec<u8>> = (0..500).map(|_| 1.5f32.to_le_bytes().to_vec()).collect();
        let buf = gguf_buf(
            &[
                kvb("general.architecture", 8, &strb("qwen2")),
                kvb("tokenizer.ggml.tokens", 9, &arr_val(8, &tokens)),
                kvb("tokenizer.ggml.scores", 9, &arr_val(6, &scores)),
                kvb("tokenizer.ggml.add_bos_token", 7, &[1]),
                kvb("qwen2.context_length", 4, &u32b(32768)),
            ],
            3,
        );
        let meta = parse_gguf_meta(&buf).unwrap();
        assert_eq!(meta.architecture.as_deref(), Some("qwen2"));
        assert_eq!(meta.context_length, Some(32768));
    }

    #[test]
    fn version_2_supported_and_foreign_architectures_work() {
        let buf = gguf_buf(&[kvb("gemma.context_length", 4, &u32b(8192))], 2);
        assert_eq!(parse_gguf_meta(&buf).unwrap().context_length, Some(8192));
        let buf2 = gguf_buf(&[kvb("bert.context_length", 4, &u32b(512))], 3);
        assert_eq!(parse_gguf_meta(&buf2).unwrap().context_length, Some(512));
    }

    #[test]
    fn broken_or_truncated_files_error_out() {
        assert!(parse_gguf_meta(b"NOPE").is_err());
        assert!(parse_gguf_meta(&[0u8; 10]).is_err());
        let good = gguf_buf(&[kvb("llama.context_length", 4, &u32b(4096))], 3);
        assert!(parse_gguf_meta(&good[..good.len() - 3]).is_err());
        assert_eq!(
            parse_gguf_meta(&gguf_buf(&[kvb("x", 99, &u32b(1))], 3)),
            Err(GgufError::UnknownValueType(99))
        );
        let mut bad_version = b"GGUF".to_vec();
        bad_version.extend_from_slice(&u32b(9));
        bad_version.extend_from_slice(&u64b(0));
        bad_version.extend_from_slice(&u64b(0));
        assert_eq!(
            parse_gguf_meta(&bad_version),
            Err(GgufError::UnsupportedVersion(9))
        );
    }

    #[test]
    fn without_context_length_returns_none() {
        let buf = gguf_buf(
            &[
                kvb("general.architecture", 8, &strb("llama")),
                kvb("general.name", 8, &strb("x")),
            ],
            3,
        );
        assert_eq!(parse_gguf_meta(&buf).unwrap().context_length, None);
    }

    #[test]
    fn read_context_from_real_file_and_reject_junk() {
        let file = tmp_file(
            "modell.gguf",
            &gguf_buf(
                &[
                    kvb("general.architecture", 8, &strb("llama")),
                    kvb("llama.context_length", 4, &u32b(131072)),
                ],
                3,
            ),
        );
        assert_eq!(read_gguf_context(&file, MAX_READ), Some(131072));

        let txt = tmp_file("kein-gguf.txt", b"hallo welt");
        assert_eq!(read_gguf_context(&txt, MAX_READ), None);
        assert_eq!(
            read_gguf_context(Path::new("/nonexistent/gibts-nicht.gguf"), MAX_READ),
            None
        );
        // Reading only the first 20 bytes leaves the metadata incomplete → None, no panic.
        assert_eq!(read_gguf_context(&file, 20), None);
    }
}
