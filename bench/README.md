# Client benchmarks

A harness that measures BitTorrent clients side by side on one Linux host: apitorrent,
qBittorrent-nox, Transmission, Deluge, rTorrent, and rqbit, each built from its upstream
source on the same pinned Debian base. Every byte moves between containers on a private,
shaped network with its own tracker and its own torrents; nothing touches a public swarm.

The results are in [RESULTS.md](RESULTS.md), and how they were measured and compared is in
[METHODOLOGY.md](METHODOLOGY.md).

## Layout

- `images/`: one Dockerfile per client, plus `base` (pinned `debian:trixie-slim`, apt from
  snapshot.debian.org), `builder`, `tracker` (opentracker) and `controller`.
  `images/versions.json` pins every input: base images by digest, source tarballs by
  SHA-256, git sources by commit.
- `src/`: the controller (Bun, TypeScript, no dependencies).
  - `matrix.ts`: scenarios, cells and suites.
  - `runner.ts`: one run of one cell; `suite.ts`: rounds, shuffling, resume, calibration.
  - `net.ts`: the data plane (veth pairs into a router namespace, `tc netem`, nftables).
  - `collect.ts`: measurements from cgroup v2 and `/proc`, never from the clients.
  - `clients/`: one adapter per client, each using that client's own API.
  - `fixtures.ts`, `tools/make_torrents.py`: payloads (ChaCha20 keystream) and torrents
    (made by libtorrent's creator).
  - `analyze.ts`, `stats.ts`: per-cell summaries and the tie rule.
  - `report.ts`: fills the tables in `RESULTS.md` from the runs listed at its top.
- `test/`: unit tests (`bun test ./test`).
- `results/<date>-<host>/`: raw run records, `run-manifest.json`, summaries.

## Running

Needs a Linux host with Docker (cgroup v2), python3, and a dedicated ext4 filesystem for
`BENCH_DISK` that nothing else uses (download, state and fixture files; it is written to
and its page cache dropped between runs).

```sh
export BENCH_DISK=/mnt/apitorrent-bench
export BENCH_RESULTS=$PWD/bench/results/2026-12-08
bench/bench.sh build            # all images (long: several C++ and Rust builds)
bench/bench.sh fixtures smoke   # payloads and torrents for a suite (or: all)
bench/bench.sh run smoke        # resumable; rerun the same command after an interruption
bench/bench.sh analyze "$BENCH_RESULTS"
bench/bench.sh clean            # containers, work dir and RAM copies (keeps fixtures, results)
```

After new results, update the list of runs at the top of `src/report.ts` and run
`bun src/cli.ts report` in `bench/`: it rewrites the tables between the `generated` markers
in `RESULTS.md`. A test fails if the file and the data disagree. The prose around the tables
is written by hand, so check it against the new numbers.

`bun src/cli.ts estimate` prints each suite's size and rough duration; `list <suite>`
prints its cells. CPU placement is chosen from the host's cache topology (the client under
test on four cores of one L3, their SMT siblings idle, everything else elsewhere);
`BENCH_CUT_CPUS`, `BENCH_AUX_CPUS` and `BENCH_IDLE_CPUS` override it.

Every bench container runs in its own top-level systemd slice, `apitorrentbench.slice`
(Docker's systemd cgroup driver). On a shared host, the rest of the machine can be kept
off the client's cores and their siblings for the length of a run, and released after:

```sh
sudo systemctl set-property --runtime system.slice AllowedCPUs=<other cpus>
sudo systemctl set-property --runtime user.slice AllowedCPUs=<other cpus>
# ... run ...
sudo systemctl set-property --runtime system.slice AllowedCPUs=
sudo systemctl set-property --runtime user.slice AllowedCPUs=
```

Runs still flag any outside load that gets through (kernel threads, for one).

Pinning doesn't cover the shared cache, memory bandwidth, or the disk, so a busy host still
slows a run down. `run <suite> --quiet-cores 3` waits before each run until the rest of the
host uses at most three cores, and a run is flagged and tried again when the rest of the host
averaged more than four cores while it was measured, idle windows included. `--until <time>` starts no run after that
time; the suite picks up where it stopped when it is run again.

## What it leaves behind

While running: containers and a Docker network labelled `apitorrent-bench`, images tagged
`apitorrent-bench/*`, files under `BENCH_DISK`, payload copies in
`/dev/shm/apitorrent-bench`. `bench.sh clean` removes the containers, work files and RAM
copies. The network (`docker network rm apitorrent-bench-mgmt`), the images
(`docker image rm` by tag) and the filesystem are removed by hand when done.

The controller drops the host's page cache before each measured transfer
(`/proc/sys/vm/drop_caches`), which affects everything on the host, not only the
benchmark.
