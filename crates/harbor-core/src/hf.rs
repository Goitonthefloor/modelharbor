//! `hf` — die Netzwerkseite von `electron/models.js`.
//!
//! Nur Abruf und Aufbereitung: `getJson`, `modelFiles`, `onnxModelFiles` und
//! die beiden Suchen. Die reine Logik (Gruppierung, Fit, Tag-Filter) liegt in
//! [`crate::catalog`]; die Datei-Downloads in [`crate::download`].
//!
//! Vertrauensannahme wie im Original: alles, was hier ankommt, ist Fremddaten.
//! Repo-Pfade aus der API sind Download-Pfade, keine Dateisystempfade — wer
//! daraus Ziele baut, prüft weiterhin mit [`crate::paths`].
//!
//! Basis-URL ist Parameter, nicht Konstante: so laufen die Tests gegen einen
//! lokalen Server statt gegen HuggingFace.

use std::time::Duration;

use reqwest::Client;
use serde_json::Value;

use crate::catalog::{self, HfModelSummary, HfSibling, ModelFiles, OnnxFile, SearchHit};

/// Basis-URL der HuggingFace-API.
pub const HF_BASE: &str = catalog::HF;

/// Zeitlimit eines einzelnen API-Abrufs (JS: 20000 ms).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// User-Agent, den HF erwartet.
pub const USER_AGENT: &str = "ModelHarbor/1.0";

/// Fehler eines HF-Abrufs — als i18n-Schlüssel, nicht als Anzeigetext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HfError {
    /// Zeitlimit überschritten.
    Timeout,
    /// 401/403 — Repo gesperrt oder nicht öffentlich.
    Restricted,
    /// Anderer HTTP-Status als 200.
    Http(u16),
    /// Antwort war kein JSON.
    InvalidResponse,
    /// Transportfehler (DNS, TLS, Verbindung).
    Network(String),
}

impl HfError {
    /// i18n-Schlüssel der Meldung.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Timeout => "error.hfTimeout",
            Self::Restricted => "error.hfRestricted",
            Self::Http(_) => "error.hfHttp",
            Self::InvalidResponse => "error.hfInvalidResponse",
            Self::Network(_) => "error.hfNetwork",
        }
    }

    /// Platzhalter für den i18n-Text.
    #[must_use]
    pub fn params(&self) -> Option<Value> {
        match self {
            Self::Http(status) => Some(serde_json::json!({ "status": status })),
            Self::Network(detail) => Some(serde_json::json!({ "detail": detail })),
            _ => None,
        }
    }
}

/// `encodeURIComponent` — Leerzeichen wird `%20`, nicht `+`.
#[must_use]
pub fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// `{base}/api/models?search=…&filter=…&sort=downloads&direction=-1&limit=…`.
#[must_use]
pub fn models_url(base: &str, query: &str, filter: &str, limit: u64) -> String {
    format!(
        "{}/api/models?search={}&filter={}&sort=downloads&direction=-1&limit={}",
        base.trim_end_matches('/'),
        encode_component(query),
        filter,
        limit
    )
}

/// `{base}/api/models/{repo}?blobs=true` — Dateiliste inkl. Hashes.
#[must_use]
pub fn repo_url(base: &str, repo: &str) -> String {
    format!(
        "{}/api/models/{}?blobs=true",
        base.trim_end_matches('/'),
        repo
    )
}

/// Ein JSON-Abruf mit 20-s-Limit.
///
/// Weiterleitungen folgen dem Client (auch relative, wie HF sie bei
/// umbenannten Repos schickt).
pub async fn get_json(client: &Client, url: &str) -> Result<Value, HfError> {
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                HfError::Timeout
            } else {
                HfError::Network(error.to_string())
            }
        })?;
    let status = response.status().as_u16();
    if status == 401 || status == 403 {
        return Err(HfError::Restricted);
    }
    if status != 200 {
        return Err(HfError::Http(status));
    }
    let text = response.text().await.map_err(|error| {
        if error.is_timeout() {
            HfError::Timeout
        } else {
            HfError::Network(error.to_string())
        }
    })?;
    serde_json::from_str(&text).map_err(|_| HfError::InvalidResponse)
}

/// `siblings` einer Repo-Antwort; alles andere ergibt eine leere Liste.
#[must_use]
pub fn siblings_of(value: &Value) -> Vec<HfSibling> {
    value
        .get("siblings")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| serde_json::from_value(item.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Dateiliste eines GGUF-Repos (`modelFiles`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RepoFiles {
    pub repo: String,
    pub files: ModelFiles,
    pub downloads: Option<i64>,
    pub likes: Option<i64>,
    pub tags: Vec<String>,
}

/// GGUF-Dateien eines Repos samt Metadaten (ein API-Abruf).
pub async fn repo_files(client: &Client, base: &str, repo: &str) -> Result<RepoFiles, HfError> {
    let data = get_json(client, &repo_url(base, repo)).await?;
    Ok(RepoFiles {
        repo: repo.to_string(),
        files: catalog::model_files(&siblings_of(&data)),
        downloads: data.get("downloads").and_then(Value::as_i64),
        likes: data.get("likes").and_then(Value::as_i64),
        tags: data
            .get("tags")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// Dateiliste eines ONNX-Katalog-Eintrags (`onnxModelFiles`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OnnxRepoFiles {
    pub repo: String,
    /// `None` = der komplette Repo-Root wurde geladen.
    pub onnx_sub: Option<String>,
    pub files: Vec<OnnxFile>,
    pub size: u64,
    pub downloads: i64,
    pub likes: i64,
}

/// ONNX-Dateien eines Repos samt Gesamtgröße (ein API-Abruf).
pub async fn onnx_repo_files(
    client: &Client,
    base: &str,
    repo: &str,
    onnx_sub: Option<&str>,
) -> Result<OnnxRepoFiles, HfError> {
    let data = get_json(client, &repo_url(base, repo)).await?;
    let siblings = siblings_of(&data);
    let flat = onnx_sub.map(|sub| sub.trim().is_empty()).unwrap_or(true);
    let files = if flat {
        catalog::parse_onnx_folder_files(&siblings)
    } else {
        catalog::parse_onnx_files(&siblings, onnx_sub)
    };
    let size = files.iter().map(|file| file.size).sum();
    Ok(OnnxRepoFiles {
        repo: repo.to_string(),
        onnx_sub: if flat {
            None
        } else {
            onnx_sub.map(str::to_string)
        },
        files,
        size,
        downloads: data.get("downloads").and_then(Value::as_i64).unwrap_or(0),
        likes: data.get("likes").and_then(Value::as_i64).unwrap_or(0),
    })
}

/// Rohliste einer Suche; ein Nicht-Array ergibt eine leere Liste.
fn summaries_of(value: &Value) -> Vec<HfModelSummary> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| serde_json::from_value(item.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Zweite, verzeihliche Suche: ONNX-/NPU-Modelle (Ordner-Download).
///
/// `limit` ist die Zahl der Treffer; die API wird mit dem Dreifachen befragt,
/// weil der Namensfilter danach noch aussiebt.
pub async fn search_onnx_models(
    client: &Client,
    base: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<SearchHit>, HfError> {
    let url = models_url(base, query, "onnx", (limit as u64) * 3);
    let value = get_json(client, &url).await?;
    Ok(catalog::onnx_hits(&summaries_of(&value), limit))
}

/// Suche in zwei Gruppen: erst GGUF-Treffer, darunter ONNX-/NPU-Treffer.
///
/// Fällt die ONNX-Suche aus (Netz, Rate-Limit), bleiben die GGUF-Treffer
/// nutzbar — die GGUF-Suche selbst meldet ihre Fehler.
pub async fn search_models(
    client: &Client,
    base: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<SearchHit>, HfError> {
    let url = models_url(base, query, "gguf", limit as u64);
    let onnx = search_onnx_models(client, base, query, 10);
    let gguf = async {
        let value = get_json(client, &url).await?;
        Ok::<Vec<SearchHit>, HfError>(catalog::gguf_hits(&summaries_of(&value)))
    };
    let (gguf, onnx) = tokio::join!(gguf, onnx);
    Ok(catalog::merge_hits(gguf?, onnx.unwrap_or_default()))
}

/* -------------------------------- Tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Startet einen Server, der `requests` Anfragen beantwortet; `handler`
    /// bekommt die Request-Zeile (Pfad inkl. Query) und liefert `(status, body)`.
    async fn serve<F>(requests: usize, handler: F) -> String
    where
        F: Fn(&str) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            for _ in 0..requests {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut buffer = [0u8; 8192];
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                let target = request
                    .lines()
                    .next()
                    .and_then(|line| line.split(' ').nth(1))
                    .unwrap_or("/")
                    .to_string();
                let (status, body) = handler(&target);
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        format!("http://{addr}")
    }

    fn client() -> Client {
        crate::download::client()
    }

    #[tokio::test]
    async fn get_json_returns_the_parsed_body() {
        let base = serve(1, |_| (200, r#"{"ok":true,"siblings":[]}"#.to_string())).await;
        let value = get_json(&client(), &repo_url(&base, "org/model"))
            .await
            .expect("json");
        assert_eq!(value["ok"], true);
    }

    #[tokio::test]
    async fn restricted_repos_are_reported_as_such() {
        let base = serve(1, |_| (403, "{}".to_string())).await;
        let error = get_json(&client(), &repo_url(&base, "org/private"))
            .await
            .expect_err("403");
        assert_eq!(error, HfError::Restricted);
        assert_eq!(error.code(), "error.hfRestricted");
        assert_eq!(error.params(), None);
    }

    #[tokio::test]
    async fn other_statuses_carry_their_code() {
        let base = serve(1, |_| (503, "{}".to_string())).await;
        let error = get_json(&client(), &repo_url(&base, "org/model"))
            .await
            .expect_err("503");
        assert_eq!(error, HfError::Http(503));
        assert_eq!(error.code(), "error.hfHttp");
        assert_eq!(error.params().expect("params")["status"], 503);
    }

    #[tokio::test]
    async fn a_non_json_body_is_invalid() {
        let base = serve(1, |_| (200, "<html>nope</html>".to_string())).await;
        let error = get_json(&client(), &repo_url(&base, "org/model"))
            .await
            .expect_err("html");
        assert_eq!(error, HfError::InvalidResponse);
        assert_eq!(error.code(), "error.hfInvalidResponse");
    }

    #[test]
    fn urls_encode_the_query_like_encode_uri_component() {
        assert_eq!(
            models_url("https://huggingface.co/", "gemma 3/it", "gguf", 25),
            "https://huggingface.co/api/models?search=gemma%203%2Fit&filter=gguf&sort=downloads&direction=-1&limit=25"
        );
        assert_eq!(
            repo_url("https://huggingface.co", "org/model-GGUF"),
            "https://huggingface.co/api/models/org/model-GGUF?blobs=true"
        );
        assert_eq!(encode_component("a-b_c.d!~*'()"), "a-b_c.d!~*'()");
    }

    #[tokio::test]
    async fn repo_files_groups_splits_and_keeps_metadata() {
        let body = r#"{"siblings":[
            {"rfilename":"big-00001-of-00002.gguf","size":10,"lfs":{"sha256":"aa"}},
            {"rfilename":"big-00002-of-00002.gguf","size":20,"lfs":{"sha256":"bb"}},
            {"rfilename":"small-q4_k_m.gguf","size":5,"blobId":"cc"},
            {"rfilename":"mmproj-x.gguf","size":1},
            {"rfilename":"README.md","size":2}
        ],"downloads":99,"likes":7,"tags":["gguf","text-generation"]}"#;
        let base = serve(1, move |_| (200, body.to_string())).await;
        let files = repo_files(&client(), &base, "org/big")
            .await
            .expect("files");
        assert_eq!(files.repo, "org/big");
        assert_eq!(files.downloads, Some(99));
        assert_eq!(files.likes, Some(7));
        assert_eq!(files.tags, vec!["gguf", "text-generation"]);
        assert_eq!(files.files.files.len(), 2, "Split-Gruppe plus Einzeldatei");
        assert_eq!(files.files.files[0].size, 30, "größter Quant zuerst");
        assert_eq!(files.files.files[0].parts.len(), 2);
        assert_eq!(files.files.all_files.len(), 4, "nur GGUFs");
    }

    #[tokio::test]
    async fn onnx_repo_files_sum_the_whole_folder() {
        let body = r#"{"siblings":[
            {"rfilename":"genai_config.json","size":5},
            {"rfilename":"model.onnx","size":100},
            {"rfilename":"cache/blob","size":999},
            {"rfilename":"README.md","size":3}
        ],"downloads":4,"likes":2}"#;
        let base = serve(1, move |_| (200, body.to_string())).await;
        let files = onnx_repo_files(&client(), &base, "amd/model", None)
            .await
            .expect("onnx");
        assert_eq!(files.onnx_sub, None);
        assert_eq!(files.size, 105);
        assert_eq!(files.files.len(), 2);
        assert_eq!(files.downloads, 4);
        assert_eq!(files.likes, 2);
    }

    #[tokio::test]
    async fn search_merges_gguf_and_onnx_hits() {
        let base = serve(2, |target| {
            if target.contains("filter=gguf") {
                (
                    200,
                    r#"[{"id":"org/a-GGUF","downloads":50,"likes":1,"lastModified":"2026-12-01T00:00:00.000Z","tags":["gguf","q4_k_m"]},
                        {"id":"org/shared","downloads":10}]"#
                        .to_string(),
                )
            } else {
                (
                    200,
                    r#"[{"id":"org/shared","downloads":10},{"id":"amd/x-onnx-hybrid","downloads":3,"tags":["onnx","npu"]}]"#
                        .to_string(),
                )
            }
        })
        .await;
        let hits = search_models(&client(), &base, "qwen", 25)
            .await
            .expect("search");
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].repo, "org/a-GGUF");
        assert_eq!(
            hits[0].last_modified.as_deref(),
            Some("2026-12-01T00:00:00.000Z")
        );
        assert!(!hits[0].onnx);
        assert_eq!(hits[1].repo, "org/shared");
        assert_eq!(hits[2].repo, "amd/x-onnx-hybrid", "ONNX-Treffer zuletzt");
        assert!(hits[2].onnx);
        assert_eq!(hits[2].tags, vec!["onnx", "npu"]);
    }

    #[tokio::test]
    async fn a_failing_onnx_search_keeps_the_gguf_hits() {
        let base = serve(2, |target| {
            if target.contains("filter=gguf") {
                (200, r#"[{"id":"org/a-GGUF","downloads":1}]"#.to_string())
            } else {
                (500, "{}".to_string())
            }
        })
        .await;
        let hits = search_models(&client(), &base, "x", 5).await.expect("gguf");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].repo, "org/a-GGUF");
    }
}
