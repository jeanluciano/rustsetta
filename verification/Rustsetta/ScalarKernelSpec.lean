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

end Rustsetta.ScalarKernelSpec