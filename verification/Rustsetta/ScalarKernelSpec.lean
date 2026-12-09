/-
Lean 4 specification of the pure-scalar kernel (Anneal/Lean plan §5).

Mirrors `crates/rustsetta-ir/src/scalar_kernel.rs`: `widthMask`, the
`ValidBitString` invariant, and the `BitstringGetBitSpec` contract.
-/

namespace Rustsetta.ScalarKernelSpec

/-- Low-`w` bit mask, mirroring `width_mask`. -/
def widthMask (w : UInt32) : UInt64 :=
  if w == 0 then 0
  else if w >= 64 then (2^64 - 1 : UInt64)
  else (1 <<< w.toUInt64) - 1

/-- A bitstring value is valid iff its width is ≤ 64 and no bit above the
    mask is set. Mirrors the `ScalarVal::BitString` invariant. -/
def ValidBitString (value : UInt64) (width : UInt32) : Prop :=
  width ≤ 64 ∧ (value &&& ~~~(widthMask width)) = 0

/-- Contract for `bitstring_get_bit`: width guard, bounds guard, exact bit. -/
structure BitstringGetBitSpec
    (value : UInt64) (width : UInt32) (index : UInt32)
    (ret : Except String Bool) : Prop where
  width_guard : width > 64 → ret = .error "WidthExceeds64"
  bounds_guard : width ≤ 64 → index ≥ width → ret = .error "IndexOutOfBounds"
  exact_bit : width ≤ 64 → index < width →
    ret = .ok (((value >>> index.toUInt64) &&& 1) == 1)

/-- Cast target mirror of `ScalarCastTarget`. -/
inductive CastTarget where
  | int
  | uint
  | float
  | angle
  | bool
  | bit
  | complex
  deriving Repr, BEq

/-- Scalar value mirror of `ScalarVal` (cast-relevant subset; no bitstring ops). -/
inductive ScalarV where
  | int (v : Int)
  | uint (v : UInt64)
  | float (v : Float)
  | angle (v : Float)
  | boolean (v : Bool)
  | bitv (v : Bool)
  | bitstring (value : UInt64) (width : UInt32)
  | complex (re im : Float)
  deriving Repr, BEq

/-- Contract for `eval_cast` (mirrors `scalar_kernel.rs::eval_cast`):
    - float → int/uint rejects NaN/inf with `NonFiniteFloat`,
    - float → int/uint truncates toward zero,
    - Angle ↔ Float is an identity pair,
    - shapes outside the matrix (e.g. complex → float) error with `InvalidCast`. -/
structure EvalCastSpec (val : ScalarV) (target : CastTarget)
    (ret : Except String ScalarV) : Prop where
  /-- NaN cast to int or uint errors with `NonFiniteFloat`. -/
  nan_to_int_errors :
    val = .float (Float.nan) → (target = .int ∨ target = .uint) →
      ret = .error "NonFiniteFloat"
  /-- `angle(v)` cast to float is `float(v)` (identity). -/
  angle_float_identity :
    ∀ v, val = .angle v → target = .float → ret = .ok (.float v)
  /-- `float(v)` cast to angle is `angle(v)` (identity). -/
  float_angle_identity :
    ∀ v, val = .float v → target = .angle → ret = .ok (.angle v)
  /-- Complex values never cast to float/bool/uint. -/
  complex_invalid :
    ∀ re im, val = .complex re im →
      (target = .float ∨ target = .bool ∨ target = .uint) → ret = .error "InvalidCast"

end Rustsetta.ScalarKernelSpec