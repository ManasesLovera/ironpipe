# Task 35: Packaging and release files

Make ironpipe easy to install.

| Field | Value |
| --- | --- |
| Branch | `build/35-packaging` |
| Wave | 10 |
| Depends on | [31](31-security.md), [32](32-performance.md), [33](33-examples-docs.md), [34](34-operations.md) |
| Unblocks | [36](36-acceptance.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`packaging/**`, `Dockerfile`, `.dockerignore`, `.github/workflows/release.yml`, `CHANGELOG.md`

## Build

- Build single binaries with the embedded editor for Linux on x86-64 and ARM64, macOS, and Windows where supported.
- Create a small container image that runs without root and has a health check and a data volume.
- Add a systemd service with sandboxing options.
- Generate checksums, a software bill of materials, and third-party license notices.
- Write a release workflow that starts only by hand or from a tag.
- Ask the user to choose a license before adding a license file.
- Do not publish anything.

## Acceptance

- The Linux binary and container start from nothing and complete setup.
- Data survives replacing the container.
- An upgrade from a database created by an earlier build works.
- Platforms that could not be tested are listed as untested.
- Everything in the definition of done in `plan/README.md` is met.
