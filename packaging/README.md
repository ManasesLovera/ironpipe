# Packaging and deployment

This directory holds the release packaging files. User-facing operations
such as backups, upgrades, and reverse proxies remain in
[`docs/operations.md`](../docs/operations.md).

## Release archives

The release workflow builds one archive per target, named
`ironpipe-<version>-<target>.tar.gz` (`.zip` on Windows). Each archive
contains the `ironpipe` binary with the web editor embedded, `LICENSE-MIT`,
`LICENSE-APACHE`, and `README.md`.

| Target | Format | Local test status |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` | tar.gz | Tested on Linux x86-64 |
| `aarch64-unknown-linux-gnu` | tar.gz | Untested; workflow only |
| `aarch64-apple-darwin` | tar.gz | Untested; workflow only |
| `x86_64-apple-darwin` | tar.gz | Untested; workflow only |
| `x86_64-pc-windows-msvc` | zip | Untested; workflow only |

The binary is self-contained apart from the C runtime of its target (glibc on
Linux). Windows ARM64 is not built. The container image is built and tested
for `linux/amd64` only; an ARM64 container image is not built.

To build and check the binary locally:

```bash
just build
node packaging/smoke-binary.mjs --binary target/release/ironpipe
```

To also check an upgrade from a database created by an earlier build:

```bash
node packaging/smoke-binary.mjs --binary target/release/ironpipe \
  --upgrade-from /path/to/earlier/ironpipe
```

The upgrade check creates a data directory with the earlier binary, completes
setup and a run, then opens the same directory with the new binary and
verifies that setup is not repeated and that the workflow and run history
still work. Pending schema migrations take a pre-migration snapshot in
`data_dir/backups/` before changing the database.

## Container image

`Dockerfile` builds the web editor with Bun, builds a static musl binary in
an Alpine Rust builder, and copies it into a small Alpine runtime image. The
image runs as non-root user `10001:10001`, declares the data volume
`/var/lib/ironpipe`, exposes port `7878`, installs CA certificates for
outbound HTTPS, and defines a `HEALTHCHECK` against `/healthz`.

```bash
docker build -t ironpipe:0.1.0 .
docker volume create ironpipe-data
docker run -d --name ironpipe \
  -p 127.0.0.1:7878:7878 \
  -e IRONPIPE_PUBLIC_URL=http://localhost:7878 \
  -v ironpipe-data:/var/lib/ironpipe \
  ironpipe:0.1.0
docker logs ironpipe
```

The container listens on `0.0.0.0:7878`, so the first-run setup page asks for
the setup code printed in `docker logs ironpipe` (`Setup code: ...`). A new
code is printed on every start. Open <http://localhost:7878>, enter the code,
the owner password, and the timezone.

The data directory holds `ironpipe.db`, `key`, WAL sidecars, and
`backups/`. To replace the container with a new image, keep the same volume:

```bash
docker rm -f ironpipe
docker run -d --name ironpipe \
  -p 127.0.0.1:7878:7878 \
  -e IRONPIPE_PUBLIC_URL=http://localhost:7878 \
  -v ironpipe-data:/var/lib/ironpipe \
  ironpipe:0.1.0
```

With a bind mount instead of a named volume, make the host directory owned by
`10001:10001` and mode `0700`. Run the container test with:

```bash
node packaging/smoke-container.mjs --image ironpipe:0.1.0
```

## systemd service

`packaging/systemd/ironpipe.service` runs `ironpipe serve` as the `ironpipe`
system user with `/var/lib/ironpipe` as its state directory and
`/etc/ironpipe/ironpipe.env` as an optional environment file.

```bash
sudo useradd --system --home-dir /var/lib/ironpipe --shell /usr/sbin/nologin ironpipe
sudo install -m 0755 ironpipe /usr/local/bin/ironpipe
sudo install -D -m 0644 packaging/systemd/ironpipe.service /etc/systemd/system/ironpipe.service
sudo install -D -m 0600 packaging/systemd/ironpipe.env.example /etc/ironpipe/ironpipe.env
sudo systemctl daemon-reload
sudo systemctl enable --now ironpipe
```

The sample environment file lists every supported `IRONPIPE_*` variable.
Set `IRONPIPE_PUBLIC_URL` to the address users and webhooks reach. The unit
listens on `127.0.0.1:7878` by default; put a reverse proxy in front of it or
set `IRONPIPE_LISTEN=0.0.0.0:7878`. When listening on a non-loopback address,
the setup code appears in `journalctl -u ironpipe` on every start.

The unit uses `StateDirectory=ironpipe` (mode `0700`, `UMask=0077`) and
sandboxing: `NoNewPrivileges`, `ProtectSystem=strict`, `ProtectHome`,
`PrivateTmp`, `PrivateDevices`, `ProtectKernel*`, `ProtectClock`,
`ProtectHostname`, `ProtectProc=invisible`, `ProcSubset=pid`,
`RestrictAddressFamilies`, `RestrictNamespaces`, `RestrictRealtime`,
`RestrictSUIDSGID`, `LockPersonality`, `MemoryDenyWriteExecute`,
`SystemCallFilter=@system-service`, and an empty capability set. The data
directory is the only writable path. Check the unit syntax with:

```bash
systemd-analyze verify packaging/systemd/ironpipe.service
```

The unit has not been started under a real systemd on the development
machine; only its syntax and directives were verified.

## Release workflow

`.github/workflows/release.yml` starts only from a manual
`workflow_dispatch` or from pushing a `v*` tag. A tag must match the
`Cargo.toml` workspace version (`v0.1.0` for `0.1.0`). The workflow has
read-only permissions and never creates a release, pushes an image, or
uploads to a package registry. It produces workflow artifacts for a
maintainer to review and publish by hand:

- five platform archives from the build matrix;
- a CycloneDX 1.5 SBOM for all Rust crates and runtime web packages;
- a third-party license notices file with bundled font licenses and license
  texts;
- a `sha256sum`-format checksums file covering the archives, SBOM, and
  notices;
- a container image build and a container smoke test that starts from
  nothing, completes setup, runs a workflow, and replaces the container
  while keeping the data volume.

The copyright notice line in `LICENSE-MIT` and the version in `Cargo.toml`
are the only project-specific license and version fields to update for a
release.

## SBOM and license notices

Generate the SBOM and third-party license notices locally with:

```bash
bun install --frozen-lockfile
cargo fetch --locked
node packaging/generate-materials.mjs --out dist --version 0.1.0
```

`packaging/generate-materials.mjs` reads `cargo metadata`, `Cargo.lock`,
`bun.lock`, installed `node_modules` package manifests, crate and package
license files, and `web/public/licenses`. It writes
`ironpipe-<version>-sbom.cdx.json` and
`ironpipe-<version>-third-party-licenses.txt`. The notices list every
third-party Rust crate and runtime web package, their declared licenses, the
bundled font licenses, and the deduplicated license texts. Components whose
archives shipped no license file are listed with their declared license and
repository in the SBOM.

## License

ironpipe is licensed under either Apache License 2.0 or the MIT license, at
your option (`MIT OR Apache-2.0`). See [`LICENSE-MIT`](../LICENSE-MIT) and
[`LICENSE-APACHE`](../LICENSE-APACHE).
