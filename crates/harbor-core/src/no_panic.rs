//! Deterministischer No-Panic-Harness für kaputte Archive und HTTP-/Range-Antworten.
//!
//! Plan-Vorgabe: kaputte Archive und Range-Antworten dürfen **nie paniken**, nur
//! Fehler liefern. Dieser Harness belegt das ohne nightly und ohne `cargo fuzz`:
//!
//! * **Reproduzierbar** — jede Eingabe entsteht aus `xorshift64` mit einer festen
//!   Seed-Liste ([`SEEDS`]). Es gibt keinen Zufall ohne Seed, keine Uhrzeit und
//!   keine Hashmap-Reihenfolge; `no_panic_harness_is_deterministic` belegt, dass
//!   derselbe Seed byte-gleiche Mutationen erzeugt.
//! * **Drei Zusagen.** 1. `archive::extract` liefert für beliebige Bytes `Ok` oder
//!   `Err`, nie einen Panic. 2. Bei `Err` entsteht außerhalb des Zielordners nichts
//!   (Sandkasten-Prüfung nach jedem Fall — `../`, `/abs`, `a//../..` und Binärmüll
//!   als Eintragsnamen). 3. `download::download_to_file` liefert `Ok`/`Err`; im
//!   `Ok`-Fall ist die Dateigröße genau `outcome.bytes`, nie größer als
//!   `outcome.total`, und nie mehr Bytes auf Platte als gesendet.
//! * **Laufzeit** — der komplette Lauf bleibt in `cargo test -p harbor-core`
//!   (Debug, deutlich unter 10 s): kleine Archive, ein Loopback-Server pro
//!   Antwortfall, keine Timeouts.
//!
//! ## Warum ein gemeinsames Modul statt zweier `mod tests`-Blöcke
//!
//! `archive.rs` und `download.rs` brauchen dieselbe Mutationsmaschine (RNG,
//! Bitflip, Truncation, Feld-Überschreiben) und dieselbe Sandkasten-Prüfung. Zwei
//! Kopien würden mit jedem neuen Fall auseinanderlaufen. Der Loopback-TLS-Server
//! (`crate::test_https`) ist ohnehin ein Crate-Modul; ein `#[cfg(test)]`-Modul auf
//! Crate-Ebene ist damit die kleinste Stelle, die alle Bausteine sieht — inklusive
//! `updater::download_file_with`. Die Archiv-Builder (`build_zip`/`build_tar`)
//! bleiben, wo sie sind, und sind deshalb `pub(crate)`.
//!
//! ## Andocken eines späteren `cargo fuzz`-Targets
//!
//! Der deterministische Lauf ist die Vorstufe; ein echter Fuzzer dockt an denselben
//! Einstiegen und derselben Invariante an:
//!
//! * `archive::extract` — `fuzz_target!(|data: &[u8]|)` schreibt `data` in eine
//!   temporäre Datei (Endung aus `data[0] % 3` → `.zip`/`.tar`/`.tar.gz`) und ruft
//!   `extract(&path, &target, Budget::default())`. Invariante: kein Panic, und im
//!   Elternordner des Ziels liegt nach dem Lauf nur das Ziel plus die Datei.
//! * `download::download_to_file` — ein Fuzz-Ziel braucht einen Server; der
//!   Einstieg ist deshalb `(response_bytes, url)` gegen denselben Loopback-Server,
//!   dessen Handler `data` unverändert zurückgibt. Invariante: kein Panic,
//!   `Ok` ⇒ Dateigröße == `outcome.bytes` ≤ `outcome.total`, nie mehr Bytes als
//!   gesendet.
//! * `updater::download_file_with` — gleiche Form plus Digest: Invariante
//!   `Err` ⇒ Zieldatei wurde wieder entfernt.
//!
//! Ein `cargo fuzz`-Target erbt damit genau die Asserts aus diesem Modul; die
//! Seed-Liste hier bleibt der schnelle Regressionslauf ohne nightly.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::archive::{self, Budget};
use crate::download;
use crate::test_https;
use crate::updater::{self, DownloadOptions};

/// Feste Seed-Liste — der einzige "Zufall" im Lauf. Wer einen Fall reproduzieren
/// will, nennt Seed + Fallindex aus der Ausgabe.
const SEEDS: [u64; 8] = [
    0x0000_0000_0000_0001,
    0x9E37_79B9_7F4A_7C15,
    0x0123_4567_89AB_CDEF,
    0xDEAD_BEEF_CAFE_BABE,
    0x5EED_5EED_5EED_5EED,
    0x1234_5678_9ABC_DEF0,
    0x8000_0000_0000_0001,
    0xFFFF_FFFF_FFFF_FFFF,
];

/// Anzahl der Fälle mit Binärmüll als Eintragsname.
const BINARY_NAME_CASES: usize = 4;

/// Eintragsnamen, die ein Archiv nie enthalten darf. `../` und absolut sind
/// Escape-Versuche, `a//../..` kombiniert leere Segmente mit Aufstieg, der
/// Backslash-Fall trifft Windows-Pfadnormalisierung, `x/./..` den `CurDir`-Zweig.
const HOSTILE_NAMES: [&str; 6] = [
    "../evil.txt",
    "/abs/evil.txt",
    "a//../../evil.bin",
    "..\\..\\evil.txt",
    "a/../../evil.txt",
    "x/./../../evil.txt",
];

// ---------------------------------------------------------------------------
// Deterministischer Zufall
// ---------------------------------------------------------------------------

/// xorshift64 mit fester Schrittfolge. `seed | 1` schließt den Fixpunkt 0 aus
/// (xorshift bleibt sonst für immer 0).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, bound: usize) -> usize {
        assert!(bound > 0, "bound muss positiv sein");
        (self.next_u64() % bound as u64) as usize
    }

    fn byte(&mut self) -> u8 {
        (self.next_u64() >> 33) as u8
    }
}

// ---------------------------------------------------------------------------
// Gemeinsame Helfer
// ---------------------------------------------------------------------------

/// Frisches Arbeitsverzeichnis pro Test unter `target/test-tmp` (kein /tmp-Rest,
/// kein Netzzugriff).
fn scratch(tag: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-tmp/no-panic")
        .join(tag);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Prüft die Containment-Zusage: im Sandkasten liegt ausschließlich, was der Fall
/// erzeugen darf (die Archivdatei und ggf. der Zielordner). Ein `../evil.txt`
/// oder ein absolut geschriebener Pfad würde hier als fremder Eintrag auftauchen.
fn assert_only(dir: &Path, allowed: &[&str], context: &str) {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("{context}: Sandkasten nicht lesbar: {err}"))
        .map(|entry| {
            entry
                .expect("Verzeichniseintrag")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    let mut expected: Vec<String> = allowed.iter().map(|name| (*name).to_string()).collect();
    expected.sort();
    assert_eq!(
        names, expected,
        "{context}: nichts außerhalb des Zielordners angelegt"
    );
}

/// Prüft eine Ebene ÜBER dem Sandkasten. Ein Eintragsname `../../evil.txt` aus
/// dem Zielordner landet nicht im Sandkasten, sondern im gemeinsamen Wurzelordner
/// der Fälle — dort wäre er für `assert_only` unsichtbar. Erlaubt ist ausschließlich
/// das eigene `case-NNNN`-Verzeichnis jedes gelaufenen Falls.
fn assert_root_clean(root: &Path, context: &str) {
    let foreign: Vec<String> = fs::read_dir(root)
        .unwrap_or_else(|err| panic!("{context}: Fallwurzel nicht lesbar: {err}"))
        .map(|entry| {
            entry
                .expect("Verzeichniseintrag")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| {
            let digits = name.strip_prefix("case-").unwrap_or_default();
            !(digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    assert!(
        foreign.is_empty(),
        "{context}: Ausbruch über den Sandkasten hinaus angelegt: {foreign:?}"
    );
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

// ---------------------------------------------------------------------------
// Archiv-Fälle
// ---------------------------------------------------------------------------

/// Basis-Archive: zwei ZIPs (Store + Deflate) und zwei tars (roh + gzip), alle
/// über die bestehenden Test-Builder in `archive::tests` gebaut — dieselbe Form,
/// die der Produktionspfad im Betrieb sieht.
fn archive_bases() -> Vec<(&'static str, Vec<u8>)> {
    let zip_stored = archive::tests::build_zip(&[
        ("bin/llama-server", b"#!/bin/sh\nexit 0\n", 0o100755, 0, 18),
        ("lib/libfoo.so", b"ELFpayload", 0o100644, 0, 10),
    ]);
    let zip_deflated = archive::tests::build_zip(&[
        (
            "data.txt",
            b"compress me, this text repeats a lot",
            0o100644,
            8,
            38,
        ),
        ("nested/readme.md", b"# hi\n", 0o100644, 8, 5),
    ]);
    let tar = archive::tests::build_tar(&[("pkg/a.txt", b"hello"), ("pkg/b.txt", b"world")]);
    let tar_gz = gzip(&tar);
    vec![
        ("pkg.zip", zip_stored),
        ("deflated.zip", zip_deflated),
        ("pkg.tar", tar),
        ("pkg.tar.gz", tar_gz),
    ]
}

/// Mutationsarten. Die ZIP-spezifischen (CRC, EOCD) laufen nur auf ZIP-Basen,
/// weil ein tar diese Felder nicht hat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArchiveMutation {
    Bitflip,
    Truncate,
    FieldOverwrite,
    CrcCorrupt,
    EocdShift,
}

impl ArchiveMutation {
    const ALL: [ArchiveMutation; 5] = [
        ArchiveMutation::Bitflip,
        ArchiveMutation::Truncate,
        ArchiveMutation::FieldOverwrite,
        ArchiveMutation::CrcCorrupt,
        ArchiveMutation::EocdShift,
    ];

    /// Mutiert jede Bytefolge, nicht nur ZIPs.
    fn every_base(self) -> bool {
        matches!(
            self,
            ArchiveMutation::Bitflip | ArchiveMutation::Truncate | ArchiveMutation::FieldOverwrite
        )
    }

    fn code(self) -> u64 {
        match self {
            ArchiveMutation::Bitflip => 0x11,
            ArchiveMutation::Truncate => 0x22,
            ArchiveMutation::FieldOverwrite => 0x33,
            ArchiveMutation::CrcCorrupt => 0x44,
            ArchiveMutation::EocdShift => 0x55,
        }
    }
}

/// Ein einzelner Archiv-Fall: Dateiname (bestimmt die Endungs-Auswahl),
/// verstümmelte Bytes und das Budget, mit dem entpackt wird.
struct ArchiveCase {
    label: String,
    file_name: String,
    bytes: Vec<u8>,
    budget: Budget,
}

fn apply_archive_mutation(mutation: ArchiveMutation, rng: &mut Rng, base: &[u8]) -> Vec<u8> {
    let mut bytes = base.to_vec();
    if bytes.is_empty() {
        return bytes;
    }
    match mutation {
        ArchiveMutation::Bitflip => {
            // 1..=8 Bitflips an beliebigen Stellen: kippt Signaturen, Längen und
            // Nutzdaten gleichermaßen.
            let flips = 1 + rng.below(8);
            for _ in 0..flips {
                let at = rng.below(bytes.len());
                let bit = rng.below(8);
                bytes[at] ^= 1u8 << bit;
            }
        }
        ArchiveMutation::Truncate => {
            let keep = rng.below(bytes.len() + 1);
            bytes.truncate(keep);
        }
        ArchiveMutation::FieldOverwrite => {
            // Überschreibt 1..=8-Byte-Fenster mit Zufallswerten: deckt gelogene
            // Größen-/Längenfelder, CRC-Felder und EOCD-Zähler ab.
            let writes = 1 + rng.below(6);
            for _ in 0..writes {
                let at = rng.below(bytes.len());
                let width = 1 + rng.below(8);
                let values = rng.next_u64().to_le_bytes();
                for offset in 0..width {
                    if at + offset < bytes.len() {
                        bytes[at + offset] = values[offset % values.len()];
                    }
                }
            }
        }
        ArchiveMutation::CrcCorrupt => {
            let value = rng.next_u64() as u32;
            corrupt_crc(&mut bytes, value);
        }
        ArchiveMutation::EocdShift => {
            shift_eocd(&mut bytes, rng);
        }
    }
    bytes
}

/// Setzt jedes CRC-Feld (Local File Header +14, Central Directory +16) auf einen
/// falschen Wert — die Nutzdaten selbst bleiben lesbar, damit der CRC-Zweig
/// tatsächlich getroffen wird statt eines früheren Parser-Abbruchs.
fn corrupt_crc(bytes: &mut [u8], value: u32) {
    let mut patched = 0usize;
    let mut at = 0usize;
    while at + 4 <= bytes.len() {
        let field = if bytes[at..].starts_with(b"PK\x03\x04") {
            Some(at + 14)
        } else if bytes[at..].starts_with(b"PK\x01\x02") {
            Some(at + 16)
        } else {
            None
        };
        if let Some(position) = field {
            if position + 4 <= bytes.len() {
                bytes[position..position + 4].copy_from_slice(&value.to_le_bytes());
                patched += 1;
            }
        }
        at += 1;
    }
    assert!(patched > 0, "Harness: ZIP-Basis ohne CRC-Felder");
}

/// Verschiebt EOCD-Zeiger/-Größe (Zentralverzeichnis zeigt ins Leere) oder
/// schneidet das EOCD nach der Signatur ab. Beide Formen sind klassische
/// Archiv-Verstümmelungen, keine gültigen ZIPs.
fn shift_eocd(bytes: &mut Vec<u8>, rng: &mut Rng) {
    let mut eocd = None;
    let mut at = 0usize;
    while at + 4 <= bytes.len() {
        if bytes[at..].starts_with(b"PK\x05\x06") {
            eocd = Some(at);
        }
        at += 1;
    }
    let Some(start) = eocd else {
        // tar-Basis hat kein EOCD — dann bleibt nur die reine Signatur-Erhaltung.
        return;
    };
    if start + 22 > bytes.len() {
        bytes.truncate(start + 4);
        return;
    }
    let delta = (1 + rng.below(4096)) as u32;
    let central_size = u32::from_le_bytes([
        bytes[start + 12],
        bytes[start + 13],
        bytes[start + 14],
        bytes[start + 15],
    ]);
    let central_offset = u32::from_le_bytes([
        bytes[start + 16],
        bytes[start + 17],
        bytes[start + 18],
        bytes[start + 19],
    ]);
    bytes[start + 12..start + 16].copy_from_slice(&central_size.wrapping_add(delta).to_le_bytes());
    bytes[start + 16..start + 20]
        .copy_from_slice(&central_offset.wrapping_add(delta).to_le_bytes());
}

/// Ersetzt die Namensfelder im Local File Header und im Zentralverzeichnis —
/// für Namen, die kein `&str` sein können (Binärmüll mit NUL, 0xFF, Slashes).
fn rewrite_zip_names(bytes: &mut [u8], name: &[u8]) {
    let mut at = 0usize;
    while at + 4 <= bytes.len() {
        let local = bytes[at..].starts_with(b"PK\x03\x04");
        let central = !local && bytes[at..].starts_with(b"PK\x01\x02");
        if local || central {
            let (name_at, len_at) = if local {
                (at + 30, at + 26)
            } else {
                (at + 46, at + 28)
            };
            if len_at + 2 <= bytes.len() {
                let len = u16::from_le_bytes([bytes[len_at], bytes[len_at + 1]]) as usize;
                if len == name.len() && name_at + len <= bytes.len() {
                    bytes[name_at..name_at + len].copy_from_slice(name);
                }
            }
        }
        at += 1;
    }
}

/// Baut alle Archiv-Fälle deterministisch auf: 16 Mutationen je Seed (2 ZIPs ×
/// 5 + 2 tars × 3), die feindlichen Namen als ZIP und tar, vier Binärmüll-Namen
/// und je Seed einen reinen Zufallsblob.
fn archive_cases() -> Vec<ArchiveCase> {
    let bases = archive_bases();
    let zip_bases = bases
        .iter()
        .filter(|(name, _)| name.ends_with(".zip"))
        .count();
    let tar_bases = bases.len() - zip_bases;
    let mut cases = Vec::new();
    let mut index = 0usize;

    for seed in SEEDS {
        for (name, base) in &bases {
            let is_zip = name.ends_with(".zip");
            for mutation in ArchiveMutation::ALL {
                if !mutation.every_base() && !is_zip {
                    continue;
                }
                let mut rng = Rng::new(seed ^ ((index as u64 + 1) << 8) ^ mutation.code());
                let bytes = apply_archive_mutation(mutation, &mut rng, base);
                cases.push(ArchiveCase {
                    label: format!("{name} {mutation:?} seed={seed:#x}"),
                    file_name: (*name).to_string(),
                    bytes,
                    budget: Budget::default(),
                });
                index += 1;
            }
        }
    }

    for hostile in HOSTILE_NAMES {
        let zip = archive::tests::build_zip(&[(hostile, b"pwn", 0o100644, 0, 3)]);
        let tar = archive::tests::build_tar(&[(hostile, b"pwn")]);
        cases.push(ArchiveCase {
            label: format!("zip entry {hostile:?}"),
            file_name: "hostile.zip".to_string(),
            bytes: zip,
            budget: Budget::default(),
        });
        cases.push(ArchiveCase {
            label: format!("tar entry {hostile:?}"),
            file_name: "hostile.tar".to_string(),
            bytes: tar,
            budget: Budget::default(),
        });
    }

    // Binärmüll als Eintragsname: 24 zufällige Bytes in einem 24 Byte langen
    // Namensfeld, damit die Offsets gültig bleiben und nur der Name kaputt ist.
    for seed in &SEEDS[..BINARY_NAME_CASES] {
        let mut rng = Rng::new(*seed ^ 0xB1A4_0344);
        let placeholder = "aaaaaaaaaaaaaaaaaaaaaaaa";
        let mut zip = archive::tests::build_zip(&[(placeholder, b"payload", 0o100644, 0, 7)]);
        let junk: Vec<u8> = (0..placeholder.len()).map(|_| rng.byte()).collect();
        rewrite_zip_names(&mut zip, &junk);
        cases.push(ArchiveCase {
            label: format!("binary entry name seed={seed:#x}"),
            file_name: "binary-name.zip".to_string(),
            bytes: zip,
            budget: Budget::default(),
        });
    }

    // Reiner Zufall ohne jede Struktur, alternierend als .zip/.tar einsortiert.
    for (count, seed) in SEEDS.iter().enumerate() {
        let mut rng = Rng::new(*seed ^ 0xB10B_1234);
        let len = 1 + rng.below(4096);
        let bytes: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        let file_name = if count % 2 == 0 {
            "junk.zip"
        } else {
            "junk.tar"
        };
        cases.push(ArchiveCase {
            label: format!("random blob seed={seed:#x}"),
            file_name: file_name.to_string(),
            bytes,
            budget: Budget::new(64, 2),
        });
    }

    let expected = SEEDS.len() * (zip_bases * 5 + tar_bases * 3)
        + HOSTILE_NAMES.len() * 2
        + BINARY_NAME_CASES
        + SEEDS.len();
    assert_eq!(
        cases.len(),
        expected,
        "Fallzahl der Archiv-Mutationen weicht vom Aufbau ab"
    );
    cases
}

/// Entpackt einen Fall im eigenen Sandkasten und prüft die beiden Zusagen
/// (kein Panic, keine Spur außerhalb des Zielordners). Liefert `true` für `Ok`.
fn run_archive_case(root: &Path, index: usize, case: &ArchiveCase) -> bool {
    let sandbox = root.join(format!("case-{index:04}"));
    fs::create_dir_all(&sandbox).expect("Sandkasten");
    let archive_path = sandbox.join(&case.file_name);
    fs::write(&archive_path, &case.bytes).expect("Archiv schreiben");
    let target = sandbox.join("out");

    let result = archive::extract(&archive_path, &target, case.budget);

    let allowed: &[&str] = if target.exists() {
        &[case.file_name.as_str(), "out"]
    } else {
        &[case.file_name.as_str()]
    };
    assert_only(&sandbox, allowed, &case.label);
    assert_root_clean(root, &case.label);

    match &result {
        Ok(extracted) => {
            assert_eq!(extracted.dir, target, "{}: Zielordner", case.label);
            assert!(target.is_dir(), "{}: Zielordner nach Ok", case.label);
            true
        }
        Err(err) => {
            // Auch die Meldungs-Bausteine dürfen nicht paniken (sie laufen in der
            // UI auf genau diesen Fehlern).
            let _ = err.key();
            let _ = err.detail();
            let _ = err.to_string();
            false
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP-/Range-Fälle
// ---------------------------------------------------------------------------

/// Eine Antwort, die der Loopback-Server unverändert zurückgibt.
struct ResponseCase {
    label: String,
    /// Komplette Rohantwort (Kopfzeilen inkl. Leerzeile plus Rumpf).
    reply: Vec<u8>,
    resume: bool,
    /// Bytes, die vor dem Aufruf schon in der Zieldatei liegen.
    existing: usize,
}

impl ResponseCase {
    fn new(
        label: impl Into<String>,
        head: &str,
        body: &[u8],
        resume: bool,
        existing: usize,
    ) -> Self {
        let mut reply = head.as_bytes().to_vec();
        reply.extend_from_slice(body);
        ResponseCase {
            label: label.into(),
            reply,
            resume,
            existing,
        }
    }
}

/// Kopfzeilen einer Antwort; die Länge setzt der Aufrufer selbst — nur so lässt
/// sich ein lügender `Content-Length` bauen.
fn http_head(status: &str, headers: &[(&str, &str)]) -> String {
    let mut head = format!("HTTP/1.1 {status}\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    head
}

/// Alle Antwortmutationen: gelogene Längen, kaputte/fehlende `Content-Range`,
/// `200` trotz Range, `416` ohne Range, Abbruch mitten im Rumpf, Header-Müll,
/// Statuswirrwarr und Bitflips an einer gültigen `206`-Antwort.
fn download_cases() -> Vec<ResponseCase> {
    let body: Vec<u8> = (0..100u8).collect();
    let short = &body[..10];
    let full = http_head("200 OK", &[("Content-Length", "100")]);
    let mut cases = Vec::new();

    cases.push(ResponseCase::new("200 complete", &full, &body, true, 0));

    // Gelogene Längen: kleiner als der Rumpf, größer als der Rumpf, unlesbar,
    // doppelt — und ein Abbruch mitten im Rumpf (Verbindung endet vor der
    // angekündigten Länge).
    let lying_small = http_head("200 OK", &[("Content-Length", "10")]);
    cases.push(ResponseCase::new(
        "200 content-length smaller than body",
        &lying_small,
        &body,
        true,
        0,
    ));
    let lying_large = http_head("200 OK", &[("Content-Length", "100")]);
    cases.push(ResponseCase::new(
        "200 content-length larger than body",
        &lying_large,
        short,
        true,
        0,
    ));
    let abort = http_head("200 OK", &[("Content-Length", "1000")]);
    cases.push(ResponseCase::new(
        "200 connection ends mid-body",
        &abort,
        short,
        true,
        0,
    ));
    let junk_length = http_head("200 OK", &[("Content-Length", "not-a-number")]);
    cases.push(ResponseCase::new(
        "200 junk content-length",
        &junk_length,
        short,
        true,
        0,
    ));
    let duplicate_length = http_head(
        "200 OK",
        &[("Content-Length", "50"), ("Content-Length", "100")],
    );
    cases.push(ResponseCase::new(
        "200 duplicate content-length",
        &duplicate_length,
        &body,
        true,
        0,
    ));
    let no_length = http_head("200 OK", &[]);
    cases.push(ResponseCase::new(
        "200 without content-length",
        &no_length,
        &body,
        true,
        0,
    ));

    // 200 trotz Range-Header: der Server ignoriert die Fortsetzung, die Datei
    // muss neu geschrieben werden statt doppelt zu zählen.
    cases.push(ResponseCase::new(
        "200 ignores range with existing part",
        &full,
        &body,
        true,
        30,
    ));

    // 206-Varianten: kaputte Range-Angabe, fehlende Range-Angabe, leerer Rumpf,
    // Range die nicht zum vorhandenen Rest passt, 206 ohne vorhandene Datei.
    let range_junk = http_head(
        "206 Partial Content",
        &[("Content-Length", "70"), ("Content-Range", "bytes garbage")],
    );
    cases.push(ResponseCase::new(
        "206 junk content-range",
        &range_junk,
        &body[30..],
        true,
        30,
    ));
    let range_missing = http_head("206 Partial Content", &[("Content-Length", "70")]);
    cases.push(ResponseCase::new(
        "206 without content-range",
        &range_missing,
        &body[30..],
        true,
        30,
    ));
    let range_empty = http_head(
        "206 Partial Content",
        &[("Content-Length", "0"), ("Content-Range", "bytes 30-29/30")],
    );
    cases.push(ResponseCase::new(
        "206 empty body",
        &range_empty,
        &[],
        true,
        30,
    ));
    let range_mismatch = http_head(
        "206 Partial Content",
        &[
            ("Content-Length", "100"),
            ("Content-Range", "bytes 0-99/100"),
        ],
    );
    cases.push(ResponseCase::new(
        "206 content-range does not match existing part",
        &range_mismatch,
        &body,
        true,
        30,
    ));
    cases.push(ResponseCase::new(
        "206 without existing part",
        &range_mismatch,
        &body,
        true,
        0,
    ));

    // 416 mit und ohne vorhandene Datei (ohne Datei ist es ein Statusfehler).
    let range_416 = http_head("416 Range Not Satisfiable", &[]);
    cases.push(ResponseCase::new(
        "416 with existing part",
        &range_416,
        &[],
        true,
        42,
    ));
    cases.push(ResponseCase::new(
        "416 without existing part",
        &range_416,
        &[],
        true,
        0,
    ));

    for status in [
        "401 Unauthorized",
        "403 Forbidden",
        "404 Not Found",
        "500 Internal Server Error",
        "204 No Content",
        "304 Not Modified",
        "599 Custom",
    ] {
        let head = http_head(status, &[("Content-Length", "3")]);
        cases.push(ResponseCase::new(
            format!("status {status}"),
            &head,
            b"nah",
            true,
            0,
        ));
    }

    // Header-Müll: Binärwerte, Zeile ohne Doppelpunkt, 4 KiB langer Wert.
    let junk_value = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nX-Junk: \u{1}\u{2}\u{7f}\r\nConnection: close\r\n\r\n";
    cases.push(ResponseCase::new(
        "junk header value",
        junk_value,
        short,
        true,
        0,
    ));
    let no_colon =
        "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nBogusHeaderLine\r\nConnection: close\r\n\r\n";
    cases.push(ResponseCase::new(
        "header line without colon",
        no_colon,
        short,
        true,
        0,
    ));
    let long_value = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nX-Long: {}\r\nConnection: close\r\n\r\n",
        "a".repeat(4096)
    );
    cases.push(ResponseCase::new(
        "oversized header value",
        &long_value,
        short,
        true,
        0,
    ));

    // Weitere Status- und Rumpfformen: 3xx ohne brauchbares Location, leerer
    // Rumpf, riesiger angekündigter Rumpf, 200 mit Range-Kopfzeile, chunked.
    let no_location = http_head("302 Found", &[("Content-Length", "0")]);
    cases.push(ResponseCase::new(
        "302 without location",
        &no_location,
        &[],
        true,
        0,
    ));
    let junk_location = http_head(
        "302 Found",
        &[("Location", "ht!tp::/\\0 jUnK"), ("Content-Length", "0")],
    );
    cases.push(ResponseCase::new(
        "302 junk location",
        &junk_location,
        &[],
        true,
        0,
    ));
    let empty_body = http_head("200 OK", &[("Content-Length", "0")]);
    cases.push(ResponseCase::new(
        "200 empty body",
        &empty_body,
        &[],
        true,
        0,
    ));
    let huge_claim = http_head("200 OK", &[("Content-Length", "1099511627776")]);
    cases.push(ResponseCase::new(
        "200 claims 1 TiB but sends 10 bytes",
        &huge_claim,
        short,
        true,
        0,
    ));
    let range_on_200 = http_head(
        "200 OK",
        &[
            ("Content-Length", "100"),
            ("Content-Range", "bytes 0-99/100"),
        ],
    );
    cases.push(ResponseCase::new(
        "200 carrying a content-range header",
        &range_on_200,
        &body,
        true,
        30,
    ));
    let chunked_ok = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n10\r\nthe-chunk-body!!\r\n0\r\n\r\n";
    cases.push(ResponseCase::new(
        "200 chunked body without content-length",
        chunked_ok,
        b"",
        true,
        0,
    ));
    let chunked_broken = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\nzz\r\nthe-chunk-body!!\r\n";
    cases.push(ResponseCase::new(
        "200 chunked with broken chunk size",
        chunked_broken,
        b"",
        true,
        0,
    ));
    for status in ["415 Unsupported Media Type", "429 Too Many Requests"] {
        let head = http_head(status, &[("Content-Length", "2")]);
        cases.push(ResponseCase::new(
            format!("status {status}"),
            &head,
            b"no",
            true,
            0,
        ));
    }

    // Gar kein HTTP: kaputte Statuszeile, Freitext, leere Antwort.
    cases.push(ResponseCase::new(
        "garbage status line",
        "HTTP/1.1 GARBAGE\r\n\r\n",
        b"",
        true,
        0,
    ));
    cases.push(ResponseCase::new(
        "not http at all",
        "not http, definitely\r\n\r\n",
        b"junk",
        true,
        0,
    ));
    cases.push(ResponseCase::new("empty reply", "", b"", true, 0));

    // Bitflips/Truncation an einer gültigen 206-Antwort: der eigentliche
    // Fuzz-Teil, aber mit fester Seed-Liste reproduzierbar.
    let valid_206 = {
        let mut reply = http_head(
            "206 Partial Content",
            &[
                ("Content-Length", "70"),
                ("Content-Range", "bytes 30-99/100"),
            ],
        )
        .into_bytes();
        reply.extend_from_slice(&body[30..]);
        reply
    };
    for seed in &SEEDS {
        let mut rng = Rng::new(*seed ^ 0x5EED_D00D);
        let mut reply = valid_206.clone();
        let flips = 1 + rng.below(12);
        for _ in 0..flips {
            let at = rng.below(reply.len());
            let bit = rng.below(8);
            reply[at] ^= 1u8 << bit;
        }
        if rng.below(2) == 0 {
            let keep = rng.below(reply.len() + 1);
            reply.truncate(keep);
        }
        cases.push(ResponseCase {
            label: format!("206 mutated seed={seed:#x}"),
            reply,
            resume: true,
            existing: 30,
        });
    }

    cases
}

/// Fährt einen Antwortfall gegen den echten Loopback-TLS-Server und prüft die
/// Zusagen: kein Panic, nie mehr Bytes auf Platte als gesendet, im `Ok`-Fall
/// Dateigröße == `outcome.bytes` und `outcome.bytes <= outcome.total`.
async fn run_download_case(root: &Path, index: usize, case: &ResponseCase) -> bool {
    let reply = case.reply.clone();
    let server = test_https::spawn_server(move |_| reply.clone()).await;
    let dest = root.join(format!("case-{index:03}.part"));
    let _ = fs::remove_file(&dest);
    if case.existing > 0 {
        fs::write(&dest, vec![0xAAu8; case.existing]).expect("Rest-Datei");
    }

    let outcome = download::download_to_file(
        &test_https::client(),
        &server.url("/pkg.exe"),
        &dest,
        case.resume,
        |_| {},
    )
    .await;

    let on_disk = fs::metadata(&dest).map(|meta| meta.len()).unwrap_or(0);
    let sent = case.existing as u64 + case.reply.len() as u64;
    assert!(
        on_disk <= sent,
        "{}: nie mehr Bytes als gesendet ({on_disk} > {sent})",
        case.label
    );

    match outcome {
        Ok(outcome) => {
            assert_eq!(
                on_disk, outcome.bytes,
                "{}: Dateigröße == gemeldete Bytes",
                case.label
            );
            if let Some(total) = outcome.total {
                assert!(
                    outcome.bytes <= total,
                    "{}: gemeldete Bytes ({}) <= total ({total})",
                    case.label,
                    outcome.bytes
                );
            }
            true
        }
        Err(err) => {
            let _ = err.key();
            let _ = err.status();
            let _ = err.to_string();
            false
        }
    }
}

/// Ein Fall für `updater::download_file_with`: Rohantwort plus erwarteter Digest.
struct UpdaterCase {
    label: String,
    reply: Vec<u8>,
    sha256: Option<String>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Antwortmutationen gegen den Update-Download (Digest-Prüfung inklusive).
fn updater_cases() -> Vec<UpdaterCase> {
    let body = b"installer-bytes".to_vec();
    let good = sha256_hex(&body);
    let full = http_head("200 OK", &[("Content-Length", "15")]);
    let mut cases = vec![
        UpdaterCase {
            label: "200 with matching digest".to_string(),
            reply: ResponseCase::new("", &full, &body, true, 0).reply,
            sha256: Some(good.clone()),
        },
        UpdaterCase {
            label: "200 with wrong digest".to_string(),
            reply: ResponseCase::new("", &full, &body, true, 0).reply,
            sha256: Some(sha256_hex(b"something else")),
        },
        UpdaterCase {
            label: "200 without digest".to_string(),
            reply: ResponseCase::new("", &full, &body, true, 0).reply,
            sha256: None,
        },
        UpdaterCase {
            label: "200 connection ends mid-body".to_string(),
            reply: ResponseCase::new(
                "",
                &http_head("200 OK", &[("Content-Length", "1500")]),
                &body,
                true,
                0,
            )
            .reply,
            sha256: Some(good.clone()),
        },
        UpdaterCase {
            label: "500 server error".to_string(),
            reply: ResponseCase::new(
                "",
                &http_head("500 Internal Server Error", &[("Content-Length", "3")]),
                b"nah",
                true,
                0,
            )
            .reply,
            sha256: Some(good.clone()),
        },
        UpdaterCase {
            label: "garbage reply".to_string(),
            reply: b"definitely not http\r\n\r\n".to_vec(),
            sha256: Some(good.clone()),
        },
        UpdaterCase {
            label: "206 empty body".to_string(),
            reply: ResponseCase::new(
                "",
                &http_head("206 Partial Content", &[("Content-Length", "0")]),
                b"",
                true,
                0,
            )
            .reply,
            sha256: Some(good),
        },
    ];

    let valid = ResponseCase::new("", &full, &body, true, 0).reply;
    for seed in &SEEDS[..4] {
        let mut rng = Rng::new(*seed ^ 0xF00D_1234);
        let mut reply = valid.clone();
        let flips = 1 + rng.below(10);
        for _ in 0..flips {
            let at = rng.below(reply.len());
            let bit = rng.below(8);
            reply[at] ^= 1u8 << bit;
        }
        cases.push(UpdaterCase {
            label: format!("mutated reply seed={seed:#x}"),
            reply,
            sha256: Some(sha256_hex(&body)),
        });
    }
    cases
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// Archiv-Mutationen: `Ok` oder `Err`, nie Panic — und bei `Err` nichts außerhalb
/// des Zielordners. Gibt Fallzahl und Ok-Anteil aus.
#[test]
fn archive_mutations_never_panic() {
    let root = scratch("archives");
    let cases = archive_cases();
    let mut ok_cases = 0usize;
    let started = std::time::Instant::now();

    for (index, case) in cases.iter().enumerate() {
        if run_archive_case(&root, index, case) {
            ok_cases += 1;
        }
    }

    println!(
        "no_panic archive: {} Faelle, {} davon Ok, {:?}",
        cases.len(),
        ok_cases,
        started.elapsed()
    );
    assert!(
        cases.len() >= 140,
        "Fallzahl geschrumpft: {} Faelle",
        cases.len()
    );
}

/// HTTP-/Range-Mutationen: `Ok`/`Err` ohne Panic, Dateigröße nie größer als
/// gesendet und im `Ok`-Fall genau `outcome.bytes`.
#[tokio::test]
async fn download_response_mutations_never_panic() {
    let root = scratch("downloads");
    let cases = download_cases();
    let mut ok_cases = 0usize;
    let started = std::time::Instant::now();

    for (index, case) in cases.iter().enumerate() {
        if run_download_case(&root, index, case).await {
            ok_cases += 1;
        }
    }

    println!(
        "no_panic download: {} Antwortmutationen, {} davon Ok, {:?}",
        cases.len(),
        ok_cases,
        started.elapsed()
    );
    assert!(
        cases.len() >= 40,
        "Fallzahl geschrumpft: {} Faelle",
        cases.len()
    );
}

/// Update-Download: gleiche Antwortmutationen plus Digest-Zusage (`Err` ⇒ die
/// Zieldatei ist wieder weg).
#[tokio::test]
async fn updater_response_mutations_never_panic() {
    let root = scratch("updater");
    let cases = updater_cases();
    let mut ok_cases = 0usize;

    for (index, case) in cases.iter().enumerate() {
        let reply = case.reply.clone();
        let server = test_https::spawn_server(move |_| reply.clone()).await;
        let dest = root.join(format!("case-{index:03}.exe"));
        let options = DownloadOptions {
            inactivity: Duration::from_secs(5),
            sha256: case.sha256.clone(),
        };

        let result = updater::download_file_with(
            &test_https::client(),
            &server.url("/ModelHarbor-Setup.exe"),
            &dest,
            options,
            |_| {},
        )
        .await;

        match result {
            Ok(download) => {
                ok_cases += 1;
                let on_disk = fs::metadata(&dest).map(|meta| meta.len()).unwrap_or(0);
                assert_eq!(on_disk, download.size, "{}: Dateigröße == size", case.label);
            }
            Err(err) => {
                let _ = err.code();
                let _ = err.to_string();
                assert!(
                    !dest.exists(),
                    "{}: ungeprüfte Datei muss nach einem Fehler entfernt sein",
                    case.label
                );
            }
        }
    }

    println!(
        "no_panic updater: {} Antwortmutationen, {} davon Ok",
        cases.len(),
        ok_cases
    );
    assert!(
        cases.len() >= 10,
        "Fallzahl geschrumpft: {} Faelle",
        cases.len()
    );
}

/// Ohne diese Probe wäre „deterministisch“ nur eine Behauptung im Modulkopf:
/// derselbe Lauf muss byte-gleiche Archiv-Eingaben erzeugen.
#[test]
fn no_panic_harness_is_deterministic() {
    let fingerprint = |cases: &[ArchiveCase]| -> Vec<(String, String, Vec<u8>)> {
        cases
            .iter()
            .map(|case| {
                (
                    case.label.clone(),
                    case.file_name.clone(),
                    case.bytes.clone(),
                )
            })
            .collect()
    };
    let first = archive_cases();
    let second = archive_cases();
    assert!(!first.is_empty(), "Harness erzeugt Faelle");
    assert_eq!(
        fingerprint(&first),
        fingerprint(&second),
        "derselbe Seed muss dieselben Archiv-Bytes erzeugen"
    );
    // Zwei Seeds dürfen nicht dieselbe Mutation liefern, sonst wäre die
    // Seed-Liste nur Dekoration.
    let distinct: std::collections::HashSet<&Vec<u8>> =
        first.iter().map(|case| &case.bytes).collect();
    assert!(distinct.len() > 1, "Mutationen sind seed-abhaengig");
}
