import FastpqDeployTapeInputs

/-! The outer guard runs before the phase reset. The context guard runs
inside decode_fields, after that reset. Both compare the address, length
and marked digest. Equality of the triples does not imply byte equality.
TODO: derive borrow stability across retries from the host reads. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn decode_payload(&mut self, bytes: &[u8]) -> Result<(), Error> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::let identity = (bytes.as_ptr() as usize, bytes.len(), Hash::new(bytes));
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::if self.context_source.is_some_and(|source| source != identity) {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::enum TapePhase {
namespace Fastpq.Security.DeployTapeIdentity
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployArchiveFinish (Phase)
open DeployArchiveRead (Tape Full)
open DeployArchiveRecord (data)
open DeployTapePools (Recovered)
open DeployTapeAllocate (Supply Issued)
open DeployTapeDeposit (Outputs)
open DeployTapeWalk (next)
open StatementBinding (field)
set_option maxHeartbeats 720000
set_option maxRecDepth 12288

structure Identity where
  ptr : Nat
  size : Nat
  hash : Hash
  deriving DecidableEq

def identify (ptr : Nat) (bs : Bytes) : Identity :=
  ⟨ptr,bs.length,HashWriter.new PaymentDigest.payment bs⟩

structure Input where
  outer : Identity
  context : Identity
  tape : Tape

/-- Compute the context address after its compact prefix. This projection
uses canonical inputs. It omits partial state left by syntax errors. -/
def input (base : Nat) (raw : Bytes) (i : Nat) : Option Input := do
  let span ← DeployTapeWindow.locate raw i
  let bs ← span.get raw
  let (ctx,tail) ← next bs
  let d ← EffectTape.read bs
  let a := base + span.start
  return ⟨identify a bs,identify (a+(bs.length-tail.length-ctx.length)) ctx,
    DeployArchiveRead.fromData d⟩

def packet (base off : Nat) (t : Tape) : Input :=
  let ctx := EffectContext.body (data t).context
  let a := base + off
  ⟨identify a (DeployArchiveRead.bytes t),
   identify (a+((field ctx).length-ctx.length)) ctx,t⟩

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P} {u : Supply}
  {r : Full} {lim : DeployArchiveRecord.Limits} {g : Issued u r lim} {os : Outputs}
  {pool i : Nat} {raw : Bytes} {stable : Bool} {t : Tape}

theorem view (ok : Recovered c g os pool raw stable) (hit : r.tapes[i]? = some t) :
    ∃ span, DeployTapeWindow.locate raw i = some span ∧
      span.get raw = some (DeployArchiveRead.bytes t) ∧
      ∀ base, input base raw i = some (packet base span.start t) := by
  obtain ⟨read,parsed⟩ := DeployTapeWindow.borrowed ok hit
  change DeployTapeWindow.tape raw i = some (DeployArchiveRead.bytes t) at read
  obtain ⟨span,found,got⟩ := Option.bind_eq_some_iff.mp read
  refine ⟨span,found,got,?_⟩
  intro base
  let ctx := EffectContext.body (data t).context
  let tail := field (EffectTape.sequence (data t).effects)
  have head : next (DeployArchiveRead.bytes t) = some (ctx,tail) :=
    DeployTapeWalk.nextField ctx tail
  have width : (DeployArchiveRead.bytes t).length - tail.length = (field ctx).length := by
    change (field ctx ++ tail).length - tail.length = _
    rw [List.length_append,Nat.add_sub_cancel]
  simp only [input,found,bind,Option.bind,got,head,parsed,width,pure]
  rfl

structure State where
  phase : Phase
  source : Option Identity
  context : Option Identity

def fresh : State := ⟨.pending,none,none⟩
def bound (x : Input) (p : Phase) : State := ⟨p,some x.outer,some x.context⟩

def conflict (old : Option Identity) (x : Identity) : Bool :=
  match old with
  | none => false
  | some a => decide (a ≠ x)

def enter (s : State) (x : Input) : State × Bool :=
  if s.phase = .taken ∨ conflict s.source x.outer = true then (s,false)
  else
    let next := {s with phase := .pending, source := some x.outer}
    if conflict s.context x.context then (next,false)
    else (bound x .pending,true)

theorem initial (x : Input) : enter fresh x = (bound x .pending,true) := by
  simp [enter,fresh,conflict]

theorem retry (x : Input) (p : Phase) (live : p ≠ .taken) :
    enter (bound x p) x = (bound x .pending,true) := by
  simp [enter,bound,conflict,live]

theorem denied (x y : Input) (p : Phase) (bad : x.outer ≠ y.outer) :
    enter (bound x p) y = (bound x p,false) := by
  simp [enter,bound,conflict,bad]

theorem relocated (a b off : Nat) (t : Tape) (p : Phase) (diff : a ≠ b) :
    enter (bound (packet a off t) p) (packet b off t) = (bound (packet a off t) p,false) := by
  apply denied
  intro eq
  exact diff (Nat.add_right_cancel (show a + off = b + off from congrArg Identity.ptr eq))

theorem changedContext (x y : Input) (p : Phase) (live : p ≠ .taken)
    (same : x.outer = y.outer) (bad : x.context ≠ y.context) :
    enter (bound x p) y = (bound x .pending,false) := by
  simp [enter,bound,conflict,live,same,bad]

theorem terminal (x y : Input) :
    enter (bound x .taken) y = (bound x .taken,false) := by
  simp [enter,bound]

#print axioms view
#print axioms initial
#print axioms retry
#print axioms denied
#print axioms relocated
#print axioms changedContext
#print axioms terminal
end Fastpq.Security.DeployTapeIdentity
