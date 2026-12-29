import Fastpq.Security.CounterWalk
import Fastpq.Security.CounterReturn
import Fastpq.Security.ReturnCleanup
import Fastpq.Security.BlockReader

/-! The effect experiment uses the work producer blocks, both Result
branches, the live return slots, checked destruction of the local owners
and the final copy to the caller. The chosen placement and owners give one
normal execution of this projection. Other placements and cleanup effects
are governed by the memory and frame theorems in the imported modules. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/iroha_core/src/block.rs::fn validate_static_with_snapshot(

namespace Fastpq.Security.ReturnedPayment
open FieldRealization FixedAirInputs VerifierSchedule Native
open ReportVerifier (input)
open ReportOperands (prepare counts)
open CounterReturn (pairOf tripleOf)
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 500000

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (r : Abi.Relation) {row : Nat} {q : Receipt}

theorem fields (pad : UInt64) (x : BodyArguments.Inputs UInt64) (c : ReportInputs.Counts) :
    CounterWalk.outputs pad (ReportInputs.args x c) = (pairOf pad c,tripleOf pad c) := rfl

theorem records (x : BodyArguments.Inputs UInt64) (pad : UInt64)
    (ok : Implementation.decision v p h a log = some (row,q)) :
    let c := counts (input v p h a log row q)
    CounterWalk.computed pad (ReportBounds.attempt v p h a log) q =
      some (pairOf pad c,tripleOf pad c) := by
  have eq := congrArg (CounterWalk.outputs pad) (ReportOperands.decision v p h a log x ok)
  rewrite [fields] at eq
  exact (CounterWalk.counted pad v p h a log ok).trans (congrArg some eq.symm)

def produce (x : BodyArguments.Inputs UInt64) (plans : Nat) (pad : UInt64) (n : Nat) (b : Receipt) :=
  (CounterWalk.computed pad (ReportBounds.attempt v p h a log) b).bind fun z =>
    CounterReturn.staged r (prepare x (input v p h a log n b)) plans pad z.1 z.2

theorem produced (x : BodyArguments.Inputs UInt64) (plans : Nat) (pad : UInt64)
    (ok : Implementation.decision v p h a log = some (row,q)) :
    let t := input v p h a log row q
    ∃ s, produce v p h a log r x plans pad row q = some s ∧
      ReportInputs.Path r (prepare x t) (counts t) s := by
  let t := input v p h a log row q
  obtain ⟨s,staged,path⟩ := CounterReturn.path r (prepare x t) plans pad (counts t)
  exact ⟨s,Option.bind_eq_some_iff.mpr ⟨_,records v p h a log x pad ok,staged⟩,path⟩

def finish (s : ReportMachine.State) :=
  ((ReportMachine.run (ReportCode.code r) 114 991 {s with copies := []}).map ReportExecution.inspect).bind
    (ReturnCleanup.replay (ReportExit.context r) (fun _ _ m => m) (fun _ _ m => m)
      ReportMemory.permissions (ReturnCleanup.owners (80*4)) ReturnCleanup.descriptors)

theorem finished (t : ReportMachine.Args) (s : ReportMachine.State)
    (live : ReportInputs.project s.mem = ReportMachine.initial t) :
    finish r s = ReturnCleanup.canonical r t :=
  congrArg (fun u : Option ReportExecution.Snapshot => u.bind (ReturnCleanup.replay (ReportExit.context r)
      (fun _ _ m => m) (fun _ _ m => m) ReportMemory.permissions
      (ReturnCleanup.owners (80*4)) ReturnCleanup.descriptors)) (ReportInputs.execute_live r t s live)

def returned (x : BodyArguments.Inputs UInt64) (plans : Nat) (pad : UInt64) (n : Nat) (b : Receipt) :=
  (produce v p h a log r x plans pad n b).bind (finish r)

theorem transferred (x : BodyArguments.Inputs UInt64) (plans : Nat) (pad : UInt64)
    (ok : Implementation.decision v p h a log = some (row,q)) :
    returned v p h a log r x plans pad row q = some (Codegen.result v p h a log (row,q)) := by
  let t := input v p h a log row q
  obtain ⟨s,done,path⟩ := produced v p h a log r x plans pad ok
  have live := ReportInputs.initial_from_prelude r (prepare x t) (counts t) s path
  have same : ReportInputs.args (prepare x t) (counts t) = t := ReportOperands.decision v p h a log x ok
  rewrite [same] at live
  have fit := (ReportBounds.widths v p h a log ok).1
  exact Option.bind_eq_some_iff.mpr ⟨s,done,
    (finished r t s live).trans (ReturnCleanup.canonical_eq r t fit.rootWidth fit.counters)⟩

private theorem bind_map {α β γ : Type} (u t : Option (α × β)) (f : α → β → Option γ)
    (g : α × β → γ) (same : u = t) (ok : ∀ x y, t = some (x,y) → f x y = some (g (x,y))) :
    (u.bind fun z => f z.1 z.2) = t.map g := by
  subst u
  cases t with
  | none => rfl
  | some z => exact ok z.1 z.2 rfl

def result (x : BodyArguments.Inputs UInt64) (plans : Nat) (pad : UInt64) :=
  (ReportVerifier.routed v p h a log).bind fun z => returned v p h a log r x plans pad z.1 z.2

theorem result_eq (x : BodyArguments.Inputs UInt64) (plans : Nat) (pad : UInt64) :
    result v p h a log r x plans pad =
      (Implementation.decision v p h a log).map (Codegen.result v p h a log) :=
  bind_map (ReportVerifier.routed v p h a log) (Implementation.decision v p h a log)
    (returned v p h a log r x plans pad) (Codegen.result v p h a log)
    (ReportVerifier.routed_eq ..) (fun _ _ ok => transferred v p h a log r x plans pad ok)

variable (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  {σ : Type} (f : VerifierReport.Event → σ) (offset : UInt64)

/-- The dummy values stand for dead words. The input theorem quantifies
over every choice of those words, plan offset and tag padding. -/
def scratch : BodyArguments.Inputs UInt64 := ⟨0,0,0,0,fun _ => 0,fun _ => 0,0⟩

def accepts :=
  ReportVerifier.accepts v p h a log raw r l f offset &&
    (result v p h (Codegen.submitted a l) log r scratch 0 0).isSome

theorem accepts_eq :
    accepts v p h a log r l raw f offset = Link.LoadedImage.accepts v p h a log l raw f r offset := by
  simp only [accepts,ReportVerifier.mir_agreement,Link.LoadedImage.mir_agreement,Codegen.mir_eq,result_eq]
  cases Implementation.decision v p h (Codegen.submitted a l) log <;> rfl

theorem authorized {c text signed d x src sheet fields}
    (g : BlockReader.admitted c text signed d x src)
    (w : LedgerRows.Witness v h.code sheet src.fixed.statement fields) :
    BlockReader.Corresponds c text signed d x v h.code sheet src fields ∧
    TransferPolicy.Allowed x.world x.actor x.source ∧
    ValidationFee.Admitted c.origin.funded.fees d.tx :=
  ⟨BlockReader.every_witness.mp ⟨g,w⟩,(ReportPayment.authorized v h g.2 w).2⟩

end
end Fastpq.Security.ReturnedPayment
