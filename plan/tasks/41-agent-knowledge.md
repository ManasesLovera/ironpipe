# Task 41: Agent knowledge conversion and chunking

Turn Markdown, text, CSV, Word, and Excel files into Markdown and split them into chunks.

| Field | Value |
| --- | --- |
| Branch | `feat/41-agent-knowledge` |
| Wave | 13 |
| Depends on | 39 |
| Unblocks | 42 |

Read `plan/README.md`, `plan/AGENTS.md` ("Agent scope", "Storage", and the
"Knowledge uploads" part of "HTTP API"), and the workspace manifest before starting.

## Owned files

`crates/knowledge/**`, `Cargo.toml` and `Cargo.lock` (only to add the new workspace
member dependency lines and the crates below), `plan/ARCHITECTURE.md` (only if the
workspace dependency table needs a line; report it)

Do not edit server, web, other crates, or other plan files.

## Build

- **New crate:** Add `crates/knowledge` with package name `ironpipe-knowledge` and
  workspace dependency entries. It is a pure library (no server, store, or core
  dependency). Add the minimum versions of `zip` and `quick-xml` needed for Office
  files; report them in the summary. `Cargo.lock` is committed.
- **Public API:** Provide doc-commented functions:
  - `convert(filename: &str, bytes: &[u8]) -> Result<Converted, KnowledgeError>`
    returning the Markdown text and a short format label (`markdown`, `text`, `csv`,
    `docx`, `xlsx`).
  - `chunk(markdown: &str) -> Vec<String>` splitting into 1,000-character chunks
    with 100 characters of overlap, preferring paragraph breaks, then lines, then
    sentence ends, then spaces, never splitting a UTF-8 character, never returning
    empty chunks, and terminating on short input.
  - An error enum with user-facing messages, no paths beyond the file name, and no
    panics on malformed input.
- **Plain formats:** `.md` and `.markdown` are returned as UTF-8 text with a leading
  BOM removed. `.txt` is validated UTF-8 and returned as text. Invalid UTF-8 returns
  a clear error.
- **CSV:** Parse RFC 4180 quoting, escaped quotes, embedded commas, and embedded
  newlines into a Markdown table. Escape pipes and newlines inside cells; use the
  first row as the header; if rows have different lengths pad or trim to the widest
  row; an empty file returns empty Markdown.
- **Word (`.docx`):** Read the ZIP safely: reject bad archives, missing
  `word/document.xml`, and entries whose decompressed size exceeds 20 MiB. Convert
  body paragraphs to Markdown, decoding XML entities and preserving `w:t`, tabs, and
  line breaks; map `Heading1` to `Heading6` styles to `#` through `######`; turn
  list paragraphs into `- ` items; convert `w:tbl` tables into Markdown tables;
  ignore headers, footers, footnotes, comments, and formatting beyond that.
- **Excel (`.xlsx`):** Read the ZIP safely with the same size guard. Resolve sheet
  names and order from `xl/workbook.xml` and its relationships (fall back to
  `sheet1.xml`, `sheet2.xml`, ... if the relationship file is missing); read
  `xl/sharedStrings.xml`; read cells of type shared string, inline string, boolean,
  and number; expand cell references so columns line up; skip entirely empty rows;
  render each non-empty sheet as a `## <sheet name>` heading followed by a Markdown
  table with the first row as header. Escape pipes and newlines. Ignore formulas and
  styles.
- **Testing:** Generate minimal `.docx` and `.xlsx` fixtures in tests (or commit small
  fixtures under `crates/knowledge/tests/fixtures/`). Cover every format, headings,
  lists, tables, CSV quoting and ragged rows, shared and inline strings, sparse
  cells, BOM, invalid UTF-8, corrupt ZIP, missing document entries, the decompressed
  size guard, chunk boundaries with multibyte characters and long words, overlap,
  and unsupported extensions.

## Acceptance

- All five conversions and chunking match the contract with unit tests;
  malformed input never panics.
- The crate has no ironpipe dependencies, public items are documented, and no
  `unwrap` or `expect` appears outside tests.
- `cargo test -p ironpipe-knowledge`, Clippy with warnings as errors, and `just check`
  pass. Everything in the definition of done in `plan/README.md` is met.
