//! Löschpfad für Modelle — portiert 1:1 aus `electron/models.js`
//! (`deleteModel`, `splitKey`, `isAuxiliary`, `isModelGguf`, `isVisionProjector`).
//!
//! Die Regeln sind sicherheitsrelevant (Audit-Findings F1, F2, F6, F7, F8):
//! ein Modell aus einem fremden Ordner wird nie gelöscht, ein Symlink bricht
//! den Löschpfad nicht aus dem Modellordner aus, eine unbekannte ID wird
//! gemeldet statt still nichts zu tun, und ein `<repo>/onnx`-Aufruf reißt
//! keine GGUF-Modelle mit.

use std::fs;
use std::io;
use std::path::Path;

use crate::paths::{self, PathError};

/// Fehler beim Löschen. `code()` liefert den i18n-Schlüssel, den die
/// UI-Schicht übersetzt — `harbor-core` bleibt sprachfrei.
#[derive(Debug)]
pub enum DeleteError {
    /// Modell liegt in einem zusätzlichen Ordner und gehört nicht dieser App.
    External,
    /// ID ist keine `<ordner>/<datei>`-Adresse (bare Repo-ID, `onnx`-Missbrauch, Traversal).
    Invalid,
    /// Ordner existiert, aber die ID benennt keine Datei darin.
    Missing,
    /// Ordner liegt nach dem Auflösen der Symlinks außerhalb des Modellordners.
    Outside,
    /// Dateisystemfehler (EACCES, ENOTDIR, …). Wird gemeldet, nicht verschluckt.
    Io(io::Error),
}

impl DeleteError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        match self {
            DeleteError::External => "error.externalModelDelete",
            DeleteError::Invalid => "error.invalidPath",
            DeleteError::Missing => "toast.modelMissing",
            DeleteError::Outside => "error.modelPathOutside",
            DeleteError::Io(_) => "error.io",
        }
    }
}

impl std::fmt::Display for DeleteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeleteError::External => f.write_str("Modell liegt in einem fremden Ordner"),
            DeleteError::Invalid => f.write_str("ungültige Modell-ID"),
            DeleteError::Missing => f.write_str("Modell nicht gefunden"),
            DeleteError::Outside => {
                f.write_str("Modellordner liegt außerhalb des Modellverzeichnisses")
            }
            DeleteError::Io(err) => write!(f, "Dateizugriff fehlgeschlagen: {err}"),
        }
    }
}

impl std::error::Error for DeleteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DeleteError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for DeleteError {
    fn from(err: io::Error) -> Self {
        DeleteError::Io(err)
    }
}

impl From<PathError> for DeleteError {
    fn from(err: PathError) -> Self {
        match err {
            PathError::Invalid => DeleteError::Invalid,
            PathError::Io(err) => DeleteError::Io(err),
        }
    }
}

/// `ext<digits>:…` — Modell aus einem zusätzlichen Ordner, nicht uns.
pub fn is_external_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("ext") else {
        return false;
    };
    let Some(colon) = rest.find(':') else {
        return false;
    };
    let digits = &rest[..colon];
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Entfernt den Shard-Anteil `-00001-of-00002` vor `.gguf`, damit alle Teile
/// einer Datei auf denselben Modellschlüssel fallen.
pub fn split_key(file: &str) -> &str {
    // "-ddddd-of-ddddd.gguf" = 1 + 5 + 4 + 5 + 5 Bytes am Ende.
    const TAIL: usize = 20;
    let bytes = file.as_bytes();
    if bytes.len() <= TAIL {
        return file;
    }
    let start = bytes.len() - TAIL;
    let ok = bytes[start] == b'-'
        && bytes[start + 1..start + 6].iter().all(u8::is_ascii_digit)
        && &bytes[start + 6..start + 10] == b"-of-"
        && bytes[start + 10..start + 15].iter().all(u8::is_ascii_digit)
        && bytes[start + 15..].eq_ignore_ascii_case(b".gguf");
    if ok {
        &file[..start]
    } else {
        file
    }
}

fn basename(file: &str) -> String {
    file.rsplit(['/', '\\'])
        .next()
        .unwrap_or(file)
        .to_lowercase()
}

/// Beidatei zum Modell: mmproj-Projektor, Notizen, Quant-Matrix, README.
pub fn is_auxiliary(file: &str) -> bool {
    let base = basename(file);
    base.starts_with("mmproj")
        || base.ends_with(".md")
        || base.contains("imatrix")
        || base.contains("readme")
}

/// Echte Modelldatei (GGUF, kein mmproj/imatrix/README)?
pub fn is_model_gguf(file: &str) -> bool {
    file.to_ascii_lowercase().ends_with(".gguf") && !is_auxiliary(file)
}

/// mmproj-Projektor (Vision-Anteil) eines GGUF-Modells.
pub fn is_vision_projector(file: &str) -> bool {
    let base = basename(file);
    base.starts_with("mmproj") && base.ends_with(".gguf")
}

fn dir_files(dir: &Path) -> Result<Vec<String>, DeleteError> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        out.push(entry?.file_name().to_string_lossy().into_owned());
    }
    Ok(out)
}

/// Löscht `<models_dir>/<ordner>/<datei>` (alle Shards) oder einen echten
/// ONNX-Ordner über `<ordner>/onnx`. Danach werden mmproj-Waisen entfernt und
/// ein geleerter Ordner aufgeräumt.
pub fn delete_model(models_dir: impl AsRef<Path>, model_id: &str) -> Result<(), DeleteError> {
    // Kein Trim: die ID wird 1:1 behandelt wie in JS (`String(modelId || '')`) —
    // Leerraum gehört zur Adresse und führt dann eben zu "unbekannte ID".
    let id = model_id;
    // Modelle aus zusätzlichen Ordnern gehören nicht dieser App -> nicht löschen.
    if is_external_id(id) {
        return Err(DeleteError::External);
    }
    let models_dir = models_dir.as_ref();
    let (dir_name, key) = match id.find('/') {
        Some(idx) => (&id[..idx], &id[idx + 1..]),
        None => (id, ""),
    };
    if dir_name.is_empty() || dir_name == "." || dir_name == ".." {
        return Err(DeleteError::Invalid);
    }
    let dir_path = models_dir.join(dir_name);
    if !paths::is_within(models_dir, &dir_path) {
        return Err(DeleteError::Invalid);
    }
    // Nur "<ordner>/<datei>.gguf" oder "<ordner>/onnx": eine bloße Repo-ID würde
    // den ganzen Ordner mit allen Quants löschen.
    if key.is_empty() {
        return Err(DeleteError::Invalid);
    }

    let files = match dir_files(&dir_path) {
        Ok(files) => files,
        Err(DeleteError::Io(err)) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(()); // Ordner fehlt: nichts zu tun
        }
        // EACCES/ENOTDIR dürfen nicht als Erfolg durchgehen.
        Err(err) => return Err(err),
    };

    // Symlink-Schutz: der Ordner muss auch nach dem Auflösen aller Symlinks
    // innerhalb des Modellordners liegen, sonst würden fremde Dateien gelöscht.
    let inside = match paths::is_within_real(models_dir, &dir_path) {
        Ok(inside) => inside,
        Err(PathError::Io(err)) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    if !inside {
        return Err(DeleteError::Outside);
    }

    if key == "onnx" {
        // Als Ganzes nur einen echten ONNX-Modellordner entfernen — nicht einen
        // Repo-Ordner, in dem auch GGUF-Modelle liegen.
        let has_config = files.iter().any(|f| f == "genai_config.json");
        if !has_config || files.iter().any(|f| is_model_gguf(f)) {
            return Err(DeleteError::Invalid);
        }
        remove_dir_force(&dir_path)?;
        return Ok(());
    }

    // Nur Dateinamen sind Modell-Schlüssel; Pfadanteile oder Sammelpfade nicht.
    if key.contains('/') || key.contains('\\') || key == "." || key == ".." {
        return Err(DeleteError::Invalid);
    }
    let targets: Vec<&String> = files.iter().filter(|f| split_key(f) == key).collect();
    // Unbekannte ID (z. B. ohne ".gguf"): melden statt still nichts zu tun.
    if targets.is_empty() {
        return Err(DeleteError::Missing);
    }
    for file in &targets {
        remove_file_force(&dir_path.join(file.as_str()))?;
    }
    let rest = dir_files(&dir_path)?;
    // Bleibt kein echtes Modell übrig, sind die mmproj-Projektoren Waisen: sie
    // wären in der UI unsichtbar und ließen sich dort nie mehr löschen.
    if !rest.iter().any(|f| is_model_gguf(f)) {
        for file in &rest {
            if is_vision_projector(file) {
                remove_file_force(&dir_path.join(file.as_str()))?;
            }
        }
    }
    let left = dir_files(&dir_path)?;
    if left.is_empty() {
        remove_dir_force(&dir_path)?;
    }
    Ok(())
}

/// `fs.rm(path, { force: true })`: fehlende Datei ist kein Fehler.
fn remove_file_force(path: &Path) -> Result<(), DeleteError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(DeleteError::Io(err)),
    }
}

/// `fs.rm(dir, { recursive: true, force: true })`: fehlender Ordner ist kein Fehler.
fn remove_dir_force(path: &Path) -> Result<(), DeleteError> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(DeleteError::Io(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static N: AtomicU32 = AtomicU32::new(0);

    struct Fixture {
        base: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let base = std::env::temp_dir().join(format!(
                "mh-del-{}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst),
                tag
            ));
            let _ = fs::remove_dir_all(&base);
            fs::create_dir_all(&base).unwrap();
            Fixture { base }
        }

        fn put(&self, dir: &Path, name: &str, bytes: usize) -> PathBuf {
            let path = dir.join(name);
            fs::write(&path, vec![0x41u8; bytes]).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // chmod-Fixtures zuerst wieder öffnen, sonst schlägt das Aufräumen fehl.
            if let Ok(entries) = fs::read_dir(&self.base) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let _ =
                                fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
                        }
                    }
                }
            }
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    fn sorted_files(dir: &Path) -> Vec<String> {
        let mut files: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        files
    }

    /* ------------------------------ F1 ------------------------------ */

    #[cfg(unix)]
    #[test]
    fn f1_reports_eacces_instead_of_success() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new("eacces");
        let repo = fixture.base.join("owner__locked");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "a-Q4_K_M.gguf", 512);
        fs::set_permissions(&repo, fs::Permissions::from_mode(0o000)).unwrap();
        // root ignoriert Dateirechte — dann gibt es hier nichts zu prüfen.
        let root_ignores = fs::read_dir(&repo).is_ok();

        let result = delete_model(&fixture.base, "owner__locked/a-Q4_K_M.gguf");

        fs::set_permissions(&repo, fs::Permissions::from_mode(0o755)).unwrap();
        if root_ignores {
            // Kein stilles Grün: der Fall ist unter root schlicht nicht prüfbar.
            eprintln!("skip: root ignoriert Dateirechte (chmod 0o000) — EACCES nicht prüfbar");
            return;
        }
        assert!(
            result.is_err(),
            "gesperrter Ordner muss einen Fehler liefern"
        );
        assert_eq!(sorted_files(&repo), vec!["a-Q4_K_M.gguf"]);
    }

    #[test]
    fn f1_reports_enotdir_instead_of_success() {
        let fixture = Fixture::new("enotdir");
        // "owner__file" ist eine Datei, kein Ordner -> readdir scheitert.
        fixture.put(&fixture.base, "owner__file", 16);

        let result = delete_model(&fixture.base, "owner__file/a-Q4_K_M.gguf");

        assert!(result.is_err(), "ENOTDIR darf nicht als Erfolg durchgehen");
        assert!(fixture.base.join("owner__file").exists());
    }

    #[test]
    fn f1_missing_folder_stays_silent_success() {
        let fixture = Fixture::new("enoent");
        delete_model(&fixture.base, "gibt__es-nicht/a-Q4_K_M.gguf").unwrap();
        assert!(sorted_files(&fixture.base).is_empty());
    }

    /* ------------------------------ F2 ------------------------------ */

    #[cfg(unix)]
    #[test]
    fn f2_is_within_real_rejects_symlink_outside() {
        let fixture = Fixture::new("symlink-check");
        let root = fixture.base.join("models");
        let outside = fixture.base.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linkRepo")).unwrap();

        assert!(!paths::is_within_real(&root, root.join("linkRepo")).unwrap());
        assert!(paths::is_within_real(&root, &root).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn f2_delete_through_symlink_keeps_foreign_files() {
        let fixture = Fixture::new("symlink-delete");
        let root = fixture.base.join("models");
        let outside = fixture.base.join("outside2");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fixture.put(&outside, "wichtig.gguf", 512);
        std::os::unix::fs::symlink(&outside, root.join("linkRepo")).unwrap();

        let result = delete_model(&root, "linkRepo/wichtig.gguf");

        assert!(result.is_err(), "Symlink-Ausbruch muss abgelehnt werden");
        assert!(
            outside.join("wichtig.gguf").exists(),
            "Datei außerhalb bleibt erhalten"
        );
        assert!(
            root.join("linkRepo").exists(),
            "Symlink selbst bleibt erhalten"
        );
    }

    /* ------------------------------ F6 ------------------------------ */

    #[test]
    fn f6_unknown_id_without_extension_is_reported() {
        let fixture = Fixture::new("unknown-noext");
        let repo = fixture.base.join("owner__vision");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "m-Q4_K_M.gguf", 512);
        fixture.put(&repo, "mmproj-m-f16.gguf", 512);

        let result = delete_model(&fixture.base, "owner__vision/m-Q4_K_M");

        assert!(
            matches!(result, Err(DeleteError::Missing)),
            "ID ohne Endung ist unbekannt und muss einen Fehler liefern"
        );
        assert_eq!(
            sorted_files(&repo),
            vec!["m-Q4_K_M.gguf", "mmproj-m-f16.gguf"]
        );
    }

    #[test]
    fn f6_unknown_file_in_existing_folder_is_reported() {
        let fixture = Fixture::new("unknown-file");
        let repo = fixture.base.join("owner__model");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "m-Q4_K_M.gguf", 512);

        let result = delete_model(&fixture.base, "owner__model/tippe-Q8_0.gguf");

        assert!(matches!(result, Err(DeleteError::Missing)));
        assert_eq!(sorted_files(&repo), vec!["m-Q4_K_M.gguf"]);
    }

    /* ------------------------------ F7 ------------------------------ */

    #[test]
    fn f7_bare_repo_id_is_rejected() {
        let fixture = Fixture::new("bare-repo");
        let repo = fixture.base.join("owner__model-GGUF");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "model-Q4_K_M.gguf", 512);
        fixture.put(&repo, "model-Q8_0.gguf", 512);
        fixture.put(&repo, "model-F16.gguf", 512);

        let result = delete_model(&fixture.base, "owner__model-GGUF");

        assert!(
            matches!(result, Err(DeleteError::Invalid)),
            "bare Repo-ID muss abgelehnt werden"
        );
        assert_eq!(
            sorted_files(&repo),
            vec!["model-F16.gguf", "model-Q4_K_M.gguf", "model-Q8_0.gguf"]
        );
    }

    #[test]
    fn f7_onnx_bucket_does_not_take_gguf_models() {
        let fixture = Fixture::new("onnx-mixed");
        let repo = fixture.base.join("owner__mixed");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "mixed-Q4_K_M.gguf", 512);
        fixture.put(&repo, "genai_config.json", 10);

        let result = delete_model(&fixture.base, "owner__mixed/onnx");

        assert!(
            matches!(result, Err(DeleteError::Invalid)),
            "onnx-Sammelpfad auf einem GGUF-Ordner muss abgelehnt werden"
        );
        assert_eq!(
            sorted_files(&repo),
            vec!["genai_config.json", "mixed-Q4_K_M.gguf"]
        );
    }

    #[test]
    fn f7_real_onnx_folder_is_still_removed() {
        let fixture = Fixture::new("onnx-real");
        let repo = fixture.base.join("Phi-4-mini-onnx");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "genai_config.json", 10);
        fixture.put(&repo, "model.onnx", 2048);

        delete_model(&fixture.base, "Phi-4-mini-onnx/onnx").unwrap();

        assert!(!repo.exists());
    }

    /* ------------------------------ F8 ------------------------------ */

    #[test]
    fn f8_mmproj_of_deleted_vision_model_goes_with_it() {
        let fixture = Fixture::new("mmproj-waise");
        let repo = fixture.base.join("owner__vision-GGUF");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "model-Q4_K_M.gguf", 512);
        fixture.put(&repo, "mmproj-model-f16.gguf", 512);
        fixture.put(&repo, "README.md", 10);

        delete_model(&fixture.base, "owner__vision-GGUF/model-Q4_K_M.gguf").unwrap();

        assert!(
            !repo.join("mmproj-model-f16.gguf").exists(),
            "mmproj-Waise muss mitgelöscht werden"
        );
        assert!(!repo.join("model-Q4_K_M.gguf").exists());
        assert_eq!(
            sorted_files(&repo),
            vec!["README.md"],
            "Ordner wird nur geleert, nicht blind entfernt"
        );
    }

    #[test]
    fn f8_mmproj_stays_while_another_quant_remains() {
        let fixture = Fixture::new("mmproj-bleibt");
        let repo = fixture.base.join("owner__vision-GGUF");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "model-Q4_K_M.gguf", 512);
        fixture.put(&repo, "model-Q8_0.gguf", 512);
        fixture.put(&repo, "mmproj-model-f16.gguf", 512);

        delete_model(&fixture.base, "owner__vision-GGUF/model-Q4_K_M.gguf").unwrap();

        assert_eq!(
            sorted_files(&repo),
            vec!["mmproj-model-f16.gguf", "model-Q8_0.gguf"],
            "der verbleibende Quant braucht seinen Projektor weiter"
        );
    }

    #[test]
    fn f8_no_invisible_rest_and_empty_folder_is_removed() {
        let fixture = Fixture::new("mmproj-leer");
        let repo = fixture.base.join("owner__vision-GGUF");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "model-Q4_K_M.gguf", 512);
        fixture.put(&repo, "mmproj-model-f16.gguf", 512);

        delete_model(&fixture.base, "owner__vision-GGUF/model-Q4_K_M.gguf").unwrap();

        // Der Ordner wird nur entfernt, wenn readdir nach dem Aufräumen leer ist —
        // ein unsichtbarer mmproj-Rest hätte ihn stehen lassen.
        assert!(
            !repo.exists(),
            "kein unsichtbarer Rest im Modellordner, leerer Ordner wird aufgeräumt"
        );
    }

    #[test]
    fn id_leerraum_wird_nicht_abgeschnitten() {
        let fixture = Fixture::new("kein-trim");
        let repo = fixture.base.join("owner__x");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "a.gguf", 256);

        // JS behandelt die ID roh (`String(modelId || '')`): ein führendes Leerzeichen
        // adressiert einen anderen Ordner — hier gibt es ihn nicht, also bleibt alles.
        delete_model(&fixture.base, " owner__x/a.gguf").unwrap();

        assert_eq!(sorted_files(&repo), vec!["a.gguf"]);
    }

    /* --------------------- Externe Modelle (Zusatzordner) --------------------- */

    #[test]
    fn external_model_is_rejected_and_files_stay() {
        let fixture = Fixture::new("extern");
        let root = fixture.base.join("models");
        let extra = fixture.base.join("lmstudio");
        fs::create_dir_all(&root).unwrap();
        // LM-Studio-Ablage: <publisher>/<model>/<datei>.gguf — zwei Ebenen.
        let repo = extra.join("publisher").join("modell");
        fs::create_dir_all(&repo).unwrap();
        fixture.put(&repo, "m-Q4_K_M.gguf", 512);

        let result = delete_model(&root, "ext0:publisher/modell/m-Q4_K_M.gguf");

        assert!(
            matches!(result, Err(DeleteError::External)),
            "Modell aus einem Zusatzordner gehört nicht dieser App"
        );
        assert!(
            repo.join("m-Q4_K_M.gguf").exists(),
            "Datei im Zusatzordner bleibt erhalten"
        );
        // Für Pfad-Guards ist derselbe Zusatzordner ein legitimer Root.
        let candidate = repo.join("m-Q4_K_M.gguf");
        assert_eq!(
            paths::within_any_root([&root, &extra], candidate.to_str()).unwrap(),
            candidate
        );
    }

    /* --------------------------- Hilfsfunktionen --------------------------- */
    #[test]
    fn shard_suffix_is_folded_to_one_key() {
        assert_eq!(split_key("m-00001-of-00002.gguf"), "m");
        assert_eq!(split_key("m-00002-of-00002.GGUF"), "m");
        assert_eq!(split_key("m-Q4_K_M.gguf"), "m-Q4_K_M.gguf");
        assert_eq!(split_key("m-0001-of-00002.gguf"), "m-0001-of-00002.gguf");
    }

    #[test]
    fn auxiliary_and_projector_classification() {
        assert!(is_auxiliary("mmproj-model-f16.gguf"));
        assert!(is_auxiliary("README.md"));
        assert!(is_auxiliary("imatrix.dat"));
        assert!(!is_auxiliary("model-Q4_K_M.gguf"));
        assert!(is_model_gguf("model-Q4_K_M.gguf"));
        assert!(!is_model_gguf("mmproj-model-f16.gguf"));
        assert!(!is_model_gguf("notes.json"));
        assert!(is_vision_projector("mmproj-model-f16.gguf"));
        assert!(!is_vision_projector("model-Q4_K_M.gguf"));
    }

    #[test]
    fn external_ids_are_recognized() {
        assert!(is_external_id("ext0:owner__model/m-Q4_K_M.gguf"));
        assert!(is_external_id("ext12:owner__model/onnx"));
        assert!(!is_external_id("owner__model/m-Q4_K_M.gguf"));
        assert!(!is_external_id("ext:owner__model/m.gguf"));
        assert!(!is_external_id("extx:owner__model/m.gguf"));
    }
}
