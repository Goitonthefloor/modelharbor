//! ONNX-Backend: Python-Venv mit `onnxruntime-genai`.
//!
//! Port von `installOnnxBackend`, `pickSystemPython`, `ensureUv`,
//! `findUvBinary`, `uvAssetFor`, `isSupportedOnnxPython` und
//! `onnxInstallCommand` aus `electron/backends.js`.
//!
//! Das ONNX-Backend hat kein llama.cpp-Archiv: das venue selbst **ist** das
//! Backend. Zwei Wege führen dorthin:
//!
//! 1. **System-Python 3.11/3.12** (bevorzugt) — `python -m venv`, dann `pip`
//!    aus dem venv.
//! 2. **Ohne passendes System-Python** — `uv` (astral-sh) wird in
//!    `<install_root>/onnx-tools` geladen, bringt CPython
//!    [`ONNX_PYTHON_PIN`] selbst mit und legt das venv an; installiert wird
//!    anschließend über `uv pip`, weil ein uv-venv kein `pip` enthält.
//!
//! ## Sicherheitseigenschaft: immer der Hash-Lock
//!
//! Beide Wege installieren ausschließlich aus dem mitgelieferten Lock
//! ([`ONNX_REQUIREMENTS`], exakte Versionen plus SHA256 je Wheel) mit
//! `--require-hashes`. Es gibt keinen Pfad, der einen nackten Paketnamen
//! auflöst. [`onnx_install_command`] ist deshalb rein funktional und in beiden
//! Varianten getestet.
//!
//! ## Warum die Lock-Datei kopiert wird (asar-Argument)
//!
//! In der Electron-Fassung liegt [`ONNX_REQUIREMENTS`] im `app.asar`.
//! `pip`/`uv` können aus einem asar-Archiv nicht lesen — sie bekommen einen
//! echten Dateipfad. Deshalb wird der eingebettete Inhalt einmal nach
//! `<install_root>/onnx/onnx-requirements.txt` geschrieben und **nur dieser
//! Pfad** an den Installer gegeben. Hier ist der Inhalt per `include_str!`
//! eingebettet (eine Quelle: `electron/onnx-requirements.txt`), die Kopie ins
//! Dateisystem bleibt aus demselben Grund bestehen.
//!
//! ## Prozessaufrufe
//!
//! Die echten `exec`-Schritte laufen über [`CommandRunner`]. Die Vorgabe
//! ([`SystemCommandRunner`]) startet Prozesse mit `std::process`, ohne Shell
//! und ohne Fenster; Tests setzen einen Doppel ein und prüfen Reihenfolge und
//! Argumente, ohne ein venv anzulegen.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::archive::{self, ArchiveError, Budget};
use crate::backend_install::InstallProgress;
use crate::backends::{self, Arch, BackendError, InstalledBackend, Platform};
use crate::download::{self, DownloadError};
use crate::hf::{self, HfError};
use crate::integrity::{self, Expected, IntegrityError};
use crate::paths::{self, PathError};
use crate::updater;

/// Backend-ID des Python-Backends in [`crate::backends::BACKENDS`].
pub const ONNX_BACKEND_ID: &str = "onnx";

/// Exakter CPython-Patch für den uv-Pfad (kein stiller Drift auf neue Builds).
pub const ONNX_PYTHON_PIN: &str = "3.12.13";

/// Mitgelieferte Lock-Datei: exakte Versionen plus SHA256 aller passenden Wheels.
pub const ONNX_REQUIREMENTS: &str = "onnx-requirements.txt";

/// Untergrenze: `onnxruntime-genai` veröffentlicht keine cp310-Wheels mehr.
pub const ONNX_PYTHON_MIN: (u32, u32) = (3, 11);

/// Obergrenze (exklusiv): der Lock führt nur cp311/cp312-Hashes.
pub const ONNX_PYTHON_MAX_EXCLUSIVE: (u32, u32) = (3, 13);

/// Ordner unterhalb der Installationswurzel, in dem `uv` landet.
pub const ONNX_TOOLS_DIR: &str = "onnx-tools";

/// Wie tief [`find_uv_binary`] sucht (JS: `if (depth > 4) return;`).
pub const FIND_UV_MAX_DEPTH: u8 = 4;

/// Zeitlimit für `--version`-Proben (JS: `timeout: 10000`).
pub const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Release-Endpunkt von astral/uv (`releases/latest`, ein einzelnes Objekt).
pub const UV_RELEASES_API: &str = "https://api.github.com/repos/astral-sh/uv/releases/latest";

/// Inhalt des Lock. Eine Quelle: `electron/onnx-requirements.txt` — die Datei
/// wird beim Bauen eingebettet, damit Lock und Code nie auseinanderlaufen.
pub const ONNX_REQUIREMENTS_LOCK: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../electron/onnx-requirements.txt"
));

/// Fortschrittstext, den das Original für venv/uv-Schritte meldet.
const VENV_LABEL: &str = "Python-Venv anlegen";
const UV_PYTHON_LABEL: &str = "Python 3.12 (uv)";
const GENAI_LABEL: &str = "onnxruntime-genai";

/// Kandidaten für ein System-Python, in Prüfreihenfolge (Windows: `py`-Launcher
/// zuerst, sonst die versionierten Interpreter).
const WINDOWS_PYTHON_CANDIDATES: &[&str] = &["py -3.12", "py -3.11", "python3.12", "python"];
const UNIX_PYTHON_CANDIDATES: &[&str] = &["python3.12", "python3.11", "python3"];

/* ------------------------------ Kontext ------------------------------ */

/// Alles, was die ONNX-Installation außer Pfad und Rückruf braucht.
///
/// `platform`/`arch` sind injizierbar (Tests, Cross-Checks);
/// `uv_release_api` zeigt in Tests auf einen lokalen HTTP-Server.
#[derive(Debug, Clone)]
pub struct OnnxContext {
    pub client: reqwest::Client,
    pub platform: Platform,
    pub arch: Arch,
    pub uv_release_api: String,
}

impl OnnxContext {
    /// Kontext für eine explizit gewählte Plattform.
    pub fn new(platform: Platform, arch: Arch) -> Self {
        OnnxContext {
            client: download::client(),
            platform,
            arch,
            uv_release_api: UV_RELEASES_API.to_string(),
        }
    }

    /// Kontext der laufenden Plattform — entspricht `process.platform`/`process.arch`.
    pub fn detect() -> Self {
        let platform = if cfg!(target_os = "windows") {
            Platform::Win32
        } else if cfg!(target_os = "macos") {
            Platform::Darwin
        } else {
            Platform::Linux
        };
        let arch = if cfg!(target_arch = "aarch64") {
            Arch::Arm64
        } else {
            Arch::X64
        };
        Self::new(platform, arch)
    }

    /// Ersetzt den uv-Release-Endpunkt (Tests, Spiegel).
    pub fn with_uv_release_api(mut self, api: impl Into<String>) -> Self {
        self.uv_release_api = api.into();
        self
    }
}

/* --------------------------- Reine Helfer --------------------------- */

/// Liegt `version` im unterstützten Bereich? Untergrenze inklusiv
/// [`ONNX_PYTHON_MIN`], Obergrenze exklusiv [`ONNX_PYTHON_MAX_EXCLUSIVE`].
///
/// Bewusst als Tupel-Vergleich und nicht über `f64` wie im Original: dort wird
/// `"3.20"` zu `3.2` und gälte fälschlich als unterstützt.
pub fn is_supported_onnx_python(version: (u32, u32)) -> bool {
    version >= ONNX_PYTHON_MIN && version < ONNX_PYTHON_MAX_EXCLUSIVE
}

/// Liest die ersten beiden Versionszahlen aus beliebigem Text
/// (`"Python 3.12.13"` → `(3, 12)`) — wie `out.match(/(\d+)\.(\d+)/)`.
pub fn parse_python_version(text: &str) -> Option<(u32, u32)> {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if !chars[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let (major, after_major) = read_number(&chars, index);
        if chars.get(after_major) == Some(&'.') {
            let (minor, after_minor) = read_number(&chars, after_major + 1);
            if after_minor > after_major + 1 {
                return Some((major, minor));
            }
        }
        index = after_major.max(index + 1);
    }
    None
}

fn read_number(chars: &[char], start: usize) -> (u32, usize) {
    let mut value: u32 = 0;
    let mut index = start;
    while index < chars.len() && chars[index].is_ascii_digit() {
        value = value
            .saturating_mul(10)
            .saturating_add(chars[index].to_digit(10).unwrap_or(0));
        index += 1;
    }
    (value, index)
}

/// Name des uv-Release-Assets für Plattform/Architektur.
///
/// `Platform::Any`/`Arch::Any` haben kein Archiv — die Installation braucht eine
/// konkrete Zielplattform.
pub fn uv_asset_for(platform: Platform, arch: Arch) -> Option<&'static str> {
    match (platform, arch) {
        (Platform::Linux, Arch::X64) => Some("uv-x86_64-unknown-linux-gnu.tar.gz"),
        (Platform::Linux, Arch::Arm64) => Some("uv-aarch64-unknown-linux-gnu.tar.gz"),
        (Platform::Win32, Arch::X64) => Some("uv-x86_64-pc-windows-msvc.zip"),
        (Platform::Win32, Arch::Arm64) => Some("uv-aarch64-pc-windows-msvc.zip"),
        (Platform::Darwin, Arch::X64) => Some("uv-x86_64-apple-darwin.tar.gz"),
        (Platform::Darwin, Arch::Arm64) => Some("uv-aarch64-apple-darwin.tar.gz"),
        _ => None,
    }
}

/// Kandidatenzeilen für `pick_system_python` je Plattform.
pub fn python_candidates(platform: Platform) -> &'static [&'static str] {
    if platform == Platform::Win32 {
        WINDOWS_PYTHON_CANDIDATES
    } else {
        UNIX_PYTHON_CANDIDATES
    }
}

/* --------------------------- Prozessaufrufe --------------------------- */

/// Ergebnis eines Prozessaufrufs. `status: None` heißt: der Prozess ließ sich
/// gar nicht starten (dann steht der Grund in `stderr`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapturedOutput {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CapturedOutput {
    /// Erfolgreich beendet (Exit 0) — wie `execFileSync` ohne Ausnahme.
    pub fn succeeded(&self) -> bool {
        self.status == Some(0)
    }

    /// `stdout` und `stderr` hintereinander: der `py`-Launcher schreibt
    /// `--version` auf stderr, `python3` auf stdout — beide werden gelesen.
    pub fn combined(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }

    /// Kurze Fehlerbeschreibung für Meldungen (stderr, sonst der Status).
    fn failure(&self) -> String {
        let text = self.stderr.trim();
        if !text.is_empty() {
            return text.to_string();
        }
        match self.status {
            Some(code) => format!("Exit {code}"),
            None => "Prozess nicht startbar".to_string(),
        }
    }
}

/// Ein vollständig bestimmter Prozessaufruf ohne Shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

impl CommandSpec {
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        CommandSpec {
            program: program.into(),
            args,
        }
    }

    /// Darstellung für Fehlermeldungen (`uv pip install …`).
    fn line(&self) -> String {
        if self.args.is_empty() {
            return self.program.clone();
        }
        format!("{} {}", self.program, self.args.join(" "))
    }
}

/// Führt Prozesse aus. Tests setzen einen Doppel ein; die Vorgabe startet echte
/// Kindprozesse ohne Shell.
pub trait CommandRunner {
    fn run(&self, program: &str, args: &[String]) -> CapturedOutput;

    /// Wie [`CommandRunner::run`], aber mit Frist. Nur die Versionsprobe nutzt
    /// das (JS: 10 s); Installationen dürfen minutenlang laufen. Die Vorgabe
    /// nimmt das Limit der Sonde, damit Test-Doppel nur `run` überschreiben.
    fn run_with_timeout(
        &self,
        program: &str,
        args: &[String],
        _timeout: Duration,
    ) -> CapturedOutput {
        self.run(program, args)
    }
}

/// Prozesse mit `std::process`: kein Fenster (Windows), stdin geschlossen.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &str, args: &[String]) -> CapturedOutput {
        match command(program, args).output() {
            Ok(output) => CapturedOutput {
                status: output.status.code(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            },
            Err(err) => CapturedOutput {
                status: None,
                stdout: String::new(),
                stderr: err.to_string(),
            },
        }
    }

    fn run_with_timeout(
        &self,
        program: &str,
        args: &[String],
        timeout: Duration,
    ) -> CapturedOutput {
        let mut child = match command(program, args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(err) => {
                return CapturedOutput {
                    status: None,
                    stdout: String::new(),
                    stderr: err.to_string(),
                }
            }
        };

        // Beide Pipes in eigenen Threads leeren: sonst blockiert der
        // Kindprozess, sobald ein Pipe-Puffer voll ist, und die Frist greift nie.
        let stdout = read_async(child.stdout.take());
        let stderr = read_async(child.stderr.take());

        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code(),
                Ok(None) => {
                    if started.elapsed() >= timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        return CapturedOutput {
                            status: None,
                            stdout: String::new(),
                            stderr: "Prozess nicht startbar".to_string(),
                        };
                    }
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return CapturedOutput {
                        status: None,
                        stdout: String::new(),
                        stderr: err.to_string(),
                    };
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        };

        CapturedOutput {
            status,
            stdout: stdout.join().unwrap_or_default(),
            stderr: stderr.join().unwrap_or_default(),
        }
    }
}

fn read_async<P>(pipe: Option<P>) -> std::thread::JoinHandle<String>
where
    P: Read + Send + 'static,
{
    std::thread::spawn(move || {
        let Some(mut pipe) = pipe else {
            return String::new();
        };
        let mut buffer = Vec::new();
        let _ = pipe.read_to_end(&mut buffer);
        String::from_utf8_lossy(&buffer).into_owned()
    })
}

fn command(program: &str, args: &[String]) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: `windowsHide: true` aus dem Original.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/* ------------------------- Pfade und Kommandos ------------------------- */

/// Ablage der ONNX-Installation unterhalb der Installationswurzel.
///
/// Die Namen folgen CPython: `bin/python`, `bin/pip` auf Unix,
/// `Scripts/python.exe`, `Scripts/pip.exe` auf Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnnxLayout {
    pub target_dir: PathBuf,
    pub venv_dir: PathBuf,
    pub venv_python: PathBuf,
    pub venv_pip: PathBuf,
    pub requirements_path: PathBuf,
    /// `<install_root>/onnx-tools` — hier entpackt [`ensure_uv`] sein Archiv.
    pub tools_dir: PathBuf,
}

impl OnnxLayout {
    /// Baut die Ablage für eine Plattform. `Platform::Any` ist unzulässig: ohne
    /// konkrete Plattform gibt es weder `bin`/`Scripts` noch uv-Assets.
    pub fn new(
        install_root: impl AsRef<Path>,
        platform: Platform,
    ) -> Result<Self, OnnxInstallError> {
        let root = install_root.as_ref();
        let def = backends::find(ONNX_BACKEND_ID).ok_or_else(|| {
            OnnxInstallError::Backend(BackendError::Unknown {
                id: ONNX_BACKEND_ID.to_string(),
            })
        })?;
        let target_dir = def.install_dir(root).map_err(OnnxInstallError::Backend)?;
        let tools_dir =
            paths::child_path(root, Some(ONNX_TOOLS_DIR)).map_err(OnnxInstallError::Path)?;
        let venv_dir = target_dir.join("venv");
        let bin = venv_dir.join(if platform == Platform::Win32 {
            "Scripts"
        } else {
            "bin"
        });
        let suffix = if platform == Platform::Win32 {
            ".exe"
        } else {
            ""
        };
        Ok(OnnxLayout {
            venv_python: bin.join(format!("python{suffix}")),
            venv_pip: bin.join(format!("pip{suffix}")),
            requirements_path: target_dir.join(ONNX_REQUIREMENTS),
            venv_dir,
            target_dir,
            tools_dir,
        })
    }
}

/// Eingaben von [`onnx_install_command`]. `uv_path: Some` bedeutet: das venv hat
/// kein `pip`, also übernimmt `uv pip` (ein uv-venv bringt keinen mit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnnxInstallPaths {
    pub uv_path: Option<PathBuf>,
    pub venv_python: PathBuf,
    pub venv_pip: PathBuf,
    pub requirements_path: PathBuf,
}

/// Installationskommando gegen den Hash-Lock — beide Wege rein funktional.
///
/// Immer `--require-hashes` mit der kopierten Lock-Datei: nie ein bloßer
/// Paketname, der auf „was gerade neu ist“ auflöst.
pub fn onnx_install_command(paths: &OnnxInstallPaths) -> CommandSpec {
    let requirements = paths.requirements_path.to_string_lossy().into_owned();
    match &paths.uv_path {
        Some(uv) => CommandSpec::new(
            uv.to_string_lossy().into_owned(),
            vec![
                "pip".to_string(),
                "install".to_string(),
                "--python".to_string(),
                paths.venv_python.to_string_lossy().into_owned(),
                "--require-hashes".to_string(),
                "-r".to_string(),
                requirements,
            ],
        ),
        None => CommandSpec::new(
            paths.venv_pip.to_string_lossy().into_owned(),
            vec![
                "install".to_string(),
                "-q".to_string(),
                "--require-hashes".to_string(),
                "-r".to_string(),
                requirements,
            ],
        ),
    }
}

/// Ein gefundenes System-Python samt Version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemPython {
    pub program: String,
    /// Argumente VOR dem eigentlichen Aufruf (`py -3.12` → `["-3.12"]`).
    pub args: Vec<String>,
    pub version: (u32, u32),
}

impl SystemPython {
    /// `python -m venv <dir>` für dieses Python.
    fn venv_command(&self, venv_dir: &Path) -> CommandSpec {
        let mut args = self.args.clone();
        args.push("-m".to_string());
        args.push("venv".to_string());
        args.push(venv_dir.to_string_lossy().into_owned());
        CommandSpec::new(self.program.clone(), args)
    }
}

/// Sucht das erste unterstützte System-Python der Kandidatenliste.
///
/// Geprüft wird `--version`; Fehlschlag oder unpassende Version heißt „nächster
/// Kandidat“. `None` ist kein Fehler: der Aufrufer nimmt dann den uv-Pfad.
pub fn pick_system_python(runner: &dyn CommandRunner, platform: Platform) -> Option<SystemPython> {
    for candidate in python_candidates(platform) {
        let (program, prefix) = split_candidate(candidate);
        let mut probe = prefix.clone();
        probe.push("--version".to_string());
        let output = runner.run_with_timeout(&program, &probe, VERSION_PROBE_TIMEOUT);
        if !output.succeeded() {
            continue;
        }
        let Some(version) = parse_python_version(&output.combined()) else {
            continue;
        };
        if is_supported_onnx_python(version) {
            return Some(SystemPython {
                program,
                args: prefix,
                version,
            });
        }
    }
    None
}

/// `"py -3.12"` → `("py", ["-3.12"])` — wie `c.split(' ')` im Original.
fn split_candidate(candidate: &str) -> (String, Vec<String>) {
    let mut parts = candidate.split_whitespace();
    let program = parts.next().unwrap_or_default().to_string();
    (program, parts.map(str::to_string).collect())
}

/* ------------------------------ uv-Binary ------------------------------ */

/// Sucht `uv`/`uv.exe` im entpackten uv-Archiv (max. 4 Ebenen tief).
///
/// Der Plattformname gewinnt: `uv` vor `uv.exe` (Windows umgekehrt), und zwar
/// unabhängig von der `readdir`-Reihenfolge — sonst hinge das Ergebnis an der
/// Reihenfolge des Dateisystems. Mehrere Treffer: der erste in Laufreihenfolge.
pub fn find_uv_binary(dir: &Path, platform: Platform) -> Option<PathBuf> {
    let names: &[&str] = if platform == Platform::Win32 {
        &["uv.exe", "uv"]
    } else {
        &["uv", "uv.exe"]
    };
    let mut found = Vec::new();
    collect_uv(dir, names, 0, &mut found);
    let preferred = found
        .iter()
        .position(|path| path.file_name() == Some(std::ffi::OsStr::new(names[0])));
    match preferred {
        Some(index) => Some(found.swap_remove(index)),
        None => found.into_iter().next(),
    }
}

fn collect_uv(dir: &Path, names: &[&str], depth: u8, found: &mut Vec<PathBuf>) {
    if depth > FIND_UV_MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect_uv(&path, names, depth + 1, found);
            continue;
        }
        let name = entry.file_name();
        if names.iter().any(|want| name == std::ffi::OsStr::new(want)) {
            found.push(path);
        }
    }
}

/// Ausführbar machen. Fehler werden ignoriert: `uv` wird zwar gleich gestartet,
/// aber ein `chmod`-Problem soll nicht die Installation verwerfen (wie im
/// Original).
#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) {}

/* -------------------------------- Fehler -------------------------------- */

/// Fehler der ONNX-Installation. `key()` liefert den i18n-Schlüssel.
///
/// Für „der Prozess ist gescheitert“ gibt es im Katalog keinen eigenen
/// Schlüssel (das Original reicht dort den rohen Node-Fehler durch). Gemeldet
/// wird deshalb die zutreffende Aussage: Python-Bereitstellung →
/// `error.onnxPythonMissing`, gescheiterte Paketinstallation →
/// `error.onnxBackendMissing`.
#[derive(Debug)]
pub enum OnnxInstallError {
    /// `error.onnxIntelMacUnsupported` — onnxruntime-genai hat keine x86_64-Wheels mehr.
    IntelMacUnsupported,
    /// `error.platformMismatch` mit `{label}`, `{platform}`, `{arch}` (label: `uv`).
    PlatformMismatch {
        label: &'static str,
        platform: &'static str,
        arch: &'static str,
    },
    /// `error.onnxPythonMissing` — weder System-Python noch uv-Python verfügbar.
    PythonMissing { detail: String },
    /// `error.uvAssetMissing` mit `{asset}`.
    UvAssetMissing { asset: String },
    /// `error.uvBinaryMissing` — Archiv entpackt, aber kein `uv` darin.
    UvBinaryMissing,
    /// `error.onnxBackendMissing` — `onnxruntime-genai` ließ sich nicht installieren.
    DependencyInstallFailed { program: String, detail: String },
    /// uv-Release nicht abrufbar/kein JSON.
    Release(HfError),
    /// Backend-Katalog/Pfad-Guard des Ziels.
    Backend(BackendError),
    /// Download des uv-Archivs.
    Download(DownloadError),
    /// Prüfsumme des uv-Archivs fehlt oder weicht ab.
    Integrity(IntegrityError),
    /// uv-Archiv kaputt, zu groß oder Pfadausbruch.
    Archive(ArchiveError),
    /// Pfad-Guard.
    Path(PathError),
    /// Schreib-/Lesefehler (venv-Ablage, Manifest, Aufräumen).
    Io(io::Error),
}

impl OnnxInstallError {
    /// i18n-Key für die Oberfläche.
    pub fn key(&self) -> &'static str {
        match self {
            OnnxInstallError::IntelMacUnsupported => "error.onnxIntelMacUnsupported",
            OnnxInstallError::PlatformMismatch { .. } => "error.platformMismatch",
            OnnxInstallError::PythonMissing { .. } => "error.onnxPythonMissing",
            OnnxInstallError::UvAssetMissing { .. } => "error.uvAssetMissing",
            OnnxInstallError::UvBinaryMissing => "error.uvBinaryMissing",
            OnnxInstallError::DependencyInstallFailed { .. } => "error.onnxBackendMissing",
            OnnxInstallError::Release(err) => err.code(),
            OnnxInstallError::Backend(err) => err.key(),
            OnnxInstallError::Download(err) => err.key(),
            OnnxInstallError::Integrity(err) => err.code(),
            OnnxInstallError::Archive(err) => err.key(),
            OnnxInstallError::Path(err) => err.code(),
            OnnxInstallError::Io(_) => "error.onnxBackendMissing",
        }
    }

    /// Parameter für die Übersetzung; nur die, die der Key verlangt.
    pub fn detail(&self) -> Vec<(&'static str, String)> {
        match self {
            OnnxInstallError::IntelMacUnsupported | OnnxInstallError::UvBinaryMissing => Vec::new(),
            OnnxInstallError::PlatformMismatch {
                label,
                platform,
                arch,
            } => vec![
                ("label", (*label).to_string()),
                ("platform", (*platform).to_string()),
                ("arch", (*arch).to_string()),
            ],
            OnnxInstallError::PythonMissing { detail } => vec![("detail", detail.clone())],
            OnnxInstallError::UvAssetMissing { asset } => vec![("asset", asset.clone())],
            OnnxInstallError::DependencyInstallFailed { program, detail } => {
                vec![("program", program.clone()), ("detail", detail.clone())]
            }
            OnnxInstallError::Release(err) => match err {
                HfError::Http(status) => vec![("status", status.to_string())],
                HfError::Network(detail) => vec![("detail", detail.clone())],
                _ => Vec::new(),
            },
            OnnxInstallError::Backend(err) => err.detail(),
            OnnxInstallError::Download(err) => err
                .status()
                .map(|status| vec![("status", status.to_string())])
                .unwrap_or_default(),
            OnnxInstallError::Integrity(err) => match err {
                IntegrityError::DigestMissing { file }
                | IntegrityError::DigestMismatch { file } => {
                    vec![("file", file.clone())]
                }
                IntegrityError::Io(io) => vec![("reason", io.to_string())],
            },
            OnnxInstallError::Archive(err) => err.detail(),
            OnnxInstallError::Path(err) => vec![("reason", err.to_string())],
            OnnxInstallError::Io(err) => vec![("reason", err.to_string())],
        }
    }
}

impl std::fmt::Display for OnnxInstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.key())?;
        for (name, value) in self.detail() {
            write!(f, " {name}={value}")?;
        }
        Ok(())
    }
}

impl std::error::Error for OnnxInstallError {}

/* ------------------------------ Fortschritt ------------------------------ */

fn emit(
    on_progress: &mut dyn FnMut(&InstallProgress),
    phase: &'static str,
    file: Option<&str>,
    percent: f64,
) {
    on_progress(&InstallProgress {
        phase,
        backend: ONNX_BACKEND_ID.to_string(),
        file: file.map(str::to_string),
        received: None,
        file_total: None,
        done_bytes: 0,
        total_bytes: 0,
        percent: Some(percent),
        manifest: None,
    });
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Wie `new Date().toISOString()` (dieselbe Implementierung wie in
/// `backend_install`).
fn iso_now() -> String {
    crate::benchmarks::iso_from_millis(now_millis())
}

/* -------------------------------- uv holen -------------------------------- */

/// Stellt eine `uv`-Binary in `<install_root>/onnx-tools` bereit (einmaliger
/// Download des neuesten astral/uv-Releases) und gibt ihren Pfad zurück.
///
/// uv bringt Python [`ONNX_PYTHON_PIN`] selbst mit — Voraussetzung für OGA ohne
/// System-Python. Reihenfolge wie im Original: vorhandene Binary gewinnt (kein
/// Netz), dann Release-Asset suchen, laden, **Prüfsumme vor dem Entpacken**
/// (uv wird gleich ausgeführt), entpacken, `uv` suchen, unter Unix `chmod 755`.
pub async fn ensure_uv(
    ctx: &OnnxContext,
    install_root: impl AsRef<Path>,
    on_progress: &mut dyn FnMut(&InstallProgress),
) -> Result<PathBuf, OnnxInstallError> {
    let layout = OnnxLayout::new(install_root.as_ref(), ctx.platform)?;
    if let Some(existing) = find_uv_binary(&layout.tools_dir, ctx.platform) {
        return Ok(existing);
    }

    let asset_name =
        uv_asset_for(ctx.platform, ctx.arch).ok_or(OnnxInstallError::PlatformMismatch {
            label: "uv",
            platform: ctx.platform.as_str(),
            arch: ctx.arch.as_str(),
        })?;

    emit(on_progress, "download", Some(UV_PYTHON_LABEL), 15.0);
    let release = hf::get_json(&ctx.client, &ctx.uv_release_api)
        .await
        .map_err(OnnxInstallError::Release)?;
    let asset = release["assets"]
        .as_array()
        .and_then(|assets| {
            assets
                .iter()
                .find(|item| item["name"].as_str() == Some(asset_name))
        })
        .ok_or_else(|| OnnxInstallError::UvAssetMissing {
            asset: asset_name.to_string(),
        })?;
    let url = asset["browser_download_url"].as_str().unwrap_or("");
    let sha256 = updater::digest_of(asset);

    fs::create_dir_all(&layout.tools_dir).map_err(OnnxInstallError::Io)?;
    let archive_path =
        paths::child_path(&layout.tools_dir, Some(asset_name)).map_err(OnnxInstallError::Path)?;

    // Wie im Original: Start bei 15 %, der Dateifortschritt zählt bis 30 % der
    // Skala dazu (15 + 30 = 45 % für den kompletten uv-Download).
    let progress = on_progress;
    download::download_to_file(&ctx.client, url, &archive_path, true, |chunk| {
        let percent = 15.0 + f64::from(chunk.percent.unwrap_or(0.0)) * 0.3;
        progress(&InstallProgress {
            phase: "download",
            backend: ONNX_BACKEND_ID.to_string(),
            file: Some(UV_PYTHON_LABEL.to_string()),
            received: Some(chunk.received),
            file_total: chunk.total,
            done_bytes: 0,
            total_bytes: 0,
            percent: Some(percent),
            manifest: None,
        });
    })
    .await
    .map_err(OnnxInstallError::Download)?;

    integrity::verify_download(
        &archive_path,
        &Expected {
            sha256: sha256.as_deref(),
            blob_id: None,
        },
        asset_name,
    )
    .map_err(OnnxInstallError::Integrity)?;

    archive::extract(&archive_path, &layout.tools_dir, Budget::default())
        .map_err(OnnxInstallError::Archive)?;
    // Das Archiv ist verbraucht (wie `fsp.rm(..., { force: true })`).
    let _ = fs::remove_file(&archive_path);

    let uv_path =
        find_uv_binary(&layout.tools_dir, ctx.platform).ok_or(OnnxInstallError::UvBinaryMissing)?;
    if ctx.platform != Platform::Win32 {
        make_executable(&uv_path);
    }
    Ok(uv_path)
}

/* ---------------------------- Installation ---------------------------- */

/// Manifest-Form des ONNX-Backends.
///
/// Die Feldliste ist die des Originals (`installOnnxBackend` schreibt genau
/// diese acht Felder) — kein `release`/`releaseUrl`/`assets`, weil es dafür
/// kein Release gibt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnnxManifest {
    id: String,
    label: String,
    installed_at: String,
    dir: String,
    server_path: String,
    onnx: bool,
    experimental: bool,
    npu: bool,
}

impl OnnxManifest {
    /// Die allgemeine Manifest-Form, die `list_installed` und die
    /// Fortschrittsereignisse verwenden.
    fn into_installed(self) -> InstalledBackend {
        InstalledBackend {
            id: self.id,
            label: self.label,
            release: String::new(),
            release_url: String::new(),
            installed_at: self.installed_at,
            dir: self.dir,
            server_path: self.server_path,
            assets: Vec::new(),
            experimental: self.experimental,
            npu: self.npu,
            onnx: self.onnx,
        }
    }
}

/// Baut das ONNX-Backend als Python-Venv mit `onnxruntime-genai`.
///
/// Kein llama.cpp-Asset-Download — das venv selbst ist das Backend. Ablauf wie
/// im Original, mit denselben Fortschrittsphasen:
///
/// 1. Intel-Mac-Guard (onnxruntime-genai hat keine x86_64-Wheels mehr),
/// 2. Lock-Datei ins echte Dateisystem kopieren,
/// 3. venv anlegen — System-Python [`pick_system_python`], sonst uv
///    (`uv python install` + `uv venv`),
/// 4. `onnxruntime-genai` aus dem Hash-Lock installieren,
/// 5. Manifest mit `onnx: true, experimental: true, npu: true` schreiben.
///
/// Ein vorhandenes venv wird wiederverwendet (Schritt 3 entfällt), genau wie
/// `if (!fs.existsSync(venvPython))` im Original.
pub async fn install_onnx_backend<F>(
    ctx: &OnnxContext,
    install_root: impl AsRef<Path>,
    runner: &dyn CommandRunner,
    mut on_progress: F,
) -> Result<InstalledBackend, OnnxInstallError>
where
    F: FnMut(&InstallProgress),
{
    let install_root = install_root.as_ref().to_path_buf();
    let def = backends::find(ONNX_BACKEND_ID).ok_or_else(|| {
        OnnxInstallError::Backend(BackendError::Unknown {
            id: ONNX_BACKEND_ID.to_string(),
        })
    })?;
    let layout = OnnxLayout::new(&install_root, ctx.platform)?;

    // Klar melden statt einen Installationsfehler zu produzieren, der wie ein
    // Netzwerkproblem aussieht.
    if ctx.platform == Platform::Darwin && ctx.arch == Arch::X64 {
        return Err(OnnxInstallError::IntelMacUnsupported);
    }

    fs::create_dir_all(&layout.target_dir).map_err(OnnxInstallError::Io)?;
    fs::write(&layout.requirements_path, ONNX_REQUIREMENTS_LOCK).map_err(OnnxInstallError::Io)?;

    if !layout.venv_python.exists() {
        match pick_system_python(runner, ctx.platform) {
            Some(python) => {
                emit(&mut on_progress, "download", Some(VENV_LABEL), 15.0);
                let spec = python.venv_command(&layout.venv_dir);
                run_python_step(runner, &spec)?;
            }
            None => {
                // Kein unterstütztes System-Python: uv holen und den Pin
                // mitinstallieren. Fehler werden wie im Original als
                // „Python fehlt“ gemeldet, mit der Ursache im Detail.
                let uv = ensure_uv(ctx, &install_root, &mut on_progress)
                    .await
                    .map_err(|err| OnnxInstallError::PythonMissing {
                        detail: err.to_string(),
                    })?;
                let uv = uv.to_string_lossy().into_owned();
                emit(&mut on_progress, "download", Some(UV_PYTHON_LABEL), 30.0);
                run_python_step(
                    runner,
                    &CommandSpec::new(
                        uv.clone(),
                        vec![
                            "python".to_string(),
                            "install".to_string(),
                            ONNX_PYTHON_PIN.to_string(),
                        ],
                    ),
                )?;
                emit(&mut on_progress, "download", Some(VENV_LABEL), 40.0);
                run_python_step(
                    runner,
                    &CommandSpec::new(
                        uv,
                        vec![
                            "venv".to_string(),
                            "--python".to_string(),
                            ONNX_PYTHON_PIN.to_string(),
                            layout.venv_dir.to_string_lossy().into_owned(),
                        ],
                    ),
                )?;
            }
        }
    }

    emit(&mut on_progress, "download", Some(GENAI_LABEL), 55.0);
    // Ein klassisches venv (System-Python) hat pip, ein uv-venv nicht — dann
    // übernimmt `uv pip`. Beide Wege installieren nur aus dem Hash-Lock.
    let uv_path = if layout.venv_pip.exists() {
        None
    } else {
        Some(ensure_uv(ctx, &install_root, &mut on_progress).await?)
    };
    let spec = onnx_install_command(&OnnxInstallPaths {
        uv_path,
        venv_python: layout.venv_python.clone(),
        venv_pip: layout.venv_pip.clone(),
        requirements_path: layout.requirements_path.clone(),
    });
    let output = runner.run(&spec.program, &spec.args);
    if !output.succeeded() {
        return Err(OnnxInstallError::DependencyInstallFailed {
            program: spec.line(),
            detail: output.failure(),
        });
    }
    emit(&mut on_progress, "extract", None, 100.0);

    let manifest_file = OnnxManifest {
        id: ONNX_BACKEND_ID.to_string(),
        label: def.label.to_string(),
        installed_at: iso_now(),
        dir: layout.target_dir.to_string_lossy().into_owned(),
        server_path: layout.venv_python.to_string_lossy().into_owned(),
        onnx: true,
        experimental: def.experimental,
        npu: def.npu,
    };
    let text = serde_json::to_string_pretty(&manifest_file)
        .map_err(|err| OnnxInstallError::Io(io::Error::new(io::ErrorKind::InvalidData, err)))?;
    fs::write(layout.target_dir.join(backends::MANIFEST_FILE), text)
        .map_err(OnnxInstallError::Io)?;

    let manifest = manifest_file.into_installed();
    on_progress(&InstallProgress {
        phase: "done",
        backend: ONNX_BACKEND_ID.to_string(),
        file: None,
        received: None,
        file_total: None,
        done_bytes: 0,
        total_bytes: 0,
        percent: Some(100.0),
        manifest: Some(manifest.clone()),
    });
    Ok(manifest)
}

/// Führt einen Python-Bereitstellungsschritt aus; ein Fehlschlag bedeutet hier
/// immer „kein verwendbares Python“.
fn run_python_step(runner: &dyn CommandRunner, spec: &CommandSpec) -> Result<(), OnnxInstallError> {
    let output = runner.run(&spec.program, &spec.args);
    if output.succeeded() {
        return Ok(());
    }
    Err(OnnxInstallError::PythonMissing {
        detail: format!("{} → {}", spec.line(), output.failure()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /* ------------------------------ Testserver ------------------------------ */

    /// Minimaler HTTP/1.1-Server auf Loopback; Antworten stehen in einer Map
    /// (Pfad ohne Query → Bytes), die der Test nach dem Binden füllt.
    struct FixtureServer {
        base: String,
        files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    }

    impl FixtureServer {
        fn put(&self, path: &str, body: Vec<u8>) {
            self.files.lock().unwrap().insert(path.to_string(), body);
        }
    }

    async fn fixture_server() -> FixtureServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
        let shared = Arc::clone(&files);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    match socket.read(&mut chunk).await {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let raw_path = head
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let path = raw_path.split('?').next().unwrap_or("/").to_string();
                let body = shared.lock().unwrap().get(&path).cloned();
                let (status, body) = match body {
                    Some(bytes) => (200, bytes),
                    None => (404, Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status} {}\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
                    if status == 200 { "OK" } else { "Not Found" },
                    body.len()
                );
                let mut bytes = head.into_bytes();
                bytes.extend_from_slice(&body);
                let _ = socket.write_all(&bytes).await;
                let _ = socket.shutdown().await;
            }
        });
        FixtureServer {
            base: format!("http://{addr}"),
            files,
        }
    }

    /* -------------------------------- Helfer -------------------------------- */

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mh-onnx-{}-{}-{tag}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        format!("{:x}", hasher.finalize())
    }

    fn build_zip(entry: &str, body: &[u8]) -> Vec<u8> {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        let mut buffer = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            let options = SimpleFileOptions::default().unix_permissions(0o755);
            writer.start_file(entry, options).expect("zip entry");
            writer.write_all(body).expect("zip body");
            writer.finish().expect("zip finish");
        }
        buffer.into_inner()
    }

    fn build_tar_gz(entry: &str, body: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o755);
        header.set_entry_type(tar::EntryType::Regular);
        {
            let bytes = entry.as_bytes();
            let gnu = header.as_gnu_mut().expect("GNU-Header");
            gnu.name[..bytes.len()].copy_from_slice(bytes);
        }
        header.set_cksum();
        builder.append(&header, body).expect("tar entry");
        let tar_bytes = builder.into_inner().expect("tar finish");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&tar_bytes).expect("gzip");
        encoder.finish().expect("gzip finish")
    }

    /// uv-Release (ein Objekt, `releases/latest`): ein Asset mit Digest.
    fn uv_release_body(asset_name: &str, url: &str, size: u64, digest: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "tag_name": "0.9.9",
            "assets": [{
                "name": asset_name,
                "size": size,
                "browser_download_url": url,
                "digest": format!("sha256:{digest}"),
            }],
        }))
        .expect("uv release json")
    }

    /// Antwortfunktion eines Kommandodoppels.
    type Handler = Box<dyn Fn(&str, &[String]) -> CapturedOutput + Send + Sync>;

    /// Kommandodoppel: zeichnet Aufrufe auf und antwortet über eine Closure.
    struct FakeRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
        handler: Handler,
    }

    impl FakeRunner {
        fn new<F>(handler: F) -> Self
        where
            F: Fn(&str, &[String]) -> CapturedOutput + Send + Sync + 'static,
        {
            FakeRunner {
                calls: Mutex::new(Vec::new()),
                handler: Box::new(handler),
            }
        }

        fn calls(&self) -> Vec<(String, Vec<String>)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(&self, program: &str, args: &[String]) -> CapturedOutput {
            self.calls
                .lock()
                .unwrap()
                .push((program.to_string(), args.to_vec()));
            (self.handler)(program, args)
        }
    }

    fn ok() -> CapturedOutput {
        CapturedOutput {
            status: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    fn failed(code: i32) -> CapturedOutput {
        CapturedOutput {
            status: Some(code),
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    /* --------------------------- Reine Helfer --------------------------- */

    #[test]
    fn version_untergrenze_ist_drei_elf_und_obergrenze_drei_dreizehn() {
        assert!(!is_supported_onnx_python((3, 10)));
        assert!(is_supported_onnx_python((3, 11)));
        assert!(is_supported_onnx_python((3, 12)));
        assert!(!is_supported_onnx_python((3, 13)));
        assert!(!is_supported_onnx_python((4, 0)));
        assert!(!is_supported_onnx_python((2, 7)));
        // Der Pin selbst muss im Fenster liegen, sonst wäre der uv-Pfad sinnlos.
        let pin = parse_python_version(ONNX_PYTHON_PIN).expect("Pin lesbar");
        assert!(is_supported_onnx_python(pin));
    }

    #[test]
    fn python_version_wird_aus_beliebigem_text_gelesen() {
        assert_eq!(parse_python_version("Python 3.12.13"), Some((3, 12)));
        assert_eq!(parse_python_version("Python 3.11.9\n"), Some((3, 11)));
        assert_eq!(parse_python_version("3.10"), Some((3, 10)));
        assert_eq!(parse_python_version("kein Interpreter"), None);
        assert_eq!(parse_python_version("3."), None);
        assert_eq!(parse_python_version(""), None);
        // Nur die ersten beiden Zahlen zählen (wie /(\d+)\.(\d+)/).
        assert_eq!(parse_python_version("Python 3.18.0rc1"), Some((3, 18)));
    }

    #[test]
    fn uv_asset_haengt_an_plattform_und_architektur() {
        assert_eq!(
            uv_asset_for(Platform::Linux, Arch::X64),
            Some("uv-x86_64-unknown-linux-gnu.tar.gz")
        );
        assert_eq!(
            uv_asset_for(Platform::Linux, Arch::Arm64),
            Some("uv-aarch64-unknown-linux-gnu.tar.gz")
        );
        assert_eq!(
            uv_asset_for(Platform::Win32, Arch::X64),
            Some("uv-x86_64-pc-windows-msvc.zip")
        );
        assert_eq!(
            uv_asset_for(Platform::Win32, Arch::Arm64),
            Some("uv-aarch64-pc-windows-msvc.zip")
        );
        assert_eq!(
            uv_asset_for(Platform::Darwin, Arch::X64),
            Some("uv-x86_64-apple-darwin.tar.gz")
        );
        assert_eq!(
            uv_asset_for(Platform::Darwin, Arch::Arm64),
            Some("uv-aarch64-apple-darwin.tar.gz")
        );
        // Ohne konkrete Plattform/Architektur gibt es kein Archiv.
        assert_eq!(uv_asset_for(Platform::Any, Arch::X64), None);
        assert_eq!(uv_asset_for(Platform::Linux, Arch::Any), None);
    }

    #[test]
    fn kandidatenliste_haengt_an_der_plattform() {
        assert_eq!(
            python_candidates(Platform::Win32),
            ["py -3.12", "py -3.11", "python3.12", "python"].as_slice()
        );
        assert_eq!(
            python_candidates(Platform::Linux),
            ["python3.12", "python3.11", "python3"].as_slice()
        );
        assert_eq!(
            python_candidates(Platform::Darwin),
            ["python3.12", "python3.11", "python3"].as_slice()
        );
    }

    #[test]
    fn installationskommando_nutzt_venv_pip_gegen_den_hash_lock() {
        let paths = OnnxInstallPaths {
            uv_path: None,
            venv_python: PathBuf::from("/opt/onnx/venv/bin/python"),
            venv_pip: PathBuf::from("/opt/onnx/venv/bin/pip"),
            requirements_path: PathBuf::from("/opt/onnx/onnx-requirements.txt"),
        };
        let spec = onnx_install_command(&paths);
        assert_eq!(spec.program, "/opt/onnx/venv/bin/pip");
        assert_eq!(
            spec.args,
            vec![
                "install",
                "-q",
                "--require-hashes",
                "-r",
                "/opt/onnx/onnx-requirements.txt"
            ]
        );
    }

    #[test]
    fn installationskommando_nutzt_uv_pip_mit_dem_venv_python() {
        let paths = OnnxInstallPaths {
            uv_path: Some(PathBuf::from("/opt/onnx-tools/uv")),
            venv_python: PathBuf::from("/opt/onnx/venv/bin/python"),
            venv_pip: PathBuf::from("/opt/onnx/venv/bin/pip"),
            requirements_path: PathBuf::from("/opt/onnx/onnx-requirements.txt"),
        };
        let spec = onnx_install_command(&paths);
        assert_eq!(spec.program, "/opt/onnx-tools/uv");
        assert_eq!(
            spec.args,
            vec![
                "pip",
                "install",
                "--python",
                "/opt/onnx/venv/bin/python",
                "--require-hashes",
                "-r",
                "/opt/onnx/onnx-requirements.txt"
            ]
        );
    }

    #[test]
    fn lock_datei_ist_eingebettet_und_traegt_hashes() {
        assert!(ONNX_REQUIREMENTS_LOCK.contains("onnxruntime-genai=="));
        assert!(ONNX_REQUIREMENTS_LOCK.contains("--hash=sha256:"));
        // Die Versionen im Lock müssen im unterstützten Python-Fenster liegen
        // (cp311/cp312-Wheels) — sonst schlägt pip mit „kein Wheel“ fehl.
        assert!(ONNX_REQUIREMENTS_LOCK.contains("Python 3.11 oder 3.12"));
    }

    /* ------------------------- Python-Suche ------------------------- */

    #[test]
    fn pick_system_python_liest_die_version_aus_stderr() {
        // Der py-Launcher schreibt `--version` auf stderr.
        let runner = FakeRunner::new(|program, args| {
            if program == "py" && args == ["-3.12", "--version"] {
                return CapturedOutput {
                    status: Some(0),
                    stdout: String::new(),
                    stderr: "Python 3.12.13".to_string(),
                };
            }
            failed(1)
        });
        let python = pick_system_python(&runner, Platform::Win32).expect("py -3.12");
        assert_eq!(python.program, "py");
        assert_eq!(python.args, vec!["-3.12"]);
        assert_eq!(python.version, (3, 12));
        assert_eq!(
            runner.calls().len(),
            1,
            "spätere Kandidaten nicht mehr geprüft"
        );
    }

    #[test]
    fn pick_system_python_ueberspringt_fehlschlagende_kandidaten() {
        let runner = FakeRunner::new(|program, _args| match program {
            "py" => failed(103), // Launcher ohne diese Version
            "python3.12" => CapturedOutput {
                status: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            },
            "python" => CapturedOutput {
                status: Some(0),
                stdout: "Python 3.11.7".to_string(),
                stderr: String::new(),
            },
            _ => failed(1),
        });
        let python = pick_system_python(&runner, Platform::Win32).expect("Fallback");
        // python3.12 antwortet mit Exit 0, aber ohne Version → übersprungen.
        assert_eq!(python.program, "python");
        assert_eq!(python.args, Vec::<String>::new());
        assert_eq!(python.version, (3, 11));
    }

    #[test]
    fn pick_system_python_lehnt_zu_alte_und_zu_neue_versionen_ab() {
        let runner = FakeRunner::new(|_program, _args| CapturedOutput {
            status: Some(0),
            stdout: String::new(),
            stderr: "Python 3.10.13".to_string(),
        });
        assert_eq!(pick_system_python(&runner, Platform::Linux), None);
        assert_eq!(runner.calls().len(), 3, "alle Kandidaten geprüft");

        let runner = FakeRunner::new(|_program, _args| CapturedOutput {
            status: Some(0),
            stdout: "Python 3.13.1".to_string(),
            stderr: String::new(),
        });
        assert_eq!(pick_system_python(&runner, Platform::Linux), None);
    }

    #[test]
    fn pick_system_python_meldet_ohne_kandidaten_none() {
        let runner = FakeRunner::new(|_program, _args| failed(127));
        assert_eq!(pick_system_python(&runner, Platform::Linux), None);
    }

    /* --------------------------- uv-Binary --------------------------- */

    #[test]
    fn find_uv_binary_sucht_bis_vier_ebenen_tief() {
        let root = scratch("finduv");
        let deep = root.join("a").join("b").join("c").join("d");
        fs::create_dir_all(&deep).unwrap();
        let uv = deep.join("uv");
        fs::write(&uv, b"bin").unwrap();
        assert_eq!(find_uv_binary(&root, Platform::Linux), Some(uv));

        // Eine Ebene tiefer als das Limit wird nicht mehr gefunden.
        let too_deep = root.join("a").join("b").join("c").join("d").join("e");
        fs::remove_file(root.join("a").join("b").join("c").join("d").join("uv")).unwrap();
        fs::create_dir_all(&too_deep).unwrap();
        fs::write(too_deep.join("uv"), b"bin").unwrap();
        assert_eq!(find_uv_binary(&root, Platform::Linux), None);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn find_uv_binary_bevorzugt_den_plattformnamen() {
        let root = scratch("finduvnames");
        fs::write(root.join("uv.exe"), b"win").unwrap();
        fs::write(root.join("uv"), b"unix").unwrap();
        assert_eq!(
            find_uv_binary(&root, Platform::Win32),
            Some(root.join("uv.exe"))
        );
        assert_eq!(
            find_uv_binary(&root, Platform::Linux),
            Some(root.join("uv"))
        );
        assert_eq!(
            find_uv_binary(&root.join("leer"), Platform::Linux),
            None,
            "fehlender Ordner ist kein Fund"
        );
        fs::remove_dir_all(&root).ok();
    }

    /* ------------------------- ensure_uv (HTTP) ------------------------- */

    #[tokio::test]
    async fn ensure_uv_nutzt_vorhandene_binary_ohne_netz() {
        let server = fixture_server().await;
        let root = scratch("uvcache");
        let tools = root.join(ONNX_TOOLS_DIR);
        fs::create_dir_all(&tools).unwrap();
        fs::write(tools.join("uv"), b"already here").unwrap();

        let ctx = OnnxContext::new(Platform::Linux, Arch::X64)
            .with_uv_release_api(format!("{}/uv/latest", server.base));
        let mut events = Vec::new();
        let uv = ensure_uv(&ctx, &root, &mut |event| events.push(event.clone()))
            .await
            .expect("vorhandene Binary");
        assert_eq!(uv, tools.join("uv"));
        assert!(events.is_empty(), "kein Fortschritt ohne Download");
        fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn ensure_uv_entpackt_zip_und_macht_das_binary_ausfuehrbar() {
        let server = fixture_server().await;
        let root = scratch("uvzip");
        let asset = "uv-x86_64-pc-windows-msvc.zip";
        let zip = build_zip("uv-x86_64-pc-windows-msvc/uv.exe", b"uv-binary");
        let digest = sha256_hex(&zip);
        server.put(
            "/uv/latest",
            uv_release_body(
                asset,
                &format!("{}/files/{asset}", server.base),
                zip.len() as u64,
                &digest,
            ),
        );
        server.put(&format!("/files/{asset}"), zip);

        let ctx = OnnxContext::new(Platform::Win32, Arch::X64)
            .with_uv_release_api(format!("{}/uv/latest", server.base));
        let mut events = Vec::new();
        let uv = ensure_uv(&ctx, &root, &mut |event| events.push(event.clone()))
            .await
            .expect("uv entpackt");
        assert_eq!(
            uv,
            root.join(ONNX_TOOLS_DIR)
                .join("uv-x86_64-pc-windows-msvc")
                .join("uv.exe")
        );

        // Start-Ereignis bei 15 % und mindestens ein Dateifortschritt darunter.
        assert_eq!(events.first().map(|event| event.percent), Some(Some(15.0)));
        assert!(events.iter().all(|event| event.phase == "download"));
        assert!(events
            .iter()
            .all(|event| event.file.as_deref() == Some(UV_PYTHON_LABEL)));

        // Das Archiv bleibt nicht liegen.
        let leftovers = fs::read_dir(root.join(ONNX_TOOLS_DIR))
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".zip"))
            .count();
        assert_eq!(leftovers, 0);
        fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn ensure_uv_entpackt_tar_gz() {
        let server = fixture_server().await;
        let root = scratch("uvtargz");
        let asset = "uv-x86_64-unknown-linux-gnu.tar.gz";
        let archive = build_tar_gz("uv-x86_64-unknown-linux-gnu/uv", b"uv-binary");
        let digest = sha256_hex(&archive);
        server.put(
            "/uv/latest",
            uv_release_body(
                asset,
                &format!("{}/files/{asset}", server.base),
                archive.len() as u64,
                &digest,
            ),
        );
        server.put(&format!("/files/{asset}"), archive);

        let ctx = OnnxContext::new(Platform::Linux, Arch::X64)
            .with_uv_release_api(format!("{}/uv/latest", server.base));
        let uv = ensure_uv(&ctx, &root, &mut |_| {})
            .await
            .expect("gzip-tar entpackt");
        assert_eq!(
            uv,
            root.join(ONNX_TOOLS_DIR)
                .join("uv-x86_64-unknown-linux-gnu")
                .join("uv")
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&uv).unwrap().permissions().mode();
            assert_eq!(mode & 0o755, 0o755, "uv ist nicht ausführbar: {mode:o}");
        }
        fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn ensure_uv_meldet_fehlerndes_asset_und_falsche_pruefsumme() {
        let server = fixture_server().await;
        let root = scratch("uvmissing");
        server.put(
            "/uv/latest",
            serde_json::to_vec(&serde_json::json!({ "assets": [] })).unwrap(),
        );
        let ctx = OnnxContext::new(Platform::Linux, Arch::X64)
            .with_uv_release_api(format!("{}/uv/latest", server.base));
        let error = ensure_uv(&ctx, &root, &mut |_| {})
            .await
            .expect_err("kein uv-Asset");
        assert_eq!(error.key(), "error.uvAssetMissing");
        assert!(error
            .detail()
            .contains(&("asset", "uv-x86_64-unknown-linux-gnu.tar.gz".to_string())));

        // Falscher Digest: Datei wird verworfen, bevor etwas entpackt wird.
        let asset = "uv-x86_64-unknown-linux-gnu.tar.gz";
        let archive = build_tar_gz("uv-x86_64-unknown-linux-gnu/uv", b"uv-binary");
        server.put(
            "/uv/latest",
            uv_release_body(
                asset,
                &format!("{}/files/{asset}", server.base),
                archive.len() as u64,
                &"0".repeat(64),
            ),
        );
        server.put(&format!("/files/{asset}"), archive);
        let error = ensure_uv(&ctx, &root, &mut |_| {})
            .await
            .expect_err("Prüfsumme falsch");
        assert_eq!(error.key(), "error.digestMismatch");
        fs::remove_dir_all(&root).ok();
    }

    /* ------------------------ Installation (Runner) ------------------------ */

    /// Doppel für den System-Python-Pfad: `python3.12 --version` meldet 3.12,
    /// `-m venv` legt `bin/python` + `bin/pip` an, pip installiert.
    fn system_python_runner() -> FakeRunner {
        FakeRunner::new(|program, args| {
            if args.last().map(String::as_str) == Some("--version") {
                return match program {
                    "python3.12" => CapturedOutput {
                        status: Some(0),
                        stdout: "Python 3.12.13".to_string(),
                        stderr: String::new(),
                    },
                    _ => failed(1),
                };
            }
            if program == "python3.12" && args.first().map(String::as_str) == Some("-m") {
                // venv anlegen: echtes Verzeichnis mit python/pip, damit der
                // Code danach `venv_pip.exists()` sieht (wie ein echtes venv).
                let venv = PathBuf::from(args.last().expect("venv-Pfad"));
                let bin = venv.join("bin");
                fs::create_dir_all(&bin).unwrap();
                fs::write(bin.join("python"), b"").unwrap();
                fs::write(bin.join("pip"), b"").unwrap();
                return ok();
            }
            if args.first().map(String::as_str) == Some("install") {
                return ok();
            }
            failed(2)
        })
    }

    #[tokio::test]
    async fn install_onnx_backend_nutzt_system_python_und_schreibt_manifest() {
        let root = scratch("onnxvenv");
        let ctx = OnnxContext::new(Platform::Linux, Arch::X64);
        let runner = system_python_runner();
        let mut events = Vec::new();
        let manifest =
            install_onnx_backend(&ctx, &root, &runner, |event| events.push(event.clone()))
                .await
                .expect("Installation");

        let layout = OnnxLayout::new(&root, Platform::Linux).unwrap();
        // Reihenfolge: Version-Probe, venv, pip install — mehr nicht.
        let calls = runner.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert_eq!(calls[0].0, "python3.12");
        assert_eq!(calls[0].1, vec!["--version"]);
        assert_eq!(calls[1].0, "python3.12");
        assert_eq!(
            calls[1].1,
            vec![
                "-m".to_string(),
                "venv".to_string(),
                layout.venv_dir.to_string_lossy().into_owned()
            ]
        );
        assert_eq!(calls[2].0, layout.venv_pip.to_string_lossy().to_string());
        assert_eq!(
            calls[2].1,
            vec![
                "install".to_string(),
                "-q".to_string(),
                "--require-hashes".to_string(),
                "-r".to_string(),
                layout.requirements_path.to_string_lossy().into_owned()
            ]
        );

        // Der Lock liegt als echte Datei daneben (pip kann nicht aus dem asar lesen).
        assert_eq!(
            fs::read_to_string(&layout.requirements_path).unwrap(),
            ONNX_REQUIREMENTS_LOCK
        );

        assert_eq!(manifest.id, "onnx");
        assert_eq!(manifest.label, "ONNX Runtime (NPU)");
        assert!(manifest.onnx && manifest.experimental && manifest.npu);
        assert!(manifest.release.is_empty() && manifest.assets.is_empty());
        assert_eq!(
            manifest.server_path,
            layout.venv_python.to_string_lossy().to_string()
        );
        assert_eq!(
            manifest.dir,
            layout.target_dir.to_string_lossy().to_string()
        );

        let raw = fs::read_to_string(layout.target_dir.join(backends::MANIFEST_FILE)).unwrap();
        for key in [
            "\"id\"",
            "\"label\"",
            "\"installedAt\"",
            "\"dir\"",
            "\"serverPath\"",
            "\"onnx\": true",
            "\"experimental\": true",
            "\"npu\": true",
        ] {
            assert!(raw.contains(key), "Manifest ohne {key}: {raw}");
        }
        assert!(!raw.contains("\"release\""), "ONNX hat kein Release: {raw}");
        let parsed: OnnxManifest = serde_json::from_str(&raw).expect("Manifest lesbar");
        assert_eq!(parsed.clone().into_installed(), manifest);

        // Das Backend gilt als installiert (serverPath existiert).
        assert_eq!(
            backends::list_installed(&root).expect("list"),
            vec![manifest.clone()]
        );

        // Fortschritt: venv → genai → extract → done, wie im Original.
        let phases: Vec<&str> = events.iter().map(|event| event.phase).collect();
        assert_eq!(phases, vec!["download", "download", "extract", "done"]);
        assert_eq!(
            events
                .iter()
                .filter_map(|event| event.file.clone())
                .collect::<Vec<_>>(),
            vec![VENV_LABEL.to_string(), GENAI_LABEL.to_string()]
        );
        assert_eq!(
            events
                .iter()
                .filter_map(|event| event.percent)
                .collect::<Vec<_>>(),
            vec![15.0, 55.0, 100.0, 100.0]
        );
        assert!(events
            .last()
            .and_then(|event| event.manifest.as_ref())
            .is_some());
        fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn install_onnx_backend_verweigert_intel_mac() {
        let root = scratch("onnxintel");
        let ctx = OnnxContext::new(Platform::Darwin, Arch::X64);
        let runner = FakeRunner::new(|_program, _args| failed(1));
        let error = install_onnx_backend(&ctx, &root, &runner, |_| {})
            .await
            .expect_err("Intel-Mac");

        assert_eq!(error.key(), "error.onnxIntelMacUnsupported");
        assert!(
            runner.calls().is_empty(),
            "kein Prozessaufruf vor dem Guard"
        );
        assert!(
            !root.join("onnx").exists(),
            "Guard greift vor dem Anlegen des Zielordners"
        );
        fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn install_onnx_backend_ohne_system_python_nutzt_uv_und_pip_ueber_uv() {
        let server = fixture_server().await;
        let root = scratch("onnxuv");
        let asset = "uv-x86_64-pc-windows-msvc.zip";
        let zip = build_zip("uv-x86_64-pc-windows-msvc/uv.exe", b"uv-binary");
        let digest = sha256_hex(&zip);
        server.put(
            "/uv/latest",
            uv_release_body(
                asset,
                &format!("{}/files/{asset}", server.base),
                zip.len() as u64,
                &digest,
            ),
        );
        server.put(&format!("/files/{asset}"), zip);

        // Alle Python-Kandidaten sind zu alt → uv-Pfad. uv-Aufrufe klappen,
        // legen aber bewusst kein pip an (uv-venv).
        let runner = FakeRunner::new(|program, args| {
            if args.last().map(String::as_str) == Some("--version") {
                return CapturedOutput {
                    status: Some(0),
                    stdout: "Python 3.10.11".to_string(),
                    stderr: String::new(),
                };
            }
            if program.ends_with("uv.exe") {
                return ok();
            }
            failed(2)
        });

        let ctx = OnnxContext::new(Platform::Win32, Arch::X64)
            .with_uv_release_api(format!("{}/uv/latest", server.base));
        let layout = OnnxLayout::new(&root, Platform::Win32).unwrap();
        let mut events = Vec::new();
        let manifest =
            install_onnx_backend(&ctx, &root, &runner, |event| events.push(event.clone()))
                .await
                .expect("uv-Installation");

        let calls = runner.calls();
        // 4 Python-Proben, dann uv python install, uv venv, uv pip install.
        let uv_bin = root
            .join(ONNX_TOOLS_DIR)
            .join("uv-x86_64-pc-windows-msvc")
            .join("uv.exe");
        let uv_str = uv_bin.to_string_lossy().into_owned();
        let expected: Vec<(String, Vec<String>)> = vec![
            (
                "py".to_string(),
                vec!["-3.12".to_string(), "--version".to_string()],
            ),
            (
                "py".to_string(),
                vec!["-3.11".to_string(), "--version".to_string()],
            ),
            ("python3.12".to_string(), vec!["--version".to_string()]),
            ("python".to_string(), vec!["--version".to_string()]),
            (
                uv_str.clone(),
                vec![
                    "python".to_string(),
                    "install".to_string(),
                    ONNX_PYTHON_PIN.to_string(),
                ],
            ),
            (
                uv_str.clone(),
                vec![
                    "venv".to_string(),
                    "--python".to_string(),
                    ONNX_PYTHON_PIN.to_string(),
                    layout.venv_dir.to_string_lossy().into_owned(),
                ],
            ),
            (
                uv_str,
                vec![
                    "pip".to_string(),
                    "install".to_string(),
                    "--python".to_string(),
                    layout.venv_python.to_string_lossy().into_owned(),
                    "--require-hashes".to_string(),
                    "-r".to_string(),
                    layout.requirements_path.to_string_lossy().into_owned(),
                ],
            ),
        ];
        assert_eq!(calls, expected);
        assert!(manifest.onnx);
        // Erst der uv-Download (Start + Chunks), dann Python-Install, venv,
        // genai; die Chunk-Zahl des Downloaders ist nicht festgenagelt.
        let files: Vec<String> = events
            .iter()
            .filter_map(|event| event.file.clone())
            .collect();
        assert_eq!(files.first().map(String::as_str), Some(UV_PYTHON_LABEL));
        assert!(files.len() >= 5, "Phasen fehlen: {files:?}");
        assert_eq!(
            &files[files.len() - 2..],
            &[VENV_LABEL.to_string(), GENAI_LABEL.to_string()]
        );
        assert_eq!(events.last().map(|event| event.phase), Some("done"));
        fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn install_onnx_backend_meldet_gescheiterten_pip_schritt() {
        let root = scratch("onnxfail");
        let ctx = OnnxContext::new(Platform::Linux, Arch::X64);
        let runner = FakeRunner::new(|program, args| {
            if args.last().map(String::as_str) == Some("--version") {
                return CapturedOutput {
                    status: Some(0),
                    stdout: "Python 3.12.1".to_string(),
                    stderr: String::new(),
                };
            }
            if program == "python3.12" && args.first().map(String::as_str) == Some("-m") {
                let venv = PathBuf::from(args.last().expect("venv-Pfad"));
                let bin = venv.join("bin");
                fs::create_dir_all(&bin).unwrap();
                fs::write(bin.join("python"), b"").unwrap();
                fs::write(bin.join("pip"), b"").unwrap();
                return ok();
            }
            CapturedOutput {
                status: Some(1),
                stdout: String::new(),
                stderr: "ERROR: no matching distribution".to_string(),
            }
        });
        let error = install_onnx_backend(&ctx, &root, &runner, |_| {})
            .await
            .expect_err("pip schlägt fehl");
        assert_eq!(error.key(), "error.onnxBackendMissing");
        assert!(error
            .detail()
            .iter()
            .any(|(name, value)| *name == "detail" && value.contains("no matching distribution")));
        // Kein Manifest → das Backend gilt nicht als installiert.
        assert!(backends::list_installed(&root).unwrap().is_empty());
        fs::remove_dir_all(&root).ok();
    }
}
