"""Make the benchmark's .torrent files with libtorrent's torrent creator.

Reads a JSON list of jobs on stdin, one per torrent:
  {"path": "/fixtures/x/payload/name", "out": "/fixtures/x/x.torrent",
   "pieceLength": 2097152, "version": "v1" | "v2" | "hybrid", "tracker": "http://..."}
Every torrent is private (BEP 27), has one tracker and no creation date, so the same
payload always gives the same file. Prints one JSON line per torrent with its info hashes.
"""

import json
import os
import sys

import libtorrent as lt


def flags_for(version):
    if version == "v1":
        return lt.create_torrent.v1_only
    if version == "v2":
        return lt.create_torrent.v2_only
    if version == "hybrid":
        return 0
    raise ValueError(f"unknown torrent version {version!r}")


def make(job):
    path = job["path"]
    fs = lt.file_storage()
    lt.add_files(fs, path)
    if fs.num_files() == 0:
        raise RuntimeError(f"no files under {path}")
    t = lt.create_torrent(fs, job["pieceLength"], flags=flags_for(job["version"]))
    t.add_tracker(job["tracker"])
    t.set_priv(True)
    t.set_creator("apitorrent-bench")
    lt.set_piece_hashes(t, os.path.dirname(path))
    entry = t.generate()
    # No creation date: the same payload must always give the same file.
    # (The bindings' dict keys are bytes in some versions and str in others.)
    entry.pop(b"creation date", None)
    entry.pop("creation date", None)
    data = lt.bencode(entry)
    with open(job["out"], "wb") as f:
        f.write(data)
    info = lt.torrent_info(job["out"])
    hashes = info.info_hashes()
    return {
        "out": job["out"],
        "v1": str(hashes.v1) if hashes.has_v1() else None,
        "v2": str(hashes.v2) if hashes.has_v2() else None,
        "pieces": info.num_pieces(),
        "files": info.num_files(),
        "size": info.total_size(),
    }


def main():
    jobs = json.load(sys.stdin)
    for job in jobs:
        print(json.dumps(make(job)), flush=True)


if __name__ == "__main__":
    main()
