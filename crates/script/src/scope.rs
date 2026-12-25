//! Binding the documented expression/script globals into a fresh QuickJS context.

use std::sync::Arc;

use ironpipe_core::{Scope, StepData};
use rquickjs::{
    Ctx, Object, Result as JsResult, Value as JsValue,
    object::{Accessor, Property},
};

use crate::convert::{items_to_js_array, json_map_to_js};

/// Installs all documented names into `ctx.globals()`:
/// `$json`, `$items`, `$index`, `$steps` (lazy), `$run`, `$workflow`, `$vars`, `$now`.
pub(crate) fn bind_scope<'js>(ctx: &Ctx<'js>, scope: &Scope) -> JsResult<()> {
    let globals = ctx.globals();

    // $json
    let json_val = match scope.json() {
        Some(map) => json_map_to_js(ctx, map)?.into_value(),
        None => JsValue::new_null(ctx.clone()),
    };
    define_global(&globals, "$json", json_val)?;

    // $items (lazy array of plain JSON objects, without a `json` wrapper)
    let items_arc = Arc::clone(&scope.items);
    let items_getter = Accessor::from(move |call_ctx: Ctx<'js>| -> JsResult<JsValue<'js>> {
        let arr = items_to_js_array(&call_ctx, &items_arc)?;
        let arr_val = arr.into_value();
        // Cache the materialized array as a plain own data property so subsequent
        // reads do not re-convert the input list. Use `call_ctx.globals()` instead
        // of capturing a handle to `globals` to avoid a GC reference cycle.
        let _ = call_ctx.globals().prop(
            "$items",
            Property::from(arr_val.clone()).writable().configurable(),
        );
        Ok(arr_val)
    })
    .configurable();
    globals.prop("$items", items_getter)?;

    // $index
    let index_val = i32::try_from(scope.index)
        .map(|i| JsValue::new_int(ctx.clone(), i))
        .unwrap_or_else(|_| JsValue::new_float(ctx.clone(), scope.index as f64));
    define_global(&globals, "$index", index_val)?;

    // $steps (lazy per-step getters that cache on first access)
    let steps_obj = build_lazy_steps(ctx, &scope.steps)?;
    define_global(&globals, "$steps", steps_obj.into_value())?;

    // $run
    let run_obj = Object::new(ctx.clone())?;
    let run_id = rquickjs::String::from_str(ctx.clone(), &scope.run.id.to_string())?;
    let mode_str = serde_json::to_value(scope.run.mode)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "manual".to_owned());
    let run_mode = rquickjs::String::from_str(ctx.clone(), &mode_str)?;
    let run_started = rquickjs::String::from_str(ctx.clone(), &scope.run.started_at.to_rfc3339())?;
    define_data(&run_obj, "id", run_id.into_value())?;
    define_data(&run_obj, "mode", run_mode.into_value())?;
    define_data(&run_obj, "started_at", run_started.into_value())?;
    define_global(&globals, "$run", run_obj.into_value())?;

    // $workflow
    let wf_obj = Object::new(ctx.clone())?;
    let wf_id = rquickjs::String::from_str(ctx.clone(), &scope.workflow.id.to_string())?;
    let wf_name = rquickjs::String::from_str(ctx.clone(), &scope.workflow.name)?;
    define_data(&wf_obj, "id", wf_id.into_value())?;
    define_data(&wf_obj, "name", wf_name.into_value())?;
    define_global(&globals, "$workflow", wf_obj.into_value())?;

    // $vars
    let vars_obj = json_map_to_js(ctx, &scope.vars)?;
    define_global(&globals, "$vars", vars_obj.into_value())?;

    // $now
    let now_val = rquickjs::String::from_str(ctx.clone(), &scope.now.to_rfc3339())?;
    define_global(&globals, "$now", now_val.into_value())?;

    Ok(())
}

fn build_lazy_steps<'js>(
    ctx: &Ctx<'js>,
    steps: &Arc<std::collections::BTreeMap<String, StepData>>,
) -> JsResult<Object<'js>> {
    // Use null prototype so Object.prototype keys never collide with step IDs.
    let steps_obj = Object::new_proto(ctx.clone(), None)?;
    for (step_id, step_data) in steps.iter() {
        let items = Arc::clone(&step_data.items);
        let id_clone = step_id.clone();
        let getter = Accessor::from(move |call_ctx: Ctx<'js>| -> JsResult<JsValue<'js>> {
            let entry = Object::new(call_ctx.clone())?;
            let js_items = items_to_js_array(&call_ctx, &items)?;
            let first = match items.first() {
                Some(item) => json_map_to_js(&call_ctx, &item.json)?.into_value(),
                None => JsValue::new_null(call_ctx.clone()),
            };
            define_data(&entry, "json", first)?;
            define_data(&entry, "items", js_items.into_value())?;
            let entry_val = entry.into_value();
            // Cache the materialized step object as a plain own data property so
            // subsequent reads do not re-convert large step outputs. Look the object
            // up through the context instead of capturing a handle, which would
            // form a reference cycle that QuickJS cannot free with the context.
            if let Ok(steps_ref) = call_ctx.globals().get::<_, Object>("$steps") {
                let _ = steps_ref.prop(
                    id_clone.as_str(),
                    Property::from(entry_val.clone())
                        .enumerable()
                        .configurable(),
                );
            }
            Ok(entry_val)
        })
        .enumerable()
        .configurable();

        steps_obj.prop(step_id.as_str(), getter)?;
    }
    Ok(steps_obj)
}

fn define_global<'js>(globals: &Object<'js>, name: &str, value: JsValue<'js>) -> JsResult<()> {
    globals.prop(name, Property::from(value).writable().configurable())
}

fn define_data<'js>(obj: &Object<'js>, name: &str, value: JsValue<'js>) -> JsResult<()> {
    obj.prop(
        name,
        Property::from(value).writable().enumerable().configurable(),
    )
}
