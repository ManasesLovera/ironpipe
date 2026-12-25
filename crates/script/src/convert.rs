//! Safe, bounded conversion between `serde_json::Value` and QuickJS values.
//!
//! Object properties are created with `defineProperty` semantics (`Object::prop`)
//! so keys such as `__proto__` and `constructor` remain plain own data properties
//! and never mutate prototypes.

use std::collections::HashSet;
use std::time::Instant;

use ironpipe_core::{Item, JsonMap, ScriptError, ScriptErrorKind};
use rquickjs::{
    Array, CatchResultExt, Ctx, Object, Result as JsResult, Type, Value as JsValue,
    object::{Filter, Property},
};
use serde_json::{Map, Number, Value as JsonValue};
use tokio_util::sync::CancellationToken;

use crate::error::{StopFlag, StopReason};

/// Maximum nesting depth when converting values in either direction.
const MAX_DEPTH: usize = 128;

/// Fallback cap for formatting individual log lines when remaining budget is unknown.
const DEFAULT_LOG_LINE_CAP: usize = 16 * 1024;

fn json_to_js_inner<'js>(
    ctx: &Ctx<'js>,
    value: &JsonValue,
    depth: usize,
) -> JsResult<JsValue<'js>> {
    if depth > MAX_DEPTH {
        return Err(ctx.throw(
            rquickjs::String::from_str(ctx.clone(), "Maximum nesting depth exceeded")?.into_value(),
        ));
    }
    match value {
        JsonValue::Null => Ok(JsValue::new_null(ctx.clone())),
        JsonValue::Bool(b) => Ok(JsValue::new_bool(ctx.clone(), *b)),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32_val) = i32::try_from(i) {
                    Ok(JsValue::new_int(ctx.clone(), i32_val))
                } else {
                    Ok(JsValue::new_float(ctx.clone(), i as f64))
                }
            } else if let Some(u) = n.as_u64() {
                if let Ok(i32_val) = i32::try_from(u) {
                    Ok(JsValue::new_int(ctx.clone(), i32_val))
                } else {
                    Ok(JsValue::new_float(ctx.clone(), u as f64))
                }
            } else {
                Ok(JsValue::new_float(ctx.clone(), n.as_f64().unwrap_or(0.0)))
            }
        }
        JsonValue::String(s) => Ok(rquickjs::String::from_str(ctx.clone(), s)?.into_value()),
        JsonValue::Array(items) => {
            let arr = Array::new(ctx.clone())?;
            for (idx, item) in items.iter().enumerate() {
                let js_item = json_to_js_inner(ctx, item, depth + 1)?;
                arr.set(idx, js_item)?;
            }
            Ok(arr.into_value())
        }
        JsonValue::Object(map) => json_map_to_js_inner(ctx, map, depth + 1).map(Object::into_value),
    }
}

/// Converts a [`JsonMap`] into a QuickJS object using `Object::prop` so keys like
/// `__proto__` and `constructor` remain plain own data properties.
pub(crate) fn json_map_to_js<'js>(ctx: &Ctx<'js>, map: &JsonMap) -> JsResult<Object<'js>> {
    json_map_to_js_inner(ctx, map, 0)
}

fn json_map_to_js_inner<'js>(ctx: &Ctx<'js>, map: &JsonMap, depth: usize) -> JsResult<Object<'js>> {
    if depth > MAX_DEPTH {
        return Err(ctx.throw(
            rquickjs::String::from_str(ctx.clone(), "Maximum nesting depth exceeded")?.into_value(),
        ));
    }
    let obj = Object::new(ctx.clone())?;
    for (key, val) in map {
        let js_val = json_to_js_inner(ctx, val, depth)?;
        obj.prop(
            key.as_str(),
            Property::from(js_val)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    Ok(obj)
}

/// Converts a slice of [`Item`]s into a JS array of plain JSON objects
/// (without a `json` wrapper).
pub(crate) fn items_to_js_array<'js>(ctx: &Ctx<'js>, items: &[Item]) -> JsResult<Array<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, item) in items.iter().enumerate() {
        let obj = json_map_to_js(ctx, &item.json)?;
        arr.set(idx, obj)?;
    }
    Ok(arr)
}

/// Execution guard checked during JS->JSON conversion so getters, Proxies, or
/// huge DAGs cannot hang or exhaust host memory.
pub(crate) struct ConvertGuard<'a> {
    pub(crate) remaining_bytes: usize,
    pub(crate) max_bytes: usize,
    pub(crate) deadline: Instant,
    pub(crate) cancel: &'a CancellationToken,
    pub(crate) stop: &'a StopFlag,
}

impl<'a> ConvertGuard<'a> {
    pub(crate) fn new(
        max_bytes: usize,
        deadline: Instant,
        cancel: &'a CancellationToken,
        stop: &'a StopFlag,
    ) -> Self {
        Self {
            remaining_bytes: max_bytes,
            max_bytes,
            deadline,
            cancel,
            stop,
        }
    }

    fn charge(&mut self, bytes: usize) -> Result<(), ScriptError> {
        if bytes > self.remaining_bytes {
            return Err(ScriptError::new(
                ScriptErrorKind::OutputTooLarge,
                format!("Script output exceeded the {} byte limit", self.max_bytes),
            ));
        }
        self.remaining_bytes -= bytes;
        Ok(())
    }

    fn check_alive(&self) -> Result<(), ScriptError> {
        if self.cancel.is_cancelled() {
            self.stop.set(StopReason::Cancelled);
            return Err(ScriptError::new(
                ScriptErrorKind::Cancelled,
                "Script was cancelled",
            ));
        }
        if Instant::now() >= self.deadline {
            self.stop.set(StopReason::Timeout);
            return Err(ScriptError::new(
                ScriptErrorKind::Timeout,
                "Script exceeded the time limit",
            ));
        }
        Ok(())
    }
}

/// Converts a QuickJS value into a [`JsonValue`] while enforcing output byte limit,
/// nesting depth limit, cycle detection, and timeout/cancellation checks.
pub(crate) fn js_to_json<'js>(
    ctx: &Ctx<'js>,
    value: &JsValue<'js>,
    guard: &mut ConvertGuard<'_>,
) -> Result<JsonValue, ScriptError> {
    let mut ancestors = HashSet::new();
    js_to_json_inner(ctx, value, guard, &mut ancestors, 0)
}

fn js_to_json_inner<'js>(
    ctx: &Ctx<'js>,
    value: &JsValue<'js>,
    guard: &mut ConvertGuard<'_>,
    ancestors: &mut HashSet<Object<'js>>,
    depth: usize,
) -> Result<JsonValue, ScriptError> {
    if depth > 0 {
        guard.check_alive()?;
    }
    if depth > MAX_DEPTH {
        return Err(ScriptError::new(
            ScriptErrorKind::Runtime,
            "Script result exceeded maximum nesting depth",
        ));
    }

    match value.type_of() {
        Type::Undefined | Type::Null | Type::Function | Type::Constructor | Type::Symbol => {
            guard.charge(4)?;
            Ok(JsonValue::Null)
        }
        Type::Bool => {
            let b = value.as_bool().unwrap_or(false);
            guard.charge(if b { 4 } else { 5 })?;
            Ok(JsonValue::Bool(b))
        }
        Type::Int => {
            let n = value.as_int().unwrap_or(0);
            guard.charge(n.to_string().len())?;
            Ok(JsonValue::Number(Number::from(n)))
        }
        Type::Float => {
            let f = value.as_float().unwrap_or(f64::NAN);
            if !f.is_finite() {
                guard.charge(4)?;
                return Ok(JsonValue::Null);
            }
            let num = Number::from_f64(f).unwrap_or_else(|| Number::from(0));
            guard.charge(num.to_string().len())?;
            Ok(JsonValue::Number(num))
        }
        Type::BigInt => Err(ScriptError::new(
            ScriptErrorKind::Runtime,
            "BigInt values cannot be converted to JSON",
        )),
        Type::String => {
            let Some(js_str) = value.as_string() else {
                guard.charge(4)?;
                return Ok(JsonValue::Null);
            };
            let s = js_str
                .to_string()
                .map_err(|e| ScriptError::new(ScriptErrorKind::Runtime, e.to_string()))?;
            // Account for surrounding quotes plus content bytes.
            guard.charge(s.len().saturating_add(2))?;
            Ok(JsonValue::String(s))
        }
        Type::Array => {
            let Some(arr) = value.as_array() else {
                guard.charge(4)?;
                return Ok(JsonValue::Null);
            };
            let obj = arr.as_object().clone();
            if !ancestors.insert(obj.clone()) {
                return Err(ScriptError::new(
                    ScriptErrorKind::Runtime,
                    "Script result contains a circular reference",
                ));
            }
            let result = convert_array(ctx, arr, guard, ancestors, depth);
            ancestors.remove(&obj);
            result
        }
        Type::Object | Type::Exception | Type::Promise => {
            let Some(obj) = value.as_object() else {
                guard.charge(4)?;
                return Ok(JsonValue::Null);
            };
            if is_date_object(ctx, obj) {
                let iso = date_to_iso(ctx, obj)?;
                guard.charge(iso.len().saturating_add(2))?;
                return Ok(JsonValue::String(iso));
            }
            if !ancestors.insert(obj.clone()) {
                return Err(ScriptError::new(
                    ScriptErrorKind::Runtime,
                    "Script result contains a circular reference",
                ));
            }
            let result = convert_object(ctx, obj, guard, ancestors, depth);
            ancestors.remove(obj);
            result
        }
        _ => {
            guard.charge(4)?;
            Ok(JsonValue::Null)
        }
    }
}

fn convert_array<'js>(
    ctx: &Ctx<'js>,
    arr: &Array<'js>,
    guard: &mut ConvertGuard<'_>,
    ancestors: &mut HashSet<Object<'js>>,
    depth: usize,
) -> Result<JsonValue, ScriptError> {
    guard.charge(2)?; // `[]`
    let len = arr.len();
    let mut out = Vec::with_capacity(len.min(1024));
    for idx in 0..len {
        guard.check_alive()?;
        if idx > 0 {
            guard.charge(1)?; // `,`
        }
        let elem: JsValue<'js> = arr
            .get(idx)
            .catch(ctx)
            .map_err(|e| ScriptError::new(ScriptErrorKind::Runtime, format!("{e}")))?;
        let json_elem = js_to_json_inner(ctx, &elem, guard, ancestors, depth + 1)?;
        out.push(json_elem);
    }
    Ok(JsonValue::Array(out))
}

fn convert_object<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    guard: &mut ConvertGuard<'_>,
    ancestors: &mut HashSet<Object<'js>>,
    depth: usize,
) -> Result<JsonValue, ScriptError> {
    guard.charge(2)?; // `{}`
    let mut map = Map::new();
    let mut first = true;
    let filter = Filter::new().string().enum_only();
    for key_res in obj.own_keys::<String>(filter) {
        guard.check_alive()?;
        let key = key_res
            .catch(ctx)
            .map_err(|e| ScriptError::new(ScriptErrorKind::Runtime, format!("{e}")))?;
        let val: JsValue<'js> = obj
            .get(key.as_str())
            .catch(ctx)
            .map_err(|e| ScriptError::new(ScriptErrorKind::Runtime, format!("{e}")))?;
        // Match JSON.stringify: omit object properties whose value is undefined,
        // a function, or a symbol.
        if matches!(
            val.type_of(),
            Type::Undefined | Type::Function | Type::Constructor | Type::Symbol
        ) {
            continue;
        }
        if !first {
            guard.charge(1)?; // `,`
        }
        first = false;
        // `"key":`
        guard.charge(key.len().saturating_add(3))?;
        let json_val = js_to_json_inner(ctx, &val, guard, ancestors, depth + 1)?;
        map.insert(key, json_val);
    }
    Ok(JsonValue::Object(map))
}

fn is_date_object<'js>(ctx: &Ctx<'js>, obj: &Object<'js>) -> bool {
    let Ok(date_ctor) = ctx.globals().get::<_, JsValue<'js>>("Date") else {
        return false;
    };
    obj.is_instance_of(date_ctor)
}

fn date_to_iso<'js>(ctx: &Ctx<'js>, obj: &Object<'js>) -> Result<String, ScriptError> {
    let to_iso: rquickjs::Function<'js> = obj
        .get("toISOString")
        .catch(ctx)
        .map_err(|e| ScriptError::new(ScriptErrorKind::Runtime, format!("{e}")))?;
    to_iso
        .call((rquickjs::function::This(obj.clone()),))
        .catch(ctx)
        .map_err(|e| ScriptError::new(ScriptErrorKind::Runtime, format!("{e}")))
}

/// Formats a QuickJS value for a mixed `{{ }}` template string.
/// `null` and `undefined` become empty strings.
pub(crate) fn js_value_to_template_string<'js>(
    ctx: &Ctx<'js>,
    value: &JsValue<'js>,
    guard: &mut ConvertGuard<'_>,
) -> Result<String, ScriptError> {
    match value.type_of() {
        Type::Undefined | Type::Null => Ok(String::new()),
        Type::String => {
            let s = value
                .as_string()
                .map(|s| s.to_string())
                .transpose()
                .map_err(|e| ScriptError::new(ScriptErrorKind::Runtime, e.to_string()))?
                .unwrap_or_default();
            guard.charge(s.len())?;
            Ok(s)
        }
        Type::Bool => {
            let text = if value.as_bool().unwrap_or(false) {
                "true"
            } else {
                "false"
            };
            guard.charge(text.len())?;
            Ok(text.to_owned())
        }
        Type::Int => {
            let text = value.as_int().unwrap_or(0).to_string();
            guard.charge(text.len())?;
            Ok(text)
        }
        Type::Float => {
            let f = value.as_float().unwrap_or(f64::NAN);
            let text = if f.is_nan() {
                "NaN".to_owned()
            } else if f.is_infinite() {
                if f.is_sign_positive() {
                    "Infinity".to_owned()
                } else {
                    "-Infinity".to_owned()
                }
            } else {
                f.to_string()
            };
            guard.charge(text.len())?;
            Ok(text)
        }
        _ => {
            let json = js_to_json(ctx, value, guard)?;
            match json {
                JsonValue::Null => Ok(String::new()),
                JsonValue::String(s) => Ok(s),
                other => Ok(other.to_string()),
            }
        }
    }
}

pub(crate) fn remaining_budget_or_default(remaining: usize) -> usize {
    remaining.min(DEFAULT_LOG_LINE_CAP)
}

/// Formats a single `console.log` argument safely within the remaining byte budget.
pub(crate) fn js_value_to_log_string<'js>(
    ctx: &Ctx<'js>,
    value: &JsValue<'js>,
    remaining: &mut usize,
) -> Result<String, ()> {
    let mut ancestors = HashSet::new();
    let s = format_log_value(ctx, value, remaining, &mut ancestors, 0)?;
    Ok(s)
}

fn charge_log(remaining: &mut usize, bytes: usize) -> Result<(), ()> {
    if bytes > *remaining {
        return Err(());
    }
    *remaining -= bytes;
    Ok(())
}

fn format_log_value<'js>(
    ctx: &Ctx<'js>,
    value: &JsValue<'js>,
    remaining: &mut usize,
    ancestors: &mut HashSet<Object<'js>>,
    depth: usize,
) -> Result<String, ()> {
    if depth > MAX_DEPTH {
        let marker = "[MaxDepth]";
        charge_log(remaining, marker.len())?;
        return Ok(marker.to_owned());
    }
    match value.type_of() {
        Type::Undefined => {
            charge_log(remaining, 9)?;
            Ok("undefined".to_owned())
        }
        Type::Null => {
            charge_log(remaining, 4)?;
            Ok("null".to_owned())
        }
        Type::Bool => {
            let s = if value.as_bool().unwrap_or(false) {
                "true"
            } else {
                "false"
            };
            charge_log(remaining, s.len())?;
            Ok(s.to_owned())
        }
        Type::Int => {
            let s = value.as_int().unwrap_or(0).to_string();
            charge_log(remaining, s.len())?;
            Ok(s)
        }
        Type::Float => {
            let f = value.as_float().unwrap_or(f64::NAN);
            let s = f.to_string();
            charge_log(remaining, s.len())?;
            Ok(s)
        }
        Type::String => {
            let s = value
                .as_string()
                .and_then(|s| s.to_string().ok())
                .unwrap_or_default();
            charge_log(remaining, s.len())?;
            Ok(s)
        }
        Type::Function | Type::Constructor => {
            let s = "[Function]";
            charge_log(remaining, s.len())?;
            Ok(s.to_owned())
        }
        Type::Symbol => {
            let s = "[Symbol]";
            charge_log(remaining, s.len())?;
            Ok(s.to_owned())
        }
        Type::Array => {
            let Some(arr) = value.as_array() else {
                return Ok("[]".to_owned());
            };
            let obj = arr.as_object().clone();
            if !ancestors.insert(obj.clone()) {
                let s = "[Circular]";
                charge_log(remaining, s.len())?;
                return Ok(s.to_owned());
            }
            let res = format_log_array(ctx, arr, remaining, ancestors, depth);
            ancestors.remove(&obj);
            res
        }
        Type::Object | Type::Exception | Type::Promise => {
            let Some(obj) = value.as_object() else {
                return Ok("{}".to_owned());
            };
            if is_date_object(ctx, obj)
                && let Ok(iso) = date_to_iso(ctx, obj)
            {
                charge_log(remaining, iso.len())?;
                return Ok(iso);
            }
            if !ancestors.insert(obj.clone()) {
                let s = "[Circular]";
                charge_log(remaining, s.len())?;
                return Ok(s.to_owned());
            }
            let res = format_log_object(ctx, obj, remaining, ancestors, depth);
            ancestors.remove(obj);
            res
        }
        _ => {
            let s = format!("{:?}", value.type_of());
            charge_log(remaining, s.len())?;
            Ok(s)
        }
    }
}

fn format_log_array<'js>(
    ctx: &Ctx<'js>,
    arr: &Array<'js>,
    remaining: &mut usize,
    ancestors: &mut HashSet<Object<'js>>,
    depth: usize,
) -> Result<String, ()> {
    charge_log(remaining, 2)?;
    let mut out = String::from("[");
    let len = arr.len();
    for idx in 0..len {
        if idx > 0 {
            charge_log(remaining, 2)?;
            out.push_str(", ");
        }
        let elem: JsValue<'js> = arr.get(idx).map_err(|_| ())?;
        let text = format_log_value(ctx, &elem, remaining, ancestors, depth + 1)?;
        out.push_str(&text);
    }
    out.push(']');
    Ok(out)
}

fn format_log_object<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    remaining: &mut usize,
    ancestors: &mut HashSet<Object<'js>>,
    depth: usize,
) -> Result<String, ()> {
    charge_log(remaining, 2)?;
    let mut out = String::from("{");
    let mut first = true;
    let filter = Filter::new().string().enum_only();
    for key_res in obj.own_keys::<String>(filter) {
        let key = key_res.map_err(|_| ())?;
        let val: JsValue<'js> = obj.get(key.as_str()).map_err(|_| ())?;
        if !first {
            charge_log(remaining, 2)?;
            out.push_str(", ");
        }
        first = false;
        charge_log(remaining, key.len().saturating_add(2))?;
        out.push_str(&key);
        out.push_str(": ");
        let text = format_log_value(ctx, &val, remaining, ancestors, depth + 1)?;
        out.push_str(&text);
    }
    out.push('}');
    Ok(out)
}
