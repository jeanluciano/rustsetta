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
}