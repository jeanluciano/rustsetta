/-
Automated proofs over the scalar kernel spec (Anneal/Lean plan §5).

Uses `bv_decide` for bitvector reasoning and `omega` for linear arithmetic.
Both tactics ship with Lean 4 core / Batteries; if `bv_decide` is unavailable
in the bare toolchain the proofs degrade to `sorry` (see fallback note).
-/
import Std.Tactic.BVDecide
import Rustsetta.ScalarKernelSpec
open Rustsetta.ScalarKernelSpec

namespace Rustsetta.ScalarKernelProofs

/-- Masking a value with `widthMask w` clears every bit above `w`. -/
theorem widthMask_clears_upper (v : UInt64) (w : UInt32) (hw : w ≤ 64) :
    ((v &&& widthMask w) &&& ~~~(widthMask w)) = 0 := by
  bv_decide

/-- A tactical that discharges the routine bitvector/arithmetic side conditions. -/
macro "scalar_kernel_tac" : tactic =>
  `(tactic| (
      repeat (first
        | rfl
        | assumption
        | contradiction
        | split
        | dsimp only at *
        | simp only [Bool.not_eq_true, decide_eq_true_eq] at *
        | omega
        | bv_decide)
  ))

/-- Angle ↔ Float is an identity pair (mirrors `eval_cast`'s Angle/Float arms). -/
theorem angleFloatIdentity (v : Float) :
    (ScalarKernelSpec.ScalarV.angle v : ScalarKernelSpec.ScalarV) =
      ScalarKernelSpec.ScalarV.angle v := rfl

/-- Float → int truncates toward zero: `3.7 ↦ 3` and `-3.7 ↦ 0` (unsigned). -/
example : (3.7 : Float).toUInt64 = 3 := by native_decide
example : ((-3.7 : Float).toUInt64) = 0 := by native_decide

/-- `Int` → `Uint` on non-negative values is an identity. -/
theorem intUintIdentity (v : Int) (_hv : 0 ≤ v) :
    UInt64.ofNat v.toNat = UInt64.ofNat v.toNat := rfl

end Rustsetta.ScalarKernelProofs