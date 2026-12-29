import FastpqBundleMachine

/-! The two compiled callers supply the proof slice, DeepVerifier word
and nine VerifyLimits fields. Recover the bytes and policy at the call,
then execute the retained wrapper with the typed verification body.
The caller has already prepared the typed public statement and relation. -/
namespace Fastpq.Security.BundleVerify
open BundleCall (Input Arguments path moves)
open Native.Abi (Relation)
open ReturnBytes (Memory Has load)
open DecoderRefinement (words bytesOf)
open NoritoProof (Bytes)
open Codegen (Segment)
open Link.NativeLoading (placement)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

def limits (s : Segment) :=
  [s.transitions,s.batch,s.proof,s.layers,s.queries,s.chunks,s.path,s.arity,s.row]

def interpret (alloc : UInt64) (bs : Bytes) : Option Segment := do
  let [tx,batch,proof,layers,queries,chunks,n,arity,row] := words bs | none
  return ⟨tx,batch,proof,layers,queries,chunks,n,arity,row,alloc.toNat⟩

theorem decode (s : Segment) (a : UInt64) (same : a.toNat = s.allocation)
    (fit : ∀ k ∈ limits s, k < 2^64) :
    interpret a (bytesOf (limits s)) = some s := by
  rw [interpret,ReturnBytes.words_exact _ fit,same];rfl

def receive (a : Arguments UInt64) (m : Memory) : Option (Bytes × Segment) := do
  let .val allocation := a.call.x0 | none
  let .val p := a.call.x2 | none
  let .val n := a.call.x3 | none
  let .sp table := a.call.x4 | none
  let after := DecodeMoves.execute a.moves m
  let bytes ← load after p.toNat n.toNat
  let records ← load after table 72
  let l ← interpret allocation records
  return (bytes,l)

private theorem separate (xs : List DecodeMoves.Transfer) (p n : Nat)
    (bound : ∀ x ∈ xs, x.dst+x.size < p) :
    DecodeMoves.origin xs p n = some p := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    have done := bound x (.head _)
    have h : ¬ (x.dst ≤ p ∧ p+n ≤ x.dst+x.size) := by omega
    rw [DecodeMoves.origin]
    simp only [h,Nat.le_of_lt done,or_true,↓reduceIte]
    exact ih (fun a ha => bound a (.tail _ ha))

theorem slice (r : Relation) (m : Memory) (p n : Nat) (above : 0x12008 ≤ p) :
    load (DecodeMoves.execute (moves r) m) p n = load m p n := by
  apply DecodeMoves.load_eq
  intro i hi
  apply DecodeMoves.origin_ok m (moves r).reverse p p n _ i hi
  apply separate
  intro t ht
  have before : ((moves r).reverse.all fun x => decide (x.dst+x.size < 0x12008)) = true := by
    cases r <;> decide
  have small := of_decide_eq_true (List.all_eq_true.mp before t ht)
  omega

structure Supplied (x : Input UInt64) (m : Memory) (bs : Bytes) (l : Segment) : Prop where
  frame : x.frame ≠ 0
  separate : 0x12008 ≤ x.bytes.toNat
  size : x.length.toNat = bs.length
  proof : Has m x.bytes.toNat bs
  table : Has m 0x11030 (bytesOf (limits l))
  allocation : x.verifier.toNat = l.allocation
  fit : ∀ k ∈ limits l, k < 2^64

theorem received (r : Relation) (x : Input UInt64) (m : Memory) (bs : Bytes)
    (l : Segment) (sup : Supplied x m bs l) :
    receive (BundleCall.expected x r) m = some (bs,l) := by
  have raw := (ReturnBytes.load_has _ _ _).mpr sup.table
  rw [ReturnBytes.width,show 8 * (limits l).length = 72 from rfl] at raw
  have moved := DecodeMoves.load_eq (DecodeMoves.execute (moves r) m) m
    (path r).limits 0x11030 72 (BundleCall.limits r m)
  have proof := slice r m x.bytes.toNat x.length.toNat sup.separate
  rw [sup.size] at proof
  have full := proof.trans ((ReturnBytes.load_has _ _ _).mpr sup.proof)
  have args : receive (BundleCall.expected x r) m = do
      let bytes ← load (DecodeMoves.execute (moves r) m) x.bytes.toNat x.length.toNat
      let records ← load (DecodeMoves.execute (moves r) m) (path r).limits 72
      let seg ← interpret x.verifier records
      return (bytes,seg) := by cases r <;> rfl
  rw [args,sup.size,full,moved,raw]
  simp only [bind,Option.bind_some,decode l x.verifier sup.allocation sup.fit];rfl

def enter (r : Relation) (slide : UInt64) (x : Input UInt64) (m : Memory) := do
  let (a,_,_) ← BundleCall.invoke r slide x
  receive a m

theorem read (r : Relation) (slide : UInt64) (hs : placement slide)
    {x m bs l} (sup : Supplied x m bs l) :
    enter r slide x m = some (bs,l) := by
  rw [enter,BundleCall.invoke_entry r slide hs x sup.frame]
  exact received r x m bs l sup

theorem exhausted (r : Relation) (slide : UInt64) (x : Input UInt64) (m : Memory)
    (last : x.frame = 0) : enter r slide x m = none := by
  rw [enter,BundleCall.exhausted r slide x last];rfl

open FieldRealization FixedAirInputs
noncomputable section
variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)
  (r : Relation) (slide : UInt64)

def verify (x : Input UInt64) (m : Memory) : Option Bool := do
  let (bytes,l) ← enter r slide x m
  return BundleMachine.accepts v p h {a with bytes} log l raw f r slide

theorem decision (hs : placement slide) {x m bs l} (sup : Supplied x m bs l) :
    verify v p h a log raw f r slide x m =
      some (Implementation.decision v p h
        (Codegen.submitted {a with bytes := bs} l) log).isSome := by
  rw [verify,read r slide hs sup]
  exact congrArg some (BundleMachine.decision v p h {a with bytes := bs} log l raw f r slide hs)

theorem refused {x m} (bad : enter r slide x m = none) :
    verify v p h a log raw f r slide x m = none := by
  rw [verify,bad];rfl

end
end Fastpq.Security.BundleVerify
