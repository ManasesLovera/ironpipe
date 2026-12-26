# Performance

This document records the task 32 measurements of ironpipe on the development
machine, the profiling that found the main bottleneck, the benchmark check in
`benches/`, and the fixes proposed for files outside this task's ownership.

Measurements were taken on 2026-12-25 (UTC-04:00) from branch
`feat/32-performance-and-resource-limits` at base commit `7f4c53e`, with the
release binary built from the current tree. Raw JSON outputs are committed in
`benches/results/` and the commands below reproduce them.

## Performance targets

| Measure | Target | Measured | Status |
| --- | --- | --- | --- |
| Idle memory (RSS) | Under 60 MB | 21.8 MiB (22,360 KiB) after 30 s idle | Met |
| Webhook with JavaScript median | Under 15 ms | 137.2 ms median (20 sequential calls) | Missed |
| Startup | Under 500 ms | 176.5 ms cold median; 22.7 ms warm median | Met |
| Release binary | Under 50 MB | 39.05 MiB (40,948,904 bytes) | Met |

The webhook target is missed with the current SQLite durability setting. The
profile in [Profiling and proposed fixes](#profiling-and-proposed-fixes) shows
that one-line setting change makes the median 9.65 ms, but that file is outside
this task's ownership and the change trades away power-loss durability, so it
is reported for approval instead of applied here.

## Hardware, software, and noise

| Item | Value |
| --- | --- |
| Kernel | Linux `7.0.0-48-generic` x86_64, Ubuntu 26.04.1 LTS |
| CPU | Intel Core i7-4712MQ, 4 cores, 8 threads, 2.30 GHz base |
| Memory | 15 GiB RAM |
| Data filesystem | ext4 on `/dev/mapper/ubuntu--vg-ubuntu--lv`, Samsung SSD 850 PRO 1 TB (`sda`) |
| Rust | rustc 1.97.1 (8bab26f4f 2026-07-14), cargo 1.97.1 (c980f4866 2026-06-30) |
| Frontend tools | Bun 1.3.14, Node.js v24.13.0, Vite build |
| Browser for canvas test | Chromium 160.0.8195.19 from Playwright cache (`chromium-1259`), headless, 1440 x 900 |
| n8n comparison | n8n 3.7.6 Community Edition container (`n8n-n8n-1`) and runner container, already running on port 5678 |
| Build commands | `bun install --frozen-lockfile`, `bun run --bun --filter web build`, `CARGO_BUILD_JOBS=2 cargo build --release --locked` |

The machine was shared and noisy: other agents were running `cargo`/`rustc`
builds in other worktrees during the measurements, with load averages between
about 8 and 24 on 8 threads. A 100-call `fsync` benchmark on the data
filesystem measured 12.27 ms minimum, 16.83 ms median, 52.58 ms p95, and
410.69 ms maximum during that period; `/tmp` (tmpfs) measured about 0.01 ms.
These numbers are therefore conservative and noisier than a quiet dedicated
server. All commands still ran locally against the release binary.

## Reproducing the measurements

Build the release binary and the embedded web bundle first:

```bash
bun install --frozen-lockfile
bun run --bun --filter web build
CARGO_BUILD_JOBS=2 cargo build --release --locked
```

Run the full measurement script or one section at a time:

```bash
node benches/perf.mjs all --out=results.json
node benches/perf.mjs startup
node benches/perf.mjs idle --seconds=30
node benches/perf.mjs webhook --samples=20
node benches/perf.mjs n8n --samples=20
node benches/perf.mjs runs
node benches/perf.mjs items --sizes=1000,10000
node benches/perf.mjs canvas --sizes=100,250
node benches/perf.mjs bundle
node benches/perf.mjs load --duration=3600 --rate=1 --sample=30 --out=load.json
```

Run the small regression check:

```bash
cargo run --release --manifest-path benches/Cargo.toml --offline
```

The scripts start temporary servers under
`~/.cache/ironpipe-orch/32-perf-work`, use the default `info` log level, and
remove their temporary data directories. `IRONPIPE_BIN` overrides the binary
path and `IRONPIPE_BENCH_TMP` overrides the temporary directory. The canvas
measurement uses Playwright from `e2e/node_modules`, so run `bun install` first.

## Startup

Method: cold starts use a new empty data directory and measure from spawning
`ironpipe serve` until the first `200` from `/healthz`; warm starts restart an
existing data directory that already has an owner account. The script polled
`/healthz` every 2 ms. Target: under 500 ms.

| Trial | Cold start (ms) | Warm restart (ms) |
| --- | --- | --- |
| 1 | 165.903 | 21.148 |
| 2 | 173.324 | 21.612 |
| 3 | 176.487 | 22.662 |
| 4 | 198.582 | 23.858 |
| 5 | 362.401 | 23.942 |
| Median | 176.487 | 22.662 |
| Minimum | 165.903 | 21.148 |
| Maximum | 362.401 | 23.942 |

Cold starts create the data directory, key file, database, WAL, migrations, and
QuickJS worker pool. Startup is sensitive to shared-machine stalls: across
earlier runs the cold medians were 254.671 ms, 330.841 ms, and 511.885 ms
(that last run had one 1192.409 ms outlier), and the final run above has a
362.401 ms maximum. Three of the four runs met the 500 ms target on the
median, and the final run is well under it.

Raw data: `benches/results/startup.json`.

## Idle memory

Method: start a fresh server, create the owner account, then sample `/proc/<pid>`
every 5 seconds for 30 seconds with no runs or schedules. Target: under 60 MB
RSS.

| At (s) | VmRSS (KiB) | VmHWM (KiB) | Threads | Open fds | Database + WAL (bytes) |
| --- | --- | --- | --- | --- | --- |
| 0.0 | 22144 | 40908 | 19 | 22 | 345896 |
| 5.0 | 22172 | 40908 | 19 | 21 | 345896 |
| 10.0 | 22308 | 40908 | 18 | 21 | 345896 |
| 15.1 | 22328 | 40908 | 18 | 21 | 345896 |
| 20.1 | 22348 | 40908 | 18 | 21 | 345896 |
| 25.1 | 22352 | 40908 | 18 | 21 | 345896 |
| 30.1 | 22360 | 40908 | 18 | 21 | 345896 |

The final RSS is 22,360 KiB, or 21.836 MiB; peak RSS (VmHWM) is 40,908 KiB, or
39.949 MiB. The small RSS growth during idle is 216 KiB over 30 seconds and
the database stops growing after setup. Raw data: `benches/results/idle.json`.

## Webhook with JavaScript

Method: publish a workflow with `trigger.webhook` (`response_mode` is
`last_step`) followed by `action.script` with `return [{ got: $json.body, keys:
Object.keys($json) }];`. Send `POST /hook/<path>` with
`{"name":"Ana","value":2}`: one warm-up call followed by 20 sequential calls,
timing from before `fetch` until the full response body is read. The n8n
workflow is the existing `ironpipe-hook` webhook (`responseNode`) followed by a
Code step and a Respond step returning `201`; the same 1 warm-up + 20 sequential
calls and payload were used. Target: ironpipe median under 15 ms.

Ironpipe baseline (20 sequential calls, median 137.194 ms):

```text
first call: 230.258 ms
112.558 113.271 123.905 124.612 124.847 125.681 127.299 129.315 129.590 130.007
144.381 200.688 230.493 256.026 326.407 456.288 494.397 504.503 565.306 626.387
```

| Statistic | Ironpipe (ms) | n8n same machine (ms) | n8n in RESEARCH.md (ms) |
| --- | --- | --- | --- |
| First call | 230.258 | 7498.525 | about 2000 |
| Minimum | 112.558 | 102.924 | 89 |
| Median | 137.194 | 155.545 | 101 |
| Mean | 252.298 | 226.013 | not recorded |
| p95 | 565.306 | 547.291 | not recorded |
| Maximum | 626.387 | 578.916 | 2135 |

n8n raw values on this machine (`benches/results/n8n.json`):

```text
102.924 106.959 113.728 114.929 120.993 123.331 129.996 136.039 136.244 146.386
164.704 169.205 201.931 206.346 243.341 273.733 366.715 536.545 547.291 578.916
```

Earlier n8n runs during heavier load had 12117.421 ms and 6233.407 ms first
calls and medians of 163.944 ms and 126.841 ms; the 15-second runner
auto-shutdown makes the first call vary between about 2 s and 12 s. Current `docker stats` idle snapshot: n8n main
container 400.6 MiB and runner container 11.1 MiB; current images are
311,674,404 bytes (n8n) and 194,298,604 bytes (runners), versus 500 MB / 91 MB
and 1.87 GB / 0.945 GB in `RESEARCH.md`.

On this machine the baseline ironpipe median is above the 15 ms target and the
slow tail is much worse than n8n's. The first call is also slower than a warm
call because of QuickJS worker setup and shared-disk stalls. The profile below
shows that each request performs seven SQLite commits, each waiting for an
`fsync`; that is the whole gap. Raw data: `benches/results/webhook.json` and
`benches/results/n8n.json`.

## Runs per second

Method: a three-step manual workflow (`trigger.manual` -> `action.script` ->
`logic.set`) with one input item. 50 runs are started sequentially (one after
another, waiting for completion), then 200 runs with 20 workers in parallel.
The first baseline run polled `/api/runs/{id}` every 3-5 ms; later runs use the
run `snapshot`/`run_finished` server-sent events and avoid polling. The baseline
filesystem was the same noisy shared disk.

| Case | Runs | Concurrency | Wall time (ms) | Runs per second | Median per run (ms) |
| --- | --- | --- | --- | --- | --- |
| Sequential baseline | 50 | 1 | 12161.161 | 4.11 | 149.764 |
| Concurrent baseline | 200 | 20 | 36920.030 | 5.42 | not applicable |
| Sequential with temporary `synchronous=Normal` | 20 | 1 | not recorded | 26.09 | 48.529 |
| Concurrent with temporary `synchronous=Normal` | 50 | 20 | 527.770 | 94.74 | not applicable |

Baseline sequential raw per-run values (ms) are in
`benches/results/runs.json`; min 127.245, mean 243.217, p95 595.752, max
661.512. An earlier baseline run during heavier load measured 2.54 sequential
and 3.54 concurrent runs per second. The three-step workflow performs nine
SQLite commits (create run, running status, start/end for each of three steps,
final status), so on the measured disk the baseline is commit-bound. The temporary experiment row is
not committed code; see the next section.

## Large item lists

Method: manual workflow with `trigger.manual` -> `action.script` filtering
`item.active` and mapping `(id, label, total)` over 1,000 and 10,000 input
items, returning 500 and 5,000 output items. The run is waited on through the
run events stream; `client_wall_ms` is from the run POST until `run_finished`,
and the run detail is fetched afterwards and its fetch time is reported
separately.

| Items in | Output items | Submit (ms) | Server created-to-end (ms) | Server run (ms) | Script step (ms) | Client wall (ms) | Detail fetch (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1000 | 500 | 28.081 | 146 | 126 | 29 | 187.277 | 19.071 |
| 10000 | 5000 | 102.873 | 940 | 888 | 144 | 1134.893 | 93.461 |

The earlier run at 18:50 with detail polling instead of events reported
429.507 ms (1,000 items) and 4289.545 ms (10,000 items); polling the full run
detail repeatedly loaded and decoded step data and also slowed the server
while it ran. The table above is the cleaner event-based measurement.
Profiling variants (with the temporary `synchronous=Normal` experiment) showed
10,000-item workflows at 821.9 to 1034.1 ms client wall: trigger-only 896.1 ms
with a 182 ms trigger step, script empty output 821.9 ms with a 107 ms trigger
step and 80 ms script step, passthrough 1034.1 ms with a 282 ms trigger step
and 221 ms script step, and filter/map 863.7 ms with a 135 ms trigger step and
147 ms script step. Large-list cost is linear in items and dominated by JSON
conversion, redaction/cloning, and serialization rather than a single slow
node.

Raw data: `benches/results/items.json`.

## Canvas speed

Method: open the editor at `1440 x 900` in headless Chromium after warming the
app shell once in the same browser context, on workflows with 100 and 250
`logic.set` nodes laid out in a 10-column grid with a chain of 99/249 edges.
`load_ms` is from `page.goto` until all `.react-flow__node` elements exist;
`select_ms` is from clicking a node until the inspector is visible;
pan/zoom FPS is measured by a 2-second `requestAnimationFrame` loop while
dispatching wheel and mouse moves every 16 ms.

| Nodes | Edges | Load (ms) | Select inspector (ms) | Pan/zoom frames | Average FPS | Frame p95 (ms) | Frame max (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | 99 | 829.238 | 379.070 | 121 | 60.0 | 16.8 | 16.8 |
| 250 | 249 | 952.031 | 628.588 | 121 | 60.0 | 16.7 | 16.8 |

Without the shell warm-up, the first measured page took 2368.639 ms (100
nodes) and the second 1550.462 ms (250 nodes) in an earlier run; that earlier
run also measured 55.0 and 51.6 FPS under a load average above 20. Both node
counts render and pan at the 60 FPS headless limit with the shell warm. The
click-to-inspector time was 742.452 ms (100 nodes) and 924.111 ms (250 nodes)
in an earlier heavier-load run; it is dominated by client work and CPU
contention rather than canvas frame rate. Raw data:
`benches/results/canvas.json`.

## Binary and web bundle size

Method: `node benches/perf.mjs bundle` on the release build after building the
web bundle with Bun. The binary target is 50 MB.

| Artifact | Bytes | MiB |
| --- | --- | --- |
| Release binary `target/release/ironpipe` | 40,948,904 | 39.05 |
| Web bundle `web/dist` total raw | 1,361,356 | 1.298 |
| Web bundle total gzip -9 | 545,792 | 0.521 |

Largest web files:

| File | Bytes | Gzip bytes |
| --- | --- | --- |
| `assets/index-Bq7LCloS.js` | 1,067,995 | 336,273 |
| `assets/index-R-D6Q4O4.css` | 94,835 | 16,061 |
| `assets/inter-latin-ext-wght-normal-D1UEuuI2.woff2` | 85,164 | 85,176 |
| `assets/inter-latin-wght-normal-B-_oQOMI.woff2` | 48,368 | 48,371 |
| `assets/jetbrains-mono-latin-wght-normal-B9CIFXIH.woff2` | 40,404 | 40,437 |
| `assets/jetbrains-mono-latin-ext-wght-normal-DBQx-q_a.woff2` | 15,196 | 15,219 |

The binary is an unstripped 64-bit ELF PIE executable (`file` output in
`benches/results/bundle.json`); it embeds the 9-file web bundle. Raw data:
`benches/results/bundle.json`.

## Long load test

Method: a fresh server with two published webhook + script workflows alternating
one request per second (0.5 requests/s per path, or 30/min per path, under the
60/min per-path rate limit), for 3,600 seconds. Each request waits for the
full `200` response from `response_mode=last_step`, and every 30 seconds the
script records `/proc/<pid>` RSS, high-water RSS, threads, open file
descriptors, and the database, WAL, and SHM sizes. Command:

```bash
node benches/perf.mjs load --duration=3600 --rate=1 --sample=30 --out=load.json
```

Summary from the final run (`benches/results/load-1h.json`):

| Field | Value |
| --- | --- |
| Duration | 3600.4 s |
| Requests attempted / succeeded | 3536 / 3536 |
| Errors | 0 |
| Request latency min / median / mean / p95 / max | 96.361 / 150.665 / 233.904 / 507.899 / 6120.661 ms |
| RSS first / min / max / last | 24.789 / 19.992 / 29.160 / 28.426 MiB |
| VmHWM | 42,996 KiB (41.988 MiB) throughout |
| Open fds first / min / max / last | 23 / 20 / 23 / 20 |
| Threads observed | 16 to 19 |
| Database + WAL first / last | 469,496 / 20,045,664 bytes |

Sample table (one sample near every five minutes; the full 121-sample table is
in `benches/results/load-1h.json`):

| At (s) | Requests | Errors | RSS (KiB) | HWM (KiB) | Threads | Open fds | DB + WAL (bytes) | WAL (bytes) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0.0 | 0 | 0 | 25384 | 42996 | 19 | 23 | 469496 | 432632 |
| 301.1 | 278 | 0 | 22620 | 42996 | 18 | 22 | 5594832 | 4161232 |
| 600.0 | 577 | 0 | 26140 | 42996 | 18 | 22 | 6958800 | 4161232 |
| 900.9 | 878 | 0 | 28828 | 42996 | 18 | 22 | 8335104 | 4169472 |
| 1200.8 | 1178 | 0 | 29216 | 42996 | 18 | 22 | 9584480 | 4185952 |
| 1500.9 | 1478 | 0 | 29224 | 42996 | 18 | 22 | 10973024 | 4185952 |
| 1800.9 | 1777 | 0 | 29860 | 42996 | 17 | 21 | 12336992 | 4185952 |
| 2100.9 | 2077 | 0 | 29256 | 42996 | 18 | 22 | 13578080 | 4185952 |
| 2400.9 | 2377 | 0 | 29320 | 42996 | 18 | 22 | 14950240 | 4185952 |
| 2700.9 | 2677 | 0 | 29320 | 42996 | 18 | 22 | 16322400 | 4185952 |
| 3003.0 | 2969 | 0 | 28180 | 42996 | 18 | 22 | 17571680 | 4185952 |
| 3300.8 | 3247 | 0 | 27928 | 42996 | 18 | 22 | 18816864 | 4185952 |
| 3600.2 | 3536 | 0 | 29108 | 42996 | 16 | 20 | 20045664 | 4185952 |

Memory is stable: after warm-up RSS stays between 19.992 and 29.160 MiB with
no upward trend (the peak is at 1800.9 s, and the last sample is 28.426 MiB),
VmHWM never changes from 42,996 KiB, and open fds stay between 20 and 23 with
no growth. The database grows linearly because each run is stored (about 5.5
KiB per run including the WAL over the hour), which is expected with the
default 30-day retention and no deletion during the test. Request p95 and
maximum latency show the same slow tail as the baseline webhook measurements
(maximum 6120.661 ms from shared-disk `fsync` stalls). The per-request latency
array is not stored in `benches/results/load-1h.json` to keep the file small;
the summary statistics above come from all 3,536 requests. An early version of
the script had a formatting bug that corrupted sorted raw values; it was
fixed after the load run; the load summary was reduced to the summary
statistics above, which were computed correctly by the summary function.

## Profiling and proposed fixes

Profiling was done before changing anything. `strace -f -c -w` around a server
handling setup, one publish, and 10 warm webhook requests recorded 87 `fsync`
calls taking 6.289840 s in total (72.3 ms per call under `strace` and the
shared load). A separate 100-call direct `fsync` benchmark on the data
filesystem measured a 12.27 ms minimum, 16.83 ms median, 52.58 ms p95, and
410.69 ms maximum. Every step save and status change runs in its own SQLite
write transaction with `BEGIN IMMEDIATE` and commits in WAL mode, so each
commit waits for one `fsync`:

- a two-step webhook run (`hook`, `js`) performs 7 commits: create run, running
  status, start and end of each of the 2 steps, final status;
- a three-step manual run (`start`, `js`, `done`) performs 9 commits.

The webhook baseline median of 137.194 ms is explained by those 7 commits
times the measured disk `fsync` time plus scheduling; the slow tail (up to
2,037.8 ms) is disk stalls. A temporary, uncommitted experiment changed only
`crates/store/src/lib.rs:78` from `SqliteSynchronous::Full` to
`SqliteSynchronous::Normal` and rebuilt the same tree. The measured effect:

| Measurement | Baseline `Full` | Temporary `Normal` |
| --- | --- | --- |
| Webhook + script median (20 calls) | 137.194 ms | 9.653 ms |
| Webhook min / max | 112.558 / 626.387 ms | 6.428 / 15.004 ms |
| First webhook call | 230.258 ms | 28.104 ms |
| Sequential runs per second | 4.11 (50 runs) | 26.09 (20 runs) |
| Concurrent runs per second (20 workers) | 5.42 (200 runs) | 94.74 (50 runs) |
| 10,000-item run wall | 1134.893 ms | 1034.1 / 863.7 ms (profile variants) |

The experiment was reverted and the baseline binary rebuilt before the final
measurements and the long load test; no production source file is changed in
this branch. The temporary experiment's raw outputs were not kept; the table
above records the values captured during the experiment. Baseline outputs for
the final runs are in `benches/results/`.

The same temporary `Normal` build was used to profile 10,000-item manual runs
with the script step varied:

| Variant (10,000 input items) | Client wall (ms) | Trigger step (ms) | Script step (ms) |
| --- | --- | --- | --- |
| Trigger only, no script | 896.1 | 182 | not present |
| Script returns `[]` | 821.9 | 107 | 80 |
| Script returns `$items` unchanged | 1034.1 | 282 | 221 |
| Script filters and maps to 5,000 items | 863.7 | 135 | 147 |

Large-item time scales linearly with item count and is spread across JSON
conversion, redaction/cloning of the full input and output on both the running
and final step saves, and SQLite writes. `GET /api/runs/{id}` also decodes all
step input and output through `store.load_run` at
`crates/server/src/routes/runs.rs:399-403` just to return step summaries;
fetching that detail after a 10,000-item run took 93.461 ms in the final
measurement (56.335 ms in an earlier run), and polling it repeatedly while the
run was active slowed the server noticeably. These are observations for follow-up, with no production
change applied here.

### Proposed fix 1: store synchronous mode

- File: `crates/store/src/lib.rs:78`.
- Problem: `SqliteSynchronous::Full` makes every SQLite commit wait for a
  storage flush. A webhook with one script step commits 7 times, so the
  measured 16.83 ms median `fsync` alone exceeds the 15 ms webhook target;
  measured webhook median is 137.194 ms and runs per second are 4.11
  sequential / 5.42 concurrent.
- Expected fix: change `SqliteSynchronous::Full` to `SqliteSynchronous::Normal`
  (or another explicitly approved durability setting). In WAL mode this keeps
  database consistency and app-crash recovery, while a power loss may lose the
  last committed transactions. The temporary experiment measured a 9.653 ms
  webhook median and 26.09 sequential / 94.74 concurrent runs per second.
- Reason not applied: the file is outside this task's ownership and the change
  alters the durability tradeoff, so it needs orchestrator approval.

### Proposed fix 2: summary-only run detail read

- File: `crates/server/src/routes/runs.rs:399-403`.
- Problem: `get_run` calls `store.load_run`, which decodes every step's full
  `input` and `output` JSON, even though the response omits that data. On a
  10,000-item run, the detail fetch took 93.461 ms and polling it slowed runs.
- Expected fix: add a summary-only run read (steps without `input`/`output`
  JSON, or a dedicated `load_run_summary`/query) and use it in `get_run`;
  exposing it through `ironpipe-core`'s `RunStore` trait requires orchestrator
  approval for the public contract.

### Other profiling observation

`crates/engine/src/executor.rs:1312-1313` and the closure at
`crates/engine/src/executor.rs:1298-1323` clone and deep-redact the whole input
and output on both the running and final `save_step` records (redaction at
`crates/engine/src/context.rs:139-143` clones even when no secrets were
learned). For 10,000 items this is measurable CPU and allocation pressure but
was not isolated with a separate benchmark, so no fix is proposed in this
task beyond noting it.

## Benchmark check

`benches/` is a self-contained Rust crate with its own `[workspace]` in
`benches/Cargo.toml`, separate from the root workspace `members = ["crates/*"]`.
It has one small binary, `ironpipe-bench`, that starts the release binary on a
temporary data directory and checks for large regressions; it exits non-zero
when a limit fails.

```bash
cargo run --release --manifest-path benches/Cargo.toml --offline
```

The limits are deliberately loose (calibrated against a shared noisy machine)
so that only large slowdowns fail; the stricter product targets are in the
table at the top. Current limits:

| Check | Limit | Result in the final check |
| --- | --- | --- |
| Startup cold median (3 fresh data dirs) | 1500 ms | 183.2 ms (raw `[374.8, 155.3, 183.2]`) |
| Idle RSS after setup | 120 MiB | 21.7 MiB |
| Webhook + script median (10 calls) | 500 ms | 111.0 ms |
| 1,000-item run wall (POST to terminal) | 10,000 ms | 405.5 ms |
| Release binary size | 60 MiB | 39.1 MiB |

The check's raw output is committed at `benches/results/bench-check.txt`; it
passed on the final baseline build. The crate also has unit tests for median,
chunked HTTP decoding, and session cookie parsing; `cargo test --manifest-path
benches/Cargo.toml --offline`, `cargo clippy --manifest-path
benches/Cargo.toml --all-targets -- -D warnings`, and formatting checks pass.
