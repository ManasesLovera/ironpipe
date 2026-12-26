# ironpipe architecture and contracts

This file is the contract between tasks. Agents build against it without waiting for each
other. Only the orchestrator changes it. If the code and this file disagree, this file wins
until the orchestrator updates it.

## Product scope

A self-hosted workflow automation app in one binary with SQLite. One owner account.

- **Triggers:** manual, webhook, schedule, form, chat, Telegram, workflow call, error
- **Steps:** Set, If, Switch, Filter, Merge, Wait, Approval, JavaScript, HTTP Request, AI,
  Respond, Run workflow, Telegram message, Stop with error
- **Not in v1:** multiple users, file or binary data, loops in the graph, plugins,
  distributed workers, OAuth credentials

Phase 2 adds first-class agents with models and fallbacks, tools, knowledge files,
channels (web chat, OpenAI-compatible API, WhatsApp, and Instagram), guardrails,
budgets, memory, and schedules. Their contract is in `plan/AGENTS.md`.

Repetition is handled by per-item execution and by Run workflow in per-item mode.

## Technology

| Area | Choice |
| --- | --- |
| Runtime and server | `tokio`, `axum`, `tower-http` |
| Storage | SQLite through `sqlx`, WAL mode, embedded migrations |
| JavaScript | `rquickjs` |
| HTTP client | `reqwest` with rustls |
| Schedules | `croner`, `chrono`, `chrono-tz` |
| Secrets | `chacha20poly1305`, `argon2`, `sha2`, `rand` |
| Errors and logs | `thiserror`, `tracing` |
| CLI | `clap` |
| Editor | Preact (`preact/compat`), TypeScript, Vite, Tailwind v4, shadcn/ui, `@xyflow/react`, TanStack Query and Router, CodeMirror; Bun for workspaces, lockfile, scripts, and tests |
| Web tests | Vitest, Testing Library, Playwright |

Use the latest stable versions at scaffold time and commit both lockfiles.

## Repository layout

```text
ironpipe/
  Cargo.toml  Cargo.lock  rust-toolchain.toml  justfile
  crates/
    core/      types, traits, errors, registry, test kit; no I/O
    script/    QuickJS expressions and scripts
    store/     SQLite implementation of the store traits
    engine/    graph execution, retries, suspend, recovery
    nodes/     built-in steps, one file each
    ai/        LLM client, the AI step, and the agent runtime
    knowledge/ Knowledge files converted to Markdown and chunked
    triggers/  schedule calculation and Telegram polling
    server/    HTTP API, auth, services, public pages, embedded editor
    cli/       the ironpipe binary
  web/         Preact editor
  examples/    example workflows
  e2e/         Playwright tests against the real binary
  docs/        user documentation
  plan/        this plan
```

### Dependency direction

`core` depends on no other ironpipe crate. `script`, `store`, `engine`, `nodes`, `ai`, and
`triggers` depend only on `core`. `server` depends on all of them. `cli` depends on
`server` and, for offline runs, the crates below it. Test-only dependencies may cross this
line.

## Workflow format

```json
{
  "format": 1,
  "name": "Support chatbot",
  "settings": {
    "timezone": "America/Santo_Domingo",
    "timeout_ms": 300000,
    "error_workflow": null,
    "save_runs": "all"
  },
  "nodes": [
    {
      "id": "chat",
      "type": "trigger.chat",
      "type_version": 1,
      "name": "Chat message",
      "position": { "x": 0, "y": 0 },
      "params": { "path": "support" }
    },
    {
      "id": "urgent",
      "type": "logic.if",
      "type_version": 1,
      "name": "Is it urgent?",
      "position": { "x": 260, "y": 0 },
      "params": { "condition": "{{ $json.message.includes('down') }}" },
      "disabled": false,
      "notes": "",
      "on_error": "stop",
      "always_output": false,
      "retry": { "max_attempts": 1, "delay_ms": 1000, "backoff": "fixed" },
      "timeout_ms": 60000,
      "mock_output": null
    }
  ],
  "edges": [
    { "from": "chat", "output": "main", "to": "urgent", "input": "main" }
  ]
}
```

### Format rules

- `id` matches `[a-z][a-z0-9_]{0,63}`, is unique, and never changes when a step is renamed.
- `output` and `input` default to `main`. Other omitted step settings use the values shown
  for the second step above.
- `on_error` is `stop`, `continue`, or `error_output`. The last one sends the error to an
  extra output named `error`.
- `retry.backoff` is `fixed` or `exponential`. `max_attempts` is 1 to 10.
- `save_runs` is `all`, `failed`, or `none`. Active and waiting runs are always stored; the
  setting applies when a run ends.
- The timeout of a run counts active time, not time spent waiting.
- The graph has no cycles. Triggers have no inputs. A workflow may have several triggers.
- Unknown fields are rejected, with the JSON path in the error.
- Credentials are referenced by ID. A workflow file never contains a secret.
- `mock_output` applies only to manual runs of a draft.

## Execution rules

1. A run starts at one trigger. Only steps reachable from it take part.
2. Data is a list of items: `{ "json": { ... } }`. The `json` value is always an object.
3. An edge becomes **delivered** when its source emits items on that output, or **skipped**
   when the output is empty or the source was skipped.
4. A step is ready when every incoming edge that takes part is delivered or skipped.
5. If all incoming edges were skipped, the step is skipped. Otherwise it runs once with the
   delivered items, grouped by input and ordered by edge order in the file.
6. With `always_output`, a step that produces nothing emits one item with an empty object.
7. A disabled step passes its `main` input to its `main` output.
8. Up to 4 ready steps of a run execute at once. Persisted order uses a sequence number.
9. Retries cover errors marked retryable. After the last attempt, `on_error` applies.
10. `stop` cancels the other running steps and fails the run. `continue` passes the step's
    input items to its first output, with an `error` field added to each.
11. State is saved before a step starts and after it ends.

### Run and step statuses

| Kind | Values |
| --- | --- |
| Run | `queued`, `running`, `waiting`, `success`, `failed`, `cancelled` |
| Step | `running`, `waiting`, `success`, `failed`, `skipped`, `cancelled` |

### Recovery after a crash

At startup the engine loads runs that were `running` or `queued`. Queued runs start
normally. A step that was in progress is run again only if its descriptor has
`safe_to_repeat`. Otherwise the run fails with code `interrupted`, because repeating it could
send a message or payment twice. Waiting runs stay waiting.

## Expressions and scripts

- `{{ expression }}` works in any string parameter that allows expressions.
- A string that is only one expression keeps the result's type. Mixed text becomes a string.
- `null` and `undefined` become empty text inside mixed strings.
- Parameters are resolved for each item unless the descriptor marks the field `once`.

| Name | Value |
| --- | --- |
| `$json` | The current item's JSON |
| `$items` | Array with the JSON object of each input item, without a `json` wrapper |
| `$index` | Index of the current item |
| `$steps.<id>` | `{ json, items }` of a finished step; `items` has the shape of `$items` and `json` is its first entry |
| `$run` | `{ id, mode, started_at }` |
| `$workflow` | `{ id, name }` |
| `$vars` | Workspace variables |
| `$now` | Current time as ISO 8601 text with the workflow timezone's offset |

Scripts receive the same names, must return an object or an array of objects, and can use
`console.log`. They have no network, file, process, or module access.

| Limit | Expression | Script |
| --- | --- | --- |
| Time | 250 ms | 10 s |
| Memory | 16 MB | 64 MB |
| Output | 1 MB | 10 MB |

## Core Rust contracts

Task 02 implements these in `crates/core`. Names and signatures are fixed; derive macros,
small helper methods, and supporting types are up to the task.

```rust
pub type JsonMap = serde_json::Map<String, serde_json::Value>;
pub struct Item { pub json: JsonMap }
pub type PortMap = std::collections::BTreeMap<String, Vec<Item>>;

#[async_trait]
pub trait Node: Send + Sync + 'static {
    fn descriptor(&self) -> &NodeDescriptor;
    fn validate(&self, params: &Value) -> Vec<ParamIssue> { Vec::new() }
    /// Output names; dynamic for steps such as Switch.
    fn outputs(&self, params: &Value) -> Vec<String>;
    async fn execute(&self, ctx: &dyn NodeContext, input: PortMap)
        -> Result<NodeOutcome, NodeError>;
    /// Only steps that suspend override this; the default returns an error.
    async fn resume(&self, ctx: &dyn NodeContext, input: PortMap, data: ResumeData)
        -> Result<NodeOutcome, NodeError>;
}

pub enum NodeOutcome { Output(PortMap), Suspend(SuspendRequest) }

pub struct SuspendRequest {
    pub kind: SuspendKind, // Timer, Webhook, Form, Approval, ChildRun
    pub wake_at: Option<DateTime<Utc>>,
    pub page: Value, // what a public resume page shows
}

pub enum ResumeData { Timer, TimedOut, Submitted(Value), ChildFinished(Value) }

pub struct NodeError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub retry_after: Option<Duration>,
    pub details: Option<Value>,
}

#[async_trait]
pub trait NodeContext: Send + Sync {
    fn run(&self) -> &RunInfo;
    fn node(&self) -> &NodeSpec;
    async fn params(&self, item_index: usize) -> Result<Value, NodeError>;
    async fn credential(&self, id: &str) -> Result<Credential, NodeError>;
    async fn run_script(&self, source: &str, item_index: Option<usize>)
        -> Result<Value, NodeError>;
    /// Starts a child run. The engine decides whether the caller must suspend.
    async fn run_workflow(&self, id: WorkflowId, items: Vec<Item>, wait: bool)
        -> Result<ChildRun, NodeError>;
    async fn respond(&self, response: TriggerResponse) -> Result<(), NodeError>;
    /// Creates the resume URL for this step; call before suspending.
    async fn resume_url(&self) -> Result<String, NodeError>;
    fn chat_store(&self) -> &dyn ChatStore;
    fn http(&self) -> &reqwest::Client;
    /// Sends partial text, such as streamed AI output, to live listeners.
    fn stream_text(&self, text: &str);
    fn log(&self, level: LogLevel, message: &str);
    fn cancelled(&self) -> &CancellationToken;
}

pub enum ChildRun { Finished(Vec<Item>), Started(RunId), Waiting(RunId) }

#[async_trait]
pub trait ScriptEngine: Send + Sync {
    async fn resolve(&self, template: &Value, scope: &Scope) -> Result<Value, ScriptError>;
    async fn run(&self, source: &str, scope: &Scope) -> Result<ScriptOutput, ScriptError>;
}

#[async_trait]
pub trait CredentialResolver: Send + Sync {
    async fn get(&self, id: &str) -> Result<Credential, CredentialError>;
}

#[async_trait]
pub trait RunLauncher: Send + Sync {
    async fn start(&self, request: RunRequest) -> Result<RunHandle, EngineError>;
    async fn resume(&self, suspension: SuspensionId, data: ResumeData)
        -> Result<(), EngineError>;
    async fn cancel(&self, run: RunId) -> Result<(), EngineError>;
    fn subscribe(&self, run: RunId) -> broadcast::Receiver<RunEvent>;
}
```

`RunHandle` gives the run ID, a future for the trigger response, and a future for the final
result. `Credential` never prints its values through `Debug`. `CredentialResolver` decrypts;
the server and the offline CLI each provide one. `NodeRegistry` maps `(type, type_version)`
to a node and lists descriptors. Time comes from an injected `Clock`.

### Step descriptors

Descriptors drive validation and the editor's settings form, so a new step needs no
frontend code.

```rust
pub struct NodeDescriptor {
    pub node_type: &'static str,
    pub version: u32,
    pub name: &'static str,
    pub description: &'static str,
    pub group: NodeGroup, // Trigger, Logic, Action, Ai
    pub icon: &'static str, // Lucide icon name
    pub inputs: Vec<&'static str>,
    pub params: Vec<ParamField>,
    pub safe_to_repeat: bool,
}

pub struct ParamField {
    pub key: &'static str,
    pub label: &'static str,
    pub help: Option<&'static str>,
    pub kind: ParamKind,
    pub required: bool,
    pub default: Value,
    pub expressions: bool,
    pub once: bool,
    pub show_when: Option<ShowWhen>, // another key equals one of these values
}
```

`ParamKind` is one of `Text`, `LongText`, `Number`, `Boolean`, `Select(options)`, `Json`,
`Code`, `KeyValue`, `List(fields)`, `Conditions`, `Credential(type)`, `Workflow`, `Cron`,
`Duration`, or `FormFields`.

### Parameter values

The JSON each `ParamKind` stores. Steps and the editor both rely on these shapes. Any value in a
field that allows expressions can also be a string with `{{ }}`.

| Kind | Stored value |
| --- | --- |
| `Text`, `LongText`, `Code`, `Cron` | String |
| `Number`, `Boolean`, `Json` | The JSON value itself |
| `Select` | The option's `value` |
| `KeyValue` | `[{ "name": "Accept", "value": "text/plain" }]`, in order; names may repeat |
| `List(fields)` | Array of objects with those fields |
| `Conditions` | `{ "match": "all", "conditions": [{ "left": ..., "operator": "equals", "right": ... }] }`; `match` is `all` or `any` |
| `Credential`, `Workflow` | The ID as a string |
| `Duration` | Whole milliseconds as a number |
| `FormFields` | `[{ "key", "label", "type", "required", "placeholder", "options" }]`; `type` is `text`, `long_text`, `email`, `number`, `date`, `select`, `checkbox`, or `hidden`; `options` is an array of strings |

Condition operators, where the unary ones ignore `right`:

- **Any type:** `equals`, `not_equals`, `exists`, `not_exists`, `is_empty`, `is_not_empty`
- **Text:** `contains`, `not_contains`, `starts_with`, `ends_with`, `matches`; the first two also
  work on lists
- **Numbers:** `greater`, `greater_or_equal`, `less`, `less_or_equal`
- **Dates:** `before`, `after`
- **Booleans:** `is_true`, `is_false`

### Credential types

| Type | Fields |
| --- | --- |
| `basic` | `username`, `password` |
| `bearer` | `token` |
| `header` | `name`, `value` |
| `ai` | `base_url`, `api_key` (optional) |
| `telegram` | `token` |
| `exa` | `api_key` |
| `whatsapp_cloud` | `phone_number_id`, `access_token`, `verify_token`, `app_secret` |
| `instagram` | `ig_user_id`, `access_token`, `verify_token`, `app_secret` |

A `Credential` field accepts one type. A step that supports several has a select for the type and
one credential field per type, shown with `show_when`.

### Store traits

| Trait | Responsibilities |
| --- | --- |
| `WorkflowStore` | Draft CRUD with revision check, publish, unpublish, versions, restore, find active triggers |
| `RunStore` | Create runs, save step start and end, load state, list and filter, delete, find interrupted |
| `SuspensionStore` | Create, claim once by ID or token hash, list due timers, cancel |
| `CredentialStore` | CRUD on encrypted blobs; plaintext never crosses this trait |
| `VariableStore` | CRUD on workspace variables |
| `ChatStore` | Append messages and read the last N by workflow and session |
| `ScheduleStore` | Read the last fire time, and save it in one transaction with a queued run |
| `AuthStore` | Owner, sessions, API tokens |
| `SettingsStore` | Typed key and value settings |

Claiming a suspension and saving a step are atomic. Every trait has an in-memory fake in the
`core` test kit, behind the `testkit` feature.

## Database

IDs are UUIDv7 text. Times are UTC milliseconds. JSON is text.

| Table | Main columns |
| --- | --- |
| `workflows` | id, name, draft, revision, published_version_id, archived, created_at, updated_at |
| `workflow_versions` | id, workflow_id, number, name, description, definition, created_at |
| `active_triggers` | workflow_id, node_id, version_id, kind, method, path; unique on kind, method, and path |
| `runs` | id, workflow_id, version_id, definition, trigger_node, mode, status, parent_run_id, error, started_at, ended_at |
| `run_steps` | run_id, node_id, seq, status, attempts, input, output, error, logs, started_at, ended_at |
| `suspensions` | id, run_id, node_id, kind, token_hash, wake_at, page, claimed_at |
| `credentials` | id, name, type, nonce, ciphertext, created_at, updated_at |
| `variables` | key, value |
| `chat_messages` | id, workflow_id, session_id, role, content, created_at |
| `schedule_state` | workflow_id, node_id, last_fired_at |
| `owner`, `sessions`, `api_tokens`, `settings` | Authentication and configuration |

A run stores its own copy of the definition, so publishing never affects active runs.

## Step types

| Type | Outputs | Safe to repeat | Task |
| --- | --- | --- | --- |
| `trigger.manual`, `trigger.workflow_call`, `trigger.error` | `main` | Yes | 06 |
| `trigger.webhook`, `trigger.schedule`, `trigger.form`, `trigger.chat`, `trigger.telegram` | `main` | Yes | 06 |
| `logic.set`, `logic.filter`, `logic.merge` | `main` | Yes | 06 |
| `logic.if` | `true`, `false` | Yes | 06 |
| `logic.switch` | One per rule, plus `fallback` | Yes | 06 |
| `logic.stop` | None | Yes | 06 |
| `action.script` | `main` | Yes | 07 |
| `action.http` | `main` | No | 08 |
| `ai.generate` | `main` | No | 09 |
| `logic.wait` | `main`, `timeout` | Yes | 24 |
| `logic.approval` | `approved`, `rejected`, `timeout` | Yes | 24 |
| `action.respond` | `main` | No | 20 |
| `action.run_workflow` | `main` | No | 23 |
| `action.telegram` | `main` | No | 25 |

Trigger nodes pass their start items through. Listening for events happens in `triggers` and
`server`.

## HTTP API

All `/api` routes need a session cookie or an API token, except setup and login. Requests
that change data with a cookie must have a matching `Origin`.

| Method and path | Purpose |
| --- | --- |
| `GET /healthz` | Liveness and version |
| `GET /api/setup`, `POST /api/setup` | First-run state; create owner (full name, email, password) and timezone |
| `POST /api/login`, `POST /api/logout`, `GET, PUT /api/me` | Session and owner profile |
| `POST /api/password`, `GET /api/sessions`, `DELETE /api/sessions/{id}` | Password and active sessions |
| `GET, POST /api/tokens`, `DELETE /api/tokens/{id}` | API tokens; value shown once |
| `GET /api/node-types` | Descriptors |
| `GET, POST /api/workflows` | List and create |
| `GET, PUT, DELETE /api/workflows/{id}` | Read, save draft, archive |
| `POST /api/workflows/{id}/duplicate` | Copy |
| `POST /api/workflows/import`, `GET /api/workflows/{id}/export` | Files |
| `POST /api/workflows/validate` | Validate without saving |
| `POST /api/workflows/{id}/publish`, `/unpublish` | Publish control |
| `GET /api/workflows/{id}/versions`, `POST .../versions/{version}/restore` | History |
| `POST /api/workflows/{id}/run` | Manual run, optionally up to one step |
| `POST, DELETE /api/workflows/{id}/listen` | Wait 120 s for one test event, or stop |
| `GET /api/runs`, `GET, DELETE /api/runs/{id}` | History and detail |
| `GET /api/runs/{id}/steps/{node}/data` | Full input and output of a step |
| `POST /api/runs/{id}/cancel`, `/retry` | Run control |
| `GET /api/runs/{id}/events` | Server-sent events |
| `GET /api/credential-types` | Credential form fields |
| `GET, POST /api/credentials`, `GET, PUT, DELETE /api/credentials/{id}` | Metadata and write-only secrets |
| `POST /api/credentials/{id}/test`, `GET /api/credentials/{id}/models` | Connection test and AI models |
| `GET, PUT /api/variables`, `GET, PUT /api/settings` | Configuration |
| `POST /api/expressions/preview` | Resolve an expression against run data |
| `POST /api/schedules/preview` | Next run times for a schedule |
| `POST /api/import/curl` | Turn a cURL command into HTTP step parameters |

`GET /api/workflows/{id}/versions` returns the full version records, including each version's
`definition`.

### Public routes

| Path | Purpose |
| --- | --- |
| `/hook/{path}`, `/hook-test/{path}` | Webhooks: published and test |
| `/form/{path}` | Form page |
| `/chat/{path}` | Chat page and its message endpoint |
| `/resume/{token}` | Resume a wait, form page, or approval |

A `GET` on `/resume/{token}` never resumes a run; it shows a page, so link previews are
harmless. Tokens are 32 random bytes, stored hashed, and work once.

### Error shape

```json
{
  "error": {
    "code": "validation_failed",
    "message": "The workflow has 1 problem.",
    "run_id": null,
    "issues": [
      { "path": "nodes[1].params.url", "node_id": "fetch", "message": "Enter a URL." }
    ]
  }
}
```

Status codes: 400 malformed, 401 not signed in, 403 forbidden, 404 missing, 409 revision or
path conflict, 422 validation, 429 limited, 500 internal. Failed webhooks include `run_id`
but not internal error text.

### Run events

Server-sent events carry an increasing `id` and one of these types: `run_started`,
`step_started`, `step_log`, `step_text`, `step_finished` (status, item counts per output,
duration, error), `run_waiting`, and `run_finished`. The stream starts with a `snapshot`
event, so a client can reconnect without missing state.

## Security rules

- Secrets are encrypted with XChaCha20-Poly1305. The key comes from `IRONPIPE_KEY` or a
  `0600` key file created on first start.
- API responses, logs, run data, and exports never contain credential values. The engine
  redacts known secret values before saving step data.
- Passwords use Argon2id. Session and API tokens are stored hashed.
- Session cookies are `HttpOnly`, `SameSite=Lax`, and `Secure` when the public URL is HTTPS.
- Public routes have body limits, timeouts, and rate limits.
- User text is escaped on public pages, which use a strict content security policy.
- The server listens on `127.0.0.1` by default.
- `http.block_private_networks` can stop workflows from calling internal addresses. It is
  off by default because local services such as Ollama need it.

## Configuration

Precedence is command flags, then `IRONPIPE_*` variables, then `ironpipe.toml`, then
defaults.

| Key | Default |
| --- | --- |
| `listen` | `127.0.0.1:7878` |
| `public_url` | `http://localhost:7878` |
| `data_dir` | The platform's user data directory |
| `max_concurrent_runs` | 20 |
| `run_retention_days` | 30 |
| `max_body_bytes` | 5 MB |
| `http.block_private_networks` | `false` |

The Telegram API base URL can be overridden for tests with `IRONPIPE_TELEGRAM_API_BASE` or the
internal `telegram.api_base` setting. The agent services add `exa.api_base`
(`IRONPIPE_EXA_API_BASE`) and `meta.api_base` (`IRONPIPE_META_API_BASE`), and the agent
routes are described in `plan/AGENTS.md`.
