import Fastpq.Security.ReturnedPayment

/-! The return path with arbitrary heap grants, saved registers, observer
effects, and caller buffers. A descriptor failure suppresses the return
even on a successful verification. The frame contract does not assume
that any of the five local cleanup calls succeeds. -/

namespace Fastpq.Security.ReturnExecution
open FieldRealization FixedAirInputs VerifierSchedule
open BodyArguments (boundSP resultSlot)
open ReportVerifier (input)
open ReportOperands (prepare counts)
open ReportExecution (expected snapshot)
open ReturnCleanup (replay Inputs Clear Callers)
open ReturnBytes (Rights Memory Access)
open ReportExit (Context Observer Quiet Drop)
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 450000

structure Frame where
  context : Context
  drop : Drop
  observe : Observer
  rights : Rights
  owners : ReportDrop.Owners
  memory : Memory
  args : BodyArguments.Inputs UInt64
  plans : Nat
  padding : UInt64

structure Valid (c : Frame) : Prop where
  visible : Inputs c.owners c.memory
  clear : Clear c.owners
  callers : Callers c.drop
  quiet : Quiet c.observe
  writable : ReportExit.outside c.context.out.toNat
  access : Access c.rights (boundSP+8600) (boundSP+8672) resultSlot

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (c : Frame)

def released := (ReportDrop.series boundSP ReportDrop.boundCalls c.owners c.memory).isSome

def finish (s : ReportMachine.State) :=
  ((ReportMachine.run (ReportCode.code c.context.r) 114 991 {s with copies := []}).map
    ReportExecution.inspect).bind
    (replay c.context c.drop c.observe c.rights c.owners c.memory)

private theorem bindResult {α β : Type} {u : Option α} {x : α} {f : α → Option β}
    {y : Option β} (atX : u = some x) (done : f x = y) : u.bind f = y := by
  rw [atX,Option.bind_some,done]

theorem read (valid : Valid c) (t : ReportMachine.Args) (s : ReportMachine.State)
    (live : ReportInputs.project s.mem = ReportMachine.initial t)
    (root : t.root < 256^32) (small : ∀ n ∈ Codegen.counters (expected t), n < 2^64) :
    finish c s = if released c then some (t.root,expected t) else none := by
  have hash : (expected t).hashCalls < 2^64 := small _ (by simp [Codegen.counters])
  have out := (ReportInputs.execute_live c.context.r t s live).trans
    (ReportExecution.returned c.context.r t hash)
  unfold finish
  apply bindResult out
  exact ReturnCleanup.replay_eq c.context c.drop c.observe c.rights c.owners c.memory
    t.root (expected t) valid.visible valid.clear valid.callers valid.quiet valid.writable
    valid.access root small

def pass (row : Nat) (q : Receipt) :=
  (ReturnedPayment.produce v p h a log c.context.r c.args c.plans c.padding row q).bind (finish c)

theorem pass_eq (valid : Valid c) (row : Nat) (q : Receipt)
    (ok : Implementation.decision v p h a log = some (row,q)) :
    pass v p h a log c row q =
      if released c then some (Codegen.result v p h a log (row,q)) else none := by
  let t := input v p h a log row q
  obtain ⟨s,done,path⟩ :=
    ReturnedPayment.produced v p h a log c.context.r c.args c.plans c.padding ok
  have live := ReportInputs.initial_from_prelude c.context.r (prepare c.args t) (counts t) s path
  have eq : ReportInputs.args (prepare c.args t) (counts t) = t :=
    ReportOperands.decision v p h a log c.args ok
  rewrite [eq] at live
  have fit := (ReportBounds.widths v p h a log ok).1
  unfold pass
  apply bindResult done
  exact read c valid t s live fit.rootWidth fit.counters

def result :=
  (ReportVerifier.routed v p h a log).bind fun z => pass v p h a log c z.1 z.2

private theorem gated {α β γ : Type} (u t : Option (α × β)) (f : α → β → Option γ)
    (g : α × β → γ) (b : Bool) (same : u = t)
    (ok : ∀ x y, t = some (x,y) → f x y = if b then some (g (x,y)) else none) :
    (u.bind fun z => f z.1 z.2) = if b then t.map g else none := by
  subst u
  cases t with
  | none => cases b <;> rfl
  | some z => exact ok z.1 z.2 rfl

theorem result_eq (valid : Valid c) :
    result v p h a log c = if released c then
      (Implementation.decision v p h a log).map (Codegen.result v p h a log) else none :=
  gated (ReportVerifier.routed v p h a log) (Implementation.decision v p h a log)
    (pass v p h a log c) (Codegen.result v p h a log) (released c)
    (ReportVerifier.routed_eq ..) (pass_eq v p h a log c valid)

theorem no_result (valid : Valid c) (failure : released c = false) :
    result v p h a log c = none := by
  rw [result_eq v p h a log c valid,failure]
  rfl

variable (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  {σ : Type} (f : VerifierReport.Event → σ) (offset : UInt64)

theorem accepts (valid : Valid c) :
    (result v p h (Codegen.submitted a l) log c).isSome =
    (ReturnedPayment.accepts v p h a log c.context.r l raw f offset && released c) := by
  rewrite [result_eq _ _ _ _ _ _ valid,ReturnedPayment.accepts_eq,
    Link.LoadedImage.mir_agreement,Codegen.mir_eq]
  cases released c <;> cases Implementation.decision v p h (Codegen.submitted a l) log <;> rfl

theorem admitted (valid : Valid c) {origin text signed d request sheet cols}
    (g : BlockReader.admitted origin text signed d request a.source)
    (w : LedgerRows.Witness v h.code sheet a.source.fixed.statement cols)
    (ok : (result v p h (Codegen.submitted a l) log c).isSome = true) :
    ReturnedPayment.accepts v p h a log c.context.r l raw f offset = true ∧
    released c = true ∧
    BlockReader.Corresponds origin text signed d request v h.code sheet a.source cols ∧
    TransferPolicy.Allowed request.world request.actor request.source ∧
    ValidationFee.Admitted origin.origin.funded.fees d.tx := by
  rw [accepts v p h a log c l raw f offset valid,Bool.and_eq_true] at ok
  exact ⟨ok.1,ok.2,ReturnedPayment.authorized v h g w⟩

end
end Fastpq.Security.ReturnExecution
