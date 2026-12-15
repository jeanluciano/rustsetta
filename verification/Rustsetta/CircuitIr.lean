/-
Lean 4 AST mirror of `rustsetta_ir::Instruction` (Phase 1).

One constructor per IR variant. Qubit/clbit ids are `UInt32`; names/text are
`String`. This mirrors the Rust `Instruction` enum so the formal layer can
reason about the same shape the emitter consumes.
-/

namespace Rustsetta

/-- Mirror of `rustsetta_ir::ParamExpr` (algebraic gate-angle expression tree). -/
inductive ParamExpr where
  | const (v : Float)
  | symbol (name : String)
  | neg (e : ParamExpr)
  | add (left right : ParamExpr)
  | sub (left right : ParamExpr)
  | mul (left right : ParamExpr)
  | div (left right : ParamExpr)
  | pow (base exp : ParamExpr)
  deriving Repr, BEq

/-- Mirror of `rustsetta_ir::ConstVal` (compile-time constant). -/
inductive ConstVal where
  | int (v : Int)
  | float (v : Float)
  | bool (v : Bool)
  | bitstring (value : UInt64) (width : UInt32)
  | uint (v : UInt64)
  | angle (v : Float)
  | bit (v : Bool)
  | duration (p : ParamExpr)
  | stretch (p : ParamExpr)
  | complex (re im : Float)
  | clbitRead (c : UInt32)
  | clbitSliceRead (clbits : List UInt32)
  | array (items : List ConstVal)
  deriving Repr, BEq

mutual
  /-- Mirror of `rustsetta_ir::SwitchCase` (a `switch` case: value list + body). -/
  inductive SwitchCase where
    | mk (values : List ConstVal) (body : List Instruction)
    deriving Repr, BEq

  /-- Mirror of `rustsetta_ir::Instruction`. -/
  inductive Instruction where
    | gate (name : String) (params : List ParamExpr) (qubits : List UInt32)
        (adjoint : Bool) (power : ParamExpr) (controls : List Bool)
    | measure (qubit : UInt32) (clbit : Option UInt32)
    | reset (qubit : UInt32)
    | barrier (qubits : List UInt32)
    | delay (qubits : List UInt32)
    | ifElse (clbits : List UInt32) (thenBody elseBody : List Instruction)
    | while (clbits : List UInt32) (body : List Instruction)
    | switch (clbits : List UInt32) (cases : List SwitchCase) (default : Option (List Instruction))
    | nop
    | box (body : List Instruction)
    | end
    | output (name : String) (value : ConstVal)
    | defcalGrammar (grammar : String)
    | calBlock (text : String)
    | pulseDefcal (name : String) (qubits : List UInt32) (params : List String)
        (returnTy : Option String) (body : List String)
    deriving Repr, BEq
end

end Rustsetta