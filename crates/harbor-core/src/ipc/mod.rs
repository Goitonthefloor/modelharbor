//! IPC layer — one function per Electron channel, without Electron types.
//!
//! Phase 2 leaves `electron/main.js` untouched: its handlers stay the running
//! implementation. What lands here is the port that phase 5 (the Tauri shell)
//! calls as commands. Payload in, payload out, both [`serde_json::Value`] —
//! exactly the objects the renderer already sends over `ipcRenderer.invoke`
//! and expects back.
//!
//! Two rules hold for every module in here:
//!
//! * **State is a parameter.** No `static`s beyond the existing `OnceLock`
//!   catalogues (i18n, …); the caller owns the [`session::Session`] and hands
//!   it in, so tests and a future multi-window shell stay possible.
//! * **Errors are data, not strings.** A handler returns [`ErrorEnvelope`]:
//!   the i18n key as `code`, the translated text as `message`, the
//!   interpolation values as `params`. That is the split the renderer needs —
//!   `ipcMain.handle` loses the key the moment it throws a plain `Error`.
//!
//! Nothing in this module spawns a process, opens a socket or talks to
//! Electron. File IO is limited to the settings/override stores — the same
//! files the JS handlers read and write.

pub mod bench;
pub mod images;
pub mod models;
pub mod presets;
pub mod server;
pub mod session;
pub mod update;

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use session::{
    app_info, default_settings, hw_scan, load_settings, model_settings_get, model_settings_reset,
    model_settings_schema, model_settings_set, resolve_model_settings, resolved_value,
    save_model_settings, save_settings, server_defaults, settings_get, settings_set, AppMeta,
    Session, HW_CACHE_TTL,
};

/// What a failed IPC call returns to the renderer.
///
/// `code` is the stable identifier the UI branches on — in practice the i18n
/// key (`error.invalidPath`), or `"io"` for a filesystem error whose text is
/// the OS message (the Node original threw those verbatim, untranslated).
/// `params` carries the values `message` was interpolated with, so a
/// re-rendering in another language stays possible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorEnvelope {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Value>,
}

impl ErrorEnvelope {
    /// Error with an already formed message (I/O and other OS-level failures,
    /// which the JS original surfaced raw).
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            params: None,
        }
    }

    /// Error for an i18n key: `message` is translated in `lang`, `params`
    /// holds the interpolation values as a JSON object.
    #[must_use]
    pub fn i18n(lang: &str, key: &str, vars: &[(&str, &str)]) -> Self {
        let message = crate::i18n::t(lang, key, vars, None);
        let params = if vars.is_empty() {
            None
        } else {
            let mut map = Map::new();
            for (name, value) in vars {
                map.insert((*name).to_string(), Value::String((*value).to_string()));
            }
            Some(Value::Object(map))
        };
        Self {
            code: key.to_string(),
            message,
            params,
        }
    }

    /// Filesystem failure: `io` plus the OS message, as `fsp` errors reached
    /// the renderer unmodified before.
    #[must_use]
    pub fn io(source: &std::io::Error) -> Self {
        Self::new("io", source.to_string())
    }
}

impl fmt::Display for ErrorEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ErrorEnvelope {}
