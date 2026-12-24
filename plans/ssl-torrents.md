# SSL torrents

Step 21 of [`feature-gaps.md`](feature-gaps.md). Branch `gaps/ssl-torrents`, from `gaps/i2p`
(`2cd31283`).

## Goal

A torrent with an `ssl-cert` in its info dictionary talks to its peers over TLS only. Both sides
show a certificate that the torrent's publisher signed. Such torrents work here as they do in
libtorrent and the clients built on it, and never fall back to an ordinary connection.

## The rules, from libtorrent's source

From `RC_2_0` (`docs/manual.rst` "SSL torrents", `src/torrent.cpp`, `src/session_impl.cpp`,
`src/ssl.cpp`), read 2026-12-23:

- `ssl-cert` is one PEM certificate: the root for this torrent, and the only one. An empty string, or
  something that isn't a string, makes an ordinary torrent.
- The side that connects sends a server name (SNI): the info hash in lowercase hex, 40 characters
  (for v2, the first 20 bytes of the hash). The side that accepts reads the first 40 characters, finds
  the torrent by them, and shows that torrent's certificate. No server name, or an unknown one, ends
  the connection.
- Both sides must present a certificate. OpenSSL checks the chain and the dates. Then the leaf's
  DNS names (`subjectAltName`) are compared byte for byte with the torrent's `name`, or with `*`
  alone. If none matches, the last common name of the subject is compared the same way.
- The BitTorrent handshake follows inside TLS, without BitTorrent's own encryption.
- TLS runs over TCP or uTP. The wire has nothing special for either.
- libtorrent listens for TLS on a port of its own (`s` in `listen_interfaces`) and names that port to
  trackers, the DHT, LSD, and peers. Whoever connects just speaks TLS to the port they were told.
- DHT, LSD, and PEX stay on, unless the torrent is private.
- libtorrent also trusts the torrent's root for HTTPS trackers and web seeds. **We don't**: see below.
- qBittorrent keeps `ssl_certificate`, `ssl_private_key`, and `ssl_dh_params` per torrent, and wants
  all three. Deluge keeps `<id>.crt.pem`, `<id>.key.pem`, and `<id>.dh.pem` in `ssl_torrents_certs`,
  or `default.*` there.

## Certificates that rustls's verifier can't check

rustls checks a server's name with webpki, as for a web site. Certificates for these torrents don't fit:

1. **The name isn't a host name.** It is the torrent's name (`My Album (2024) [FLAC]`), or `*` alone.
   webpki refuses both as DNS names before it compares anything.
2. **It is often in the common name only.** libtorrent's own test certificates have `CN=*` and no
   `subjectAltName`. webpki never looks at the common name.
3. **The server name we connect to is the info hash**, which is in no certificate.

So the name can't be checked by rustls. Everything else can. `ssl/verify.rs` holds a verifier that
gives rustls the chain, the dates, the purpose, and the handshake signatures, with a root store that
has the torrent's root and nothing else:

- as a server: rustls's own `WebPkiClientVerifier`, with client certificates required;
- as a client: rustls's `verify_server_cert_signed_by_trust_anchor`, the function it exports for this.

Then it compares the name by the rule above, and checks the root's own dates (webpki takes a root as
given; OpenSSL checks them). Nothing skips a check, and no code of ours builds a chain or checks a
signature.

**Not supported: X.509 version 1 certificates** (`openssl x509 -req` without extensions, before
OpenSSL 3.4). webpki refuses them as leaves. We say so when one is given.

## Decisions

- **One port.** A TLS connection is told apart by its first six bytes (a TLS handshake record with a
  ClientHello). A plain BitTorrent handshake starts with `\x13BitTorrent`. An MSE one starts with a
  random key, which looks like that about once in 2³² connections. So SSL peers use the ordinary
  peer port, and everything that applies to it applies to them: the network interface, port mapping,
  the reachability check, and the proxy. Someone on a seedbox has one port to forward, not two. It
  is compatible: a peer connects to whatever port it was told, and ours is told as always.
  Incoming connections are looked at like this only while the session has an SSL torrent.
- **No resumption.** TLS sessions aren't resumed, so every connection checks the certificate anew.
- **TLS 1.2 and 1.3**, as rustls does them. It has no finite-field Diffie-Hellman, so DH parameters
  aren't used: key exchange is ECDHE, which OpenSSL also prefers. They are kept if another client's
  API or import gives them, since that API gives them back.
- **An SSL torrent and an ordinary connection never meet.** An ordinary connection that names an SSL
  torrent is treated as if the torrent weren't there, also when it is encrypted with MSE. A TLS
  connection that names an ordinary torrent is, too. The torrent's own task checks once more.
- **DHT, PEX, and LSD work as for any torrent**, unless it is private. They only pass on addresses, and
  an address gets nowhere without a certificate. It is how libtorrent's peers find each other. What
  they tell others, that this address takes part, they tell for any public torrent.
- **Without a certificate that works, a torrent does nothing on the network.** No announce, no DHT, no
  LSD, no web seeds, no connections in or out. Its files are still checked. When a certificate
  expires while it runs, it stops then, and it starts by itself once a good one is given or a
  future one becomes valid.
- **Trackers, web seeds, and the API keep their usual checks** against the system's roots. A tracker
  whose own certificate comes from the torrent's root fails here with a TLS error.
- **The certificate belongs to a torrent in a space**, like trackers and limits. A space without one
  doesn't use another space's.
- **What is refused when it is given, and what is kept and shown as a problem.** Refused: what can't
  be read, a key that isn't the certificate's, and a key with a passphrase. Kept, with a problem that
  is shown: expired, not valid yet, signed by someone else, for another torrent, or not for both
  directions.
- **The key is never given back**: not by the API, the UI, logs, or an exported `.torrent`. It is in
  the database, as proxy passwords and SSH keys are, and in backups, which only server admins can
  read. The qBittorrent-compatible API answers with an empty `ssl_private_key`.
- **What a client of that API then needs.** One that reads the three texts, changes one, and sends all
  of them back must not wipe the key. So an empty `ssl_private_key` means "keep the stored one" (400 if
  there is none, or if it isn't the new certificate's). `ssl_dh_params` may be empty as well, since
  apitorrent answers with an empty one when none was given. In `torrents/add`, the certificate is
  used for an SSL torrent and left out for any other, as in qBittorrent. `app/preferences` says
  `ssl_enabled: true`, with the ordinary port as `ssl_listen_port`.
- **The same in our own API**: `PUT /torrents/{id}/certificate` without `privateKey` keeps the stored
  key, so a renewed certificate for the same key can be given alone.
- **Only an SSL torrent takes a certificate** (`not_ssl_torrent`). A magnet link doesn't say whether it
  leads to one, so it takes none either; its details ask for one once the metadata is here. Metadata
  comes from ordinary peers only, so that works only where the torrent is known in another space.
- **A torrent with a problem shows the state `error`**, the problem in words (`error`), and as a code
  (`certificateProblem`) for translations. It takes no place in the queue.
- **Removing a torrent removes its certificate and key.**

## Steps

- [x] `ssl-cert` in `apitorrent-metainfo`
- [x] Engine: certificates, the verifier, dialing, accepting, stopping without a certificate
- [x] Engine tests
- [x] Core: storage, migration, backup and restore, imports from qBittorrent and Deluge
- [x] API, CLI, OpenAPI
- [x] qBittorrent-compatible API
- [x] Web UI and translations
- [x] Docs, `features.json`, README
- [x] A transfer with a real libtorrent client on the build host
- [x] Gemini review of the new text

## Findings

- libtorrent takes the hash for the server name from the protocol of the connection
  (`info_hashes().get(peerinfo->protocol())`), so a hybrid torrent's peers may send either hash.
  Both are accepted, and the handshake inside must name the same torrent.
- `rcgen` can't make version 1 certificates, so the unit test has one that `openssl` made.
- The transfer with libtorrent is `tests/ssl_libtorrent.rs`, ignored unless asked for. On the build host it
  runs with the image `apitorrent-ssl-interop:task` (`python:3.12-slim` and `pip install libtorrent`,
  2.1.3). Passed 2026-12-23 in all 24 combinations: v1, v2, hybrid; TCP, uTP; who connects; who
  has the files. It has to wait until libtorrent listens: after a refused connection, the engine
  leaves a peer alone for longer than the test waits.
- A daemon offers a bundled plugin again only when its version changes. The qBittorrent plugin goes to
  1.4.0 for this step, which also brings the `addPeers` change on master to upgraded daemons.
- The torrent list is up to a second behind, so a problem shows there a moment after the answer to
  `PUT /torrents/{id}/certificate` says it.

- The interface was tried in a headless browser against a real daemon on Windows (2026-12-23): a
  torrent added with a certificate for another one says so, and it starts once the right one is
  pasted. The debug daemon needs a bigger stack for this (`ISSUES.md`).
- `cargo test` without `--locked` hides an outdated `Cargo.lock`.
- Migration 35 is free here. If step 20 lands first with 35, this one becomes 36: the comment in
  `db.rs`, and its place in the list.

## Open questions

None.
