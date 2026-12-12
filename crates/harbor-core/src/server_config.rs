//! Server access settings for the local API server (LM-Studio style).
//!
//! One server, two users: the in-app chat and agents on the network. That is
//! why there is exactly one llama-server process; these settings decide port,
//! binding (local only vs. LAN), API key, CORS and parallel slots.
//!
//! Pure logic, no Electron — directly testable. The flags are verified against
//! llama-server b12527/b12373: `--host`, `--port`, `--cors-origins`,
//! `--parallel`, `--alias`. A plain `--cors` does NOT exist there.
//!
//! The API key never goes on the command line: `/proc/<pid>/cmdline` is readable
//! by every local user. llama-server reads it from `LLAMA_API_KEY`, the app's own
//! ONNX server from `MH_ONNX_API_KEY` (child env only).

use std::net::IpAddr;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::hardware::{CommandRunner, SystemCommandRunner};

/// Stable model name for agents — stays the same when the model changes.
pub const MODEL_ALIAS: &str = "ModelHarbor";

/// Upper bound for the whole comma-separated CORS origin list.
pub const CORS_ORIGINS_MAX: usize = 512;

/// Longest accepted API key; longer input is truncated, never rejected.
pub const API_KEY_MAX: usize = 256;

/// Endpoints an agent can talk to.
pub const ENDPOINTS: [(&str, &str, &str); 4] = [
    ("/v1/chat/completions", "POST", "chat"),
    ("/v1/completions", "POST", "text"),
    ("/v1/models", "GET", "models"),
    ("/health", "GET", "health"),
];

const PORT_RANGE: (f64, f64) = (1024.0, 65535.0);
const PARALLEL_RANGE: (f64, f64) = (1.0, 64.0);

/// Access settings of the local API server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfig {
    pub port: i64,
    pub lan: bool,
    pub api_key: String,
    pub cors: bool,
    pub parallel: i64,
    pub cors_origins: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            port: 1234,
            lan: false,
            api_key: String::new(),
            cors: true,
            parallel: 4,
            cors_origins: String::new(),
        }
    }
}

/// `Math.round` semantics (half up, i.e. `floor(x + 0.5)`), not Rust's
/// round-half-away-from-zero — keeps the clamp identical to the JS original.
fn js_round(value: f64) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    Some((value + 0.5).floor())
}

/// Numeric view of a JSON value the way `Number(value)` sees it. `NaN` from
/// unparsable strings becomes `None`, matching `!Number.isFinite(n)`.
fn as_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Some(0.0);
            }
            trimmed.parse::<f64>().ok()
        }
        Value::Null => Some(0.0),
        _ => None,
    }
}

/// Clamps a number into `[min, max]`. `None` for non-finite input.
fn clamp_int(value: &Value, (min, max): (f64, f64)) -> Option<i64> {
    let rounded = js_round(as_number(value)?)?;
    Some(rounded.clamp(min, max) as i64)
}

/// Characters that may appear in an origin: scheme, host, port, wildcard.
/// Anything else (spaces, quotes, semicolons, umlauts) would break the
/// command line apart or create unintended flags.
fn is_origin_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '_' | '*' | '-')
}

/// Brings a CORS origin list into the shape that works as a flag: comma
/// separated, no spaces, no empty entries, no entries with invalid characters.
/// An empty string means "no own list".
pub fn normalize_cors_origins(value: &str) -> String {
    let mut list: Vec<&str> = Vec::new();
    let mut len = 0usize;
    for part in value.split(',') {
        let entry = part.trim();
        if entry.is_empty() {
            continue; // drop empty entries
        }
        if !entry.chars().all(is_origin_char) {
            continue; // invalid characters: drop the entry, not the list
        }
        let add = if list.is_empty() {
            entry.len()
        } else {
            entry.len() + 1
        };
        if len + add > CORS_ORIGINS_MAX {
            break; // never cut inside an origin
        }
        list.push(entry);
        len += add;
    }
    list.join(",")
}

/// The value that actually becomes `--cors-origins` ("" = no flag).
/// Precedence: own list > cors switch (false = localhost only) > no flag.
/// llama.cpp's default without the flag is `*` and reflects every origin, which
/// is why an explicit list always beats none.
pub fn effective_cors_origins(cfg: &ServerConfig) -> String {
    let own = normalize_cors_origins(&cfg.cors_origins);
    if !own.is_empty() {
        return own;
    }
    if !cfg.cors {
        return "localhost".to_string();
    }
    String::new()
}

/// Validates a config patch; unknown and empty values are dropped.
pub fn normalize(patch: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    let Value::Object(patch) = patch else {
        return out;
    };
    for (key, range) in [("port", PORT_RANGE), ("parallel", PARALLEL_RANGE)] {
        match patch.get(key) {
            None | Some(Value::Null) => continue,
            Some(Value::String(s)) if s.is_empty() => continue,
            Some(value) => {
                if let Some(v) = clamp_int(value, range) {
                    out.insert(key.to_string(), Value::from(v));
                }
            }
        }
    }
    for key in ["lan", "cors"] {
        if let Some(value) = patch.get(key) {
            if !value.is_null() {
                out.insert(key.to_string(), Value::Bool(is_truthy(value)));
            }
        }
    }
    if let Some(value) = patch.get("corsOrigins") {
        if !value.is_null() {
            let normalized = normalize_cors_origins(&as_js_string(value));
            out.insert("corsOrigins".to_string(), Value::String(normalized));
        }
    }
    if let Some(value) = patch.get("apiKey") {
        if !value.is_null() {
            // No spaces or line breaks in the key — the command line would split on them.
            let key: String = as_js_string(value)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let key: String = key.chars().take(API_KEY_MAX).collect();
            out.insert("apiKey".to_string(), Value::String(key));
        }
    }
    out
}

/// JavaScript truthiness of a JSON value.
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `String(value)` for the scalar types a config patch can carry.
fn as_js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Defaults overlaid with whatever the stored config holds.
pub fn resolve(stored: &Value) -> ServerConfig {
    let mut cfg = ServerConfig::default();
    let patch = normalize(stored);
    if let Some(v) = patch.get("port").and_then(Value::as_i64) {
        cfg.port = v;
    }
    if let Some(v) = patch.get("parallel").and_then(Value::as_i64) {
        cfg.parallel = v;
    }
    if let Some(v) = patch.get("lan").and_then(Value::as_bool) {
        cfg.lan = v;
    }
    if let Some(v) = patch.get("cors").and_then(Value::as_bool) {
        cfg.cors = v;
    }
    if let Some(v) = patch.get("corsOrigins").and_then(Value::as_str) {
        cfg.cors_origins = v.to_string();
    }
    if let Some(v) = patch.get("apiKey").and_then(Value::as_str) {
        cfg.api_key = v.to_string();
    }
    cfg
}

/// Makes sure an API key exists. Without one the local server is open to every
/// process on the machine and every web page that sends a request to
/// 127.0.0.1 — so one is generated when none is stored. The caller persists the
/// result to keep agent configurations stable. An existing key is NEVER replaced.
pub fn ensure_key(stored: &Value) -> ServerConfig {
    let mut cfg = resolve(stored);
    if cfg.api_key.is_empty() {
        cfg.api_key = generate_key();
    }
    cfg
}

/// Bind address: LAN = every interface, otherwise loopback only.
pub fn bind_host(cfg: &ServerConfig) -> &'static str {
    if cfg.lan {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    }
}

/// Base URL an agent connects to.
pub fn base_url(ip: &str, port: i64) -> String {
    format!("http://{ip}:{port}/v1")
}

/// `Authorization` header value for the given config ("" without a key).
pub fn auth_header_value(cfg: &ServerConfig) -> String {
    if cfg.api_key.is_empty() {
        String::new()
    } else {
        format!("Bearer {}", cfg.api_key)
    }
}

/// New API key: random, URL safe, with a recognizable prefix.
pub fn generate_key() -> String {
    let mut bytes = [0u8; 24];
    // OS entropy; cannot fail on the platforms we ship, but never panic in a
    // getter that the UI calls on demand.
    if getrandom::getrandom(&mut bytes).is_err() {
        return String::new();
    }
    format!("mh-{}", base64url(&bytes))
}

/// Unpadded base64url — the alphabet the JS original gets from
/// `Buffer.toString('base64url')`.
fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(triple >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[triple as usize & 63] as char);
        }
    }
    out
}

/* ------------------------------------------------------------------ */
/* LAN-Adressen: welche IPv4-Adressen kann ein Agent im Netz ansprechen? */
/* ------------------------------------------------------------------ */

/// Eine Interface-Adresse wie ein Eintrag aus `os.networkInterfaces()`:
/// Adresse, Familie (`"IPv4"`/`"IPv6"`) und das Loopback-Merkmal.
///
/// Das Original bekommt diese Liste fertig von Node. Hier füllt sie
/// [`interface_addresses`] aus der Ausgabe des jeweiligen Systemkommandos —
/// die Struktur bleibt, damit `lan_addresses` gegen eine vorgegebene Liste
/// testbar ist (kein Netzwerk, kein Prozess im Test).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceAddress {
    pub address: String,
    pub family: String,
    pub internal: bool,
}

impl InterfaceAddress {
    /// Externe IPv4-Adresse (der Regelfall in `ip`/`ifconfig`-Ausgaben).
    pub fn ipv4(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            family: "IPv4".to_string(),
            internal: false,
        }
    }

    /// Loopback-Adresse, wie Node sie als `internal: true` meldet.
    pub fn loopback(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            family: "IPv4".to_string(),
            internal: true,
        }
    }

    /// IPv6-Adresse (wird von `lan_addresses` verworfen, aber `os.networkInterfaces`
    /// liefert sie mit — der Filter muss sie also sehen).
    pub fn ipv6(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            internal: false,
            family: "IPv6".to_string(),
        }
    }
}

/// Alle LAN-fähigen IPv4-Adressen dieses Rechners.
///
/// Entspricht `lanAddresses()` aus `electron/server-config.js`:
/// nur `family === 'IPv4'`, nur nicht-interne Interfaces.
pub fn lan_addresses() -> Vec<String> {
    lan_addresses_with(&SystemCommandRunner::default(), current_platform())
}

/// Wie [`lan_addresses`], aber mit injiziertem Kommando-Runner und
/// Plattformname (`process.platform`: `linux`, `win32`, `darwin`).
///
/// Derselbe `CommandRunner` wie in [`crate::hardware`] — kein zweiter Runner,
/// damit Test-Doubles und Zeitlimits identisch bleiben.
pub fn lan_addresses_with(cmd: &dyn CommandRunner, platform: &str) -> Vec<String> {
    lan_addresses_from(&interface_addresses(cmd, platform))
}

/// Filtert und sortiert eine vorgegebene Interface-Liste.
///
/// Wie im Original: nur IPv4, `internal` fliegt raus. Zusätzlich fliegen
/// Loopback-Adressen auch dann raus, wenn das Flag fehlt — die
/// Kommando-Ausgaben kennen kein `internal`, und `127.0.0.1` als „LAN-Adresse“
/// wäre für einen Agenten wertlos. Doppelte Adressen (mehrere Interfaces)
/// bleiben einmalig. Abweichung mit Absicht: sortiert statt
/// Interface-Reihenfolge, damit Tests und Anzeige stabil sind.
pub fn lan_addresses_from(addrs: &[InterfaceAddress]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in addrs {
        if entry.family != "IPv4" || entry.internal {
            continue;
        }
        let trimmed = entry.address.trim().to_string();
        if trimmed.is_empty() || is_loopback(&trimmed) || out.contains(&trimmed) {
            continue;
        }
        out.push(trimmed);
    }
    out.sort();
    out
}

/// `process.platform` des laufenden Systems (nur die drei Zweige, die
/// [`interface_addresses`] kennt).
fn current_platform() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

fn is_loopback(address: &str) -> bool {
    IpAddr::from_str(address).is_ok_and(|ip| ip.is_loopback())
}

/// Adressen aus dem System abfragen. Linux kennt `ip -4 -o addr show`
/// (iproute2), macOS `ifconfig`, Windows `Get-NetIPAddress` mit `ipconfig`
/// als Rückfall. Kein Eintrag dort ist ein normaler Zustand (Rechner ohne
/// Netz) — dann bleibt die Liste leer, Fehler werden nicht geworfen.
fn interface_addresses(cmd: &dyn CommandRunner, platform: &str) -> Vec<InterfaceAddress> {
    match platform {
        "win32" => windows_addresses(cmd),
        "darwin" => macos_addresses(cmd),
        _ => linux_addresses(cmd),
    }
}

fn linux_addresses(cmd: &dyn CommandRunner) -> Vec<InterfaceAddress> {
    if let Some(out) = cmd.run("ip", &["-4", "-o", "addr", "show"]) {
        let entries = parse_ip_addr(&out);
        if !entries.is_empty() {
            // Node/libuv nimmt nur Interfaces mit IFF_UP+IFF_RUNNING
            // (`uv__ifaddr_exclude`). Ohne diesen Filter erscheint eine Brücke
            // ohne Carrier (docker0, `state DOWN`) als LAN-Adresse, die kein
            // Agent erreichen kann — Node listet sie genauso wenig.
            let aktiv = cmd
                .run("ip", &["-o", "link", "show"])
                .map(|links| parse_link_flags(&links));
            return entries
                .into_iter()
                .filter(|(name, address)| {
                    address.internal
                        || aktiv
                            .as_ref()
                            .is_none_or(|aktiv| aktiv.iter().any(|a| a == name))
                })
                .map(|(_, address)| address)
                .collect();
        }
    }
    // Ohne iproute2: `hostname -I` listet alle Adressen ohne Interface-Namen.
    cmd.run("hostname", &["-I"])
        .map(|out| parse_address_list(&out))
        .unwrap_or_default()
}

fn macos_addresses(cmd: &dyn CommandRunner) -> Vec<InterfaceAddress> {
    cmd.run("ifconfig", &[])
        .map(|out| parse_ifconfig(&out))
        .unwrap_or_default()
}

fn windows_addresses(cmd: &dyn CommandRunner) -> Vec<InterfaceAddress> {
    // Objektmodell statt Textausgabe: `Get-NetIPAddress` ist unabhängig von der
    // Systemsprache, `ipconfig` ist es nicht.
    const SCRIPT: &str = "Get-NetIPAddress -AddressFamily IPv4 | ForEach-Object { $_.IPAddress }";
    if let Some(out) = cmd.run(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", SCRIPT],
    ) {
        let parsed = parse_address_list(&out);
        if !parsed.is_empty() {
            return parsed;
        }
    }
    // Rückfall für Systeme ohne das NetTCPIP-Modul. „IPv4“ steckt auch in der
    // lokalisierten Ausgabe (z. B. „IPv4-Adresse“), nur das Layout wechselt.
    cmd.run("ipconfig", &[])
        .map(|out| parse_ipconfig(&out))
        .unwrap_or_default()
}

/// `ip -4 -o addr show` zeilenweise: `<nr>: <iface> inet <addr>/<len> …`.
/// Gibt Interface-Namen und Adresse zurück — der Name entscheidet später über
/// `IFF_RUNNING` (siehe [`parse_link_flags`]).
fn parse_ip_addr(output: &str) -> Vec<(String, InterfaceAddress)> {
    let mut out = Vec::new();
    for line in output.lines() {
        let mut tokens = line.split_whitespace();
        // Erster Token ist der Interface-INDEX mit Doppelpunkt (`2:`), erst der
        // zweite der Name.
        let Some(index) = tokens.next() else { continue };
        if !index.ends_with(':') {
            continue;
        }
        let Some(name) = tokens.next() else { continue };
        let name = name.to_string();
        let rest: Vec<&str> = tokens.collect();
        let Some(pos) = rest.iter().position(|token| *token == "inet") else {
            continue;
        };
        let Some(value) = rest.get(pos + 1) else {
            continue;
        };
        let address = value.split('/').next().unwrap_or_default();
        if address.is_empty() {
            continue;
        }
        // `scope host` ist Loopback; `lo` heißt auf jedem Linux so.
        let host_scope = rest.contains(&"scope") && rest.contains(&"host");
        let entry = if name == "lo" || host_scope || is_loopback(address) {
            InterfaceAddress::loopback(address)
        } else {
            InterfaceAddress::ipv4(address)
        };
        out.push((name, entry));
    }
    out
}

/// `ip -o link show` zeilenweise: `<nr>: <iface>: <FLAGS> mtu …`.
/// Liefert die Namen der Interfaces mit `IFF_UP` UND `IFF_RUNNING` —
/// iproute2 zeigt `IFF_RUNNING` als `LOWER_UP` an.
fn parse_link_flags(output: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in output.lines() {
        let Some((_, rest)) = line.split_once(": ") else {
            continue;
        };
        let Some((name, after)) = rest.split_once(':') else {
            continue;
        };
        let Some(start) = after.find('<') else {
            continue;
        };
        let Some(end) = after.find('>') else { continue };
        let flags: Vec<&str> = after[start + 1..end].split(',').collect();
        if flags.contains(&"UP") && flags.contains(&"LOWER_UP") {
            out.push(name.trim().to_string());
        }
    }
    out
}

/// `ifconfig` auf macOS: Interface-Kopfzeilen ohne Einrückung, darunter
/// eingerückte `inet <addr> netmask …`-Zeilen. `lo0` ist Loopback.
fn parse_ifconfig(output: &str) -> Vec<InterfaceAddress> {
    let mut out = Vec::new();
    let mut current = String::new();
    for line in output.lines() {
        if !line.starts_with(char::is_whitespace) {
            current = line
                .split(':')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.first() != Some(&"inet") {
            continue;
        }
        let Some(address) = tokens.get(1) else {
            continue;
        };
        let address = *address;
        // IPv6-Zeilen heißen `inet6`, fallen oben schon raus; ein `%scope`
        // hängt nur an IPv6-Adressen.
        if address.contains(':') || address.is_empty() {
            continue;
        }
        out.push(if current == "lo0" || is_loopback(address) {
            InterfaceAddress::loopback(address)
        } else {
            InterfaceAddress::ipv4(address)
        });
    }
    out
}

/// Adressen als Whitespace-getrennte Liste: `Get-NetIPAddress` liefert eine
/// pro Zeile, `hostname -I` alle in einer Zeile — für beide reicht derselbe
/// Blick auf die Tokens.
fn parse_address_list(output: &str) -> Vec<InterfaceAddress> {
    let mut out = Vec::new();
    for token in output.split_whitespace() {
        match IpAddr::from_str(token) {
            Ok(ip) if ip.is_ipv4() => {
                if ip.is_loopback() {
                    out.push(InterfaceAddress::loopback(token));
                } else {
                    out.push(InterfaceAddress::ipv4(token));
                }
            }
            _ => {}
        }
    }
    out
}

/// `ipconfig` (Fallback): nur Zeilen mit „IPv4“, Adresse steht hinter dem `:`.
/// Subnetzmasken und Gateways fallen damit raus, ohne dass ihre Beschriftung
/// übersetzt werden müsste.
fn parse_ipconfig(output: &str) -> Vec<InterfaceAddress> {
    let mut out = Vec::new();
    for line in output.lines() {
        if !line.contains("IPv4") {
            continue;
        }
        let Some((_, value)) = line.rsplit_once(':') else {
            continue;
        };
        let address = value.trim();
        match IpAddr::from_str(address) {
            Ok(ip) if ip.is_ipv4() => {
                if ip.is_loopback() {
                    out.push(InterfaceAddress::loopback(address));
                } else {
                    out.push(InterfaceAddress::ipv4(address));
                }
            }
            _ => {}
        }
    }
    out
}

/// Everything an agent needs to connect: addresses, model name, key, endpoints
/// and ready-made examples. `ips` is injected (testable).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInfo {
    pub local_url: String,
    pub lan_urls: Vec<String>,
    pub ips: Vec<String>,
    pub lan: bool,
    pub port: i64,
    pub host: String,
    pub model: String,
    pub api_key: String,
    pub cors: bool,
    pub parallel: i64,
    pub endpoints: Vec<Endpoint>,
}

/// One endpoint row in the connection info.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Endpoint {
    pub path: String,
    pub method: String,
    pub note: String,
}

impl Endpoint {
    fn all() -> Vec<Self> {
        ENDPOINTS
            .iter()
            .map(|(path, method, note)| Self {
                path: path.to_string(),
                method: method.to_string(),
                note: note.to_string(),
            })
            .collect()
    }
}

pub fn connection_info(cfg: &ServerConfig, ips: &[String]) -> ConnectionInfo {
    let lan_urls = if cfg.lan {
        ips.iter().map(|ip| base_url(ip, cfg.port)).collect()
    } else {
        Vec::new()
    };
    ConnectionInfo {
        local_url: base_url("127.0.0.1", cfg.port),
        lan_urls,
        ips: if cfg.lan { ips.to_vec() } else { Vec::new() },
        lan: cfg.lan,
        port: cfg.port,
        host: bind_host(cfg).to_string(),
        model: MODEL_ALIAS.to_string(),
        api_key: cfg.api_key.clone(),
        cors: cfg.cors,
        parallel: cfg.parallel,
        endpoints: Endpoint::all(),
    }
}

/// Full server info for the UI: connection data plus runtime state.
/// Addresses (`ips`/`lanUrls`) follow the RUNNING process — otherwise the server
/// tab shows LAN URLs nobody can reach because the process is bound locally
/// (or the other way round).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeInfo {
    pub running: bool,
    pub starting: bool,
    pub local_url: String,
    pub lan_urls: Vec<String>,
    pub ips: Vec<String>,
    pub lan: bool,
    pub port: i64,
    pub host: String,
    pub model: Option<String>,
    pub api_key: String,
    pub cors: bool,
    pub parallel: i64,
    pub endpoints: Vec<Endpoint>,
    pub active_port: i64,
    pub active_host: String,
    pub active_lan: bool,
    pub error: Option<String>,
    pub restart_required: bool,
}

pub fn runtime_info(cfg: &ServerConfig, state: &Value, ips: &[String]) -> RuntimeInfo {
    let running = state.get("running").is_some_and(is_truthy);
    let lan = if running {
        state.get("lan").is_some_and(is_truthy)
    } else {
        cfg.lan
    };
    let port = state
        .get("port")
        .and_then(Value::as_i64)
        .filter(|p| *p != 0)
        .unwrap_or(cfg.port);
    let active = ServerConfig {
        lan,
        port,
        ..cfg.clone()
    };
    let info = connection_info(&active, if lan { ips } else { &[] });
    RuntimeInfo {
        running,
        starting: state.get("starting").is_some_and(is_truthy),
        local_url: info.local_url,
        lan_urls: info.lan_urls,
        ips: info.ips,
        lan: info.lan,
        port: info.port,
        host: info.host,
        model: state
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string),
        api_key: info.api_key,
        cors: info.cors,
        parallel: info.parallel,
        endpoints: info.endpoints,
        // In operation the actually bound address / real port number counts.
        active_port: port,
        active_host: state
            .get("host")
            .and_then(Value::as_str)
            .map_or_else(|| bind_host(cfg).to_string(), str::to_string),
        active_lan: lan,
        error: state
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string),
        restart_required: restart_required(cfg, state),
    }
}

/// If the running process differs from the stored configuration, only a restart
/// helps: binding, port, key, CORS and parallel slots live in the command line
/// or the child env and are not applied afterwards.
/// `state` comes from the server state; missing fields count as "unknown" and
/// never trigger a false warning.
pub fn restart_required(cfg: &ServerConfig, state: &Value) -> bool {
    let Value::Object(state) = state else {
        return false;
    };
    if !state.get("running").is_some_and(is_truthy) {
        return false;
    }
    if let Some(host) = state.get("host").and_then(Value::as_str) {
        if host != bind_host(cfg) {
            return true;
        }
    }
    if let Some(port) = state.get("port").and_then(Value::as_i64) {
        if port != 0 && port != cfg.port {
            return true;
        }
    }
    if state.get("lan").is_some_and(is_truthy) != cfg.lan {
        return true;
    }
    if let Some(key) = state.get("apiKey").and_then(Value::as_str) {
        if key != cfg.api_key {
            return true;
        }
    }
    if let Some(origins) = state.get("corsOrigins").and_then(Value::as_str) {
        if origins != effective_cors_origins(cfg) {
            return true;
        }
    }
    if let Some(parallel) = state.get("parallel").and_then(Value::as_i64) {
        if parallel != cfg.parallel {
            return true;
        }
    }
    false
}

/// curl example for agents; always carries the real key, never a placeholder.
pub fn curl_example(cfg: &ServerConfig, ip: &str) -> String {
    [
        format!("curl {}/chat/completions \\", base_url(ip, cfg.port)),
        "  -H \"Content-Type: application/json\" \\".to_string(),
        format!("  -H \"Authorization: {}\" \\", auth_header_value(cfg)),
        format!("  -d '{{\"model\":\"{MODEL_ALIAS}\",\"messages\":[{{\"role\":\"user\",\"content\":\"Hallo\"}}]}}'"),
    ]
    .join("\n")
}

/// Python (openai client) example for agents.
pub fn python_example(cfg: &ServerConfig, ip: &str) -> String {
    [
        "from openai import OpenAI".to_string(),
        String::new(),
        format!(
            "client = OpenAI(base_url=\"{}\", api_key=\"{}\")",
            base_url(ip, cfg.port),
            cfg.api_key
        ),
        "resp = client.chat.completions.create(".to_string(),
        format!("    model=\"{MODEL_ALIAS}\","),
        "    messages=[{\"role\": \"user\", \"content\": \"Hallo\"}],".to_string(),
        ")".to_string(),
        "print(resp.choices[0].message.content)".to_string(),
    ]
    .join("\n")
}

/// JSON snippet an agent config understands.
pub fn agent_json(cfg: &ServerConfig, ip: &str) -> String {
    let value = serde_json::json!({
        "base_url": base_url(ip, cfg.port),
        "api_key": cfg.api_key,
        "model": MODEL_ALIAS,
    });
    serde_json::to_string_pretty(&value).expect("static keys serialize")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg(patch: Value) -> ServerConfig {
        resolve(&patch)
    }

    fn ips() -> Vec<String> {
        vec!["192.0.2.50".to_string()]
    }

    #[test]
    fn defaults_and_validation() {
        assert_eq!(
            cfg(json!({})),
            ServerConfig {
                port: 1234,
                lan: false,
                api_key: String::new(),
                cors: true,
                parallel: 4,
                cors_origins: String::new()
            }
        );
        let n = normalize(
            &json!({ "port": 999999, "parallel": 0, "lan": "ja", "cors": 0, "apiKey": "  abc def \n", "bogus": 1 }),
        );
        assert_eq!(n.get("port"), Some(&json!(65535)));
        assert_eq!(n.get("parallel"), Some(&json!(1)));
        assert_eq!(n.get("lan"), Some(&json!(true)));
        assert_eq!(n.get("cors"), Some(&json!(false)));
        assert_eq!(n.get("apiKey"), Some(&json!("abcdef"))); // spaces/line breaks gone
        assert_eq!(n.get("bogus"), None);
    }

    #[test]
    fn port_below_1024_is_clamped_and_empty_values_ignored() {
        assert_eq!(
            normalize(&json!({ "port": 80 })).get("port"),
            Some(&json!(1024))
        );
        assert!(normalize(&json!({ "port": "", "lan": Value::Null })).is_empty());
        assert!(normalize(&Value::Null).is_empty());
        let long = normalize(&json!({ "apiKey": "x".repeat(400) }));
        assert_eq!(
            long.get("apiKey").and_then(Value::as_str).map(str::len),
            Some(API_KEY_MAX)
        );
    }

    #[test]
    fn lan_switch_determines_the_bind_address() {
        assert_eq!(bind_host(&cfg(json!({ "lan": false }))), "127.0.0.1");
        assert_eq!(bind_host(&cfg(json!({ "lan": true }))), "0.0.0.0");
    }

    #[test]
    fn cors_origins_are_validated() {
        // Spaces and empty entries are dropped, order stays.
        assert_eq!(
            normalize(
                &json!({ "corsOrigins": " http://localhost:3000 , ,https://agent.example " })
            )
            .get("corsOrigins"),
            Some(&json!("http://localhost:3000,https://agent.example"))
        );
        // Entries with invalid characters (quotes, semicolon, space, umlauts)
        // are dropped — they could break the command line apart.
        let cleaned = normalize(&json!({
            "corsOrigins": "https://ok.example,\"><script>,http://x.example;rm -rf /,böse origin"
        }));
        let cleaned = cleaned
            .get("corsOrigins")
            .and_then(Value::as_str)
            .unwrap()
            .to_string();
        assert_eq!(cleaned, "https://ok.example");
        assert!(!cleaned
            .chars()
            .any(|c| c.is_whitespace() || ";<>\"'".contains(c)));
        // Only garbage -> empty list, not the garbage.
        assert_eq!(
            normalize(&json!({ "corsOrigins": "böse origin" })).get("corsOrigins"),
            Some(&json!(""))
        );
        assert_eq!(
            normalize(&json!({ "corsOrigins": "" })).get("corsOrigins"),
            Some(&json!(""))
        );
        assert_eq!(
            normalize(&json!({ "corsOrigins": ",,," })).get("corsOrigins"),
            Some(&json!(""))
        );
        // Length is capped and never cuts inside an origin.
        let long: Vec<String> = (0..80)
            .map(|i| format!("https://host{i}.example"))
            .collect();
        let capped = normalize(&json!({ "corsOrigins": long.join(",") }))
            .get("corsOrigins")
            .cloned()
            .unwrap();
        let capped = capped.as_str().unwrap();
        assert!(
            capped.len() <= CORS_ORIGINS_MAX,
            "length {} <= {}",
            capped.len(),
            CORS_ORIGINS_MAX
        );
        for entry in capped.split(',') {
            assert!(
                entry.starts_with("https://host")
                    && entry.ends_with(".example")
                    && !entry.contains("hostt"),
                "{entry}"
            );
            let number = entry
                .trim_start_matches("https://host")
                .trim_end_matches(".example");
            assert!(
                number.parse::<u32>().is_ok(),
                "no truncated origin: {entry}"
            );
        }
        // resolve() provides the field, default is "" (no own list).
        assert_eq!(cfg(json!({})).cors_origins, "");
        assert_eq!(
            cfg(json!({ "corsOrigins": "https://agent.example" })).cors_origins,
            "https://agent.example"
        );
        // effectiveCorsOrigins: own list > cors switch.
        assert_eq!(
            effective_cors_origins(&cfg(
                json!({ "corsOrigins": "https://a.example", "cors": false })
            )),
            "https://a.example"
        );
        assert_eq!(
            effective_cors_origins(&cfg(
                json!({ "corsOrigins": "https://a.example", "cors": true })
            )),
            "https://a.example"
        );
        assert_eq!(
            effective_cors_origins(&cfg(json!({ "cors": false }))),
            "localhost"
        );
        assert_eq!(effective_cors_origins(&cfg(json!({ "cors": true }))), "");
    }

    #[test]
    fn connection_info_local_url_always_lan_urls_only_with_switch_key_always_active() {
        let local = connection_info(&ensure_key(&json!({})), &ips());
        assert_eq!(local.local_url, "http://127.0.0.1:1234/v1");
        assert!(local.lan_urls.is_empty());
        assert!(local.ips.is_empty());
        assert_eq!(local.model, "ModelHarbor");
        assert!(
            local.api_key.starts_with("mh-"),
            "a key is active locally too"
        );

        let lan = connection_info(
            &ensure_key(&json!({ "lan": true })),
            &["192.0.2.50".to_string(), "10.0.0.5".to_string()],
        );
        assert_eq!(
            lan.lan_urls,
            vec!["http://192.0.2.50:1234/v1", "http://10.0.0.5:1234/v1"]
        );
        assert!(lan.api_key.starts_with("mh-"), "LAN never without a key");

        let fixed = generate_key();
        let lan_key = connection_info(&cfg(json!({ "lan": true, "apiKey": fixed })), &ips());
        assert_eq!(lan_key.api_key, fixed, "stored key stays unchanged");
        assert!(lan
            .endpoints
            .iter()
            .any(|e| e.path == "/v1/chat/completions"));
        assert!(lan.endpoints.iter().any(|e| e.path == "/health"));
    }

    #[test]
    fn runtime_info_addresses_follow_the_running_process() {
        let ips = ips();
        // Saved: LAN ON, but the running process binds locally only — then the
        // app must not show a LAN URL nobody can reach.
        let saved_lan = cfg(json!({ "lan": true, "port": 1234 }));
        let running_local = runtime_info(
            &saved_lan,
            &json!({ "running": true, "lan": false, "host": "127.0.0.1", "port": 1234, "parallel": 4, "corsOrigins": "" }),
            &ips,
        );
        assert!(running_local.running);
        assert!(!running_local.lan);
        assert!(!running_local.active_lan);
        assert!(running_local.lan_urls.is_empty());
        assert!(running_local.ips.is_empty());
        assert_eq!(running_local.local_url, "http://127.0.0.1:1234/v1");
        assert_eq!(running_local.active_host, "127.0.0.1");

        // The other way round: running with LAN binding, saved local -> LAN URLs shown.
        let running_lan = runtime_info(
            &cfg(json!({ "lan": false, "port": 1234 })),
            &json!({ "running": true, "lan": true, "host": "0.0.0.0", "port": 1234, "parallel": 4, "corsOrigins": "" }),
            &ips,
        );
        assert_eq!(running_lan.lan_urls, vec!["http://192.0.2.50:1234/v1"]);
        assert_eq!(running_lan.ips, vec!["192.0.2.50".to_string()]);
        assert!(running_lan.active_lan);
        assert_eq!(running_lan.active_host, "0.0.0.0");

        // Stopped: the stored config counts.
        let stopped = runtime_info(&saved_lan, &json!({ "running": false }), &ips);
        assert!(!stopped.running);
        assert_eq!(stopped.lan_urls, vec!["http://192.0.2.50:1234/v1"]);
        assert_eq!(stopped.active_port, 1234);

        // The real port of the running process beats the stored one.
        let other_port = runtime_info(
            &cfg(json!({ "lan": true, "port": 1234 })),
            &json!({ "running": true, "lan": true, "port": 4321 }),
            &ips,
        );
        assert_eq!(other_port.active_port, 4321);
        assert_eq!(other_port.lan_urls, vec!["http://192.0.2.50:4321/v1"]);
    }

    #[test]
    fn restart_required_only_when_running_and_actually_differing() {
        let base = cfg(
            json!({ "port": 1234, "lan": false, "apiKey": "mh-test", "cors": false, "parallel": 4 }),
        );
        // How the running process looks when it started with exactly this config.
        let state = json!({ "running": true, "host": "127.0.0.1", "port": 1234, "lan": false, "apiKey": "mh-test", "corsOrigins": "localhost", "parallel": 4 });
        assert!(
            !restart_required(&base, &state),
            "unchanged -> no restart needed"
        );
        assert!(
            !restart_required(&base, &json!({ "running": false })),
            "stopped -> nothing to restart"
        );
        assert!(
            !restart_required(&base, &json!({})),
            "no state -> no false warning"
        );
        // Binding (LAN switch) changed
        assert!(restart_required(
            &cfg(
                json!({ "port": 1234, "lan": true, "apiKey": "mh-test", "cors": false, "parallel": 4 })
            ),
            &state
        ));
        // Port changed
        assert!(restart_required(
            &cfg(
                json!({ "port": 4321, "lan": false, "apiKey": "mh-test", "cors": false, "parallel": 4 })
            ),
            &state
        ));
        // API key changed
        assert!(restart_required(
            &cfg(
                json!({ "port": 1234, "lan": false, "apiKey": "mh-anders", "cors": false, "parallel": 4 })
            ),
            &state
        ));
        // CORS changed: switch and own origin list
        assert!(restart_required(
            &cfg(
                json!({ "port": 1234, "lan": false, "apiKey": "mh-test", "cors": true, "parallel": 4 })
            ),
            &state
        ));
        assert!(restart_required(
            &cfg(
                json!({ "port": 1234, "lan": false, "apiKey": "mh-test", "cors": false, "parallel": 4, "corsOrigins": "https://agent.example" })
            ),
            &state
        ));
        // parallel slots changed
        assert!(restart_required(
            &cfg(
                json!({ "port": 1234, "lan": false, "apiKey": "mh-test", "cors": false, "parallel": 8 })
            ),
            &state
        ));
        // and the same as a field in the info for the UI
        assert!(!runtime_info(&base, &state, &[]).restart_required);
        assert!(runtime_info(&cfg(json!({ "port": 1234, "lan": false, "apiKey": "mh-test", "cors": false, "parallel": 8 })), &state, &[]).restart_required);
        assert!(runtime_info(&cfg(json!({ "port": 1234, "lan": true, "apiKey": "mh-test", "cors": false, "parallel": 4 })), &state, &[]).restart_required);
        assert!(!runtime_info(&base, &json!({ "running": false }), &[]).restart_required);
    }

    #[test]
    fn agent_examples_always_carry_the_key() {
        let cfg = ensure_key(&json!({ "port": 1234 }));
        let curl = curl_example(&cfg, "192.0.2.50");
        assert!(curl.contains("curl http://192.0.2.50:1234/v1/chat/completions"));
        assert!(curl.contains(&format!("Authorization: Bearer {}", cfg.api_key)));
        assert!(curl.contains("\"model\":\"ModelHarbor\""));
        let py = python_example(&cfg, "192.0.2.50");
        assert!(py.contains("base_url=\"http://192.0.2.50:1234/v1\""));
        assert!(py.contains(&format!("api_key=\"{}\"", cfg.api_key)));
        let parsed: Value = serde_json::from_str(&agent_json(&cfg, "192.0.2.50")).unwrap();
        assert_eq!(
            parsed,
            json!({ "base_url": "http://192.0.2.50:1234/v1", "api_key": cfg.api_key, "model": "ModelHarbor" })
        );
    }

    #[test]
    fn generate_key_is_unique_prefixed_and_without_spaces() {
        let a = generate_key();
        let b = generate_key();
        assert!(a.starts_with("mh-") && b.starts_with("mh-"));
        assert_ne!(a, b);
        assert_eq!(a.len(), 3 + 32); // 24 bytes -> 32 base64url chars, no padding
        assert!(!a.chars().any(char::is_whitespace));
        assert!(a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }

    #[test]
    fn base64url_matches_the_js_padding_free_alphabet() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"a"), "YQ");
        assert_eq!(base64url(b"ab"), "YWI");
        assert_eq!(base64url(b"abc"), "YWJj");
        assert_eq!(base64url(&[0xfb, 0xff, 0xbf]), "-_-_");
    }

    /* ---------------- LAN-Adressen (lanAddresses) ---------------- */

    /// Kommando-Runner, der nur fest hinterlegte Antworten kennt.
    struct FakeRunner {
        answers: Vec<(String, Option<String>)>,
    }

    impl FakeRunner {
        fn new(answers: &[(&str, Option<&str>)]) -> Self {
            Self {
                answers: answers
                    .iter()
                    .map(|(key, out)| ((*key).to_string(), out.map(str::to_string)))
                    .collect(),
            }
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(&self, cmd: &str, args: &[&str]) -> Option<String> {
            let full = if args.is_empty() {
                cmd.to_string()
            } else {
                format!("{cmd} {}", args.join(" "))
            };
            self.answers
                .iter()
                .find(|(key, _)| *key == cmd || *key == full)
                .and_then(|(_, out)| out.clone())
        }
    }

    const IP_AUSGABE: &str = "\
1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever preferred_lft forever
2: ens18    inet 192.0.2.50/24 metric 100 brd 192.0.2.255 scope global dynamic ens18\\       valid_lft 3043sec
3: docker0    inet 172.17.0.1/16 brd 172.17.255.255 scope global docker0\\       valid_lft forever
4: br-abc    inet 172.18.0.1/16 brd 172.18.255.255 scope global br-abc\\       valid_lft forever
";

    /// Zugehörige Link-Ausgabe: `docker0` hat keinen Carrier (`NO-CARRIER`,
    /// kein `LOWER_UP`) — Node listet es deshalb NICHT.
    const LINK_AUSGABE: &str = "\
1: lo: <LOOPBACK,UP,LOWER_UP> mtu 65536 qdisc noqueue state UNKNOWN
2: ens18: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc fq_codel state UP
3: docker0: <NO-CARRIER,BROADCAST,MULTICAST,UP> mtu 1500 qdisc noqueue state DOWN
4: br-abc: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc noqueue state UP
";

    #[test]
    fn lan_addresses_haelt_nur_externe_ipv4_adressen() {
        let liste = vec![
            InterfaceAddress::ipv4("192.0.2.90"),
            InterfaceAddress::loopback("127.0.0.1"),
            InterfaceAddress::ipv6("2001:db8::1"),
            InterfaceAddress::ipv4("192.0.2.10"),
            // Doppelte Adresse (mehrere Interfaces) bleibt einmalig.
            InterfaceAddress::ipv4("192.0.2.10"),
            // Loopback ohne Flag muss trotzdem raus (Kommando-Ausgaben kennen kein internal).
            InterfaceAddress::ipv4("127.0.0.5"),
            InterfaceAddress::ipv4("  "),
        ];
        assert_eq!(
            lan_addresses_from(&liste),
            vec!["192.0.2.10".to_string(), "192.0.2.90".to_string()]
        );
        assert!(lan_addresses_from(&[]).is_empty());
    }

    #[test]
    fn lan_addresses_liest_die_linux_ausgabe() {
        let runner = FakeRunner::new(&[
            ("ip -4 -o addr show", Some(IP_AUSGABE)),
            ("ip -o link show", Some(LINK_AUSGABE)),
        ]);
        // Loopback und die Brücke ohne Carrier (docker0) fliegen raus; die
        // aktive Brücke und das LAN bleiben — genau wie bei
        // `os.networkInterfaces()`: libuv nimmt nur IFF_UP+IFF_RUNNING.
        assert_eq!(
            lan_addresses_with(&runner, "linux"),
            vec!["172.18.0.1".to_string(), "192.0.2.50".to_string()]
        );
        // Ohne Link-Abfrage wird nicht überfiltert: alle Adressen bleiben.
        let ohne_link = FakeRunner::new(&[("ip -4 -o addr show", Some(IP_AUSGABE))]);
        assert_eq!(
            lan_addresses_with(&ohne_link, "linux"),
            vec![
                "172.17.0.1".to_string(),
                "172.18.0.1".to_string(),
                "192.0.2.50".to_string()
            ]
        );
    }

    #[test]
    fn lan_addresses_faellt_ohne_iproute2_auf_hostname_zurueck() {
        let runner = FakeRunner::new(&[
            ("ip", None),
            ("hostname -I", Some("192.0.2.50 2001:db8::1 10.0.0.7\n")),
        ]);
        assert_eq!(
            lan_addresses_with(&runner, "linux"),
            vec!["10.0.0.7".to_string(), "192.0.2.50".to_string()]
        );
        // Gar keine Quelle: leere Liste, kein Fehler.
        let stumm = FakeRunner::new(&[]);
        assert!(lan_addresses_with(&stumm, "linux").is_empty());
    }

    #[test]
    fn lan_addresses_liest_windows_und_macos_ausgaben() {
        let powershell = FakeRunner::new(&[("powershell", Some("127.0.0.1\n192.0.2.77\n"))]);
        assert_eq!(
            lan_addresses_with(&powershell, "win32"),
            vec!["192.0.2.77".to_string()]
        );

        // Ohne NetTCPIP-Modul: `ipconfig`, deutsche Ausgabe.
        const IPCONFIG: &str = "\
Drahtgebundene LAN-Verbindung Ethernet-Adapter:
   Verbindungsspezifisches DNS-Suffix:  :
   IPv4-Adresse: 192.0.2.77
   Subnetzmaske: 255.255.255.0
   Standardgateway: 192.0.2.1
";
        let ipconfig = FakeRunner::new(&[("powershell", None), ("ipconfig", Some(IPCONFIG))]);
        assert_eq!(
            lan_addresses_with(&ipconfig, "win32"),
            vec!["192.0.2.77".to_string()]
        );

        const IFCONFIG: &str = "\
lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384
\tinet 127.0.0.1 netmask 0xff000000
en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet6 fe80::1%en0 prefixlen 64 secured scopeid 0x6
\tinet 192.0.2.51 netmask 0xffffff00 broadcast 192.0.2.255
";
        let ifconfig = FakeRunner::new(&[("ifconfig", Some(IFCONFIG))]);
        assert_eq!(
            lan_addresses_with(&ifconfig, "darwin"),
            vec!["192.0.2.51".to_string()]
        );
    }

    #[test]
    fn lan_addresses_auf_diesem_system_sind_plausibel() {
        // Echter Systemaufruf: darf leer sein (Rechner ohne Netz), muss aber
        // ausschließlich IPv4-Adressen ohne Loopback liefern, sortiert.
        let adressen = lan_addresses();
        assert!(adressen.len() <= 64, "unplausibel viele Adressen");
        for adresse in &adressen {
            let ip = adresse.parse::<std::net::Ipv4Addr>();
            assert!(ip.is_ok(), "keine IPv4-Adresse: {adresse}");
            assert!(!ip.unwrap().is_loopback(), "Loopback in LAN-Liste");
        }
        let mut sortiert = adressen.clone();
        sortiert.sort();
        assert_eq!(adressen, sortiert, "Reihenfolge ist nicht deterministisch");
    }
}
