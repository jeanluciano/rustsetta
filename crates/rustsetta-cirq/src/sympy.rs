//! Serialization of IR [`ParamExpr`] trees into Cirq's `sympy` JSON types.
//!
//! Verified mappings (round-tripped through `cirq.read_json`):
//! * `Const(x)`      -> `{"cirq_type": "sympy.Float", "approx": x}`
//! * `Symbol(name)`  -> `{"cirq_type": "sympy.Symbol", "name": name}`
//! * `Neg(a)`        -> `{"cirq_type": "sympy.Mul", "args": [Integer(-1), a]}`
//! * `Add(a, b)`     -> `{"cirq_type": "sympy.Add", "args": [a, b]}`
//! * `Sub(a, b)`     -> `{"cirq_type": "sympy.Add", "args": [a, Mul(-1, b)]}`
//! * `Mul(a, b)`     -> `{"cirq_type": "sympy.Mul", "args": [a, b]}`
//! * `Div(a, b)`     -> `{"cirq_type": "sympy.Mul", "args": [Rational(1/q), a]}` when `b` is a
//!   constant, else `{"cirq_type": "sympy.Pow", "args": [b, Integer(-1)]}` folded into a Mul.
//! * `Pow(a, b)`     -> `{"cirq_type": "sympy.Pow", "args": [a, b]}`

use rustsetta_ir::ParamExpr;
use serde_json::{Map, Value};

/// Serializes a [`ParamExpr`] into a Cirq-compatible sympy JSON value.
pub fn param_expr_to_sympy(expr: &ParamExpr) -> Value {
    match expr {
        ParamExpr::Const(x) => sympy_float(*x),
        ParamExpr::Symbol(name) => obj2("sympy.Symbol", "name", Value::String(name.clone())),
        ParamExpr::Neg(inner) => sympy_mul(vec![sympy_int(-1), param_expr_to_sympy(inner)]),
        ParamExpr::Add(a, b) => {
            let args = vec![param_expr_to_sympy(a), param_expr_to_sympy(b)];
            sympy_nary("sympy.Add", args)
        }
        ParamExpr::Sub(a, b) => {
            let args = vec![param_expr_to_sympy(a), sympy_mul(vec![sympy_int(-1), param_expr_to_sympy(b)])];
            sympy_nary("sympy.Add", args)
        }
        ParamExpr::Mul(a, b) => {
            let args = vec![param_expr_to_sympy(a), param_expr_to_sympy(b)];
            sympy_nary("sympy.Mul", args)
        }
        ParamExpr::Div(a, b) => {
            // Prefer an exact Rational when the denominator is a constant.
            if let Some(d) = b.as_const() {
                if d != 0.0 {
                    let recip = 1.0 / d;
                    if let Some(r) = rational_from_f64(recip) {
                        return sympy_nary("sympy.Mul", vec![r, param_expr_to_sympy(a)]);
                    }
                }
            }
            // General case: a * b^-1
            let inv = obj2("sympy.Pow", "args", Value::Array(vec![param_expr_to_sympy(b), sympy_int(-1)]));
            sympy_nary("sympy.Mul", vec![param_expr_to_sympy(a), inv])
        }
        ParamExpr::Pow(a, b) => {
            let args = vec![param_expr_to_sympy(a), param_expr_to_sympy(b)];
            sympy_nary("sympy.Pow", args)
        }
    }
}

/// Builds a 2-key sympy object like `{"cirq_type": ..., "name": ...}`.
fn obj2(cirq_type: &str, key: &str, val: Value) -> Value {
    let mut map = Map::new();
    map.insert("cirq_type".to_string(), Value::String(cirq_type.to_string()));
    map.insert(key.to_string(), val);
    Value::Object(map)
}

/// Builds an n-ary sympy object like `{"cirq_type": "sympy.Add", "args": [...]}`.
pub fn sympy_nary(cirq_type: &str, args: Vec<Value>) -> Value {
    let mut map = Map::new();
    map.insert("cirq_type".to_string(), Value::String(cirq_type.to_string()));
    map.insert("args".to_string(), Value::Array(args));
    Value::Object(map)
}

/// `sympy.Mul` with the given args (always at least 2).
fn sympy_mul(args: Vec<Value>) -> Value {
    sympy_nary("sympy.Mul", args)
}

/// `sympy.Float` with full precision.
pub fn sympy_float(x: f64) -> Value {
    let mut map = Map::new();
    map.insert("cirq_type".to_string(), Value::String("sympy.Float".to_string()));
    map.insert("approx".to_string(), float_value(x));
    Value::Object(map)
}

/// `sympy.Integer`.
pub fn sympy_int(i: i64) -> Value {
    obj2("sympy.Integer", "i", Value::from(i))
}

/// `sympy.Rational` from p/q.
pub fn sympy_rational(p: i64, q: i64) -> Value {
    let mut map = Map::new();
    map.insert("cirq_type".to_string(), Value::String("sympy.Rational".to_string()));
    map.insert("p".to_string(), Value::from(p));
    map.insert("q".to_string(), Value::from(q));
    Value::Object(map)
}

/// Attempts to express an f64 as an exact small-denominator Rational.
///
/// Returns `None` when the value is not representable as a ratio of small integers
/// (e.g. irrational constants like `pi`), in which case the caller falls back to Float.
fn rational_from_f64(x: f64) -> Option<Value> {
    if !x.is_finite() {
        return None;
    }
    // Continued-fraction expansion to find a good rational approximation.
    let mut h_prev: i64 = 1;
    let mut k_prev: i64 = 0;
    let mut h: i64 = 0;
    let mut k: i64 = 1;
    let mut val = x;
    for _ in 0..32 {
        // `val.floor()` can exceed i64 range after `1.0 / frac` on a tiny fraction;
        // bail out instead of letting the `as i64` cast saturate to a wrong value.
        let floored = val.floor();
        if !(i64::MIN as f64..=i64::MAX as f64).contains(&floored) {
            return None;
        }
        let a = floored as i64;
        let h_new = a.checked_mul(h)?.checked_add(h_prev)?;
        let k_new = a.checked_mul(k)?.checked_add(k_prev)?;
        // Bound denominator to avoid huge rationals from irrational inputs.
        if k_new.abs() > 1_000_000 {
            return None;
        }
        h_prev = h;
        k_prev = k;
        h = h_new;
        k = k_new;
        let frac = val - val.floor();
        if frac.abs() < 1e-12 {
            break;
        }
        val = 1.0 / frac;
    }
    if k == 0 {
        return None;
    }
    // Verify the approximation is close.
    let approx = h as f64 / k as f64;
    if (approx - x).abs() > 1e-12 * x.abs().max(1.0) {
        return None;
    }
    Some(sympy_rational(h, k))
}

fn float_value(x: f64) -> Value {
    serde_json::Number::from_f64(x)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}
