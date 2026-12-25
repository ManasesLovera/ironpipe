# Task 32: Performance and resource limits

Measure the app and fix real bottlenecks.

| Field | Value |
| --- | --- |
| Branch | `perf/32-performance` |
| Wave | 9 |
| Depends on | [30](30-e2e.md) |
| Unblocks | [35](35-packaging.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`benches/**`, `docs/performance.md`; fixes in other files after orchestrator approval

## Build

- Measure startup, idle memory, webhook response time, runs per second, large item lists, canvas speed, and binary and web bundle size.
- Compare the webhook with a JavaScript step against the n8n numbers in `RESEARCH.md`. Measure both again on the same machine if n8n is still available.
- Run a load test for an hour, looking for growing memory, open files, or database size.
- Profile before optimizing. Keep only changes with a measured benefit.
- Add a small benchmark check that detects large slowdowns.

## Acceptance

- Targets: idle memory under 60 MB, webhook with script under 15 ms median, startup under 500 ms, and binary under 50 MB. Report honestly if one is missed.
- Memory is stable during the long test.
- Results include hardware, versions, commands, and raw numbers.
- Everything in the definition of done in `plan/README.md` is met.
