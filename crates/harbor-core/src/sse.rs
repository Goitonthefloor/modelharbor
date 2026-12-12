//! Parser for SSE chunks of the chat stream.
//!
//! Ported 1:1 from `ui/sse.js` (`parseSseChunk`): pure function, no UI
//! dependency, so the renderer, the IPC layer and the tests share one
//! implementation.
//!
//! A network chunk can end in the middle of a line: the incomplete tail is
//! returned as [`SseChunk::rest`] and must be prepended to the next chunk.
//! With `final_chunk = true` the last line (no trailing newline) is evaluated
//! as well — otherwise the final delta (usually the usage block) is lost.

/// Parsed payloads of one chunk plus the incomplete trailing line.
#[derive(Debug, Default, PartialEq)]
pub struct SseChunk {
    /// Successfully parsed JSON payloads, in stream order.
    pub payloads: Vec<serde_json::Value>,
    /// Incomplete trailing line to prepend to the next chunk (`""` when final).
    pub rest: String,
}

/// Splits an SSE buffer into JSON payloads.
///
/// `None` is treated like an empty buffer (JS `String(buf == null ? '' : buf)`).
/// Lines are trimmed; only lines prefixed with `data:` count. The payload is
/// everything after the prefix, trimmed. Empty payloads and `[DONE]` markers
/// are skipped, malformed JSON is dropped silently.
pub fn parse_sse_chunk(buf: Option<&str>, final_chunk: bool) -> SseChunk {
    let text = buf.unwrap_or("");
    // `str::split` always yields at least one item, like JS `String.split`.
    let mut parts: Vec<&str> = text.split('\n').collect();
    let rest = if final_chunk {
        String::new()
    } else {
        parts.pop().unwrap_or("").to_string()
    };

    let mut payloads = Vec::new();
    for raw in parts {
        let Some(data) = raw.trim().strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(data) {
            payloads.push(value);
        }
    }

    SseChunk { payloads, rest }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn liefert_payloads_und_behaelt_unvollstaendige_restzeile() {
        let first = parse_sse_chunk(Some("data: {\"a\":1}\ndata: {\"b\":"), false);
        assert_eq!(first.payloads, vec![json!({ "a": 1 })]);
        assert_eq!(first.rest, "data: {\"b\":");

        // The rest is completed by the next chunk.
        let buf = format!("{}2}}\n", first.rest);
        let second = parse_sse_chunk(Some(&buf), false);
        assert_eq!(second.payloads, vec![json!({ "b": 2 })]);
        assert_eq!(second.rest, "");
    }

    #[test]
    fn letzte_zeile_ohne_newline_geht_ohne_final_verloren() {
        let stream_end = "data: {\"usage\":{\"completion_tokens\":7}}";
        let unfinal = parse_sse_chunk(Some(stream_end), false);
        assert_eq!(unfinal.payloads, Vec::<Value>::new());
        assert_eq!(unfinal.rest, stream_end);
        let fin = parse_sse_chunk(Some(stream_end), true);
        assert_eq!(fin.payloads, vec![json!({ "usage": { "completion_tokens": 7 } })]);
        assert_eq!(fin.rest, "");
    }

    #[test]
    fn done_leerzeilen_kommentare_und_kaputtes_json_werden_uebersprungen() {
        let buf = ": keep-alive\n\ndata: [DONE]\ndata: {kaputt\ndata: {\"ok\":true}\n";
        let chunk = parse_sse_chunk(Some(buf), false);
        assert_eq!(chunk.payloads, vec![json!({ "ok": true })]);
        assert_eq!(chunk.rest, "");
    }

    #[test]
    fn crlf_und_mehrere_deltas_in_einem_chunk() {
        let buf = "data: {\"i\":1}\r\ndata: {\"i\":2}\r\n\r\n";
        let chunk = parse_sse_chunk(Some(buf), false);
        assert_eq!(chunk.payloads, vec![json!({ "i": 1 }), json!({ "i": 2 })]);
        assert_eq!(chunk.rest, "");
    }

    #[test]
    fn leerer_und_none_puffer_crasht_nicht() {
        let empty = parse_sse_chunk(Some(""), false);
        assert_eq!(empty.payloads, Vec::<Value>::new());
        assert_eq!(empty.rest, "");
        let none = parse_sse_chunk(None, true);
        assert_eq!(none.payloads, Vec::<Value>::new());
        assert_eq!(none.rest, "");
    }
}
