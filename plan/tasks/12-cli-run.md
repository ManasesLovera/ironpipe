# Task 12: Offline command line

Run and validate workflow files without a server.

| Field | Value |
| --- | --- |
| Branch | `feat/12-cli-run` |
| Wave | 4 |
| Depends on | [03](03-script-engine.md), [04](04-sqlite-store.md), [05](05-engine.md), [06](06-logic-nodes.md), [07](07-script-node.md), [08](08-http-node.md) |
| Unblocks | [30](30-e2e.md), [34](34-operations.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/cli/src/{main,args,run,validate,nodes,output}.rs`, `crates/cli/tests/offline/**`, `examples/{hello,branching,http}.json`

## Build

- `ironpipe run <file>` with `--input`, `--trigger`, `--json`, and `--timeout`.
- `ironpipe validate <file>` and `ironpipe nodes`, both with `--json`.
- Use an in-memory database unless `--data-dir` is set.
- Read credentials for offline runs from a file or environment variables, never from arguments.
- Print step progress, item counts, and durations. Send results to stdout and logs to stderr.
- Define exit codes for success, failed run, invalid workflow, and wrong usage.
- Cancel cleanly on `Ctrl+C`.
- Fail with a clear message if a workflow needs to wait or needs a server.
- Register the `serve`, `reset-password`, `backup`, `restore`, and `doctor` commands, calling the stub modules that tasks 13 and 34 fill in.

## Acceptance

- End-to-end command tests cover every exit code.
- `--json` output has a documented, stable shape.
- All three examples pass validation, and the first two run offline.
- Everything in the definition of done in `plan/README.md` is met.
