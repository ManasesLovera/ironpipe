# Quick start

This page takes you from a checkout to a published workflow. For
offline checks without a server, see [Command line](cli.md).

## 1. Build ironpipe

You need Rust through [rustup](https://rustup.rs/) (the pinned version
is in `rust-toolchain.toml`), a C compiler for QuickJS and SQLite, and
[`just`](https://github.com/casey/just). Building the editor also needs
[Bun](https://bun.sh/) 1.3.14 or later and Node.js 24 for the web unit
tests.

```bash
just build
```

This builds the editor and the release binary at
`target/release/ironpipe`. To build only the binary without the editor,
run:

```bash
cargo build --release --locked -p ironpipe-cli
```

Check that it starts:

```bash
./target/release/ironpipe --version
```

## 2. Start the server

```bash
./target/release/ironpipe serve --data-dir ./ironpipe-data
```

The server listens on `127.0.0.1:7878` by default and prints its address
on startup. Open <http://localhost:7878> in a browser.

When listening on a non-loopback address, ironpipe prints a setup code
on every start. Enter that code on the setup page along with the owner
password and timezone. On loopback the code is not required.

The database and encryption key live in the data directory. Keep the
key safe: saved credentials cannot be decrypted without it. See
[Operations](../operations.md) for backups, upgrades, and reverse
proxies.

## 3. Create a workflow

The first screen offers these entry points:

- **Blank** creates an empty workflow with a manual trigger.
- **Import file** accepts an exported ironpipe JSON file.
- **Examples** creates a draft from a bundled template included with the
  editor.

The repository's [`examples/`](../../examples/) folder contains workflow
files you can validate or import. Import one with **Import file**, for
example `examples/support-chatbot.json`.

After importing a workflow that needs credentials, the dialog lists the
credential types to connect. Open **Settings**, then **Credentials**, to
add them. Steps that reference a credential keep its ID; choose the
new credential in the step settings.

## 4. Test and publish

Select **Test run** to run the draft from a chosen trigger. Manual and
webhook triggers accept test input. Live triggers such as schedules,
forms, and Telegram pollers only start when a version is published.

Select **Publish** to name and publish a version. Publishing validates
the workflow and activates its triggers: webhooks under `/hook/{path}`,
forms under `/form/{path}`, chats under `/chat/{path}`, schedules,
Telegram pollers, and error workflows.

## 5. Run a workflow offline

Validate and run the bundled examples without a server:

```bash
./target/release/ironpipe validate examples/hello.json
./target/release/ironpipe run examples/hello.json \
  --input '{"name":"Ada"}'
```

Sample output:

```text
{"greeting":"Hello, Ada!","name":"Ada"}
```

`ironpipe run` starts at a manual trigger and uses an in-memory database
unless `--data-dir` is given. Workflows with only non-manual triggers,
or steps that wait or run another workflow, need the server. See the
[CLI reference](cli.md) for inputs, credentials, JSON output, and exit
codes.

## Next steps

- Read [Concepts](concepts.md) for items, runs, and step statuses.
- Learn [Expressions](expressions.md) and [Scripts](scripts.md).
- Browse the [examples](examples.md) and the generated
  [step reference](../reference/steps.md).
