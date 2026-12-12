//! Loopback-HTTPS-Server mit selbstsigniertem Zertifikat fuer Unit-Tests.
//!
//! Gegenstueck zu den Node-Fixtures `test/fixtures/localhost-{cert,key}.pem`:
//! die Tests sprechen echtes TLS mit einem Zertifikat, das **nicht** im
//! System-Speicher liegt. Nur so ist belegt, dass der Download-Client die
//! Zertifikatskette prueft — statt sie per `danger_accept_invalid_certs`
//! abzuschalten.
//!
//! Sichtbarkeit: `#[cfg(test)] pub(crate) mod test_https` in `lib.rs`.
//! Es gibt keine Produktionsflaeche.
//!
//! Fixtures: `tests/fixtures/https/{cert,key}.pem`; Erzeugungsbefehl und
//! Eigenschaften stehen in `tests/fixtures/https/README.md`.
//!
//! Rot-Gruen-Beleg: `download.rs::untrusted_root_is_rejected` faehrt denselben
//! Server ohne `add_root_certificate` an und erwartet einen Fehler.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

pub(crate) const CERT_PEM: &[u8] = include_bytes!("../tests/fixtures/https/cert.pem");
const KEY_PEM: &[u8] = include_bytes!("../tests/fixtures/https/key.pem");

fn server_config() -> Arc<ServerConfig> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(CERT_PEM)
        .collect::<Result<_, _>>()
        .expect("Fixture-Zertifikat ist gueltiges PEM");
    let key = PrivateKeyDer::from_pem_slice(KEY_PEM).expect("Fixture-Schluessel ist gueltiges PEM");
    // Explizit der `ring`-Provider: er ist der einzige, den `reqwest` in
    // diesem Abhaengigkeitsbaum kompiliert (`aws-lc-rs` waere ein zweiter
    // Provider, und `rustls` panickt dann ohne installierten Default).
    // `default_provider()` ist seit rustls 0.23.48 als veraltet markiert, weil
    // `ring` keine Post-Quantum-Verfahren kann — fuer einen Loopback-Testserver
    // ohne Belang.
    #[allow(deprecated)]
    let provider = ring::default_provider();
    let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .expect("ring unterstuetzt die Standard-Protokollversionen")
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .expect("Fixture-Zertifikat passt zum Fixture-Schluessel");
    Arc::new(config)
}

/// Das Fixture-Zertifikat als `reqwest`-Root.
pub(crate) fn root_certificate() -> reqwest::Certificate {
    reqwest::Certificate::from_pem(CERT_PEM).expect("Fixture-Zertifikat ist gueltiges PEM")
}

/// Client, der genau dem Fixture-Zertifikat vertraut.
pub(crate) fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(crate::download::USER_AGENT)
        .timeout(crate::download::DOWNLOAD_TIMEOUT)
        .add_root_certificate(root_certificate())
        .build()
        .expect("Test-Client ist mit gueltiger Konfiguration immer baubar")
}

/// Server auf Loopback: eine Antwort pro Verbindung, alle Anfrage-Koepfe
/// werden mitgeschrieben, damit Tests `Range`/`Location` pruefen koennen.
pub(crate) struct TestServer {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl TestServer {
    /// Absolute URL fuer einen Pfad auf diesem Server.
    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// Alle empfangenen Anfrage-Koepfe in Empfangsreihenfolge.
    pub(crate) fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// Baut eine komplette HTTP/1.1-Antwort: Statuszeile, Kopfzeilen, Leerzeile,
/// Body. Die Laenge wird immer gesetzt, damit Clients den Rumpf abgrenzen
/// koennen — dieselbe Form, die ein echter Server liefert.
pub(crate) fn response(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (key, value) in headers {
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

/// Startet den TLS-Server auf `127.0.0.1:0` und liefert seine `https://`-Basis.
///
/// `handler` bekommt den kompletten Anfrage-Kopf (inkl. Request-Zeile) und
/// gibt die komplette Antwort zurueck — dieselbe Form wie der frueher hier
/// benutzte Klartext-Server, damit die Tests nur die URL tauschen.
pub(crate) async fn spawn_server<H>(handler: H) -> TestServer
where
    H: Fn(&str) -> Vec<u8> + Send + 'static,
{
    spawn_with(handler, None).await
}

/// Wie [`spawn_server`], laesst die Verbindung nach der Antwort aber `hold`
/// offen, statt sie zu schliessen. So laesst sich ein haengender Strom bauen
/// (Kopfzeilen angekuendigt, Rumpf nie fertig) — ohne diese Variante waere ein
/// Inaktivitaets-Timeout nicht pruefbar, weil `shutdown` immer das EOF setzt.
pub(crate) async fn spawn_stalling_server<H>(handler: H, hold: Duration) -> TestServer
where
    H: Fn(&str) -> Vec<u8> + Send + 'static,
{
    spawn_with(handler, Some(hold)).await
}

async fn spawn_with<H>(handler: H, hold: Option<Duration>) -> TestServer
where
    H: Fn(&str) -> Vec<u8> + Send + 'static,
{
    let acceptor = TlsAcceptor::from(server_config());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            // Ein Client, der den Handshake abbricht (z. B. weil er dem
            // Zertifikat nicht traut), darf den Server nicht beenden.
            let Ok(mut stream) = acceptor.accept(socket).await else {
                continue;
            };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                match stream.read(&mut chunk).await {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let head = String::from_utf8_lossy(&buf).to_string();
            seen.lock().unwrap().push(head.clone());
            let _ = stream.write_all(&handler(&head)).await;
            if let Some(hold) = hold {
                tokio::time::sleep(hold).await;
            }
            let _ = stream.shutdown().await;
        }
    });
    TestServer {
        base: format!("https://{addr}"),
        requests,
    }
}
