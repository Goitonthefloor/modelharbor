//! Pfad-Guards für Werte, die aus dem Renderer kommen.
//!
//! Der Renderer ist nicht vertrauenswürdig (XSS, manipulierte API-Antworten).
//! Diese Helfer stellen sicher, dass Dateioperationen im vorgesehenen
//! Verzeichnis bleiben. Reine Funktionen, ohne Zustand, direkt testbar.
//!
//! Portiert 1:1 aus `electron/paths.js`; die Vergleichssemantik entspricht
//! `path.resolve` + Präfixtest mit Trennzeichen (`c.startsWith(r + sep)`),
//! also komponentenweise und nicht nur als String-Präfix.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Fehler aus einem Pfad-Guard. `code()` liefert den i18n-Schlüssel, den die
/// UI-Schicht übersetzt — `harbor-core` bleibt sprachfrei.
#[derive(Debug)]
pub enum PathError {
    /// Name oder Pfad ist leer, `.`/`..`, oder verlässt die Wurzel.
    Invalid,
    /// Dateisystemfehler (nur bei `is_within_real`).
    Io(io::Error),
}

impl PathError {
    /// i18n-Schlüssel für die Oberfläche.
    pub fn code(&self) -> &'static str {
        "error.invalidPath"
    }
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::Invalid => f.write_str("ungültiger Pfad"),
            PathError::Io(err) => write!(f, "Pfad konnte nicht aufgelöst werden: {err}"),
        }
    }
}

impl std::error::Error for PathError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PathError::Io(err) => Some(err),
            PathError::Invalid => None,
        }
    }
}

impl From<io::Error> for PathError {
    fn from(err: io::Error) -> Self {
        PathError::Io(err)
    }
}

/// `path.resolve` nachgebildet: relativ → gegen das Arbeitsverzeichnis, danach
/// lexikalisch normalisiert (`.`, `..`). Symlinks bleiben unangetastet — die
/// fängt erst [`is_within_real`] über `canonicalize`.
///
/// `std::path::absolute` allein genügt nicht: es entfernt bewusst kein `..`
/// (weil lexikalische Auflösung über Symlinks hinweg falsch sein kann). Genau
/// die Node-Semantik braucht aber die lexikalische Auflösung, sonst würde
/// `/modelle/../../etc/passwd` als "innerhalb" durchgehen.
///
/// Öffentlich, weil Aufrufer wie `deleteModelFiles` `path.resolve(root, name)`
/// nachbilden und dabei "ist die Wurzel" von "liegt darunter" unterscheiden
/// müssen.
pub fn resolve(path: &Path) -> Result<PathBuf, PathError> {
    use std::path::Component;
    let absolute = std::path::absolute(path)?;
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                // Am Wurzel-/Präfix-Anfang bleibt `/..` als `/` stehen (wie in Node).
                let _ = out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    Ok(out)
}

/// `c === r || c.startsWith(r + path.sep)` nachgebildet: ein reiner
/// String-Präfix genügt nicht (`/a/bc` liegt nicht in `/a/b`), deshalb
/// komponentenweise über `ancestors`. Einziger Unterschied zu Node: für die
/// Wurzel `/` wäre dort `"/" + sep === "//"` und damit immer falsch — hier gilt
/// `/etc` korrekt als innerhalb von `/`.
fn same_or_below(root: &Path, candidate: &Path) -> bool {
    candidate.ancestors().any(|ancestor| ancestor == root)
}

/// Liegt `candidate` innerhalb von `root` (echter Präfix, nicht nur String)?
pub fn is_within(root: impl AsRef<Path>, candidate: impl AsRef<Path>) -> bool {
    let Ok(r) = resolve(root.as_ref()) else {
        return false;
    };
    let Ok(c) = resolve(candidate.as_ref()) else {
        return false;
    };
    same_or_below(&r, &c)
}

/// Wie [`is_within`], löst aber vorher alle Symlinks auf. Ein Symlink im
/// Modellordner, der nach draußen zeigt, gilt damit NICHT als "innerhalb".
/// Fehler (ENOENT/EACCES …) werden nicht verschluckt, sondern an den Aufrufer
/// gegeben — nur der weiß, ob "nicht vorhanden" ein normaler Zustand ist.
pub fn is_within_real(
    root: impl AsRef<Path>,
    candidate: impl AsRef<Path>,
) -> Result<bool, PathError> {
    let r = fs::canonicalize(resolve(root.as_ref())?)?;
    let c = fs::canonicalize(resolve(candidate.as_ref())?)?;
    Ok(r == c || same_or_below(&r, &c))
}

/// Baut einen Kindpfad aus einem unvertrauenswürdigen NAMEN.
/// Verzeichnisteile werden verworfen (basename), `.`/`..`/leer abgelehnt.
/// Gibt einen absoluten Pfad innerhalb von `root` zurück.
pub fn child_path(root: impl AsRef<Path>, name: Option<&str>) -> Result<PathBuf, PathError> {
    let normalized = name.unwrap_or("").replace('\\', "/");
    let base = Path::new(&normalized)
        .file_name()
        .ok_or(PathError::Invalid)?;
    let text = base.to_string_lossy();
    let text = text.trim();
    if text.is_empty() || text == "." || text == ".." {
        return Err(PathError::Invalid);
    }
    let root = root.as_ref();
    let target = resolve(&root.join(text))?;
    if !is_within(root, &target) {
        return Err(PathError::Invalid);
    }
    Ok(target)
}

/// Prüft einen unvertrauenswürdigen PFAD (auch verschachtelt) gegen `root`.
/// Gibt den aufgelösten Pfad zurück, wenn er innerhalb von `root` liegt.
pub fn within_root(root: impl AsRef<Path>, candidate: Option<&str>) -> Result<PathBuf, PathError> {
    let candidate = candidate
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(PathError::Invalid)?;
    let target = resolve(Path::new(candidate))?;
    if !is_within(root.as_ref(), &target) {
        return Err(PathError::Invalid);
    }
    Ok(target)
}

/// Liegt `candidate` in IRGENDEINEM der Roots? Erster passender Root gewinnt.
pub fn within_any_root<I, P>(roots: I, candidate: Option<&str>) -> Result<PathBuf, PathError>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    for root in roots {
        if let Ok(target) = within_root(root.as_ref(), candidate) {
            return Ok(target);
        }
    }
    Err(PathError::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "harbor-paths-{}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst),
            tag
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn is_within_accepts_real_prefix_only() {
        assert!(is_within("/models", "/models/llama/model.gguf"));
        assert!(is_within("/models", "/models"));
        assert!(!is_within("/models", "/etc/passwd"));
        assert!(!is_within("/models", "/models-evil/model.gguf"));
        assert!(!is_within("/models", "/../etc/passwd"));
        // Richtung zählt: ein Kandidat OBERHALB der Wurzel ist nicht "innerhalb".
        assert!(!is_within("/a/b", "/a"));
        assert!(is_within("/a/b", "/a/b/c"));
    }

    #[test]
    fn child_path_discards_directory_parts() {
        let target = child_path("/models", Some("../../boese.exe")).unwrap();
        assert_eq!(target, PathBuf::from("/models/boese.exe"));
        // Vier Ebenen Aufstieg: `path.basename` schneidet alles bis zum letzten Trenner ab.
        let target = child_path("/models", Some("../../../../tmp/boese.exe")).unwrap();
        assert_eq!(target, PathBuf::from("/models/boese.exe"));
        // Windows-Trenner sind derselbe Ausbruchsversuch — `..\..\boese.exe` darf
        // nicht als Dateiname mit Backslashes im Modellordner landen.
        let target = child_path("/models", Some("..\\..\\boese.exe")).unwrap();
        assert_eq!(target, PathBuf::from("/models/boese.exe"));
        let target = child_path("/models", Some("unter/ordner/datei.gguf")).unwrap();
        assert_eq!(target, PathBuf::from("/models/datei.gguf"));
        let target = child_path("/models", Some("C:\\Windows\\boese.exe")).unwrap();
        assert_eq!(target, PathBuf::from("/models/boese.exe"));
        // Wie `path.basename`: ein abschließender Trenner fällt weg, der Name bleibt.
        let target = child_path("/models", Some("ordner/")).unwrap();
        assert_eq!(target, PathBuf::from("/models/ordner"));
    }

    #[test]
    fn child_path_rejects_empty_and_dot_names() {
        for bad in ["", "   ", ".", "..", "/", "ordner/.."] {
            assert!(
                matches!(child_path("/models", Some(bad)), Err(PathError::Invalid)),
                "Name {bad:?} muss abgelehnt werden"
            );
        }
        assert!(matches!(
            child_path("/models", None),
            Err(PathError::Invalid)
        ));
    }

    #[test]
    fn within_root_rejects_outside_and_blank() {
        assert_eq!(
            within_root("/models", Some("/models/a/b.gguf")).unwrap(),
            PathBuf::from("/models/a/b.gguf")
        );
        for bad in [None, Some(""), Some("   ")] {
            assert!(matches!(
                within_root("/models", bad),
                Err(PathError::Invalid)
            ));
        }
        assert!(matches!(
            within_root("/models", Some("/etc/passwd")),
            Err(PathError::Invalid)
        ));
        assert!(matches!(
            within_root("/models", Some("/models/../../etc/passwd")),
            Err(PathError::Invalid)
        ));
        // Praefix-Falle: "/models/.." muss wie "/models/../.." auf den Parent zeigen.
        assert!(within_root("/models", Some("/models/../models-evil/x.gguf")).is_err());
        // `/models` darf nicht als Praefix fuer `/models-evil` gelten.
        assert!(within_root("/models", Some("/models-evil/x.gguf")).is_err());
    }

    #[test]
    fn within_any_root_finds_matching_root() {
        let roots = ["/models", "/zweiter-ordner"];
        assert_eq!(
            within_any_root(roots, Some("/zweiter-ordner/x.gguf")).unwrap(),
            PathBuf::from("/zweiter-ordner/x.gguf")
        );
        assert!(matches!(
            within_any_root(roots, Some("/etc/passwd")),
            Err(PathError::Invalid)
        ));
        assert!(matches!(
            within_any_root(Vec::<String>::new(), Some("/models/x.gguf")),
            Err(PathError::Invalid)
        ));
    }

    #[test]
    fn is_within_real_follows_symlinks() {
        let dir = temp_dir("symlink");
        let inside = dir.join("innen");
        let outside = dir.join("aussen");
        fs::create_dir_all(&inside).unwrap();
        fs::create_dir_all(&outside).unwrap();
        // Datei existiert AUSSERHALB; ein Symlink im Modellordner zeigt dorthin.
        let ziel = outside.join("datei.gguf");
        fs::write(&ziel, b"x").unwrap();
        let link = inside.join("link");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(
                !is_within_real(&inside, link.join("datei.gguf")).unwrap(),
                "Symlink nach draußen darf nicht als 'innerhalb' gelten"
            );
            // Symlink, der innerhalb bleibt, ist erlaubt.
            let eigenes_ziel = inside.join("echt");
            fs::create_dir_all(&eigenes_ziel).unwrap();
            fs::write(eigenes_ziel.join("d.gguf"), b"x").unwrap();
            assert!(is_within_real(&inside, eigenes_ziel.join("d.gguf")).unwrap());
        }
        // Fehler werden durchgereicht, nicht verschluckt.
        assert!(is_within_real(&inside, dir.join("fehlt")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
