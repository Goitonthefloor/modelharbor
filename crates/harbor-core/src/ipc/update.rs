//! Update channels — port of `update:check|download|openFile` (`main.js` 626–653).
//!
//! The updater itself (`check_for_update`, `download_file`, `pick_asset`, …)
//! lives in [`crate::updater`]; this module is the channel layer: it builds the
//! renderer-facing JSON, keeps the `activeUpdate` guard of the original and
//! guards the destination path.
//!
//! **Not ported, on purpose:**
//!
//! * `update:openReleases` / the `shell.openPath` call of `update:openFile` are
//!   shell actions — [`update_open_file`] resolves and validates the path, the
//!   window opens it.
//! * `send('update:progress', …)` plus its 150 ms `throttle` — event delivery and
//!   rate are the emitter's job; [`update_download`] hands each [`Progress`]
//!   out as [`progress_value`] and the caller decides how often to publish.
//! * `app.getVersion()` / `process.platform` are shell facts; they arrive as
//!   parameters.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::paths;
use crate::updater::{
    self, Asset, CheckResult, DownloadOptions, Phase, Progress, Release, UpdaterConfig,
    UpdaterError,
};

use super::ErrorEnvelope;

/// The `activeUpdate` variable of the JS module closure.
///
/// `Some(startedAt)` while a download runs. The JS kept only `startedAt` for
/// diagnostics; the flag itself is what stops a second download.
#[derive(Debug, Default)]
pub struct UpdateState {
    pub active: Option<f64>,
}

impl UpdateState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// `path.join(userDataDir(), 'downloads')` — the folder `update:download`
/// writes into and `update:openFile` accepts paths from.
#[must_use]
pub fn downloads_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("downloads")
}

/* ------------------------------- update:check ------------------------------ */

#[must_use]
fn release_value(release: &Release) -> Value {
    json!({
        "tag": release.tag,
        "name": release.name,
        "body": release.body,
        "publishedAt": release.published_at,
        "htmlUrl": release.html_url,
        "assets": release.assets,
    })
}

#[must_use]
fn asset_value(asset: &Asset) -> Value {
    serde_json::to_value(asset).unwrap_or(Value::Null)
}

/// Renderer shape of `checkForUpdate(...)`: `{updateAvailable, reason, latest,
/// asset}`.
#[must_use]
pub fn check_result_value(result: &CheckResult) -> Value {
    let mut out = Map::new();
    out.insert(
        "updateAvailable".into(),
        Value::Bool(result.update_available),
    );
    out.insert("reason".into(), Value::String(result.reason.to_string()));
    out.insert(
        "latest".into(),
        result.latest.as_ref().map_or(Value::Null, release_value),
    );
    out.insert(
        "asset".into(),
        result.asset.as_ref().map_or(Value::Null, asset_value),
    );
    Value::Object(out)
}

/// i18n key plus message of an updater failure. The keys come from
/// [`UpdaterError::code`], so the renderer translates them like before.
#[must_use]
pub fn updater_error(lang: &str, err: &UpdaterError) -> ErrorEnvelope {
    let key = err.code();
    // `error.downloadFailedHttp`/`error.updateDownloadFailed` expect a status;
    // the original passed it as `{status}`.
    let params = match err {
        UpdaterError::DownloadFailed(status) => Some(json!({ "status": status.to_string() })),
        _ => None,
    };
    let vars: Vec<(String, String)> = match &params {
        Some(Value::Object(map)) => map
            .iter()
            .filter_map(|(key, value)| value.as_str().map(|text| (key.clone(), text.to_string())))
            .collect(),
        _ => Vec::new(),
    };
    let refs: Vec<(&str, &str)> = vars
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let mut envelope = ErrorEnvelope::i18n(lang, key, &refs);
    // I/O and network errors carry the OS/protocol text, which the JS `Error`
    // showed verbatim; it stays available next to the translated message.
    if let UpdaterError::Io(source) = err {
        envelope.code = key.to_string();
        envelope.message = source.to_string();
    }
    envelope
}

/// `update:check`.
pub async fn update_check(
    cfg: UpdaterConfig<'_>,
    current_version: &str,
    platform: &str,
    lang: &str,
) -> Result<Value, ErrorEnvelope> {
    let result = updater::check_for_update(cfg, current_version, platform)
        .await
        .map_err(|err| updater_error(lang, &err))?;
    Ok(check_result_value(&result))
}

/* ------------------------------ update:download ---------------------------- */

/// The `{ url, name }` argument of `update:download`.
#[derive(Debug, Clone, Copy)]
pub struct DownloadRequest<'a> {
    pub url: &'a str,
    /// Asset name from the release API — untrusted, only the basename is used.
    pub name: Option<&'a str>,
}

/// Where `update:download` writes: `childPath(downloads, name || 'download')`.
///
/// `paths::child_path` is the guard the JS `childPath` was: directory parts and
/// `..` are stripped (`../evil.exe` becomes `downloads/evil.exe`, an absolute
/// `/etc/passwd` becomes `downloads/passwd`), an empty name, `.` and `..` are
/// rejected outright. Only a *missing or empty* name falls back to the default
/// name — exactly like `name || 'modelharbor-update'`, which does not rescue a
/// name of `..`.
pub fn update_destination(
    downloads: &Path,
    name: Option<&str>,
    lang: &str,
) -> Result<PathBuf, ErrorEnvelope> {
    let fallback = "modelharbor-update";
    let name = match name {
        Some(text) if !text.is_empty() => text,
        _ => fallback,
    };
    paths::child_path(downloads, Some(name))
        .map_err(|_| ErrorEnvelope::i18n(lang, "error.invalidPath", &[]))
}

/// Renderer shape of one progress tick (`{phase, percent, doneBytes,
/// totalBytes}`).
#[must_use]
pub fn progress_value(progress: Progress) -> Value {
    json!({
        "phase": match progress.phase {
            Phase::Download => "download",
            Phase::Done => "done",
        },
        "percent": progress.percent,
        "doneBytes": progress.done_bytes,
        "totalBytes": progress.total_bytes,
    })
}

/// `update:download`: guard → destination → download → `{destPath, size,
/// assetPath}`.
///
/// The guard is released on the way out, including on failure — the JS did that
/// in a `finally`, so one broken download never blocks the next one.
pub async fn update_download(
    state: &mut UpdateState,
    lang: &str,
    downloads: &Path,
    request: &DownloadRequest<'_>,
    options: DownloadOptions,
    now_ms: f64,
    on_progress: impl Fn(Value),
) -> Result<Value, ErrorEnvelope> {
    if state.active.is_some() {
        return Err(ErrorEnvelope::i18n(lang, "error.updateRunning", &[]));
    }
    let dest = update_destination(downloads, request.name, lang)?;
    state.active = Some(now_ms);
    let result = updater::download_file(request.url, &dest, options, |progress| {
        on_progress(progress_value(progress));
    })
    .await;
    state.active = None;
    let download = result.map_err(|err| updater_error(lang, &err))?;
    let dest_text = download.dest.to_string_lossy().to_string();
    Ok(json!({
        "destPath": dest_text,
        "size": download.size,
        "assetPath": dest_text,
    }))
}

/* ----------------------------- update:openFile ----------------------------- */

/// `update:openFile`: the path has to live in the downloads folder.
///
/// The JS resolved it with `withinRoot(...)` and handed the result to
/// `shell.openPath`; the guard stays here, opening the file is the window's job.
pub fn update_open_file(
    downloads: &Path,
    file_path: Option<&str>,
    lang: &str,
) -> Result<PathBuf, ErrorEnvelope> {
    paths::within_root(downloads, file_path)
        .map_err(|_| ErrorEnvelope::i18n(lang, "error.invalidPath", &[]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mh-ipc-update-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /* --------------------------- Zielpfad-Guard --------------------------- */

    #[test]
    fn zielname_mit_punkten_wird_auf_den_basename_gekuerzt() {
        let dir = scratch("dest-name");
        let dest = update_destination(&dir, Some("../evil.exe"), "de").unwrap();
        assert_eq!(dest, dir.join("evil.exe"), "kein Ausbruch aus downloads/");

        let deep = update_destination(&dir, Some("a/b/c/update.AppImage"), "de").unwrap();
        assert_eq!(deep, dir.join("update.AppImage"));

        let absolute = update_destination(&dir, Some("/etc/passwd"), "de").unwrap();
        assert_eq!(absolute, dir.join("passwd"), "absoluter Pfad wird gekürzt");
    }

    #[test]
    fn leerer_oder_punkt_name_wird_abgelehnt() {
        let dir = scratch("dest-reject");
        assert_eq!(
            update_destination(&dir, Some(".."), "de").unwrap_err().code,
            "error.invalidPath"
        );
        assert!(update_destination(&dir, Some("."), "de").is_err());
        // Ein leerer Name ist falsy und fällt auf den Ersatznamen zurück
        // (JS: `name || 'modelharbor-update'`).
        assert_eq!(
            update_destination(&dir, Some(""), "de").unwrap(),
            dir.join("modelharbor-update")
        );
        // Ohne Namen schreibt der Handler auf den Ersatznamen (JS: `|| 'modelharbor-update'`).
        assert_eq!(
            update_destination(&dir, None, "de").unwrap(),
            dir.join("modelharbor-update")
        );
    }

    /* ------------------------------- openFile ------------------------------ */

    #[test]
    fn open_file_akzeptiert_nur_dateien_aus_dem_download_ordner() {
        let dir = scratch("open-file");
        let downloads = downloads_dir(&dir);
        fs::create_dir_all(&downloads).unwrap();
        let file = downloads.join("ModelHarbor.deb");
        fs::write(&file, b"x").unwrap();

        let ok = update_open_file(&downloads, file.to_str(), "de").unwrap();
        assert_eq!(ok, paths::resolve(&file).unwrap());

        let outside = dir.join("settings.json");
        fs::write(&outside, b"{}").unwrap();
        let err = update_open_file(&downloads, outside.to_str(), "de").unwrap_err();
        assert_eq!(err.code, "error.invalidPath");

        let traversal = update_open_file(&downloads, Some("../settings.json"), "de").unwrap_err();
        assert_eq!(traversal.code, "error.invalidPath");
        assert!(outside.exists(), "Guard löscht nichts");
    }

    /* ------------------------------ Aktiv-Guard ----------------------------- */

    #[tokio::test]
    async fn zweiter_download_wird_waehrend_des_laufenden_abgelehnt() {
        let dir = scratch("active");
        let downloads = downloads_dir(&dir);
        let mut state = UpdateState::new();
        state.active = Some(1_700_000_000_000.0);
        let request = DownloadRequest {
            url: "https://example.invalid/x.exe",
            name: Some("x.exe"),
        };
        let err = update_download(
            &mut state,
            "de",
            &downloads,
            &request,
            DownloadOptions::default(),
            2.0,
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "error.updateRunning");
        assert_eq!(
            state.active,
            Some(1_700_000_000_000.0),
            "Guard darf nicht zurückgesetzt werden"
        );
    }

    #[tokio::test]
    async fn fehlgeschlagener_download_gibt_den_guard_frei() {
        let dir = scratch("active-release");
        let downloads = downloads_dir(&dir);
        let mut state = UpdateState::new();
        let request = DownloadRequest {
            url: "https://example.invalid/x.exe",
            name: Some("x.exe"),
        };
        let err = update_download(
            &mut state,
            "de",
            &downloads,
            &request,
            DownloadOptions::default(),
            2.0,
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(!err.code.is_empty());
        assert_eq!(state.active, None, "finally-Reset wie im Original");
    }

    /* ------------------------------ JSON-Form ------------------------------ */

    #[test]
    fn check_ergebnis_hat_die_renderer_form() {
        let result = CheckResult {
            update_available: true,
            reason: "newer",
            latest: Some(Release {
                tag: "v9.9.9".into(),
                name: "ModelHarbor 9.9.9".into(),
                body: "notes".into(),
                published_at: Some("2026-01-01T00:00:00Z".into()),
                html_url: "https://example.invalid/r".into(),
                assets: vec![Asset {
                    name: "ModelHarbor-9.9.9.AppImage".into(),
                    url: "https://example.invalid/a".into(),
                    size: 42,
                    sha256: Some("abc".into()),
                }],
            }),
            asset: Some(Asset {
                name: "ModelHarbor-9.9.9.AppImage".into(),
                url: "https://example.invalid/a".into(),
                size: 42,
                sha256: Some("abc".into()),
            }),
        };
        let value = check_result_value(&result);
        assert_eq!(value["updateAvailable"], json!(true));
        assert_eq!(value["reason"], json!("newer"));
        assert_eq!(value["latest"]["tag"], json!("v9.9.9"));
        assert_eq!(
            value["latest"]["publishedAt"],
            json!("2026-01-01T00:00:00Z")
        );
        assert_eq!(
            value["latest"]["assets"][0]["name"],
            json!("ModelHarbor-9.9.9.AppImage")
        );
        assert_eq!(value["latest"]["assets"][0]["sha256"], json!("abc"));
        assert_eq!(value["asset"]["url"], json!("https://example.invalid/a"));

        let none = check_result_value(&CheckResult {
            update_available: false,
            reason: "no-release",
            latest: None,
            asset: None,
        });
        assert_eq!(none["latest"], Value::Null);
        assert_eq!(none["asset"], Value::Null);
    }

    #[test]
    fn fortschritt_wird_im_js_format_gemeldet() {
        let value = progress_value(Progress {
            phase: Phase::Download,
            percent: 12.5,
            done_bytes: 1024,
            total_bytes: 8192,
        });
        assert_eq!(value["phase"], json!("download"));
        assert_eq!(value["percent"], json!(12.5));
        assert_eq!(value["doneBytes"], json!(1024));
        assert_eq!(value["totalBytes"], json!(8192));
        assert_eq!(
            progress_value(Progress {
                phase: Phase::Done,
                percent: 100.0,
                done_bytes: 8192,
                total_bytes: 8192,
            })["phase"],
            json!("done")
        );
    }
}
