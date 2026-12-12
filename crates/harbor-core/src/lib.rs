//! harbor-core — ModelHarbor core domain logic.
//!
//! Phase 0 scaffold: the crate is intentionally empty.
//! Domain modules (settings, catalog, download, runtime, hardware, …)
//! land in Phase 1+ per `.hermes/plans/2026-12-10_rust-rebuild.md`.

/// Crate version, exposed for the scaffold binaries and later phases.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod archive;
pub mod attachments;
pub mod backend_install;
pub mod backends;
pub mod benchmarks;
pub mod catalog;
pub mod delete;
pub mod download;
pub mod gguf;
pub mod hardware;
pub mod hf;
pub mod i18n;
pub mod image_download;
pub mod image_engine;
pub mod image_logic;
pub mod image_service;
pub mod image_service_orchestration;
pub mod integrity;
pub mod ipc;
pub mod kv;
pub mod library;
pub mod logging;
pub mod model_backend;
pub mod model_download;
pub mod model_settings;
pub mod onnx_backend;
pub mod paths;
pub mod presets;
pub mod runtime;
pub mod server_config;
pub mod sse;
pub mod updater;
pub mod window_guard;

#[cfg(test)]
pub(crate) mod test_https;

#[cfg(test)]
mod no_panic;

#[cfg(test)]
mod tests {
    #[test]
    fn scaffold_compiles() {
        assert!(!super::VERSION.is_empty());
    }
}
