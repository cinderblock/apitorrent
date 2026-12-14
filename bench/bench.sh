#!/usr/bin/env bash
# Runs a bench command in the controller container. Needs Docker and python3 on the host.
#
#   BENCH_DISK=/mnt/apitorrent-bench BENCH_RESULTS=$PWD/bench/results/2026-12-08-sentinel \
#     bench/bench.sh run smoke
#
# BENCH_DISK    mount point of a dedicated ext4 filesystem (fixtures, client data, state)
# BENCH_RESULTS where this suite's results go (inside the repo, to be committed)
#
# The controller is privileged with the host's PID and cgroup namespaces: it wires veth
# pairs into client network namespaces, reads their cgroups and /proc, and drops the page
# cache between runs. Client containers get no extra privileges. Everything it starts is
# labelled `apitorrent-bench`; `bench/bench.sh clean` removes all of it.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/.." && pwd)
: "${BENCH_DISK:?set BENCH_DISK to the mount point of a dedicated ext4 filesystem}"
: "${BENCH_RESULTS:?set BENCH_RESULTS to the results directory for this suite}"
BENCH_RAM=/dev/shm/apitorrent-bench
MGMT=apitorrent-bench-mgmt
MGMT_SUBNET=10.78.0.0/24
CONTROLLER_IP=10.78.0.2

commit=$(git -C "$repo" rev-parse HEAD)
if ! git -C "$repo" diff --quiet HEAD --; then commit="$commit-dirty"; fi

version() { python3 -c 'import json,sys; v=json.load(open(sys.argv[1])); print(v[sys.argv[2]])' "$here/images/versions.json" "$1"; }

# The controller and its base, every time (cached builds take seconds), so edits take effect.
docker build -q --provenance=false --sbom=false -t apitorrent-bench/base --label apitorrent-bench.image=1 \
  --build-arg DEBIAN="$(version debian)" --build-arg DEBIAN_SNAPSHOT="$(version debianSnapshot)" \
  "$here/images/base" >/dev/null
docker build -q --provenance=false --sbom=false -t apitorrent-bench/controller --label apitorrent-bench.image=1 \
  --build-arg BUN="$(version bun)" --build-arg DOCKER_CLI="$(version dockerCli)" \
  "$here/images/controller" >/dev/null

if ! docker network inspect "$MGMT" >/dev/null 2>&1; then
  docker network create --internal --subnet "$MGMT_SUBNET" --label apitorrent-bench=1 "$MGMT" >/dev/null
fi

mkdir -p "$BENCH_RAM" "$BENCH_RESULTS"

cpu_env=()
for v in BENCH_CUT_CPUS BENCH_AUX_CPUS BENCH_IDLE_CPUS; do
  if [ -n "${!v:-}" ]; then cpu_env+=(-e "$v"); fi
done

# Builds fetch base images and sources, so they get the default bridge; everything else
# uses the internal management network, which has no way out.
net=(--network "$MGMT" --ip "$CONTROLLER_IP")
if [ "${1:-}" = build ]; then net=(--network bridge); fi

tty=()
if [ -t 1 ]; then tty=(-t); fi

exec docker run --rm --init "${tty[@]}" \
  --name apitorrent-bench-controller \
  --cgroup-parent apitorrentbench.slice \
  --privileged --pid=host --cgroupns=host \
  "${net[@]}" \
  -v /var/run/docker.sock:/var/run/docker.sock \
  -v /sys/fs/cgroup:/sys/fs/cgroup \
  -v "$repo:$repo" \
  -v "$BENCH_DISK:$BENCH_DISK" \
  -v "$BENCH_RAM:$BENCH_RAM" \
  -v "$BENCH_RESULTS:$BENCH_RESULTS" \
  -e BENCH_DISK -e BENCH_RESULTS -e BENCH_RAM="$BENCH_RAM" -e BENCH_COMMIT="$commit" "${cpu_env[@]}" \
  -e BENCH_OWNER="$(id -u):$(id -g)" \
  -w "$here" \
  apitorrent-bench/controller bun src/cli.ts "$@"
