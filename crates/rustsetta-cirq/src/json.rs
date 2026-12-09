//! Minimal Cirq native JSON value builder.
//!
//! Cirq's `read_json` consumes a `cirq_type`-tagged JSON object graph. This module
//! provides a tiny, allocation-frugal builder over `serde_json::Value` so the emitter
//! never hand-writes stringly-typed JSON.

use serde_json::Value;

/// Builds a `cirq_type`-tagged JSON object from `key => value` pairs.
///
/// The pair syntax makes an odd-length argument list a compile error, so there is
/// no runtime failure mode to document.
#[macro_export]
macro_rules! cirq_obj {
    ($($key:expr => $val:expr),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut map = ::serde_json::Map::new();
        $(
            map.insert($key.to_string(), $val);
        )*
        ::serde_json::Value::Object(map)
    }};
}

/// A JSON array of values.
pub fn arr(items: Vec<Value>) -> Value {
    Value::Array(items)
}

/// A JSON string.
pub fn s(value: impl Into<String>) -> Value {
    Value::String(value.into())
}

/// A JSON integer.
pub fn i(value: i64) -> Value {
    Value::from(value)
}

/// A JSON float.
pub fn f(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// A JSON bool.
pub fn b(value: bool) -> Value {
    Value::Bool(value)
}
