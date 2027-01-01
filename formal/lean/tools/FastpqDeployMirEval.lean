import FastpqDeployMirBlocks

/-! Local values in the optimized Graviola verifier. References to the
immutable inputs and call results retain their values. The four assembly
operands carry local identities through the unsizing and pointer casts.
This is a typed projection of the retained operations. It does not assign
machine addresses to locals or expand arithmetic library calls. -/
namespace Fastpq.Security.DeployMir.Machine
open SignatureInput (Point)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open WideStack (Stack)
set_option maxHeartbeats 2400000
set_option maxRecDepth 24000

inductive Kind where
  | array | slice | rawSlice | thin
  deriving DecidableEq

inductive Val where
  | key (k : Bytes) (p : Point)
  | signature (v : Slice)
  | message (msg : Hash)
  | input (v : Slice)
  | pair (r t : Slice)
  | bytes (s : Slice)
  | tag (n : Nat)
  | bit (b : Bool)
  | raw (s : Slice)
  | thin (p : Pointer)
  | array (v : Slice)
  | cast (c : Except TryFromSliceError Slice)
  | decoded (s : Option Nat)
  | scalar (s : Nat)
  | err
  | bad
  | residual
  | stop
  | ok (s : Nat)
  | proceed (s : Nat)
  | result (accepted : Bool)
  | keyArray (k : Bytes)
  | keyBytes (k : Bytes)
  | digest (d : Bytes)
  | hashRef (d : Bytes)
  | pointRef (p : Point)
  | point (p : Point)
  | zeros
  | buffer
  | limbs (kind : Kind) (writable : Bool) (width localId : Nat)
  | compressed (enc : Bytes)
  | encodedRef (enc : Bytes)

abbrev Locals := List (Nat × Val)

def start (v : Slice) (k : Bytes) (msg : Hash) (p : Point) : Locals :=
  [(1,.key k p),(2,.signature v),(3,.message msg)]

def clear (i : Nat) : Locals → Locals
  | [] => []
  | (j,v) :: tail => if i = j then clear i tail else (j,v) :: clear i tail

def put (s : Locals) (i : Nat) (v : Val) : Locals := (i,v) :: clear i s

def read (s : Locals) (a : Arg) : Option (Val × Locals) := do
  let v ← s.lookup a.slot
  return (v,if a.moved then clear a.slot s else s)

def operands (s : Locals) : List Arg → Option (Locals × Locals)
  | [] => some ([],s)
  | a :: rest => do
    let (v,t) ← read s a
    let (vs,u) ← operands t rest
    return ((a.slot,v) :: vs,u)

/-- Casts change the pointer form, preserving the source, extent and
access mode. Width here is in limbs. -/
def convert (src dst : Kind) (w : Bool) : Val → Option Val
  | .limbs form writable n i =>
    if form = src ∧ writable = w then some (.limbs dst writable n i) else none
  | _ => none

def unary (i : Nat) (v : Val) (op : Expr) : Option Val :=
  match op, v with
  | .unsizeSig, .signature s => some (.input s)
  | .field 0, .pair r _ => some (.bytes r)
  | .field 1, .pair _ t => some (.bytes t)
  | .metadata, .bytes s => some (.tag s.len)
  | .discr, .decoded s => some (.tag s.isSome.toNat)
  | .discr, .residual => some (.tag 1)
  | .borrow, .digest d => some (.hashRef d)
  | .borrow, .point p => some (.pointRef p)
  | .pointField, .key _ p => some (.pointRef p)
  | .keyField, .key k _ => some (.keyArray k)
  | .unsizeKey, .keyArray k => some (.keyBytes k)
  | .point, .zeros => some .buffer
  | .limbs true 8, .buffer => some (.limbs .array true 8 i)
  | .limbs false 8, .point _ => some (.limbs .array false 8 i)
  | .limbs false 4, .scalar _ => some (.limbs .array false 4 i)
  | .unsizeLimbs w, x => convert .array .slice w x
  | .rawLimbs w, x => convert .slice .rawSlice w x
  | .castLimbs w, x => convert .rawSlice .thin w x
  | .compressed, .compressed enc => some (.encodedRef enc)
  | .rawBytes, .bytes s => some (.raw s)
  | .castBytes 32, .raw s => some (.thin s.asPtr)
  | .reborrow, .thin p => some (.array p.as32)
  | .okArray, .array s => some (.cast (.ok s))
  | .unwrapErr, .err | .unwrapErr, .residual => some .bad
  | .residual, .bad => some .residual
  | .stop, .residual => some .stop
  | .unwrapBreak, .stop => some .residual
  | .eqInt n, .tag j => some (.bit (j == n))
  | .errReturn, .bad => some (.result false)
  | .unwrapSome, .decoded (some s) => some (.scalar s)
  | .okScalar, .scalar s => some (.ok s)
  | .unwrapOk, .ok s => some (.scalar s)
  | .proceed, .scalar s => some (.proceed s)
  | .unwrapContinue, .proceed s => some (.scalar s)
  | .transfer, .scalar s => some (.scalar s)
  | .transfer, .point p => some (.point p)
  | _, _ => none

def expression (op : Expr) : Locals → Option Val
  | [] =>
    match op with
    | .zeroArray 0 8 => some .zeros
    | .okUnit => some (.result true)
    | .badSignature => some (.result false)
    | .wrongLength => some (.cast (.error .wrongLength))
    | .errScalar => some .err
    | _ => none
  | [(i,v)] => unary i v op
  | _ => none

def statement (s : Locals) : Statement → Option Locals
  | .live i | .dead i => some (clear i s)
  | .assign i op args => do
    let (vs,t) ← operands s args
    let v ← expression op vs
    return put t i v
  | .assume a => do
    let (.bit true,t) ← read s a | none
    return t

inductive Step where
  | jump (next : Nat) (tag : Option Nat) (s : Locals)
  | issue (svc : Service) (args : List Val) (imm : Option Nat) (unwind : Bool)
      (dst next : Nat) (s : Locals)
  | ret (ok : Bool)

def tag : Val → Option Nat
  | .tag n => some n
  | .bit b => some b.toNat
  | _ => none

/-- Resolve X0 through X3 at the call, including the destination. Require
four distinct initialized locals and the compiler's output register list. -/
def assembly (s : Locals) (xs : List Val) (regs : List Nat) (n : Nat) (u : Bool) :
    Option Step := do
  let [.limbs .thin true 8 i, .limbs .thin false 4 j,
       .limbs .thin false 8 l, .limbs .thin false 4 h] := xs | none
  guard ([i,j,l,h].Nodup ∧ regs = [10,11,12,13,14,15,16,17,20,21,22,23,24,25,30,4,5,6,7,8,9])
  let .buffer ← s.lookup i | none
  let .scalar a ← s.lookup j | none
  let .point b ← s.lookup l | none
  let .scalar c ← s.lookup h | none
  return .issue .group [.scalar a,.point b,.scalar c] none u i n s

def terminate (s : Locals) : Term → Option Step
  | .call d f args imm n u => do
    let (vs,t) ← operands s args
    return .issue f (vs.map Prod.snd) imm u d n t
  | .assembly args regs n u => do
    let (vs,t) ← operands s args
    assembly t (vs.map Prod.snd) regs n u
  | .branch test cases alt => do
    let (v,t) ← read s test
    let k ← tag v
    return .jump ((cases.lookup k).getD alt) (some k) t
  | .go n => some (.jump n none s)
  | .impossible => none
  | .done => do
    let .result ok ← s.lookup 0 | none
    return .ret ok

def step (code : List Code) (pc : Nat) (s : Locals) : Option Step := do
  let b ← code[pc]?
  let t ← b.body.foldlM statement s
  terminate t b.term

theorem erased : blocks.map Code.erase = program := by rfl

theorem assume_true {s t : Locals} {a : Arg} :
    statement s (.assume a) = some t ↔ read s a = some (.bit true,t) := by
  cases h : read s a with
  | none => simp [statement,h]
  | some pair =>
    rcases pair with ⟨val,r⟩
    cases val <;> simp [statement,h]
    rename_i b
    cases b <;> simp

#print axioms erased
#print axioms assume_true
end Fastpq.Security.DeployMir.Machine
