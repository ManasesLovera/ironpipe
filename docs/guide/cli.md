# Command line

The `ironpipe` binary serves the app, runs checks or workflows offline,
and manages the data directory. Run `ironpipe --help` for the command
list and `ironpipe COMMAND --help` for flags.

```bash
./target/release/ironpipe --version
./target/release/ironpipe --help
```

## Exit codes

- `0`: success.
- `1`: the run failed, timed out, or needs a wait or the server.
- `2`: wrong usage, including bad flags, `--input`, or `--trigger`.
- `3`: invalid workflow file: missing, unreadable, malformed, or invalid.
- `4`: another local error, such as a credentials file, database, or
  output failure.
- `130`: cancelled with Ctrl+C.

With `--json`, the command prints one JSON document on stdout; logs and
progress go to stderr. Every JSON document has `"format": 1`.

## `ironpipe validate`

```bash
ironpipe validate FILE [--json]
```

Validates a workflow file without running it. `--json` prints
`{ format, ok, file, name, errors, warnings }`; otherwise it prints a
short line on success and errors on stderr.

```bash
ironpipe validate examples/hello.json --json
```

## `ironpipe run`

```bash
ironpipe run FILE [--input JSON] [--trigger ID] [--json]
  [--timeout MS] [--data-dir DIR] [--credentials FILE]
```

Runs a workflow file offline. Without `--data-dir` it uses an in-memory
database and leaves no files behind. With `--data-dir`, it stores runs in
`DIR/ironpipe.db`.

Runs start at a manual trigger. Without `--trigger`, the only manual
trigger is used; `--trigger` chooses one when there are several.
`--input` takes a JSON object, an array of objects, or `@FILE`; without
it the trigger receives one empty object item. `--timeout` overrides the
run timeout in milliseconds (0 disables it).

A workflow that only has non-manual triggers, a step that waits, a
Respond step, or a Run workflow step needs `ironpipe serve` and exits 1
with a message saying so.

Output goes to stdout as one JSON object per output item. Progress, step
logs, and errors go to stderr. With `--json`, stdout gets one document:
`{ format, ok, status, exit_code, run, error }`, where `status` is
`success`, `failed`, `cancelled`, `invalid`, or `error`, and `run` has
`id`, `status`, `duration_ms`, `output`, `steps`, and `error`.

```bash
ironpipe run examples/hello.json --input '{"name":"Ada"}'
ironpipe run examples/hello.json --input '{"name":"Ada"}' --json
ironpipe run examples/branching.json --input '{"urgent":true}'
```

### Offline credentials

Secrets are never accepted as command arguments. Supply them in a JSON
file or environment variables. A credentials file, with
`--credentials FILE` or `IRONPIPE_CREDENTIALS_FILE`:

```json
{
  "api": { "type": "bearer", "fields": { "token": "..." } }
}
```

Or environment variables for a credential reference `<NAME>`:

```bash
IRONPIPE_CREDENTIAL_API_TYPE=bearer
IRONPIPE_CREDENTIAL_API_TOKEN=...
```

`<NAME>` is upper-case, with non-alphanumeric characters replaced by
underscores. Fields are the credential field names: `TOKEN`,
`USERNAME`, `PASSWORD`, `NAME`, `VALUE`, `BASE_URL`, or `API_KEY`.

## `ironpipe nodes`

```bash
ironpipe nodes [--json]
```

Lists the registered step types. `--json` prints
`{ format, nodes }` with each descriptor's type, version, name,
description, group, icon, inputs, params, and `safe_to_repeat`. The
generated [step reference](../reference/steps.md) is built from this
output.

## `ironpipe serve`

```bash
ironpipe serve [--config FILE] [--listen ADDR] [--public-url URL]
  [--data-dir DIR] [--max-concurrent-runs N] [--run-retention-days DAYS]
  [--max-body-bytes BYTES] [--block-private-networks [BOOL]]
```

Starts the HTTP server and background services. Values come from flags,
then `IRONPIPE_*` variables, then `ironpipe.toml`, then defaults. The
exception: `public_url`, `max_concurrent_runs`, and `run_retention_days`
saved in Settings override all of these when the server starts. The
startup line shows the public URL in effect, and a warning appears when a
saved URL replaces `--public-url`.

Defaults are `127.0.0.1:7878` for `listen`,
`http://localhost:7878` for `public_url`, 20 concurrent runs, 30
retention days, a 5 MiB body limit, and private networks allowed.

Configuration environment variables are `IRONPIPE_LISTEN`,
`IRONPIPE_PUBLIC_URL`, `IRONPIPE_DATA_DIR`,
`IRONPIPE_MAX_CONCURRENT_RUNS`, `IRONPIPE_RUN_RETENTION_DAYS`,
`IRONPIPE_MAX_BODY_BYTES`, and
`IRONPIPE_HTTP_BLOCK_PRIVATE_NETWORKS`. `IRONPIPE_KEY` supplies the
encryption key instead of the key file. Logging uses
`IRONPIPE_LOG_LEVEL` (or `RUST_LOG`) and `IRONPIPE_LOG_FORMAT=json`.
`IRONPIPE_METRICS_ENABLED` toggles `/metrics`.

When listening on a non-loopback address, the server prints a setup code
that is required on the setup page. On loopback the setup page needs no
code. `public_url` must not contain a path.

```bash
ironpipe serve --data-dir ./ironpipe-data
```

## `ironpipe reset-password`

```bash
ironpipe reset-password [--config FILE] [--data-dir DIR]
  [--password-stdin]
```

Sets a new owner password and signs out all browser sessions. The
workspace must be set up first. Without `--password-stdin` it prompts
twice on the terminal. With `--password-stdin` it reads one line from
standard input.

```bash
printf '%s\n' 'new correct horse battery' | \
  ironpipe reset-password --data-dir ./ironpipe-data --password-stdin
```

Stop the server first so its sessions are not reused.

## `ironpipe backup`, `restore`, and `doctor`

```bash
ironpipe backup DIR [--config FILE] [--data-dir DIR] [--include-key]
ironpipe restore SOURCE [--config FILE] [--data-dir DIR] [--yes]
ironpipe doctor [--config FILE] [--data-dir DIR]
```

- `backup` writes an online, consistent copy of the database into a new
  or empty destination. Add `--include-key` to also copy the encryption
  key; ironpipe prints a warning because the backup can then decrypt
  credentials.
- `restore` is offline: stop the server first. It replaces the database
  after verifying the backup, and asks before overwriting unless `--yes`
  is passed. A missing or mismatched key stops the restore before data
  is touched.
- `doctor` checks configuration, permissions, database health, key
  match, and disk space, and exits non-zero on failures.

See [Operations](../operations.md) for backup schedules, moving servers,
and disaster recovery.

```bash
ironpipe backup ./backup --data-dir ./ironpipe-data
ironpipe restore ./backup --data-dir ./ironpipe-data --yes
ironpipe doctor --data-dir ./ironpipe-data
```
