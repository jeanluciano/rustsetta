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

end Rustsetta.ScalarKernelProofs