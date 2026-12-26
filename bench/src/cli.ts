// bench <command>. Runs inside the controller container (bench.sh starts it), except
// `estimate`, `list`, `analyze`, `to-tcp`, `yielding` and `report`, which run anywhere Bun does.
//
//   estimate [suite...]        cells, runs and hours per suite
//   list <suite>               the suite's cell ids
//   build [image...]           build the images (all, or the named ones)
//   fixtures <suite|all>       write payloads and make torrents
//   run <suite> [--only RE] [--seed S] [--retry-failed] [--quiet-cores N] [--until TIME]
//                              --quiet-cores: before each run, wait until the rest of the host uses at
//                              most N cores. --until: start no run after TIME (ISO); exit code 4
//   analyze <results-dir>      summary.json, points.csv, summary.md
//   to-tcp <results-dir>       off against on for the to-tcp suites; exit code 3 if T1 gained too little
//   yielding <results-dir>     the competing download's share, off against on; exit code 3 on a stop
//   report                     refill the generated tables in RESULTS.md
//   clean                      remove harness containers, the work dir and the RAM copies

import { existsSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { analyze } from './analyze';
import { buildImages } from './build';
import { benchDir, cpuList, loadHost } from './config';
import { removeAllLabelled } from './docker';
import { ensureFixture, FIXTURES } from './fixtures';
import { estimateSuite, SUITES, suiteCells } from './matrix';
import { report } from './report';
import { runSuite } from './suite';
import { compareMoves, readRecords, WORTH_IT } from './to_tcp';
import { log, run } from './util';
import { compareYielding } from './yielding';

function flag(args: string[], name: string): string | undefined {
  const i = args.indexOf(name);
  if (i < 0) return undefined;
  const v = args[i + 1];
  if (v === undefined) throw new Error(`${name} needs a value`);
  args.splice(i, 2);
  return v;
}

/** Results are written as root in the controller; hand them back to the user who ran bench.sh. */
async function giveBack(dir: string): Promise<void> {
  const owner = process.env.BENCH_OWNER;
  if (owner && existsSync(dir)) await run(['chown', '-R', owner, dir]);
}

async function main(argv: string[]): Promise<number> {
  const [cmd, ...args] = argv;
  switch (cmd) {
    case 'estimate': {
      const names = args.length ? args : Object.keys(SUITES);
      let total = 0;
      for (const s of names) {
        const cells = suiteCells(s);
        const e = estimateSuite(cells);
        total += e.hours;
        console.log(`${s.padEnd(10)} ${String(cells.length).padStart(4)} cells ${String(e.runs).padStart(5)} runs ${e.hours.toFixed(1).padStart(6)} h`);
      }
      console.log(`${'total'.padEnd(10)} ${total.toFixed(1).padStart(28)} h`);
      return 0;
    }
    case 'list': {
      for (const c of suiteCells(args[0] ?? 'smoke')) console.log(`${c.id}  x${c.rounds}`);
      return 0;
    }
    case 'build':
      await buildImages(loadHost(), args);
      return 0;
    case 'fixtures': {
      const host = loadHost();
      const which = args[0] ?? 'all';
      const ids =
        which === 'all'
          ? Object.keys(FIXTURES)
          : [...new Set(suiteCells(which).map(c => c.fixture))].filter(f => f !== 'none');
      for (const id of ids) {
        const spec = FIXTURES[id];
        if (!spec) throw new Error(`unknown fixture ${id}`);
        await ensureFixture(host, spec);
      }
      return 0;
    }
    case 'run': {
      const only = flag(args, '--only');
      const retryFailed = args.includes('--retry-failed');
      if (retryFailed) args.splice(args.indexOf('--retry-failed'), 1);
      const seed = flag(args, '--seed');
      const quiet = flag(args, '--quiet-cores');
      const quietCores = quiet === undefined ? undefined : Number(quiet);
      if (quietCores !== undefined && !(quietCores > 0)) throw new Error(`--quiet-cores ${quiet}: not a number of cores`);
      const untilArg = flag(args, '--until');
      const until = untilArg === undefined ? undefined : Date.parse(untilArg);
      if (until !== undefined && Number.isNaN(until)) throw new Error(`--until ${untilArg}: not a time`);
      const suite = args[0];
      if (!suite) throw new Error('run <suite>');
      const host = loadHost();
      // `docker stop` or Ctrl-C skips the finally below; hand the results back first.
      for (const [sig, code] of [['SIGTERM', 143], ['SIGINT', 130]] as const) {
        process.once(sig, () => {
          log(`${sig}: stopping; finished runs are kept and the suite resumes from them`);
          // The run in progress is abandoned: remove its containers, then hand results back.
          removeAllLabelled()
            .catch(e => log(`removing bench containers failed: ${String(e)}`))
            .finally(() => giveBack(host.results).finally(() => process.exit(code)));
        });
      }
      // The controller itself stays off the client's cores.
      await run(['taskset', '-a', '-p', '-c', cpuList(host.cpus.aux), String(process.pid)]);
      try {
        return await runSuite(host, suite, { only: only ? new RegExp(only) : undefined, seed, retryFailed, quietCores, until });
      } finally {
        await giveBack(host.results);
      }
    }
    case 'analyze': {
      const dir = args[0];
      if (!dir) throw new Error('analyze <results-dir>');
      analyze(dir);
      await giveBack(dir);
      log(`wrote ${join(dir, 'summary.md')}, summary.json, points.csv`);
      return 0;
    }
    case 'to-tcp': {
      const dir = args[0];
      if (!dir) throw new Error('to-tcp <results-dir>');
      const { lines, gain } = compareMoves(readRecords(dir));
      for (const l of lines) console.log(l);
      const first = gain.get('T1');
      return first !== undefined && first < WORTH_IT ? 3 : 0;
    }
    case 'yielding': {
      const dir = args[0];
      if (!dir) throw new Error('yielding <results-dir>');
      const { lines, stop } = compareYielding(readRecords(dir));
      for (const l of lines) console.log(l);
      return stop ? 3 : 0;
    }
    case 'report':
      log(`refilled ${report(benchDir())}`);
      return 0;
    case 'clean': {
      const host = loadHost();
      await removeAllLabelled();
      rmSync(host.work, { recursive: true, force: true });
      rmSync(host.ram, { recursive: true, force: true });
      log('removed harness containers, the work dir and the RAM payloads (fixtures and results kept)');
      return 0;
    }
    default:
      console.error('usage: bench estimate|list|build|fixtures|run|analyze|to-tcp|yielding|report|clean (see src/cli.ts)');
      return 2;
  }
}

if (import.meta.main) {
  main(process.argv.slice(2)).then(
    code => process.exit(code),
    e => {
      console.error(e instanceof Error ? (e.stack ?? e.message) : e);
      process.exit(1);
    },
  );
}
