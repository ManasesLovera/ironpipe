//! Integration tests for `QuickJsEngine`.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::DateTime;
use ironpipe_core::{
    CancellationToken, Item, LogLevel, RunId, RunMode, Scope, ScopeRun, ScopeWorkflow,
    ScriptEngine, ScriptErrorKind, StepData, WorkflowId,
};
use ironpipe_script::{QuickJsConfig, QuickJsEngine};
use serde_json::{Value, json};

fn make_scope(items: Vec<Value>) -> Scope {
    let items: Vec<Item> = items
        .into_iter()
        .map(|v| Item::new(v.as_object().cloned().unwrap_or_default()))
        .collect();
    let now = DateTime::parse_from_rfc3339("2026-12-25T10:00:00-04:00").unwrap();
    let started = DateTime::parse_from_rfc3339("2026-12-25T09:59:00-04:00").unwrap();
    Scope {
        items: Arc::from(items),
        index: 0,
        steps: Arc::new(BTreeMap::new()),
        run: ScopeRun {
            id: RunId::new(),
            mode: RunMode::Manual,
            started_at: started,
        },
        workflow: ScopeWorkflow {
            id: WorkflowId::new(),
            name: "Test workflow".to_owned(),
        },
        vars: Arc::new(serde_json::Map::new()),
        now,
        cancel: CancellationToken::new(),
    }
}

fn engine() -> QuickJsEngine {
    QuickJsEngine::with_config(QuickJsConfig {
        workers: 2,
        max_queued: 16,
        max_stack_size: 512 * 1024,
        max_log_bytes: 64 * 1024,
    })
}

#[tokio::test]
async fn unread_lazy_steps_do_not_leave_objects_on_runtime_free() {
    let eng = engine();
    let mut scope = make_scope(vec![json!({ "name": "Ada" })]);
    let mut steps = BTreeMap::new();
    for (id, value) in [("first", json!("one")), ("second", json!("two"))] {
        steps.insert(
            id.to_owned(),
            StepData {
                items: Arc::from(vec![Item::new(
                    json!({ "value": value }).as_object().cloned().unwrap(),
                )]),
            },
        );
    }
    scope.steps = Arc::new(steps);

    // Reading one step must leave the other lazy getters collectable when the
    // runtime is freed, and a template that never reads $steps must do the same.
    let read = eng
        .resolve(&json!("{{ $steps.first.json.value }}"), &scope)
        .await
        .unwrap();
    assert_eq!(read, json!("one"));
    let unused = eng.resolve(&json!("{{ 1 + 1 }}"), &scope).await.unwrap();
    assert_eq!(unused, json!(2));
}

#[tokio::test]
async fn template_single_expression_keeps_type() {
    let eng = engine();
    let scope = make_scope(vec![json!({
        "n": 42,
        "flag": true,
        "list": [1, 2, 3],
        "nested": { "a": "b" },
        "empty": null,
    })]);

    assert_eq!(
        eng.resolve(&json!("{{ $json.n }}"), &scope).await.unwrap(),
        json!(42)
    );
    assert_eq!(
        eng.resolve(&json!("{{ $json.flag }}"), &scope)
            .await
            .unwrap(),
        json!(true)
    );
    assert_eq!(
        eng.resolve(&json!("{{ $json.list }}"), &scope)
            .await
            .unwrap(),
        json!([1, 2, 3])
    );
    assert_eq!(
        eng.resolve(&json!("{{ $json.nested }}"), &scope)
            .await
            .unwrap(),
        json!({ "a": "b" })
    );
    assert_eq!(
        eng.resolve(&json!("{{ $json.empty }}"), &scope)
            .await
            .unwrap(),
        json!(null)
    );
}

#[tokio::test]
async fn template_mixed_text_and_null_handling() {
    let eng = engine();
    let scope = make_scope(vec![json!({ "name": "Ada", "n": null })]);

    let tpl = json!("Hello {{ $json.name }}! [{{ $json.n }}][{{ $json.missing }}]");
    assert_eq!(
        eng.resolve(&tpl, &scope).await.unwrap(),
        json!("Hello Ada! [][]")
    );
}

#[tokio::test]
async fn template_resolves_nested_objects_and_arrays() {
    let eng = engine();
    let scope = make_scope(vec![json!({ "x": 10, "y": "hi" })]);

    let tpl = json!({
        "plain": "static",
        "num": "{{ $json.x * 2 }}",
        "arr": ["{{ $json.y }}", { "deep": "{{ $json.x }}" }]
    });
    assert_eq!(
        eng.resolve(&tpl, &scope).await.unwrap(),
        json!({
            "plain": "static",
            "num": 20,
            "arr": ["hi", { "deep": 10 }]
        })
    );
}

#[tokio::test]
async fn template_handles_strings_comments_regex_braces_and_nested_templates() {
    let eng = engine();
    let scope = make_scope(vec![json!({ "a": 10, "b": 2 })]);

    // Strings containing `}}` and escapes
    assert_eq!(
        eng.resolve(&json!(r#"{{ "a}}b'c\"}}" }}"#), &scope)
            .await
            .unwrap(),
        json!(r#"a}}b'c"}}"#)
    );
    assert_eq!(
        eng.resolve(&json!(r#"{{ 'x}}y\'}}' }}"#), &scope)
            .await
            .unwrap(),
        json!("x}}y'}}")
    );

    // Comments containing `}}`
    assert_eq!(
        eng.resolve(&json!("{{ 1 + /* }} */ 2 }}"), &scope)
            .await
            .unwrap(),
        json!(3)
    );
    assert_eq!(
        eng.resolve(&json!("{{ 1 // }}\n + 4 }}"), &scope)
            .await
            .unwrap(),
        json!(5)
    );

    // Regex literals containing `}}` and character class `/`
    assert_eq!(
        eng.resolve(&json!(r#"{{ /a}}[/]b/.test("a}}/b") }}"#), &scope)
            .await
            .unwrap(),
        json!(true)
    );
    // Division operators must not be mistaken for regex literals
    assert_eq!(
        eng.resolve(&json!("{{ $json.a / $json.b + 6 / 2 }}"), &scope)
            .await
            .unwrap(),
        json!(8)
    );

    // Keyword-named properties followed by division must not start a regex literal
    let kw_scope = make_scope(vec![json!({ "in": 10, "delete": 6 })]);
    assert_eq!(
        eng.resolve(&json!("{{ $json.in / 2 }}"), &kw_scope)
            .await
            .unwrap(),
        json!(5)
    );
    assert_eq!(
        eng.resolve(&json!("{{ $json.delete / 2 }}"), &kw_scope)
            .await
            .unwrap(),
        json!(3)
    );

    // Nested object braces and adjacent `}}`
    assert_eq!(
        eng.resolve(&json!("{{ { a: { b: 1 } } }}"), &scope)
            .await
            .unwrap(),
        json!({ "a": { "b": 1 } })
    );
    assert_eq!(
        eng.resolve(&json!("{{ { a: { b: 2 }}}}"), &scope)
            .await
            .unwrap(),
        json!({ "a": { "b": 2 } })
    );
    assert_eq!(
        eng.resolve(&json!("{{ (() => { return { ok: true }; })() }}"), &scope)
            .await
            .unwrap(),
        json!({ "ok": true })
    );

    // Nested template literals containing `}}` and braces
    assert_eq!(
        eng.resolve(
            &json!("{{ `outer }} ${`inner }} ${{ x: 3 }.x}`}` }}"),
            &scope
        )
        .await
        .unwrap(),
        json!("outer }} inner }} 3")
    );
}

#[tokio::test]
async fn template_syntax_errors_report_position() {
    let eng = engine();
    let scope = make_scope(vec![json!({})]);

    let err = eng
        .resolve(&json!("ok\n{{ 1 + 2"), &scope)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Syntax);
    assert_eq!(err.line, Some(2));
    assert_eq!(err.column, Some(1));

    let err = eng.resolve(&json!("{{   }}"), &scope).await.unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Syntax);
    assert_eq!(err.line, Some(1));
    assert_eq!(err.column, Some(1));
}

#[tokio::test]
async fn scope_exposes_all_documented_names_and_lazy_steps() {
    let eng = engine();
    let mut scope = make_scope(vec![
        json!({ "id": 1, "name": "first" }),
        json!({ "id": 2, "name": "second" }),
    ]);
    scope.index = 1;

    let mut steps = BTreeMap::new();
    steps.insert(
        "fetch".to_owned(),
        StepData {
            items: Arc::from(vec![
                Item::new(json!({ "status": 200 }).as_object().cloned().unwrap()),
                Item::new(json!({ "status": 201 }).as_object().cloned().unwrap()),
            ]),
        },
    );
    scope.steps = Arc::new(steps);

    let mut vars = serde_json::Map::new();
    vars.insert("env".to_owned(), json!("test"));
    scope.vars = Arc::new(vars);

    let out = eng
        .run(
            r#"
            return {
                current: $json.name,
                itemsShape: $items,
                index: $index,
                stepKeys: Object.keys($steps),
                stepFirst: $steps.fetch.json,
                stepItems: $steps.fetch.items,
                stepCached: $steps.fetch === $steps.fetch,
                hasRun: typeof $run.id === 'string' && typeof $run.started_at === 'string' && $run.mode === 'manual',
                wfName: $workflow.name,
                env: $vars.env,
                now: $now,
            };
            "#,
            &scope,
        )
        .await
        .unwrap();

    assert_eq!(out.value["current"], json!("second"));
    // $items has plain JSON objects without a `json` wrapper
    assert_eq!(
        out.value["itemsShape"],
        json!([{ "id": 1, "name": "first" }, { "id": 2, "name": "second" }])
    );
    assert_eq!(out.value["index"], json!(1));
    assert_eq!(out.value["stepKeys"], json!(["fetch"]));
    assert_eq!(out.value["stepFirst"], json!({ "status": 200 }));
    assert_eq!(
        out.value["stepItems"],
        json!([{ "status": 200 }, { "status": 201 }])
    );
    assert_eq!(out.value["stepCached"], json!(true));
    assert_eq!(out.value["hasRun"], json!(true));
    assert_eq!(out.value["wfName"], json!("Test workflow"));
    assert_eq!(out.value["env"], json!("test"));
    assert_eq!(out.value["now"], json!("2026-12-25T10:00:00-04:00"));
}

#[tokio::test]
async fn proto_and_constructor_keys_stay_plain_data() {
    let eng = engine();
    let mut scope = make_scope(vec![json!({
        "__proto__": { "polluted": true },
        "constructor": { "prototype": { "bad": true } },
        "normal": "ok",
    })]);
    let mut vars = serde_json::Map::new();
    vars.insert("__proto__".to_owned(), json!({ "varPolluted": true }));
    scope.vars = Arc::new(vars);

    let out = eng
        .run(
            r#"
            const ownProto = Object.prototype.hasOwnProperty.call($json, "__proto__");
            const ownCtor = Object.prototype.hasOwnProperty.call($json, "constructor");
            const varOwnProto = Object.prototype.hasOwnProperty.call($vars, "__proto__");
            const protoClean = ({}).polluted === undefined && ({}).varPolluted === undefined && ({}).bad === undefined;
            const sameProto = Object.getPrototypeOf($json) === Object.prototype;
            return {
                ownProto,
                ownCtor,
                varOwnProto,
                protoClean,
                sameProto,
                protoVal: $json["__proto__"].polluted,
            };
            "#,
            &scope,
        )
        .await
        .unwrap();

    assert_eq!(out.value["ownProto"], json!(true));
    assert_eq!(out.value["ownCtor"], json!(true));
    assert_eq!(out.value["varOwnProto"], json!(true));
    assert_eq!(out.value["protoClean"], json!(true));
    assert_eq!(out.value["sameProto"], json!(true));
    assert_eq!(out.value["protoVal"], json!(true));
}

#[tokio::test]
async fn console_logs_captured_on_success_and_failure_with_limit() {
    let eng = engine();
    let scope = make_scope(vec![json!({})]);

    let out = eng
        .run(
            r#"
            console.log("hello", 42, { a: 1 });
            console.warn("careful");
            return { ok: true };
            "#,
            &scope,
        )
        .await
        .unwrap();

    assert_eq!(out.logs.len(), 2);
    assert_eq!(out.logs[0].level, LogLevel::Info);
    assert_eq!(out.logs[0].message, "hello 42 {a: 1}");
    assert_eq!(out.logs[1].level, LogLevel::Warn);
    assert_eq!(out.logs[1].message, "careful");

    // Logs written before a runtime throw are preserved on ScriptError.logs
    let err = eng
        .run(
            r#"
            console.log("before boom");
            throw new Error("boom");
            "#,
            &scope,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Runtime);
    assert_eq!(err.logs.len(), 1);
    assert_eq!(err.logs[0].message, "before boom");

    // Huge console.log output is truncated cleanly
    let out = eng
        .run(
            r#"
            const chunk = "x".repeat(1024);
            for (let i = 0; i < 200; i++) console.log(chunk);
            return { done: true };
            "#,
            &scope,
        )
        .await
        .unwrap();
    let total_bytes: usize = out.logs.iter().map(|l| l.message.len()).sum();
    assert!(total_bytes <= 64 * 1024);
    assert!(
        out.logs
            .last()
            .is_some_and(|l| l.message.contains("truncated"))
    );
}

#[tokio::test]
async fn syntax_and_runtime_errors_report_user_line_and_column() {
    let eng = engine();
    let scope = make_scope(vec![json!({})]);

    let syntax = eng
        .run("const a = 1;\nconst b = ;\n", &scope)
        .await
        .unwrap_err();
    assert_eq!(syntax.kind, ScriptErrorKind::Syntax);
    assert_eq!(syntax.line, Some(2));

    let runtime = eng
        .run(
            "const x = 1;\nconst y = 2;\nthrow new Error('nope');",
            &scope,
        )
        .await
        .unwrap_err();
    assert_eq!(runtime.kind, ScriptErrorKind::Runtime);
    assert_eq!(runtime.line, Some(3));
    assert!(runtime.message.contains("nope"));

    // Trailing line comment on last line must not break wrapper closing braces
    let ok = eng
        .run("return { ok: true }; // trailing", &scope)
        .await
        .unwrap();
    assert_eq!(ok.value, json!({ "ok": true }));
}

#[tokio::test]
async fn sandbox_blocks_files_network_process_and_modules() {
    let eng = engine();
    let scope = make_scope(vec![json!({})]);

    let out = eng
        .run(
            r#"
            const globals = [
                "std", "os", "require", "process", "fs", "fetch",
                "XMLHttpRequest", "WebSocket", "setTimeout", "setInterval",
                "Buffer", "load", "performance"
            ];
            const present = globals.filter((name) => typeof globalThis[name] !== "undefined");
            return { present };
            "#,
            &scope,
        )
        .await
        .unwrap();
    assert_eq!(out.value["present"], json!([]));

    let err = eng
        .run(r#"return import("fs");"#, &scope)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Runtime);
}

#[tokio::test]
async fn infinite_loop_regex_and_promise_jobs_timeout_and_recover() {
    let eng = engine();
    let scope = make_scope(vec![json!({})]);

    // Infinite loop via expression (250 ms limit keeps test fast)
    let err = eng
        .resolve(
            &json!("{{ (() => { console.log('looping'); while (true) {} })() }}"),
            &scope,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Timeout);
    assert!(err.logs.iter().any(|l| l.message == "looping"));

    // Catastrophic RegExp backtracking (ReDoS)
    let err = eng
        .resolve(
            &json!(r#"{{ /^(a+)+$/.test("a".repeat(32) + "!") }}"#),
            &scope,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Timeout);

    // Infinite promise microtask loop (small loop body keeps allocations << 16 MiB before 250 ms)
    let err = eng
        .resolve(
            &json!("{{ (() => { const loop = () => { for (let i = 0; i < 10000; i++) {} return Promise.resolve().then(loop); }; return loop(); })() }}"),
            &scope,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Timeout);

    // Next evaluation still succeeds
    let ok = eng
        .run("return { recovered: true };", &scope)
        .await
        .unwrap();
    assert_eq!(ok.value, json!({ "recovered": true }));
}

#[tokio::test]
async fn memory_recursion_and_output_limits_recover() {
    let eng = engine();
    let scope = make_scope(vec![json!({})]);

    // Huge allocation (expression limit: 16 MB)
    let err = eng
        .resolve(&json!("{{ 'x'.repeat(30 * 1024 * 1024) }}"), &scope)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Memory);

    // Deep recursion
    let err = eng
        .run(
            "function f() { return f() + 1; } return { v: f() };",
            &scope,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Memory);

    // Huge output (> 1 MB expression limit)
    let err = eng
        .resolve(&json!("{{ 'a'.repeat(2 * 1024 * 1024) }}"), &scope)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::OutputTooLarge);

    // Exponential DAG output must trip OutputTooLarge without OOMing host
    let err = eng
        .run(
            r#"
            let a = "x".repeat(64);
            for (let i = 0; i < 20; i++) a = [a, a];
            return { a };
            "#,
            &scope,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::OutputTooLarge);

    // Recovery check
    let ok = eng.run("return { ok: 1 };", &scope).await.unwrap();
    assert_eq!(ok.value, json!({ "ok": 1 }));
}

#[tokio::test]
async fn cancellation_stops_script() {
    let eng = engine();
    let scope = make_scope(vec![json!({})]);
    let token = scope.cancel.clone();

    let handle = tokio::spawn(async move { eng.run("while (true) {}", &scope).await });

    tokio::time::sleep(Duration::from_millis(50)).await;
    token.cancel();

    let err = handle.await.unwrap().unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Cancelled);
}

#[tokio::test]
async fn concurrent_scripts_are_isolated() {
    let eng = engine();
    let s1 = make_scope(vec![json!({ "id": "one" })]);
    let s2 = make_scope(vec![json!({ "id": "two" })]);

    let (r1, r2) = tokio::join!(
        eng.run(
            r#"
            globalThis.secret = "script-one";
            Object.prototype.leaked = "from-one";
            return { id: $json.id, seen: globalThis.secret, leaked: ({}).leaked };
            "#,
            &s1,
        ),
        eng.run(
            r#"
            const sawSecret = typeof globalThis.secret !== "undefined";
            const sawProto = typeof ({}).leaked !== "undefined";
            return { id: $json.id, sawSecret, sawProto };
            "#,
            &s2,
        )
    );

    assert_eq!(r1.unwrap().value["id"], json!("one"));
    let v2 = r2.unwrap().value;
    assert_eq!(v2["id"], json!("two"));
    assert_eq!(v2["sawSecret"], json!(false));
    assert_eq!(v2["sawProto"], json!(false));
}

#[tokio::test]
async fn uninterruptible_native_loop_times_out_and_pool_recovers() {
    let eng = QuickJsEngine::with_config(QuickJsConfig {
        workers: 1,
        max_queued: 4,
        max_stack_size: 512 * 1024,
        max_log_bytes: 64 * 1024,
    });
    let scope = make_scope(vec![json!({})]);

    // `Array.prototype.join` on an array-like object with length 2^53-1 is a C loop
    // that does not poll QuickJS interrupts.
    let start = std::time::Instant::now();
    let err = eng
        .resolve(
            &json!("{{ Array.prototype.join.call({ length: 9007199254740991 }, 'x') }}"),
            &scope,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Timeout);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "timed out too slowly: {:?}",
        start.elapsed()
    );

    // The pool must have replaced the retired worker so subsequent work succeeds immediately.
    let start = std::time::Instant::now();
    let ok = eng.run("return { ok: true };", &scope).await.unwrap();
    assert_eq!(ok.value, json!({ "ok": true }));
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "follow-up run blocked on retired worker: {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn oom_with_retained_memory_is_memory_while_throw_null_stays_runtime() {
    let eng = engine();
    let scope = make_scope(vec![json!({})]);

    // Filling memory into a global retains the allocations across unwind so the
    // runtime reports `Memory` even if QuickJS could not allocate `InternalError`.
    let oom_err = eng
        .run(
            "globalThis.hold = []; while (true) globalThis.hold.push('x'.repeat(65536));",
            &scope,
        )
        .await
        .unwrap_err();
    assert_eq!(
        oom_err.kind,
        ScriptErrorKind::Memory,
        "expected Memory, got {oom_err:?}"
    );

    let throw_null = eng.run("throw null;", &scope).await.unwrap_err();
    assert_eq!(throw_null.kind, ScriptErrorKind::Runtime);
}

#[tokio::test]
async fn lazy_items_allows_expression_when_total_items_exceed_memory_limit() {
    let eng = engine();
    // Create ~80 MiB of items (> 16 MiB expression limit and > 64 MiB script limit).
    let payload = "x".repeat(16 * 1024 * 1024);
    let mut items = Vec::with_capacity(6);
    items.push(json!({ "id": "first" }));
    for _ in 1..6 {
        items.push(json!({ "pad": payload }));
    }
    let scope = make_scope(items);

    let val = eng.resolve(&json!("{{ $json.id }}"), &scope).await.unwrap();
    assert_eq!(val, json!("first"));

    // Reading `$items` materializes it lazily and hits the 64 MiB memory limit
    // well inside the 10 s script deadline even on a heavily loaded machine.
    let err = eng.run("return $items.length;", &scope).await.unwrap_err();
    assert_eq!(err.kind, ScriptErrorKind::Memory);
}
