"""A libtorrent client with one SSL torrent, for `ssl_libtorrent.rs`.

peer.py <folder> <port> <tcp|utp> [<port to connect to>]

The folder has `a.torrent`, `cert.pem`, `key.pem`, and `dh.pem`, and what the torrent has is in
its `files` folder. Says `listening`, then `seeding` once it has everything. It stays until its
input ends, which also stops one in a container.
"""

import os
import sys
import threading
import time

import libtorrent as lt

threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()

folder, port, transport = sys.argv[1:4]
tcp = transport == "tcp"
session = lt.session(
    {
        # `s`: this port is for SSL.
        "listen_interfaces": f"127.0.0.1:{port}s",
        "enable_dht": False,
        "enable_lsd": False,
        "enable_upnp": False,
        "enable_natpmp": False,
        "allow_multiple_connections_per_ip": True,
        "enable_outgoing_tcp": tcp,
        "enable_incoming_tcp": tcp,
        "enable_outgoing_utp": not tcp,
        "enable_incoming_utp": not tcp,
        "alert_mask": lt.alert.category_t.all_categories,
    }
)
info = lt.torrent_info(f"{folder}/a.torrent")
assert info.ssl_cert(), "libtorrent doesn't take it for an SSL torrent"
params = lt.add_torrent_params()
params.ti = info
params.save_path = f"{folder}/files"
# Not running until it has its certificate.
params.flags = (params.flags | lt.torrent_flags.paused) & ~lt.torrent_flags.auto_managed
torrent = session.add_torrent(params)
torrent.set_ssl_certificate(f"{folder}/cert.pem", f"{folder}/key.pem", f"{folder}/dh.pem", "")
torrent.resume()

print("libtorrent", lt.version, flush=True)
listening = seeding = False
connected_at = 0.0
while True:
    for alert in session.pop_alerts():
        if "piece" not in alert.what() and "block" not in alert.what():
            print(alert.what(), alert.message(), file=sys.stderr, flush=True)
        if isinstance(alert, lt.listen_succeeded_alert) and not listening:
            listening = True
            print("listening", flush=True)
    status = torrent.status()
    if status.is_seeding and not seeding:
        seeding = True
        print("seeding", flush=True)
    if len(sys.argv) > 4 and status.num_peers == 0 and time.time() - connected_at > 2:
        connected_at = time.time()
        torrent.connect_peer(("127.0.0.1", int(sys.argv[4])))
    time.sleep(0.05)
