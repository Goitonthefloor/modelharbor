//! library — die lokale Modellbibliothek.
//!
//! Port des Datei-Teils von `electron/models.js`: `modelsInDir`,
//! `scanModelRoot`, `listLocal` und `isExternalId`. Der Katalog- und
//! HF-Teil derselben JS-Datei liegt in [`crate::catalog`]; hier geht es nur um
//! das, was auf der Platte liegt.
//!
//! Zwei Regeln aus dem Original, die leicht verlorengehen:
//! - `mmproj`/`imatrix` & Co. sind Hilfsdateien, keine Modelle — sie erzeugen
//!   nie einen eigenen Eintrag, machen aber ein Modell „visionfähig“.
//! - Modelle aus zusätzlichen Ordnern tragen `ext<Index>:<pfad>` als Id und
//!   werden nie gelöscht; die Dateien gehören nicht dieser App.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::catalog;

/// Kleinste Modelldatei, die einen ONNX-Ordner zum Modell macht (50 MiB) —
/// sortiert config-only-Ordner aus.
pub const ONNX_MIN_MODEL_BYTES: u64 = 50 * 1024 * 1024;

/// Modellgewichte eines ONNX-/GenAI-Ordners.
static ONNX_MODEL_FILE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\.(onnx(\.data)?|fconst|state)$").expect("onnx regex"));

/// Kennung für Modelle aus zusätzlichen Ordnern: `ext<Index>:<relDir>/<key>`.
static EXTERNAL_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ext(\d+):").expect("external id regex"));

/// `isExternalId(id)` — Modelle aus fremden Ordnern.
pub fn is_external_id(id: &str) -> bool {
    EXTERNAL_ID_RE.is_match(id)
}

/// Woher ein Eintrag stammt (das `{ external, sourceIndex, sourceDir }`-Objekt).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DirOrigin {
    pub external: bool,
    /// Index des zusätzlichen Ordners; `-1` heißt „kein fremder Ordner“.
    pub source_index: i64,
    pub source_dir: PathBuf,
}

/// Wie tief [`scan_model_root`] gräbt.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanOptions {
    pub origin: DirOrigin,
    /// Ordnerebenen unter dem Root.
    pub max_depth: i64,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            origin: DirOrigin::default(),
            max_depth: 1,
        }
    }
}

/// Ein lokal gefundenes Modell (ein Eintrag aus `modelsInDir`).
///
/// Die Feldnamen folgen dem Original; `isOnnx`, `sourceIndex` und `sourceDir`
/// fehlen im JSON, wenn das Original sie nicht gesetzt hat.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModel {
    pub id: String,
    pub repo: String,
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_onnx: Option<bool>,
    pub vision: bool,
    pub parts: Vec<String>,
    pub path: String,
    pub size_bytes: u64,
    pub size_label: String,
    pub quant: Option<String>,
    pub dir: String,
    pub external: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_index: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_dir: Option<String>,
}

/// `${(size / 1073741824).toFixed(2)} GB`.
fn size_label(size: u64) -> String {
    format!("{:.2} GB", size as f64 / 1_073_741_824.0)
}

/// Dateinamen eines Verzeichnisses; ein Lesefehler ergibt eine leere Liste.
async fn read_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return names;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        names.push(entry.file_name().to_string_lossy().to_string());
    }
    names
}

/// Modelle in EINEM Verzeichnis: GGUF-Gruppen (inkl. Splits) oder ein
/// ONNX-Ordner.
pub async fn models_in_dir(dir_path: &Path, rel_dir: &str, origin: &DirOrigin) -> Vec<LocalModel> {
    let mut out: Vec<LocalModel> = Vec::new();
    let dir_name = dir_path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let files = read_names(dir_path).await;

    // mmproj/imatrix & Co. sind Hilfsdateien, keine eigenständigen Modelle.
    let mut ggufs: Vec<String> = files
        .iter()
        .filter(|file| file.to_lowercase().ends_with(".gguf") && !catalog::is_auxiliary(file))
        .cloned()
        .collect();
    ggufs.sort();

    let vision_projector = catalog::find_vision_projector(&files).cloned();
    let repo_source = if rel_dir.is_empty() {
        &dir_name
    } else {
        rel_dir
    };
    let repo = repo_source.replace("__", "/");
    let mk_id = |key: &str| -> String {
        if origin.external {
            if rel_dir.is_empty() {
                format!("ext{}:{}", origin.source_index, key)
            } else {
                format!("ext{}:{}/{}", origin.source_index, rel_dir, key)
            }
        } else {
            format!("{dir_name}/{key}")
        }
    };
    let dir_text = dir_path.display().to_string();
    let base = LocalModel {
        id: String::new(),
        repo: repo.clone(),
        file: String::new(),
        is_onnx: None,
        vision: false,
        parts: Vec::new(),
        path: String::new(),
        size_bytes: 0,
        size_label: String::new(),
        quant: None,
        dir: dir_text.clone(),
        external: origin.external,
        source_index: origin.external.then_some(origin.source_index),
        source_dir: origin
            .external
            .then(|| origin.source_dir.display().to_string()),
    };

    if ggufs.is_empty() {
        // ONNX-/GenAI-Modellordner: genai_config.json UND eine echte grosse
        // Modelldatei (.onnx/.onnx.data/.fconst/.state ab 50 MB).
        if !files.iter().any(|file| file == "genai_config.json") {
            return out;
        }
        let mut size: u64 = 0;
        let mut biggest: u64 = 0;
        let mut model_files = 0usize;
        for file in &files {
            if !ONNX_MODEL_FILE_RE.is_match(file) {
                continue;
            }
            let Ok(metadata) = tokio::fs::metadata(dir_path.join(file)).await else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            size += metadata.len();
            model_files += 1;
            biggest = biggest.max(metadata.len());
        }
        if model_files == 0 || biggest < ONNX_MIN_MODEL_BYTES {
            return out;
        }
        out.push(LocalModel {
            id: mk_id("onnx"),
            file: format!("ONNX-{dir_name}"),
            is_onnx: Some(true),
            vision: false,
            parts: Vec::new(),
            path: dir_text,
            size_bytes: size,
            size_label: size_label(size),
            quant: None,
            ..base
        });
        return out;
    }

    // Split-Parts nach ihrem gemeinsamen Schlüssel gruppieren; die
    // Einfügereihenfolge bleibt die sortierte Dateireihenfolge.
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for file in &ggufs {
        let key = catalog::split_key(file);
        match groups.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, parts)) => parts.push(file.clone()),
            None => groups.push((key, vec![file.clone()])),
        }
    }

    for (key, parts) in groups {
        let mut size: u64 = 0;
        for part in &parts {
            if let Ok(metadata) = tokio::fs::metadata(dir_path.join(part)).await {
                size += metadata.len();
            }
        }
        let first = parts.first().cloned().unwrap_or_default();
        out.push(LocalModel {
            id: mk_id(&key),
            file: key.clone(),
            // Bilder kann nur ein Modell mit Vision-Projektor (mmproj) sehen.
            vision: vision_projector.is_some(),
            parts: parts
                .iter()
                .map(|part| dir_path.join(part).display().to_string())
                .collect(),
            path: dir_path.join(&first).display().to_string(),
            size_bytes: size,
            size_label: size_label(size),
            quant: catalog::quant_from_name(&key),
            ..base.clone()
        });
    }
    out
}

/// Scannt einen Modell-Root.
///
/// `max_depth` = Ordnerebenen unter dem Root: der eigene Modellordner hat eine
/// (Repo-Ordner), fremde Ablagen oft zwei (z. B. LM Studio:
/// `<publisher>/<model>/<datei>.gguf`).
pub async fn scan_model_root(root: &Path, options: ScanOptions) -> Vec<LocalModel> {
    let abs = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let mut out: Vec<LocalModel> = Vec::new();
    walk(&abs, "", 0, &options, &mut out).await;
    out
}

fn walk<'a>(
    abs_dir: &'a Path,
    rel_dir: &'a str,
    depth: i64,
    options: &'a ScanOptions,
    out: &'a mut Vec<LocalModel>,
) -> Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        let mut here = models_in_dir(abs_dir, rel_dir, &options.origin).await;
        out.append(&mut here);
        if depth >= options.max_depth {
            return;
        }
        let mut subs: Vec<String> = Vec::new();
        if let Ok(mut entries) = tokio::fs::read_dir(abs_dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                if entry
                    .file_type()
                    .await
                    .map(|kind| kind.is_dir())
                    .unwrap_or(false)
                {
                    subs.push(entry.file_name().to_string_lossy().to_string());
                }
            }
        }
        for name in subs {
            let child_rel = if rel_dir.is_empty() {
                name.clone()
            } else {
                format!("{rel_dir}/{name}")
            };
            walk(&abs_dir.join(&name), &child_rel, depth + 1, options, out).await;
        }
    })
}

/// Alle lokal verfügbaren Modelle: aus dem eigenen Modellordner und aus
/// zusätzlichen Ordnern (`external: true`).
///
/// Modelle aus fremden Ordnern werden geladen und angezeigt, aber nicht
/// gelöscht — die Dateien gehören nicht dieser App.
pub async fn list_local(models_dir: &Path, extra_dirs: &[PathBuf]) -> Vec<LocalModel> {
    let mut out = scan_model_root(
        models_dir,
        ScanOptions {
            origin: DirOrigin::default(),
            max_depth: 1,
        },
    )
    .await;
    for (index, dir) in extra_dirs.iter().enumerate() {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let mut found = scan_model_root(
            dir,
            ScanOptions {
                origin: DirOrigin {
                    external: true,
                    source_index: index as i64,
                    source_dir: dir.clone(),
                },
                max_depth: 2,
            },
        )
        .await;
        out.append(&mut found);
    }
    // `repo.localeCompare(b.repo) || file.localeCompare(b.file)`.
    out.sort_by(|a, b| {
        let left = (
            a.repo.to_lowercase(),
            a.repo.clone(),
            a.file.to_lowercase(),
            a.file.clone(),
        );
        let right = (
            b.repo.to_lowercase(),
            b.repo.clone(),
            b.file.to_lowercase(),
            b.file.clone(),
        );
        left.cmp(&right)
    });
    out
}

/* -------------------------------- Tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("harbor-lib-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("temp dir");
        base
    }

    fn touch(path: &Path, size: u64) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent");
        }
        let file = std::fs::File::create(path).expect("create");
        file.set_len(size).expect("set_len");
    }

    #[test]
    fn external_ids_are_recognised() {
        assert!(is_external_id("ext0:a/b.gguf"));
        assert!(is_external_id("ext12:x"));
        assert!(!is_external_id("ext:"));
        assert!(!is_external_id("org/model.gguf"));
        assert!(!is_external_id(""));
    }

    #[tokio::test]
    async fn a_folder_with_only_a_projector_is_not_a_model() {
        let dir = temp_dir("mmproj-only");
        touch(&dir.join("mmproj-model-f16.gguf"), 1024);
        let models = models_in_dir(&dir, "", &DirOrigin::default()).await;
        assert!(models.is_empty(), "mmproj darf kein Modell sein");
    }

    #[tokio::test]
    async fn a_projector_next_to_a_model_makes_it_vision_capable() {
        let dir = temp_dir("vision");
        touch(&dir.join("qwen-q4.gguf"), 2048);
        touch(&dir.join("mmproj-qwen.gguf"), 1024);
        let models = models_in_dir(&dir, "", &DirOrigin::default()).await;
        assert_eq!(models.len(), 1);
        assert!(models[0].vision);
        assert_eq!(models[0].file, catalog::split_key("qwen-q4.gguf"));
        assert!(models[0].id.ends_with(&models[0].file));
        assert!(!models[0].external);
        assert_eq!(models[0].source_index, None);
    }

    #[tokio::test]
    async fn split_parts_become_one_entry_with_summed_size() {
        let dir = temp_dir("splits");
        touch(&dir.join("big-00001-of-00002.gguf"), 10);
        touch(&dir.join("big-00002-of-00002.gguf"), 20);
        let models = models_in_dir(&dir, "", &DirOrigin::default()).await;
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].parts.len(), 2);
        assert_eq!(models[0].size_bytes, 30);
        assert_eq!(models[0].size_label, "0.00 GB");
    }

    #[tokio::test]
    async fn an_onnx_folder_needs_big_weights_to_count_as_a_model() {
        let big = temp_dir("onnx-big");
        touch(&big.join("genai_config.json"), 128);
        touch(&big.join("model.onnx"), ONNX_MIN_MODEL_BYTES + 2048);
        let models = models_in_dir(&big, "", &DirOrigin::default()).await;
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].is_onnx, Some(true));
        assert!(!models[0].vision);
        assert_eq!(models[0].quant, None);
        assert!(models[0].parts.is_empty());

        let small = temp_dir("onnx-small");
        touch(&small.join("genai_config.json"), 128);
        touch(&small.join("model.onnx"), 1024 * 1024);
        assert!(models_in_dir(&small, "", &DirOrigin::default())
            .await
            .is_empty());

        let config_only = temp_dir("onnx-config");
        touch(&config_only.join("genai_config.json"), 128);
        assert!(models_in_dir(&config_only, "", &DirOrigin::default())
            .await
            .is_empty());
    }

    #[tokio::test]
    async fn depth_limits_the_walk_down_from_the_root() {
        let root = temp_dir("depth");
        touch(&root.join("sub/model.gguf"), 16);
        let shallow = scan_model_root(
            &root,
            ScanOptions {
                origin: DirOrigin::default(),
                max_depth: 0,
            },
        )
        .await;
        assert!(shallow.is_empty(), "maxDepth 0 sieht nur den Root selbst");
        let one = scan_model_root(&root, ScanOptions::default()).await;
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].repo, "sub");
    }

    #[tokio::test]
    async fn extra_folders_are_marked_external_and_use_the_ext_id() {
        let own = temp_dir("own");
        touch(&own.join("repo/mine.gguf"), 8);
        let extra = temp_dir("extra");
        // LM-Studio-Layout: <publisher>/<model>/<datei>.gguf braucht zwei Ebenen.
        touch(&extra.join("publisher/model/foreign.gguf"), 16);
        let models = list_local(&own, std::slice::from_ref(&extra)).await;
        assert_eq!(models.len(), 2);
        let foreign = models.iter().find(|m| m.external).expect("external entry");
        assert_eq!(foreign.source_index, Some(0));
        let expected = extra.display().to_string();
        assert_eq!(foreign.source_dir.as_deref(), Some(expected.as_str()));
        assert!(foreign.id.starts_with("ext0:publisher/model/"));
        assert_eq!(foreign.repo, "publisher/model");
        let mine = models.iter().find(|m| !m.external).expect("own entry");
        assert_eq!(mine.source_index, None);
        assert_eq!(mine.source_dir, None);
    }

    #[tokio::test]
    async fn an_onnx_folder_inside_an_extra_folder_is_recognised() {
        let own = temp_dir("ext-onnx-own");
        std::fs::create_dir_all(&own).expect("own");
        let extra = temp_dir("ext-onnx-extra");
        touch(&extra.join("vendor/onnxmodel/genai_config.json"), 64);
        touch(
            &extra.join("vendor/onnxmodel/model.onnx"),
            ONNX_MIN_MODEL_BYTES + 512,
        );
        let models = list_local(&own, std::slice::from_ref(&extra)).await;
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].is_onnx, Some(true));
        assert!(models[0].external);
        assert_eq!(models[0].repo, "vendor/onnxmodel");
        assert_eq!(models[0].source_index, Some(0));
    }

    #[tokio::test]
    async fn every_extra_folder_gets_its_own_index() {
        let own = temp_dir("multi-own");
        let first = temp_dir("multi-first");
        let second = temp_dir("multi-second");
        touch(&first.join("repo/one.gguf"), 4);
        touch(&second.join("repo/two.gguf"), 4);
        let models = list_local(&own, &[first, second]).await;
        assert_eq!(models.len(), 2);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert!(ids.contains(&"ext0:repo/one.gguf"));
        assert!(ids.contains(&"ext1:repo/two.gguf"));
        assert_ne!(models[0].source_index, models[1].source_index);
    }

    #[tokio::test]
    async fn a_missing_extra_folder_is_simply_empty() {
        let own = temp_dir("missing-own");
        let missing = own.join("does-not-exist");
        let empty = own.join("empty");
        std::fs::create_dir_all(&empty).expect("empty");
        let models = list_local(&own, &[missing, empty, PathBuf::new()]).await;
        assert!(models.is_empty());
    }

    #[tokio::test]
    async fn splits_inside_an_extra_folder_are_grouped_too() {
        let own = temp_dir("ext-split-own");
        let extra = temp_dir("ext-split-extra");
        touch(&extra.join("org/model/part-00001-of-00002.gguf"), 6);
        touch(&extra.join("org/model/part-00002-of-00002.gguf"), 8);
        let models = list_local(&own, std::slice::from_ref(&extra)).await;
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].parts.len(), 2);
        assert_eq!(models[0].size_bytes, 14);
        assert!(models[0].id.starts_with("ext0:org/model/"));
    }

    #[tokio::test]
    async fn list_local_sorts_by_repo_then_file() {
        let own = temp_dir("sorted");
        touch(&own.join("zeta/a.gguf"), 4);
        touch(&own.join("Alpha/b.gguf"), 4);
        touch(&own.join("Alpha/a.gguf"), 4);
        let models = list_local(&own, &[]).await;
        let order: Vec<String> = models
            .iter()
            .map(|m| format!("{}/{}", m.repo, m.file))
            .collect();
        assert_eq!(order.len(), 3);
        let mut sorted = order.clone();
        sorted.sort_by_key(|entry| entry.to_lowercase());
        assert_eq!(order, sorted);
    }
}
