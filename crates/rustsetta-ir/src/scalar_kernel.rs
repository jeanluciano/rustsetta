//! Pure-scalar, zero-allocation kernel for `rustsetta-ir` (Anneal Profile v1 compatible).
//!
//! Every type derives `Copy` and avoids heap allocations, references, and
//! panicking operations so `cargo anneal verify` can analyze it directly under
//! Profile v1. The `const fn` helpers pin the bitstring and checked-arithmetic
//! semantics that the Lean 4 mirror in `verification/` proves against.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScalarVal {
    Int(i64),
    Uint(u64),
    Float(f64),
    Angle(f64),
    Bool(bool),
    Bit(bool),
    /// Invariant: `width <= 64` and `value <= width_mask(width)`.
    BitString { value: u64, width: u32 },
    Complex(f64, f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarCastTarget {
    Int,
    Uint,
    Float,
    Angle,
    Bool,
    Bit,
    Complex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarBinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    LogicAnd,
    LogicOr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarUnaryOp {
    Neg,
    BitNot,
    LogicNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarError {
    WidthExceeds64,
    WidthMismatch,
    IndexOutOfBounds,
    DivideByZero,
    IntegerOverflow,
    ShiftOutOfRange,
    InvalidCast,
    TypeMismatch,
    NonFiniteFloat,
}

/// Returns the low-`width` bit mask for a bitstring of the given width.
#[inline]
pub const fn width_mask(width: u32) -> u64 {
    if width == 0 {
        0
    } else if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    }
}

/// Masks `raw_value` down to `width` bits, rejecting widths above 64.
#[inline]
pub const fn make_bitstring(raw_value: u64, width: u32) -> Result<ScalarVal, ScalarError> {
    if width > 64 {
        return Err(ScalarError::WidthExceeds64);
    }
    Ok(ScalarVal::BitString {
        value: raw_value & width_mask(width),
        width,
    })
}

/// Reads bit `index` (LSB = 0) of a `width`-wide bitstring.
#[inline]
pub const fn bitstring_get_bit(value: u64, width: u32, index: u32) -> Result<bool, ScalarError> {
    if width > 64 {
        return Err(ScalarError::WidthExceeds64);
    }
    if index >= width {
        return Err(ScalarError::IndexOutOfBounds);
    }
    Ok(((value >> index) & 1) == 1)
}

/// Extracts a `slice_width`-wide slice starting at bit `start`.
#[inline]
pub const fn bitstring_slice(
    value: u64,
    width: u32,
    start: u32,
    slice_width: u32,
) -> Result<ScalarVal, ScalarError> {
    if width > 64 || slice_width > 64 {
        return Err(ScalarError::WidthExceeds64);
    }
    let Some(end) = start.checked_add(slice_width) else {
        return Err(ScalarError::IndexOutOfBounds);
    };
    if end > width {
        return Err(ScalarError::IndexOutOfBounds);
    }
    let shifted = if start == 64 { 0 } else { value >> start };
    make_bitstring(shifted, slice_width)
}

/// Concatenates `hi_val` (high) and `lo_val` (low) into a single bitstring.
#[inline]
pub const fn bitstring_concat(
    hi_val: u64,
    hi_width: u32,
    lo_val: u64,
    lo_width: u32,
) -> Result<ScalarVal, ScalarError> {
    let Some(total_width) = hi_width.checked_add(lo_width) else {
        return Err(ScalarError::WidthExceeds64);
    };
    if total_width > 64 {
        return Err(ScalarError::WidthExceeds64);
    }
    let hi_shifted = if lo_width == 64 {
        0
    } else {
        (hi_val & width_mask(hi_width)) << lo_width
    };
    let combined = hi_shifted | (lo_val & width_mask(lo_width));
    Ok(ScalarVal::BitString {
        value: combined,
        width: total_width,
    })
}

/// Whether a `RegEq` over `[first_clbit, last_clbit]` of length `len` can be
/// canonicalized to a single bitstring comparison.
#[inline]
pub const fn can_canonicalize_reg_eq(
    first_clbit: u32,
    last_clbit: u32,
    len: u32,
    is_strictly_contiguous: bool,
    expected: u64,
) -> bool {
    if len == 0 || len > 64 || !is_strictly_contiguous {
        return false;
    }
    let Some(expected_last) = first_clbit.checked_add(len - 1) else {
        return false;
    };
    if expected_last != last_clbit {
        return false;
    }
    expected <= width_mask(len)
}

/// Checked integer binary operations, returning `ScalarError` on overflow,
/// division by zero, or out-of-range shifts instead of panicking.
#[inline]
pub const fn eval_int_binop(op: ScalarBinOp, a: i64, b: i64) -> Result<ScalarVal, ScalarError> {
    match op {
        ScalarBinOp::Add => match a.checked_add(b) {
            Some(v) => Ok(ScalarVal::Int(v)),
            None => Err(ScalarError::IntegerOverflow),
        },
        ScalarBinOp::Sub => match a.checked_sub(b) {
            Some(v) => Ok(ScalarVal::Int(v)),
            None => Err(ScalarError::IntegerOverflow),
        },
        ScalarBinOp::Mul => match a.checked_mul(b) {
            Some(v) => Ok(ScalarVal::Int(v)),
            None => Err(ScalarError::IntegerOverflow),
        },
        ScalarBinOp::Div => {
            if b == 0 {
                Err(ScalarError::DivideByZero)
            } else {
                match a.checked_div(b) {
                    Some(v) => Ok(ScalarVal::Int(v)),
                    None => Err(ScalarError::IntegerOverflow),
                }
            }
        }
        ScalarBinOp::Mod => {
            if b == 0 {
                Err(ScalarError::DivideByZero)
            } else {
                match a.checked_rem(b) {
                    Some(v) => Ok(ScalarVal::Int(v)),
                    None => Err(ScalarError::IntegerOverflow),
                }
            }
        }
        ScalarBinOp::BitAnd => Ok(ScalarVal::Int(a & b)),
        ScalarBinOp::BitOr => Ok(ScalarVal::Int(a | b)),
        ScalarBinOp::BitXor => Ok(ScalarVal::Int(a ^ b)),
        ScalarBinOp::Shl => {
            if b < 0 || b >= 64 {
                Err(ScalarError::ShiftOutOfRange)
            } else {
                match a.checked_shl(b as u32) {
                    Some(v) => Ok(ScalarVal::Int(v)),
                    None => Err(ScalarError::ShiftOutOfRange),
                }
            }
        }
        ScalarBinOp::Shr => {
            if b < 0 || b >= 64 {
                Err(ScalarError::ShiftOutOfRange)
            } else {
                match a.checked_shr(b as u32) {
                    Some(v) => Ok(ScalarVal::Int(v)),
                    None => Err(ScalarError::ShiftOutOfRange),
                }
            }
        }
        ScalarBinOp::Eq => Ok(ScalarVal::Bool(a == b)),
        ScalarBinOp::Ne => Ok(ScalarVal::Bool(a != b)),
        ScalarBinOp::Lt => Ok(ScalarVal::Bool(a < b)),
        ScalarBinOp::Le => Ok(ScalarVal::Bool(a <= b)),
        ScalarBinOp::Gt => Ok(ScalarVal::Bool(a > b)),
        ScalarBinOp::Ge => Ok(ScalarVal::Bool(a >= b)),
        ScalarBinOp::LogicAnd | ScalarBinOp::LogicOr => Err(ScalarError::TypeMismatch),
    }
}

/// Casts `val` to `target`, returning `ScalarError::InvalidCast` for shapes
/// the OpenQASM 3 scalar matrix does not define (e.g. complex → float).
///
/// NOT a `const fn`: float → int/uint rejection of NaN/inf uses
/// `is_nan()`/`is_infinite()`, which are non-const. The kernel types stay
/// `Copy`/zero-alloc (Profile v1), which is what anneal checks.
pub fn eval_cast(val: ScalarVal, target: ScalarCastTarget) -> Result<ScalarVal, ScalarError> {
    match (val, target) {
        // Int sources
        (ScalarVal::Int(v), ScalarCastTarget::Float) => Ok(ScalarVal::Float(v as f64)),
        (ScalarVal::Int(v), ScalarCastTarget::Uint) => {
            if v < 0 {
                Err(ScalarError::IntegerOverflow)
            } else {
                Ok(ScalarVal::Uint(v as u64))
            }
        }
        (ScalarVal::Int(v), ScalarCastTarget::Bool) | (ScalarVal::Int(v), ScalarCastTarget::Bit) => {
            Ok(match target {
                ScalarCastTarget::Bool => ScalarVal::Bool(v != 0),
                _ => ScalarVal::Bit(v != 0),
            })
        }
        (ScalarVal::Int(v), ScalarCastTarget::Complex) => Ok(ScalarVal::Complex(v as f64, 0.0)),
        // Uint sources
        (ScalarVal::Uint(v), ScalarCastTarget::Float) => Ok(ScalarVal::Float(v as f64)),
        (ScalarVal::Uint(v), ScalarCastTarget::Int) => match i64::try_from(v) {
            Ok(i) => Ok(ScalarVal::Int(i)),
            Err(_) => Err(ScalarError::IntegerOverflow),
        },
        (ScalarVal::Uint(v), ScalarCastTarget::Bool) | (ScalarVal::Uint(v), ScalarCastTarget::Bit) => {
            Ok(match target {
                ScalarCastTarget::Bool => ScalarVal::Bool(v != 0),
                _ => ScalarVal::Bit(v != 0),
            })
        }
        (ScalarVal::Uint(v), ScalarCastTarget::Complex) => Ok(ScalarVal::Complex(v as f64, 0.0)),
        // Float sources
        (ScalarVal::Float(x), ScalarCastTarget::Int) => {
            if x.is_nan() || x.is_infinite() {
                return Err(ScalarError::NonFiniteFloat);
            }
            if x < i64::MIN as f64 || x >= (i64::MAX as f64) + 1.0 {
                return Err(ScalarError::IntegerOverflow);
            }
            Ok(ScalarVal::Int(x as i64))
        }
        (ScalarVal::Float(x), ScalarCastTarget::Uint) => {
            if x.is_nan() || x.is_infinite() {
                return Err(ScalarError::NonFiniteFloat);
            }
            if x < 0.0 || x >= (u64::MAX as f64) + 1.0 {
                return Err(ScalarError::IntegerOverflow);
            }
            Ok(ScalarVal::Uint(x as u64))
        }
        (ScalarVal::Float(x), ScalarCastTarget::Angle) => Ok(ScalarVal::Angle(x)),
        (ScalarVal::Float(x), ScalarCastTarget::Bool) | (ScalarVal::Float(x), ScalarCastTarget::Bit) => {
            Ok(match target {
                ScalarCastTarget::Bool => ScalarVal::Bool(x != 0.0),
                _ => ScalarVal::Bit(x != 0.0),
            })
        }
        (ScalarVal::Float(x), ScalarCastTarget::Complex) => Ok(ScalarVal::Complex(x, 0.0)),
        // Angle sources
        (ScalarVal::Angle(v), ScalarCastTarget::Float) => Ok(ScalarVal::Float(v)),
        (ScalarVal::Angle(v), ScalarCastTarget::Complex) => Ok(ScalarVal::Complex(v, 0.0)),
        // Bool sources
        (ScalarVal::Bool(b), ScalarCastTarget::Bit) => Ok(ScalarVal::Bit(b)),
        (ScalarVal::Bool(b), ScalarCastTarget::Int) => Ok(ScalarVal::Int(b as i64)),
        (ScalarVal::Bool(b), ScalarCastTarget::Uint) => Ok(ScalarVal::Uint(b as u64)),
        // Bit sources
        (ScalarVal::Bit(b), ScalarCastTarget::Bool) => Ok(ScalarVal::Bool(b)),
        (ScalarVal::Bit(b), ScalarCastTarget::Int) => Ok(ScalarVal::Int(b as i64)),
        (ScalarVal::Bit(b), ScalarCastTarget::Uint) => Ok(ScalarVal::Uint(b as u64)),
        // BitString sources
        (ScalarVal::BitString { value, .. }, ScalarCastTarget::Int) => Ok(ScalarVal::Int(value as i64)),
        (ScalarVal::BitString { value, .. }, ScalarCastTarget::Uint) => Ok(ScalarVal::Uint(value)),
        (ScalarVal::BitString { value, .. }, ScalarCastTarget::Bool) | (ScalarVal::BitString { value, .. }, ScalarCastTarget::Bit) => {
            Ok(match target {
                ScalarCastTarget::Bool => ScalarVal::Bool(value != 0),
                _ => ScalarVal::Bit(value != 0),
            })
        }
        // Complex sources
        (ScalarVal::Complex(re, im), ScalarCastTarget::Complex) => Ok(ScalarVal::Complex(re, im)),
        _ => Err(ScalarError::InvalidCast),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_mask_boundaries() {
        assert_eq!(width_mask(0), 0);
        assert_eq!(width_mask(1), 1);
        assert_eq!(width_mask(63), (1u64 << 63) - 1);
        assert_eq!(width_mask(64), u64::MAX);
        assert_eq!(width_mask(65), u64::MAX);
    }

    #[test]
    fn make_bitstring_masks_and_rejects() {
        assert_eq!(
            make_bitstring(0xFF, 4).unwrap(),
            ScalarVal::BitString {
                value: 0xF,
                width: 4
            }
        );
        assert_eq!(
            make_bitstring(0x1F, 8).unwrap(),
            ScalarVal::BitString {
                value: 0x1F,
                width: 8
            }
        );
        assert!(matches!(
            make_bitstring(1, 65),
            Err(ScalarError::WidthExceeds64)
        ));
    }

    #[test]
    fn bitstring_get_bit_bounds_and_value() {
        // value = 0b1010, width = 4
        assert_eq!(bitstring_get_bit(0b1010, 4, 0).unwrap(), false);
        assert_eq!(bitstring_get_bit(0b1010, 4, 1).unwrap(), true);
        assert_eq!(bitstring_get_bit(0b1010, 4, 2).unwrap(), false);
        assert_eq!(bitstring_get_bit(0b1010, 4, 3).unwrap(), true);
        assert!(matches!(
            bitstring_get_bit(0b1010, 4, 4),
            Err(ScalarError::IndexOutOfBounds)
        ));
        assert!(matches!(
            bitstring_get_bit(1, 65, 0),
            Err(ScalarError::WidthExceeds64)
        ));
    }

    #[test]
    fn bitstring_slice_in_and_out_of_bounds() {
        // value = 0b1101, width = 4
        assert_eq!(
            bitstring_slice(0b1101, 4, 1, 2).unwrap(),
            ScalarVal::BitString {
                value: 0b10,
                width: 2
            }
        );
        assert!(matches!(
            bitstring_slice(0b1101, 4, 3, 2),
            Err(ScalarError::IndexOutOfBounds)
        ));
        assert!(matches!(
            bitstring_slice(1, 65, 0, 1),
            Err(ScalarError::WidthExceeds64)
        ));
    }

    #[test]
    fn bitstring_concat_overflow() {
        assert_eq!(
            bitstring_concat(0b1, 2, 0b01, 2).unwrap(),
            ScalarVal::BitString {
                value: 0b101,
                width: 4
            }
        );
        // 64 + 1 > 64 -> overflow
        assert!(matches!(
            bitstring_concat(1, 64, 1, 1),
            Err(ScalarError::WidthExceeds64)
        ));
    }

    #[test]
    fn eval_int_binop_checked() {
        assert_eq!(eval_int_binop(ScalarBinOp::Add, 1, 2).unwrap(), ScalarVal::Int(3));
        assert!(matches!(
            eval_int_binop(ScalarBinOp::Add, i64::MAX, 1),
            Err(ScalarError::IntegerOverflow)
        ));
        assert!(matches!(
            eval_int_binop(ScalarBinOp::Div, 1, 0),
            Err(ScalarError::DivideByZero)
        ));
        assert!(matches!(
            eval_int_binop(ScalarBinOp::Mod, 1, 0),
            Err(ScalarError::DivideByZero)
        ));
        assert!(matches!(
            eval_int_binop(ScalarBinOp::Shl, 1, 64),
            Err(ScalarError::ShiftOutOfRange)
        ));
        assert!(matches!(
            eval_int_binop(ScalarBinOp::Shl, 1, -1),
            Err(ScalarError::ShiftOutOfRange)
        ));
        assert!(matches!(
            eval_int_binop(ScalarBinOp::LogicAnd, 1, 1),
            Err(ScalarError::TypeMismatch)
        ));
    }

    #[test]
    fn can_canonicalize_reg_eq_cases() {
        // contiguous, len <= 64, expected fits
        assert!(can_canonicalize_reg_eq(0, 3, 4, true, 0b1010));
        // non-contiguous
        assert!(!can_canonicalize_reg_eq(0, 5, 4, false, 0b1010));
        // len > 64
        assert!(!can_canonicalize_reg_eq(0, 64, 65, true, 0));
        // expected exceeds mask
        assert!(!can_canonicalize_reg_eq(0, 3, 4, true, 0b10000));
        // len == 0
        assert!(!can_canonicalize_reg_eq(0, 0, 0, true, 0));
    }

    #[test]
    fn int_to_float() {
        assert_eq!(
            eval_cast(ScalarVal::Int(3), ScalarCastTarget::Float).unwrap(),
            ScalarVal::Float(3.0)
        );
    }

    #[test]
    fn float_to_int_trunc() {
        assert_eq!(
            eval_cast(ScalarVal::Float(3.7), ScalarCastTarget::Int).unwrap(),
            ScalarVal::Int(3)
        );
        assert_eq!(
            eval_cast(ScalarVal::Float(-3.7), ScalarCastTarget::Int).unwrap(),
            ScalarVal::Int(-3)
        );
    }

    #[test]
    fn float_to_int_nan() {
        assert!(matches!(
            eval_cast(ScalarVal::Float(f64::NAN), ScalarCastTarget::Int),
            Err(ScalarError::NonFiniteFloat)
        ));
        assert!(matches!(
            eval_cast(ScalarVal::Float(f64::INFINITY), ScalarCastTarget::Int),
            Err(ScalarError::NonFiniteFloat)
        ));
    }

    #[test]
    fn int_to_uint_negative() {
        assert!(matches!(
            eval_cast(ScalarVal::Int(-1), ScalarCastTarget::Uint),
            Err(ScalarError::IntegerOverflow)
        ));
        assert_eq!(
            eval_cast(ScalarVal::Int(5), ScalarCastTarget::Uint).unwrap(),
            ScalarVal::Uint(5)
        );
    }

    #[test]
    fn uint_to_int_overflow() {
        assert!(matches!(
            eval_cast(ScalarVal::Uint(u64::MAX), ScalarCastTarget::Int),
            Err(ScalarError::IntegerOverflow)
        ));
    }

    #[test]
    fn bool_to_bit() {
        assert_eq!(
            eval_cast(ScalarVal::Bool(true), ScalarCastTarget::Bit).unwrap(),
            ScalarVal::Bit(true)
        );
        assert_eq!(
            eval_cast(ScalarVal::Bit(true), ScalarCastTarget::Bool).unwrap(),
            ScalarVal::Bool(true)
        );
    }

    #[test]
    fn int_to_bool() {
        assert_eq!(
            eval_cast(ScalarVal::Int(0), ScalarCastTarget::Bool).unwrap(),
            ScalarVal::Bool(false)
        );
        assert_eq!(
            eval_cast(ScalarVal::Int(5), ScalarCastTarget::Bool).unwrap(),
            ScalarVal::Bool(true)
        );
    }

    #[test]
    fn angle_float_identity() {
        assert_eq!(
            eval_cast(ScalarVal::Angle(0.5), ScalarCastTarget::Float).unwrap(),
            ScalarVal::Float(0.5)
        );
        assert_eq!(
            eval_cast(ScalarVal::Float(0.5), ScalarCastTarget::Angle).unwrap(),
            ScalarVal::Angle(0.5)
        );
    }

    #[test]
    fn bitstring_to_int() {
        assert_eq!(
            eval_cast(ScalarVal::BitString { value: 10, width: 4 }, ScalarCastTarget::Int)
                .unwrap(),
            ScalarVal::Int(10)
        );
        assert_eq!(
            eval_cast(ScalarVal::BitString { value: 10, width: 4 }, ScalarCastTarget::Uint)
                .unwrap(),
            ScalarVal::Uint(10)
        );
    }

    #[test]
    fn float_to_complex() {
        assert_eq!(
            eval_cast(ScalarVal::Float(1.0), ScalarCastTarget::Complex).unwrap(),
            ScalarVal::Complex(1.0, 0.0)
        );
    }

    #[test]
    fn complex_to_float_invalid() {
        assert!(matches!(
            eval_cast(ScalarVal::Complex(1.0, 2.0), ScalarCastTarget::Float),
            Err(ScalarError::InvalidCast)
        ));
    }
}