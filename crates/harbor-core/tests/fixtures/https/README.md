# HTTPS-Testfixtures

`cert.pem` und `key.pem` sind ein selbstsigniertes Zertifikat fuer Loopback.
Es dient **nur** als Testgegenstueck fuer `crate::test_https` (Unit-Tests) und
hat keine Bedeutung ausserhalb der Tests.

Erzeugung (OpenSSL 3, einmalig, Ergebnisse eingecheckt):

```bash
openssl req -x509 -newkey rsa:2048 -sha256 -days 3650 -nodes \
  -keyout key.pem -out cert.pem \
  -subj "/CN=127.0.0.1" \
  -addext "subjectAltName=IP:127.0.0.1" \
  -addext "basicConstraints=critical,CA:FALSE" \
  -addext "keyUsage=critical,digitalSignature,keyEncipherment"
```

Eigenschaften, auf die sich die Tests verlassen:

* `CN=127.0.0.1` + `subjectAltName=IP:127.0.0.1` — der Client verbindet sich
  ueber die IP, nicht ueber einen Namen.
* `CA:FALSE`, obwohl dasselbe Zertifikat als Trust Anchor dient.
  `rustls-webpki` lehnt ein Zertifikat mit `CA:TRUE` als End-Entity ab
  (`InvalidCertificate(Other(OtherError(CaUsedAsEndEntity)))`): die
  `basicConstraints` gelten fuer das praesentierte Blatt, nicht fuer den
  Anchor. `CA:TRUE` sieht plausibel aus und macht den Server unbrauchbar.
* Die Tests haengen das Zertifikat per `add_root_certificate` an, verifizieren
  die Kette also echt (kein `danger_accept_invalid_certs`).
* 10 Jahre gueltig. Nach Ablauf muss der Befehl oben neu laufen; die
  Fixtures sind absichtlich eingecheckt, damit die Tests ohne `openssl`
  laufen.

Der private Schluessel ist ein Testschluessel ohne Schutzbedarf.
