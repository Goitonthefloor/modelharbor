//! Gate für die generierten Assets in `crates/harbor-core/assets/`.
//!
//! Diese Dateien hier sind **Ableitungen** einer JS-Quelle und werden per
//! `include_str!` in den Core eingebettet:
//!
//! * `assets/catalog.json` ← `electron/models.js` (`CATALOG`),
//!   erzeugt von `scripts/extract-catalog.mjs`.
//! * `assets/i18n.json` ← `ui/i18n.js` (`MESSAGES`),
//!   erzeugt von `scripts/extract-i18n.mjs`.
//!
//! Die dritte Datei, `assets/image-catalog.json`, ist keine flache Kopie: sie
//! führt `electron/image-data.js` (`CONTENT`, `ENGINE_IDS`, `ENGINES`) und
//! `electron/image-models.js` (`MODELS`) zusammen und verflacht die
//! `RegExp`-Asset-Muster zu `{ re, flags }`. Erzeugt von
//! `scripts/extract-image-catalog.mjs`.
//!
//! Ohne diesen Test bleibt eine Änderung an der JS-Quelle unbemerkt: der
//! Rust-Katalog läuft dann still hinterher. Alle Skripte haben einen
//! `--check`-Modus, der die Datei neu erzeugt (im Speicher) und bei
//! Byte-Abweichung mit Exit 1 endet. Der Test ruft ihn auf, damit
//! `cargo test` und der JS-Weg dieselbe Wahrheit prüfen.
//!
//! Kein Netzwerk: beide Skripte lesen nur lokale Dateien und `require`n die
//! JS-Quelle. Node muss installiert sein (das Repo ist eine Electron-App); ein
//! fehlendes `node` lässt den Test bewusst fehlschlagen, statt das Gate still
//! zu überspringen.

use std::path::PathBuf;
use std::process::Command;

/// Repo-Wurzel, ausgehend vom Crate-Verzeichnis (`crates/harbor-core`).
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// Führt `<script> --check` in der Repo-Wurzel aus und verlangt Exit 0.
fn run_check(script: &str) {
    let root = repo_root();
    let path = root.join("scripts").join(script);
    let output = Command::new("node")
        .arg(&path)
        .arg("--check")
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| {
            panic!(
                "{} nicht startbar ({err}); dieser Test braucht Node im PATH",
                path.display()
            )
        });
    assert!(
        output.status.success(),
        "{} --check ist fehlgeschlagen (Status {:?}):\n--- stdout ---\n{}--- stderr ---\n{}",
        script,
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("aktuell"),
        "{} --check hat nicht bestätigt, dass die Datei aktuell ist",
        script
    );
}

/// `assets/catalog.json` muss byte-gleich zu `electron/models.js` (`CATALOG`) sein.
#[test]
fn catalog_json_ist_aktuell() {
    run_check("extract-catalog.mjs");
}

/// `assets/i18n.json` muss byte-gleich zu `ui/i18n.js` (`MESSAGES`) sein.
#[test]
fn i18n_json_ist_aktuell() {
    run_check("extract-i18n.mjs");
}

/// `assets/image-catalog.json` muss byte-gleich zur Ableitung aus
/// `electron/image-data.js` + `electron/image-models.js` sein.
#[test]
fn image_catalog_json_ist_aktuell() {
    run_check("extract-image-catalog.mjs");
}
