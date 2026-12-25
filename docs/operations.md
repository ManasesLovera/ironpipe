# Operations

ironpipe keeps everything in one data directory: the encrypted SQLite database
`ironpipe.db`, the encryption key file `key`, and the `backups/` directory with
automatic pre-migration snapshots. This guide covers upgrades, backups,
restores, retention, monitoring, reverse proxies, moving servers, and disaster
recovery.

## Data directory layout

| Path | Purpose |
| --- | --- |
| `ironpipe.db` | SQLite database in WAL mode, mode `0600` |
| `ironpipe.db-wal`, `ironpipe.db-shm` | SQLite WAL files while the server runs, mode `0600` |
| `key` | 32-byte encryption key as 64 hex digits, mode `0600` |
| `backups/pre-migration-*.db` | Up to five automatic snapshots taken before schema migrations, mode `0600` |

The directory itself should be mode `0700`. `IRONPIPE_KEY` can supply the key
from the environment instead of the key file; it takes precedence over the
file. Keep one copy of the key safe: without it, saved credentials cannot be
decrypted.

## Upgrades

1. Take a manual backup before replacing the binary:

   ```bash
   ironpipe backup /var/backups/ironpipe-before-upgrade
   ```

   The backup is online and consistent while the server runs.

2. Stop the server, replace the binary, and start it again.
3. When the new version has pending migrations, the server automatically takes
   a consistent snapshot in `data_dir/backups/` before migrating. The newest
   five pre-migration backups are kept. If the migration fails, the server does
   not start and the database is left as it was.
4. Run `ironpipe doctor` to confirm configuration, permissions, database health,
   the key match, and disk space.

Downgrades are refused: a database created by a newer schema version is not
opened by an older binary. To recover from a failed upgrade, stop the server,
restore the backup taken before the upgrade, and start the previous binary.

## Backups

### Creating a backup

```bash
ironpipe backup /var/backups/ironpipe-2026-12-25
```

Options:

| Flag | Meaning |
| --- | --- |
| `--config FILE` | Path to `ironpipe.toml` instead of the default in this directory |
| `--data-dir DIR` | Data directory to back up |
| `--include-key` | Also copy the encryption key into the backup |

The destination must be new or empty. The backup contains `ironpipe.db` and,
only with `--include-key`, a `key` file. By default the key is not included. A
backup without the key restores on a server that already has the matching key
file or `IRONPIPE_KEY`.

```text
Warning: this backup includes the encryption key. Anyone with the backup and
key can decrypt its credentials. Store it with private permissions.
```

The command prints that warning when `--include-key` is passed. Protect
backups that include the key like the live data directory, and store copies
off the machine.

### Restoring a backup

Stop the server first. Restore is offline: it replaces `ironpipe.db` and
removes old WAL sidecars.

```bash
ironpipe restore /var/backups/ironpipe-2026-12-25
```

If the data directory already has a database, `restore` asks for confirmation:

```text
This will overwrite the existing ironpipe database. Type 'yes' to continue:
```

Pass `--yes` for non-interactive runs. Without `yes` or `--yes`, the restore
refuses and changes nothing. The backup is copied to a private staging
directory, its integrity and schema are checked, and its key is verified
against the database before the existing database is replaced. A missing or
mismatched key stops the restore before any data is touched.

Restore options:

| Flag | Meaning |
| --- | --- |
| `--config FILE` | Path to `ironpipe.toml` instead of the default in this directory |
| `--data-dir DIR` | Data directory to restore into |
| `--yes` | Overwrite existing data without asking |

After restoring, run `ironpipe doctor` and start the server.

## Retention

`run_retention_days` controls how long finished runs and their steps are kept.
The default is 30 days. The value can be set in `ironpipe.toml`, with
`IRONPIPE_RUN_RETENTION_DAYS`, or through the settings API; the settings API
value takes effect on the next retention pass.

The retention service runs at startup and every hour. It deletes runs that
ended before the cutoff in batches of 200, pausing briefly between batches so
active runs keep progressing. Queued, running, and waiting runs have no end
time and are never deleted. A retention pass logs one structured line with the
number deleted, batches, and retention period.

If the system clock jumps forward by more than two intervals or backwards
between passes, that pass is skipped and retried at the next interval, so a
clock correction cannot delete a large group of runs at once.

## Monitoring

### Structured logs

The server writes logs to standard error. Set the level with
`IRONPIPE_LOG_LEVEL` or `RUST_LOG` (for example `info`, `debug`, or
`ironpipe_server=debug`); the default is `info`. Set
`IRONPIPE_LOG_FORMAT=json` for one JSON object per line, or leave it as text.

Log lines carry structured fields such as `run`, `step`, `error`,
`retention_days`, and `deleted`. They never contain workflow data, run input or
output, variable values, or secret values. A known secret is redacted from
saved step data before it is written.

### Metrics

The Prometheus metrics route is off by default. Turn it on with the
`metrics_enabled` boolean setting or `IRONPIPE_METRICS_ENABLED=true`; set
`IRONPIPE_METRICS_ENABLED=false` to disable it again. When off, `/metrics`
answers `404`.

```bash
curl --silent http://127.0.0.1:7878/metrics
```

| Metric | Meaning |
| --- | --- |
| `ironpipe_info{version="..."}` | Build version |
| `ironpipe_uptime_seconds` | Seconds since the process started |
| `ironpipe_database_bytes` | Size of `ironpipe.db` in bytes |
| `ironpipe_run_retention_days` | Retention period in days |
| `ironpipe_max_concurrent_runs` | Configured run concurrency limit |
| `ironpipe_runs{status="..."}` | Stored runs by status |
| `ironpipe_retention_deleted_total` | Finished runs deleted by retention |

Metrics contain only counts, sizes, and configuration numbers. They do not
include workflow names, IDs, run data, variable values, or secrets. `/metrics`
is not under `/api`, so it needs no session; bind the server to `127.0.0.1` and
proxy it only where your monitoring can reach it.

## Reverse proxies

The server listens on `127.0.0.1:7878` by default. Put a reverse proxy in front
for TLS, and set `public_url` to the external HTTPS URL so cookies carry
`Secure`, redirects and resume links use the public host, and origin checks
match the browser. Do not add a path prefix: `public_url` must not include a
path.

Caddy example:

```text
flows.example.com {
    reverse_proxy 127.0.0.1:7878 {
        flush_interval -1
    }
}
```

Nginx example:

```nginx
server {
    listen 443 ssl http2;
    server_name flows.example.com;

    location / {
        proxy_pass http://127.0.0.1:7878;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_buffering off;
        proxy_request_buffering off;
        proxy_read_timeout 1h;
    }
}
```

Proxy notes:

- Disable response buffering for run event streams (server-sent events), or
  live run updates arrive in bursts.
- Raise the read timeout for long waits and streaming AI responses.
- Match the proxy request body limit to `max_body_bytes`; the default is 5 MiB.
- Forward the original `Host` and leave `Origin` untouched; cookie requests
  that change data are accepted only from the `public_url` origin.
- Do not expose `ironpipe.db`, the `key` file, or the data directory through
  the web server. Only the HTTP port should be reachable.
- Bind the server only on loopback or a private network; use the setup code
  printed in the terminal when binding a non-local address.

## Moving servers

1. Stop workflows or wait for active runs, then stop the old server.
2. Take a backup that includes the key:

   ```bash
   ironpipe backup /var/backups/ironpipe-move --include-key
   ```

3. Copy the backup to the new machine and protect it. If the server uses
   `IRONPIPE_KEY`, move that value through your secret manager instead of
   `--include-key`.
4. Install the same version of the binary on the new machine, then restore
   into its data directory:

   ```bash
   ironpipe restore /var/backups/ironpipe-move --data-dir /var/lib/ironpipe --yes
   ```

5. Set `public_url`, `listen`, and any `IRONPIPE_*` values for the new host.
6. Run `ironpipe doctor --data-dir /var/lib/ironpipe`, start the server, and
   verify a manual run, a resume link, and login.

## Disaster recovery

### Database lost or corrupt

1. Stop the server.
2. Run `ironpipe doctor` to see the reported problem.
3. Restore the newest backup with `restore`, confirming the overwrite.
4. Run `doctor` again and start the server.

### Encryption key lost

The database's stored key check will refuse the wrong key, and saved
credentials cannot be decrypted without the original key. Restore a backup that
includes the key, set the original `IRONPIPE_KEY`, or restore the `key` file.
After the server starts, re-enter credentials that can no longer be decrypted.

### Runs interrupted by a crash

On startup the engine resumes queued runs and runs that were running. A step
that was in progress is repeated only when it is safe to repeat; otherwise the
run fails with an `interrupted` error instead of risking a duplicate message or
payment. Waiting runs stay waiting and resume from their timers or links.

### Disk full

The server refuses writes when the disk is full. `ironpipe doctor` fails below
32 MiB and warns below 512 MiB. Free space, move the data directory to a larger
volume using the moving-servers steps, and check old backups. Backups are
self-contained files and can be copied off the machine and removed locally.
