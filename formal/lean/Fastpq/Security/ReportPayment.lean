import Fastpq.Security.ReportOperands
import Fastpq.Security.ReportTry
import Fastpq.Security.ReportMemory
import Fastpq.Security.PaymentOrigin

/-! Carry the accepted receipt into both the decoded return buffer and
the block admission theorem. A real call may use any permitted placement.
The canonical placement makes the same computation available to the
security experiment without a separate memory-success premise. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(

namespace Fastpq.Security.ReportPayment
open FieldRealization FixedAirInputs VerifierSchedule Native
open ReportVerifier (input)
open ReportOperands (prepare counts)
open ReportMachine (State)
open ReturnBytes (Rights Memory Access Apart)
noncomputable section
set_option maxRecDepth 8192
set_option maxHeartbeats 410000

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (r : Abi.Relation) {row : Nat} {q : Receipt}

def read (s : State) (rights : Rights) (m : Memory) (sp out : Nat) :
    Option (Nat × VerifierReport.Work) := do
  let final ← (ReportMachine.run (ReportCode.code r) 114 991 {s with copies := []}).map ReportExecution.inspect
  let after ← ReportMemory.replay rights m sp out final
  ReturnBytes.readResult after out

theorem live (x : BodyArguments.Inputs UInt64) (s : State)
    (ok : Implementation.decision v p h a log = some (row,q))
    (path : let t := input v p h a log row q
            ReportInputs.Path r (prepare x t) (counts t) s)
    (rights : Rights) (m : Memory) (sp out : Nat) (outside : ReturnBytes.Apart sp 8776 out 112)
    (access : Access rights (sp+8600) (sp+8672) out) :
    read r s rights m sp out = some (Codegen.result v p h a log (row,q)) := by
  let t := input v p h a log row q
  have init := ReportInputs.initial_from_prelude r (prepare x t) (counts t) s path
  have same : ReportInputs.args (prepare x t) (counts t) = t := ReportOperands.decision v p h a log x ok
  rw [same] at init
  have fit := (ReportBounds.widths v p h a log ok).1
  have replay := ReportMemory.recover r t rights m sp out outside access fit.rootWidth fit.counters
  simp only [ReportMemory.result,← ReportInputs.execute_live r t s init] at replay
  exact replay

theorem from_leaves (x : BodyArguments.Inputs UInt64) (b d : State) (pad₁ pad₂ : UInt64)
    (ok : Implementation.decision v p h a log = some (row,q))
    (leaves : let t := input v p h a log row q
              ReportTry.Leaves r (prepare x t) (counts t) b d pad₁)
    (rights : Rights) (m : Memory) (sp out : Nat) (outside : ReturnBytes.Apart sp 8776 out 112)
    (access : Access rights (sp+8600) (sp+8672) out) :
    ∃ last, ReportTry.execute 3774320 (ReportInputs.setup d 0x20b0 0x2048) pad₂ = some last ∧
      read r {mem := last} rights m sp out = some (Codegen.result v p h a log (row,q)) := by
  let t := input v p h a log row q
  obtain ⟨last,done,path⟩ :=
    ReportTry.path_from_leaves r (prepare x t) (counts t) b d pad₁ pad₂ leaves
  exact ⟨last,done,live v p h a log r x {mem := last} ok path rights m sp out outside access⟩

private theorem bind_map {α β γ : Type} (u t : Option (α × β)) (f : α → β → Option γ)
    (g : α × β → γ) (same : u = t) (ok : ∀ x y, t = some (x,y) → f x y = some (g (x,y))) :
    (u.bind fun z => f z.1 z.2) = t.map g := by
  subst u
  cases t with
  | none => rfl
  | some z => exact ok z.1 z.2 rfl

def result :=
  (ReportVerifier.routed v p h a log).bind fun z =>
    ReportMemory.canonical r (input v p h a log z.1 z.2)

theorem result_eq :
    result v p h a log r =
      (Implementation.decision v p h a log).map (Codegen.result v p h a log) := by
  refine bind_map (ReportVerifier.routed v p h a log) (Implementation.decision v p h a log)
    (fun n b => ReportMemory.canonical r (input v p h a log n b)) (Codegen.result v p h a log)
    (ReportVerifier.routed_eq ..) ?_
  intro n b eq
  have fit := (ReportBounds.widths v p h a log eq).1
  exact ReportMemory.canonical_eq r (input v p h a log n b) fit.rootWidth fit.counters

variable (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  {σ : Type} (f : VerifierReport.Event → σ) (offset : UInt64)

def accepts :=
  ReportVerifier.accepts v p h a log raw r l f offset &&
    (result v p h (Codegen.submitted a l) log r).isSome

theorem accepts_eq :
    accepts v p h a log r l raw f offset = Link.LoadedImage.accepts v p h a log l raw f r offset := by
  simp only [accepts,ReportVerifier.mir_agreement,Link.LoadedImage.mir_agreement,Codegen.mir_eq,result_eq]
  cases Implementation.decision v p h (Codegen.submitted a l) log <;> rfl

theorem authorized {c text signed d x src sheet fields}
    (g : PaymentOrigin.admitted c text signed d x src)
    (w : LedgerRows.Witness v h.code sheet src.fixed.statement fields) :
    PaymentOrigin.Corresponds c text signed d x v h.code sheet src fields ∧
    TransferPolicy.Allowed x.world x.actor x.source ∧
    ValidationFee.Admitted c.funded.fees d.tx :=
  ⟨PaymentOrigin.every_witness.mp ⟨g,w⟩,(NativePayment.authorized g.2 none false).2⟩

end
end Fastpq.Security.ReportPayment
