//! Benchmarks for small expression resolution and scripts over 1,000 items.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::DateTime;
use criterion::{Criterion, criterion_group, criterion_main};
use ironpipe_core::{
    CancellationToken, Item, RunId, RunMode, Scope, ScopeRun, ScopeWorkflow, ScriptEngine,
    WorkflowId,
};
use ironpipe_script::QuickJsEngine;
use serde_json::{Value, json};

fn make_scope(count: usize) -> Scope {
    let items: Vec<Item> = (0..count)
        .map(|i| {
            let v = json!({
                "id": i,
                "name": format!("item-{i}"),
                "amount": (i as f64) * 1.5,
                "active": i % 2 == 0,
            });
            Item::new(v.as_object().cloned().unwrap_or_default())
        })
        .collect();
    let now = DateTime::parse_from_rfc3339("2026-12-25T10:00:00-04:00").unwrap();
    Scope {
        items: Arc::from(items),
        index: 0,
        steps: Arc::new(BTreeMap::new()),
        run: ScopeRun {
            id: RunId::new(),
            mode: RunMode::Manual,
            started_at: now,
        },
        workflow: ScopeWorkflow {
            id: WorkflowId::new(),
            name: "Bench".to_owned(),
        },
        vars: Arc::new(serde_json::Map::new()),
        now,
        cancel: CancellationToken::new(),
    }
}

fn bench_script_engine(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let engine = QuickJsEngine::new();

    let small_scope = make_scope(1);
    let expr = Value::String("Hello {{ $json.name }} ({{ $json.amount * 2 }})".to_owned());
    c.bench_function("small_expression", |b| {
        b.iter(|| rt.block_on(async { engine.resolve(&expr, &small_scope).await.unwrap() }));
    });

    let large_scope = make_scope(1_000);
    let source = r#"
        return $items
            .filter((item) => item.active)
            .map((item) => ({
                id: item.id,
                label: item.name.toUpperCase(),
                total: item.amount * 1.1,
            }));
    "#;
    c.bench_function("script_1000_items", |b| {
        b.iter(|| rt.block_on(async { engine.run(source, &large_scope).await.unwrap() }));
    });
}

criterion_group!(benches, bench_script_engine);
criterion_main!(benches);
