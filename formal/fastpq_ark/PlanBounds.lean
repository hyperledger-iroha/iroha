import BudgetPayment
import FastpqPlanPayment
import FastpqTransferDispatch
import FastpqInitialGate
import FastpqDispatchNative
import FastpqDispatchMeter
import FastpqDispatchOrigin
import FastpqDispatchProvenance
import FastpqDispatchGuards
import FastpqDispatchSites
import FastpqDispatchImage
import FastpqFundedBatch
import FastpqFundedAuthority
import FastpqIteratorRetention
import FastpqBundleProcessLoop
import FastpqArchiveBinding
import FastpqTransitionReceipt
import FastpqTransitionCaller
import FastpqPermitDomain
import FastpqUserPurpose
import FastpqSignedAmount
import FastpqExecutorMemo
import FastpqSignatureRoute

/-! Soundness for an ordinary transfer materialized from the signed bytes
and executed in the registered ISI model. The input fixes the initial
world and the entry census. It must be a successful producer result with
64-bit route identifiers. The event requires the very same plan, output
world, indexed AVL assignment, four leaf preimages and a witness of
the selected statement. The allocation result applies to every successful
reservation for the selected keys.
The Initial executor dispatches the single signed transfer without a
contract context or swap debit. The same run fixes both AIR leaf pairs.
A successful transfer also discharges the Initial permission lookup.
The gate preserves the signer through every normally returning handoff.
For the two arm64 adapters the instruction model reaches the policy
entry and restores the caller on normal resumption. The meter projection
derives the references from the signed singleton and the incoming ABI.
Given the constructor buffer at X3, the meter forwards the constructor’s
signed transaction pointer in X1. All five arguments match the MIR projection.
The origin selector tests the exact signed slot and three views of the
entry digest. It preserves the derived callback on a failed test.
The arm64 model reads the journal and seal, the callback depth, the
instruction vector and the entry-index tag from represented storage.
It takes the direct-body bit from the saved arguments. The three digest
comparisons use the typed results. The meter forwards the selected origin.
The getter reads the journal again to decide whether to save that origin.
Both normal returns carry the policy result to the meter. The wrapped
path also traces the panic payload back to the lifecycle frame. The typed
scope agrees with the branch given the journal option representation.
The placement result installs direct calls and callback addresses together
for a supplied symbol table. The linked image must still realize that table.
The tape producer below derives the census from the typed effects and
binds the selected row to the authority and purpose in the request.
The archive specialization recovers the full tape from canonical bytes,
recomputes the journal and fixes the direct transfer authorization preimage.
The source specialization derives the sorted rows, ordering digest and
root chain and requires byte equality with the submitted payload.
The Core specialization installs the entrypoint computed from the signed
payload and the actor digest in the registered executor. Its transcript and
captured effect must identify that same call and authority. The signature
uses that envelope under both arm64 admission routes, including the
relocated scalar comparison in the release-profile Graviola path.
The circuit and oracle hypotheses are those of BudgetPayment. -/
namespace Fastpq.Security.PlanBounds
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open ConcreteAir (Op Sheet)
open Verified (profile scale scale_sq)
open AuthenticatedExecution (Evidence)
open scoped Classical
noncomputable section
set_option maxHeartbeats 3000000
set_option maxRecDepth 16384

structure Input where
  request : IteratorExecution.Request
  image : IteratorMapping.Valid request.base
  budget : ComputedPayment.Config
  ptr : Nat
  tls : FieldDebit.Tls
  frame : PaymentDecision.Frame
  census : FundedStatement.Census
  initial : Iroha.Isi.Asset.Numeric.W
  record : PlanPayment.Record
  generated : PlanPayment.materialize request census initial = some record
  widths : TransferBridge.fits record.plan.source ∧ TransferBridge.fits record.plan.destination

def project (i : Input) : BudgetPayment.Input :=
  ⟨⟨PlanPayment.request i.request i.census i.record,i.image,ComputedPayment.budget i.budget,
    i.ptr,i.tls⟩,i.frame⟩

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {ops : List Op}
  {σ : Type} (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)

def execute (i : Input) (calls : Oracle.Table) :=
  BudgetPayment.execute p h f raw (project i) calls

/-- Any arena obtained from the original reservation produces the same
map and charge as the statement. Its live intervals cover the exact
occupied paths. The free chain and backing survive all indexed edits. -/
def Indexed (c : FundedStatement.Census) (x : FundedStatement.Input) (o : FundedStatement.Output) :=
  let ks := FundedDictionary.ordered (FundedStatement.keys c x)
  ∀ budget pool credits addr a rem,
    FundedArena.reserve budget pool ks.length credits addr = .ready a rem →
    ∃ b t, FundedBatch.run c.maxSteps a (fun _ => none) 0 ks =
        some ⟨b,o.table.path,o.table.steps,none⟩ ∧
      FundedBatch.Retained a b budget credits rem ks.length t ∧
      FundedTree.Covers t o.table ∧ o.table.steps ≤ 4 * ks.length

def Executed (i : Input) (d : Evidence) :=
  let r := i.record
  (∃ x y, TransferBridge.Admitted (PlanPayment.context i.census r) (LedgerPayment.actor d)
    (LedgerPayment.source d) (LedgerPayment.receiver d) d.action.quantity i.initial
    r.output.entry r.plan r.finalWorld x y) ∧
  FundedStatement.Ready i.census (PlanPayment.input r.message r.plan) r.output ∧
  PlanPayment.Rows profile h i.request i.census r ∧
  FundedRuntime.Allocated i.census (PlanPayment.input r.message r.plan) r.output ∧
  Indexed i.census (PlanPayment.input r.message r.plan) r.output ∧
  TransferDispatch.Bound profile h i.request i.census i.initial r d ∧
  InitialGate.Verified i.request.signedBytes i.initial d ∧
  DispatchNative.Verified i.request.signedBytes d i.initial r.finalWorld ∧
  DispatchMeter.Verified i.request.signedBytes d i.initial r.finalWorld ∧
  DispatchFeeMir.Verified i.request.signedBytes d ∧ DispatchConstructor.Verified ∧
  DispatchOrigin.Verified i.request.signedBytes d ∧
  DispatchProvenance.Verified i.request.signedBytes d i.initial r.finalWorld ∧
  DispatchGuards.Verified i.request.signedBytes d i.initial r.finalWorld ∧
  DispatchSites.Verified ∧ DispatchImage.Verified

theorem executed {i : Input} {calls d s}
    (ok : execute p h f raw i calls = some (d,s)) : Executed h i d := by
  obtain ⟨admitted,ready,rows⟩ :=
    PlanPayment.principal profile p h raw f calls (cfg := i.budget) (ptr := i.ptr)
      (tls := i.tls) i.generated i.widths ok
  have gen := PlanPayment.generated i.generated
  have made := FundedRuntime.prepared gen.prepared
  have seen := FundedSelection.observed profile p h raw f calls
    (q := PlanPayment.request i.request i.census i.record) (cfg := i.budget)
    (ptr := i.ptr) (tls := i.tls) ok
  have bound := TransferDispatch.bound profile h gen i.widths seen
  have native := DispatchNative.verified bound seen.signed seen.call
  have provenance := DispatchProvenance.verified seen.signed seen.call native
  have source := DispatchIdentity.identity profile p h raw f calls
    (q := PlanPayment.request i.request i.census i.record) (cfg := i.budget)
    (ptr := i.ptr) (tls := i.tls) ok
  exact ⟨admitted,ready,rows,made,(fun _ _ _ _ _ _ hold => FundedBatch.allocated made hold),
    bound,InitialGate.verified bound,native,DispatchMeter.verified seen.signed seen.call native,
    DispatchFeeMir.verified seen.signed seen.call,DispatchConstructor.verified,
    DispatchOrigin.verified seen.signed seen.call,
    provenance,DispatchGuards.verified seen.call provenance source,
    DispatchSites.verified,DispatchImage.verified⟩

def wins (i : Input) (calls : Oracle.Table) :=
  ∃ d s, execute p h f raw i calls = some (d,s) ∧
    ¬ (Executed h i d ∧ BudgetPayment.Authorized p h f raw (project i) calls d s ∧
      ∃ cols, LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols ∧
        BudgetPayment.Corresponds p h sheet f raw (project i) calls d s cols)

theorem witness {i : Input} {calls d s cols}
    (ok : execute p h f raw i calls = some (d,s))
    (air : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Executed h i d ∧ BudgetPayment.Authorized p h f raw (project i) calls d s ∧
      BudgetPayment.Corresponds p h sheet f raw (project i) calls d s cols :=
  ⟨executed p h f raw ok,BudgetPayment.witness p h sheet f raw ok air⟩

theorem subset (i : Input) (calls : Oracle.Table) :
    wins p h sheet f raw i calls → BudgetPayment.wins p h sheet f raw (project i) calls := by
  rintro ⟨d,s,ok,no⟩
  refine ⟨d,s,ok,?_⟩
  rintro ⟨auth,cols,a,t,bound,rows⟩
  have air : LedgerRows.Witness profile h.code sheet a.input.candidate.source.fixed.statement cols :=
    (BlockReader.every_witness.mpr rows).2
  rw [bound.verified.candidate] at air
  exact no ⟨executed p h f raw ok,auth,cols,air,a,t,bound,rows⟩

variable (submit : Nat → Oracle.Table → Input)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let i := submit w d
    let calls := ByteVerifier.calls profile (pub p h)
      (Implementation.request p (Machine.project
        (BundlePayment.project .effect (IteratorPayment.project (ProviderPayment.project (BudgetPayment.project (project i))))).item)) d
    .stop (decide (wins p h sheet f raw i calls))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_le {t : Nat} (player : ReceiptGame.Player t) (d : Oracle.Table) :
    Game.prob (play p h sheet f raw submit player d) ≤
    Game.prob (BudgetPayment.play p h sheet f raw (fun w c => project (submit w c)) player d) := by
  induction player generalizing d with
  | finish w =>
    rw [play,BudgetPayment.play]
    apply AdmittedGame.stop
    exact subset p h sheet f raw _ _
  | read a next ih =>
    rw [play,BudgetPayment.play]
    split
    · exact ih _ _
    · exact AdmittedGame.read _ _ _ _ (fun y => ih y _)

theorem classical (loaded : ConcreteAir.load ops sheet = some h)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h sheet f raw submit player []) < 1/2^157 :=
  lt_of_le_of_lt (play_le p h sheet f raw submit player [])
    (BudgetPayment.classical p h sheet f raw _ loaded player)

open Purified

theorem quantum (loaded : ConcreteAir.load ops sheet = some h) (input : Nat → Input)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h sheet f raw (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  refine le_trans (AdmittedGame.measure _ _ _ ?_)
    (BudgetPayment.quantum p h sheet f raw loaded (fun w => project (input w)) run)
  intro w
  rw [decide_eq_true_eq,decide_eq_true_eq]
  exact subset p h sheet f raw _ _

/-- The joint producer needs the typed tape, two resource limits, the
signed request and the initial world. It computes the other keys, the
incarnation, scale and path dictionary internally. -/
structure Receipt where
  message : PayloadWire.Fields
  plan : Iroha.Isi.Asset.Numeric.Plan
  post : Iroha.Isi.Asset.Numeric.W
  choice : FundedOrigin.Choice

def Receipt.record (r : Receipt) : PlanPayment.Record :=
  ⟨r.message,r.plan,r.post,r.choice.output⟩

deriving instance DecidableEq for FundedStatement.Input

private instance (k : Iroha.AssetKey) : Decidable (TransferBridge.fits k) := by
  unfold TransferBridge.fits
  cases k.scope <;> infer_instance

def produce (q : IteratorExecution.Request) (t : FundedTape.Tape) (lim : FundedTape.Limits)
    (w : Iroha.Isi.Asset.Numeric.W) : Option Receipt := do
  let x ← FundedSelection.fields q.signedBytes
  let (m,post) ← ((PlanPayment.execute x).run w).toOption
  let b ← FundedBinding.choose q t lim
  if PlanPayment.input x m = b.input ∧ TransferBridge.fits m.source ∧
      TransferBridge.fits m.destination then some ⟨x,m,post,b⟩ else none

structure Produced (q : IteratorExecution.Request) (t : FundedTape.Tape) (lim : FundedTape.Limits)
    (w : Iroha.Isi.Asset.Numeric.W) (r : Receipt) : Prop where
  checked : FundedBinding.Checked q t lim r.choice
  fields : PlanPayment.input r.message r.plan = r.choice.input
  widths : TransferBridge.fits r.plan.source ∧ TransferBridge.fits r.plan.destination
  made : PlanPayment.materialize q (r.choice.census q t lim) w = some r.record
  installed : PlanPayment.request q (r.choice.census q t lim) r.record =
    FundedBinding.install q t lim r.choice

theorem produced {q t lim w r} (pass : produce q t lim w = some r) : Produced q t lim w r := by
  obtain ⟨x,wire,pass⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨⟨m,post⟩,ran,pass⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨b,read,pass⟩ := Option.bind_eq_some_iff.mp pass
  split at pass
  · rename_i eq
    cases pass
    have checked := FundedBinding.checked read
    refine ⟨checked,eq.1,eq.2,?_,?_⟩
    · apply Option.bind_eq_some_iff.mpr
      refine ⟨x,wire,Option.bind_eq_some_iff.mpr ⟨(m,post),ran,?_⟩⟩
      apply Option.bind_eq_some_iff.mpr
      exact ⟨b.output,by rw [eq.1];exact checked.prepared,rfl⟩
    · simp only [PlanPayment.request,Receipt.record,eq.1,FundedBinding.install]
  · contradiction

structure TapeInput where
  request : IteratorExecution.Request
  image : IteratorMapping.Valid (FundedAuthority.specialize request).base
  budget : ComputedPayment.Config
  ptr : Nat
  tls : FieldDebit.Tls
  frame : PaymentDecision.Frame
  tape : FundedTape.Tape
  limits : FundedTape.Limits
  initial : Iroha.Isi.Asset.Numeric.W
  receipt : Receipt
  pass : produce (FundedAuthority.specialize request) tape limits initial = some receipt

def TapeInput.payment (i : TapeInput) : Input :=
  have made := produced (q := FundedAuthority.specialize i.request) (t := i.tape)
    (lim := i.limits) (w := i.initial) (r := i.receipt) i.pass
  ⟨FundedAuthority.specialize i.request,i.image,i.budget,i.ptr,i.tls,i.frame,
    i.receipt.choice.census (FundedAuthority.specialize i.request) i.tape i.limits,
    i.initial,i.receipt.record,made.made,made.widths⟩

def Authenticated (i : TapeInput) (d : Evidence) :=
  Produced (FundedAuthority.specialize i.request) i.tape i.limits i.initial i.receipt ∧
  FundedBinding.Signed (FundedAuthority.specialize i.request) i.tape i.limits i.receipt.choice d ∧
  i.receipt.choice.effect.authority = FundedAuthority.digest d.tx.payload.authority ∧
  Executed h i.payment d

theorem authenticated {i : TapeInput} {calls d s}
    (ok : execute p h f raw i.payment calls = some (d,s)) : Authenticated h i d := by
  obtain ⟨_,a,u,payment⟩ := BudgetPayment.authorized p h f raw (i := project i.payment) ok
  have made := produced (q := FundedAuthority.specialize i.request) (t := i.tape)
    (lim := i.limits) (w := i.initial) (r := i.receipt) i.pass
  have signed := FundedBinding.signed made.checked payment made.installed
  exact ⟨made,signed,FundedAuthority.selected signed,executed p h f raw ok⟩

theorem tape_witness {i : TapeInput} {calls d s cols}
    (ok : execute p h f raw i.payment calls = some (d,s))
    (air : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Authenticated h i d ∧ BudgetPayment.Authorized p h f raw (project i.payment) calls d s ∧
      BudgetPayment.Corresponds p h sheet f raw (project i.payment) calls d s cols :=
  ⟨authenticated p h f raw ok,(witness p h sheet f raw ok air).2⟩

def tapeWins (i : TapeInput) (calls : Oracle.Table) :=
  ∃ d s, execute p h f raw i.payment calls = some (d,s) ∧
    ¬ (Authenticated h i d ∧ BudgetPayment.Authorized p h f raw (project i.payment) calls d s ∧
      ∃ cols, LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols ∧
        BudgetPayment.Corresponds p h sheet f raw (project i.payment) calls d s cols)

/-- This equality is pointwise in the oracle table. The classical and
coherent estimates above therefore apply with the same query budgets. -/
theorem tape_event (i : TapeInput) (calls : Oracle.Table) :
    tapeWins p h sheet f raw i calls = wins p h sheet f raw i.payment calls := by
  apply propext
  constructor
  · rintro ⟨d,s,ok,no⟩
    exact ⟨d,s,ok,fun good => no ⟨authenticated p h f raw ok,good.2⟩⟩
  · rintro ⟨d,s,ok,no⟩
    exact ⟨d,s,ok,fun good => no ⟨good.1.2.2.2,good.2⟩⟩

/-- Keep the installed image at every modeled iterator instruction, in
either binding order, for the same accepted transfer. The placement uses
the checked provider file, import targets and two reserved caller slots.
A full image reservation also keeps the direct branches and the verifier
wrappers in this process for every segment of the bundle. -/
theorem retained {i : TapeInput} {calls d s}
    (ok : execute p h f raw i.payment calls = some (d,s))
    (file : IteratorFixups.File) (prior : IteratorMapping.Process) (links : IteratorFixups.Imports)
    (checked : IteratorFixups.accepts file = true) :
    let req := (project i.payment).payment.request
    Authenticated h i d ∧ ∃ a t,
      IteratorExecution.Verified profile p h raw f req calls a t d s ∧
      BundleProcessLoop.Joint profile p h raw f req calls file prior links a t d s ∧
      (BoundPayment.Reserved a.input t → IteratorRetention.Loaded profile p h raw f req calls
        file prior links a t d s (ProcessPlacement.base (ProcessPlacement.pick a.input t 0))) := by
  obtain ⟨a,t,_,_,verified,_,_,_,_,_,_,_,_,_,loaded⟩ :=
    PlanPayment.submitted profile p h raw f calls (cfg := i.budget) (ptr := i.ptr) (tls := i.tls)
      i.payment.generated i.payment.widths ok file prior links checked
  exact ⟨authenticated p h f raw ok,a,t,verified,
    BundleProcessLoop.joined profile p h raw f _ calls file prior links verified checked,fun reserved =>
    IteratorRetention.loaded profile p h raw f _ calls file prior links (loaded reserved)⟩

/-- A successful parse fixes the typed effects used by the producer.
Archive bytes arrive independently of the submitted batch. The ordinary
user path fixes both hash functions before any admission check. -/
def userRequest (q : IteratorExecution.Request) (files : ArchiveJournal.Store)
    (lim : FundedTape.Limits) :=
  UserPurpose.specialize (ArchiveJournal.specialize q files lim)

structure ArchiveInput where
  request : IteratorExecution.Request
  files : ArchiveJournal.Store
  limits : FundedTape.Limits
  data : EffectTape.Data
  decoded : EffectTape.read request.data.tape = some data
  image : IteratorMapping.Valid (FundedAuthority.specialize (userRequest request files limits)).base
  budget : ComputedPayment.Config
  ptr : Nat
  tls : FieldDebit.Tls
  frame : PaymentDecision.Frame
  initial : Iroha.Isi.Asset.Numeric.W
  receipt : Receipt
  pass : produce (FundedAuthority.specialize (userRequest request files limits))
    data.effects limits initial = some receipt

def ArchiveInput.tape (i : ArchiveInput) : TapeInput :=
  ⟨userRequest i.request i.files i.limits,i.image,i.budget,i.ptr,i.tls,i.frame,
    i.data.effects,i.limits,i.initial,i.receipt,i.pass⟩

def Archived (i : ArchiveInput) (d : Evidence) :=
  let b := i.receipt.choice
  Authenticated h i.tape d ∧ ArchiveBinding.Bound i.request i.files i.limits i.data ∧
    SignedAmount.Bound (FundedAuthority.specialize i.tape.request) b i.receipt.record d ∧
    b.effect.purpose = UserPurpose.digest d.tx.payload.authority b.input.left b.input.right
      b.effect.op.values.amount

private theorem original (q : IteratorExecution.Request)
    (files : ArchiveJournal.Store) (lim : FundedTape.Limits)
    (t : FundedTape.Tape) (b : FundedOrigin.Choice)
    (pass : ArchiveBinding.Submitted (FundedBinding.install
      (FundedAuthority.specialize (userRequest q files lim)) t lim b)) :
    ArchiveBinding.Submitted (ArchiveJournal.specialize q files lim) := by
  simp only [ArchiveBinding.Submitted,ArchiveBinding.Captured,BundleSelection.canonical,
    FundedBinding.install,FundedStatement.install,userRequest,UserPurpose.specialize,
    FundedAuthority.specialize,EffectSelection.batch,EffectSelection.publicBytes] at pass ⊢
  exact pass

private theorem purpose (q : IteratorExecution.Request)
    (files : ArchiveJournal.Store) (lim : FundedTape.Limits)
    (t : FundedTape.Tape) (b : FundedOrigin.Choice) (d : Evidence)
    (checked : FundedBinding.Checked (FundedAuthority.specialize (userRequest q files lim)) t lim b)
    (signed : FundedBinding.Signed (FundedAuthority.specialize (userRequest q files lim)) t lim b d) :
    b.effect.purpose = UserPurpose.digest d.tx.payload.authority b.input.left b.input.right
      b.effect.op.values.amount := by
  have eq : FundedAuthority.specialize (userRequest q files lim) =
      UserPurpose.specialize (FundedAuthority.specialize (ArchiveJournal.specialize q files lim)) := rfl
  rw [eq] at checked signed
  exact UserPurpose.selected checked signed

theorem archived {i : ArchiveInput} {calls d s}
    (ok : execute p h f raw i.tape.payment calls = some (d,s)) : Archived h i d := by
  have auth := authenticated p h f raw (i := i.tape) ok
  obtain ⟨_,a,u,payment⟩ := BudgetPayment.authorized p h f raw (i := project i.tape.payment) ok
  have bound := ArchiveBinding.submitted payment.verified
  have made := auth.1
  let q := FundedAuthority.specialize i.tape.request
  let c := i.receipt.choice.census q i.data.effects i.limits
  change ArchiveBinding.Submitted (PlanPayment.request q c i.receipt.record) at bound
  have eq : PlanPayment.request q c i.receipt.record =
    FundedBinding.install q i.data.effects i.limits i.receipt.choice := made.installed
  rw [eq] at bound
  have obs := FundedSelection.observed profile p h raw f calls (q := PlanPayment.request q c
    i.receipt.record) (cfg := i.budget) (ptr := i.ptr) (tls := i.tls) ok
  refine ⟨auth,ArchiveBinding.accepted (q := i.request) (files := i.files)
    (lim := i.limits) i.decoded
      (original i.request i.files i.limits i.data.effects i.receipt.choice bound),?_,?_⟩
  · exact SignedAmount.bound (q := q) (t := i.data.effects) (lim := i.limits)
      (b := i.receipt.choice) (r := i.receipt.record) (w := i.initial)
      (PlanPayment.generated made.made) made.fields made.checked obs
  · exact purpose i.request i.files i.limits i.data.effects i.receipt.choice d made.checked auth.2.1

theorem archive_witness {i : ArchiveInput} {calls d s cols}
    (ok : execute p h f raw i.tape.payment calls = some (d,s))
    (air : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Archived h i d ∧ BudgetPayment.Authorized p h f raw (project i.tape.payment) calls d s ∧
      BudgetPayment.Corresponds p h sheet f raw (project i.tape.payment) calls d s cols :=
  ⟨archived p h f raw ok,(tape_witness p h sheet f raw (i := i.tape) ok air).2⟩

def archiveWins (i : ArchiveInput) (calls : Oracle.Table) :=
  ∃ d s, execute p h f raw i.tape.payment calls = some (d,s) ∧
    ¬ (Archived h i d ∧ BudgetPayment.Authorized p h f raw (project i.tape.payment) calls d s ∧
      ∃ cols, LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols ∧
        BudgetPayment.Corresponds p h sheet f raw (project i.tape.payment) calls d s cols)

theorem archive_event (i : ArchiveInput) (calls : Oracle.Table) :
    archiveWins p h sheet f raw i calls = wins p h sheet f raw i.tape.payment calls := by
  rw [← tape_event]
  apply propext
  constructor
  · rintro ⟨d,s,ok,no⟩
    exact ⟨d,s,ok,fun good => no ⟨archived p h f raw ok,good.2⟩⟩
  · rintro ⟨d,s,ok,no⟩
    exact ⟨d,s,ok,fun good => no ⟨good.1.1,good.2⟩⟩

/-- The offered bytes and fixed statement stay independent of the constructor.
Only the comparison side gets the locally derived roots, ordering and rows. -/
structure SourceInput where
  request : IteratorExecution.Request
  files : ArchiveJournal.Store
  limits : FundedTape.Limits
  policy : TransitionLimits.Limits
  updates : UInt64
  data : EffectTape.Data
  decoded : EffectTape.read request.data.tape = some data
  product : TransitionMaterial.Product
  built : TransitionMaterial.generate request.offered data limits policy updates = some product
  image : IteratorMapping.Valid request.base
  budget : ComputedPayment.Config
  ptr : Nat
  tls : FieldDebit.Tls
  frame : PaymentDecision.Frame
  initial : Iroha.Isi.Asset.Numeric.W
  receipt : Receipt
  pass : produce (FundedAuthority.specialize (userRequest
    (TransitionReceipt.origin request data product) files limits))
    data.effects limits initial = some receipt

def SourceInput.archive (i : SourceInput) : ArchiveInput :=
  ⟨TransitionReceipt.origin i.request i.data i.product,i.files,i.limits,i.data,i.decoded,
    i.image,i.budget,i.ptr,i.tls,i.frame,i.initial,i.receipt,i.pass⟩

def Materialized (i : SourceInput) (calls : Oracle.Table) (d : Evidence) (state : BundleWork.State) :=
  let s := TransitionMaterial.build i.request.offered i.data i.product
  Archived h i.archive d ∧
    TransitionCaller.Called profile p h raw f (project i.archive.tape.payment).payment calls d state ∧
    TransitionReceipt.Exact i.request i.data i.product ∧
    TransitionReceipt.Selected i.request i.data i.product i.receipt.choice ∧
    (∀ e, TransitionMaterial.verify i.request.offered s e i.limits i.policy = some i.product.out ↔
      e.effects = i.request.offered.digest ∧ e.statement = TransitionStatement.digest s ∧
        e.inputs = s.inputs) ∧
    ∀ pool credits v g, TransitionStorage.Fits (2*i.data.effects.length) credits v g →
      TransitionStorage.Built pool s.transitions credits v g

private theorem original_ports (q : IteratorExecution.Request)
    (files : ArchiveJournal.Store) (lim : FundedTape.Limits) (t : FundedTape.Tape)
    (b : FundedOrigin.Choice)
    (pass : TransitionReceipt.Ports (FundedBinding.install
      (FundedAuthority.specialize (userRequest q files lim)) t lim b).ctx
        q.candidate.source.fixed.statement) :
    TransitionReceipt.Ports (FundedBinding.install q t lim b).ctx
      q.candidate.source.fixed.statement := by
  simp only [TransitionReceipt.Ports,EffectSelection.chain,FundedBinding.install,
    FundedStatement.install,userRequest,UserPurpose.specialize,
    FundedAuthority.specialize,ArchiveJournal.specialize] at pass ⊢
  exact pass

theorem materialized {i : SourceInput} {calls d s}
    (ok : execute p h f raw i.archive.tape.payment calls = some (d,s)) :
    Materialized p h f raw i calls d s := by
  have archivedInput := archived p h f raw (i := i.archive) ok
  have made := archivedInput.1.1
  have built := TransitionMaterial.generate_iff.mp i.built
  obtain ⟨_,a,u,payment⟩ := BudgetPayment.authorized p h f raw
    (i := project i.archive.tape.payment) ok
  have bound := ArchiveBinding.submitted payment.verified
  have seen := TransitionReceipt.selected payment.verified
  let q := FundedAuthority.specialize i.archive.tape.request
  let c := i.receipt.choice.census q i.data.effects i.limits
  let submitted := PlanPayment.request q c i.receipt.record
  change ArchiveBinding.Submitted submitted at bound
  change TransitionReceipt.Ports submitted.ctx submitted.candidate.source.fixed.statement at seen
  have eq : submitted = FundedBinding.install q i.data.effects i.limits i.receipt.choice :=
    made.installed
  rw [eq] at bound seen
  have originalBytes := original i.archive.request i.files i.limits i.data.effects i.receipt.choice bound
  have originalAir := original_ports i.archive.request i.files i.limits i.data.effects i.receipt.choice seen
  refine ⟨archivedInput,TransitionCaller.called profile p h raw f _ calls d s payment,
    TransitionReceipt.exact_segment (q := i.request) built i.decoded originalBytes,
    TransitionReceipt.updates (q := i.request) (b := i.receipt.choice) built made.checked.full
      made.checked.chronology made.checked.effect made.checked.entry originalAir,
    TransitionMaterial.expectations built,?_⟩
  exact fun pool _ _ _ fit => TransitionMaterial.storage built pool fit

theorem materialized_witness {i : SourceInput} {calls d s cols}
    (ok : execute p h f raw i.archive.tape.payment calls = some (d,s))
    (air : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Materialized p h f raw i calls d s ∧
      BudgetPayment.Authorized p h f raw (project i.archive.tape.payment) calls d s ∧
      BudgetPayment.Corresponds p h sheet f raw (project i.archive.tape.payment) calls d s cols :=
  ⟨materialized p h f raw (i := i) ok,
    (archive_witness p h sheet f raw (i := i.archive) ok air).2⟩

def sourceWins (i : SourceInput) (calls : Oracle.Table) :=
  ∃ d s, execute p h f raw i.archive.tape.payment calls = some (d,s) ∧
    ¬ (Materialized p h f raw i calls d s ∧
      BudgetPayment.Authorized p h f raw (project i.archive.tape.payment) calls d s ∧
      ∃ cols, LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols ∧
        BudgetPayment.Corresponds p h sheet f raw (project i.archive.tape.payment) calls d s cols)

theorem materialized_event (i : SourceInput) (calls : Oracle.Table) :
    sourceWins p h sheet f raw i calls = wins p h sheet f raw i.archive.tape.payment calls := by
  rw [← archive_event]
  apply propext
  constructor
  · rintro ⟨d,s,ok,no⟩
    exact ⟨d,s,ok,fun good => no ⟨materialized p h f raw (i := i) ok,good.2⟩⟩
  · rintro ⟨d,s,ok,no⟩
    exact ⟨d,s,ok,fun good => no ⟨good.1.1,good.2⟩⟩

/-- The registered transfer and the capture start with the same balances
and supply. Retirement also needs the separate token inventory. -/
structure Opening where
  world : Iroha.Isi.Asset.Numeric.W
  tokens : TransferWire.Definition → Option SourceAdmission.Hash

def Opening.view (o : Opening) : CaptureLedger.World :=
  ⟨fun k => o.world.ledger.bal (TransferBridge.decode k.project),
   fun d => o.world.ledger.supply ⟨GrantLookup.defId d⟩,o.tokens⟩

abbrev RowSource := CaptureArchive.Snapshot Opening Opening.view

/-- Archive bodies and the opening ledger come from the same selected
run. The submitter still supplies the statement, candidate and bare tape. -/
structure CoreInput where
  request : IteratorExecution.Request
  packets : List RowSource
  selected : RowSource
  found : CaptureArchive.find packets request.offered.entry.hash = some selected
  limits : FundedTape.Limits
  policy : TransitionLimits.Limits
  updates : UInt64
  data : EffectTape.Data
  decoded : EffectTape.read request.data.tape = some data
  product : TransitionMaterial.Product
  built : TransitionMaterial.generate request.offered data limits policy updates = some product
  image : IteratorMapping.Valid request.base
  budget : ComputedPayment.Config
  ptr : Nat
  tls : FieldDebit.Tls
  frame : PaymentDecision.Frame
  receipt : Receipt
  pass : produce (FundedAuthority.specialize (userRequest
    (TransitionReceipt.origin request data product) (CaptureArchive.files packets) limits))
    data.effects limits (ExecutorEntry.enter selected.initial.world request.signedBytes) = some receipt

def CoreInput.source (i : CoreInput) : SourceInput :=
  ⟨i.request,CaptureArchive.files i.packets,i.limits,i.policy,i.updates,i.data,i.decoded,
    i.product,i.built,i.image,i.budget,i.ptr,i.tls,i.frame,
    ExecutorEntry.enter i.selected.initial.world i.request.signedBytes,i.receipt,i.pass⟩

def Captured (i : CoreInput) (calls : Oracle.Table) (d : Evidence) (state : BundleWork.State) :=
  Materialized p h f raw i.source calls d state ∧
    ExecutorEntry.Bound i.selected.initial.world i.request.signedBytes i.receipt.record d
      i.selected.context.2.hash ∧
    ExecutorMemo.Agrees d.tx.payloadBytes i.selected.context.2.hash ∧
    SignatureRoute.Bound i.request.signedBytes d ∧
    CaptureArchive.Linked i.request i.data i.selected i.product ∧
    PermitDomain.Verified i.selected ∧
    PermitBatch.Batches
      (CaptureStamp.start i.selected.context i.selected.initial.view i.selected.explicitEmpty)
      i.selected.batches i.selected.finalState ∧
    CapturePermit.execute i.selected.context
      (CaptureStamp.start i.selected.context i.selected.initial.view i.selected.explicitEmpty)
      i.selected.batches = some i.selected.finalState ∧
    CaptureArchive.Origin i.selected.context i.selected.batches i.request.ctx.ordinal.toNat
      i.receipt.choice.effect ∧
    ∃ a t, PaymentExecution.Bound profile p h raw f
      (project i.source.archive.tape.payment).payment calls a t d state ∧
      ∀ file prior links, IteratorFixups.accepts file = true →
        BundleProcessLoop.Joint profile p h raw f
          (project i.source.archive.tape.payment).payment.request calls file prior links a t d state

theorem captured {i : CoreInput} {calls d s}
    (ok : execute p h f raw i.source.archive.tape.payment calls = some (d,s)) :
    Captured p h f raw i calls d s := by
  have m := materialized p h f raw (i := i.source) ok
  have hit : i.data.effects[i.request.ctx.ordinal.toNat]? = some i.receipt.choice.effect :=
    m.1.1.1.checked.effect
  have ne : i.data.effects ≠ [] := by
    intro zero
    rw [zero] at hit
    contradiction
  have linked := CaptureArchive.linked (q := i.source.archive.request) i.found m.1.2.1
    (TransitionMaterial.generate_iff.mp i.built) ne
  have original : CaptureArchive.Linked i.request i.data i.selected i.product :=
    ⟨linked.exactData,linked.batches,linked.journal,linked.storage,linked.origin⟩
  let q := FundedAuthority.specialize i.source.archive.tape.request
  let c := i.receipt.choice.census q i.data.effects i.limits
  have made := m.1.1.1
  have auth := m.1.1.2.1.1
  change PaymentInput.Authenticated
    (FundedBinding.install q i.data.effects i.limits i.receipt.choice).ctx q.signedBytes d at auth
  have installed : PlanPayment.request q c i.receipt.record =
      FundedBinding.install q i.data.effects i.limits i.receipt.choice := made.installed
  rw [← installed] at auth
  have seen := FundedSelection.observed profile p h raw f calls
    (q := PlanPayment.request q c i.receipt.record) (cfg := i.budget) (ptr := i.ptr)
    (tls := i.tls) ok
  have target : q.ctx.selection.tape.entry.hash = i.selected.context.2.hash :=
    (congrArg (fun x : EffectContext.Context => x.2.hash) m.1.2.1.committed.context).symm.trans
      (congrArg (fun x : EffectTape.Data => x.context.2.hash) original.exactData)
  have entry := ExecutorEntry.bound (q := q) (c := c) (r := i.receipt.record)
    (w := i.selected.initial.world) (PlanPayment.generated made.made) auth seen target
  obtain ⟨a,t,paid⟩ := PaymentExecution.authorized profile p h raw f
    (project i.source.archive.tape.payment).payment calls ok
  exact ⟨m,entry,ExecutorMemo.bound entry,SignatureRoute.bound auth,original,
    PermitDomain.snapshot i.selected,
    PermitBatch.every original.batches,
    CapturePermit.snapshot i.selected,original.origin _ _ hit,a,t,paid,
    fun file prior links =>
      BundleProcessLoop.joined profile p h raw f _ calls file prior links paid.verified⟩

theorem captured_witness {i : CoreInput} {calls d s cols}
    (ok : execute p h f raw i.source.archive.tape.payment calls = some (d,s))
    (air : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Captured p h f raw i calls d s ∧
      BudgetPayment.Authorized p h f raw (project i.source.archive.tape.payment) calls d s ∧
      BudgetPayment.Corresponds p h sheet f raw (project i.source.archive.tape.payment) calls d s cols :=
  ⟨captured p h f raw (i := i) ok,
    (materialized_witness p h sheet f raw (i := i.source) ok air).2⟩

def coreWins (i : CoreInput) (calls : Oracle.Table) :=
  ∃ d s, execute p h f raw i.source.archive.tape.payment calls = some (d,s) ∧
    ¬ (Captured p h f raw i calls d s ∧
      BudgetPayment.Authorized p h f raw (project i.source.archive.tape.payment) calls d s ∧
      ∃ cols, LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols ∧
        BudgetPayment.Corresponds p h sheet f raw (project i.source.archive.tape.payment) calls d s cols)

theorem captured_event (i : CoreInput) (calls : Oracle.Table) :
    coreWins p h sheet f raw i calls = wins p h sheet f raw i.source.archive.tape.payment calls := by
  rw [← materialized_event]
  apply propext
  constructor
  · rintro ⟨d,s,ok,no⟩
    exact ⟨d,s,ok,fun good => no ⟨captured p h f raw (i := i) ok,good.2⟩⟩
  · rintro ⟨d,s,ok,no⟩
    exact ⟨d,s,ok,fun good => no ⟨good.1.1,good.2⟩⟩

end
end Fastpq.Security.PlanBounds

#check Fastpq.Security.PlanBounds.executed
#print axioms Fastpq.Security.PlanBounds.executed
#check Fastpq.Security.PlanBounds.witness
#print axioms Fastpq.Security.PlanBounds.witness
#check Fastpq.Security.PlanBounds.subset
#print axioms Fastpq.Security.PlanBounds.subset
#check Fastpq.Security.PlanBounds.play_le
#print axioms Fastpq.Security.PlanBounds.play_le
#check Fastpq.Security.PlanBounds.classical
#print axioms Fastpq.Security.PlanBounds.classical
#check Fastpq.Security.PlanBounds.quantum
#print axioms Fastpq.Security.PlanBounds.quantum
#check Fastpq.Security.PlanBounds.produced
#print axioms Fastpq.Security.PlanBounds.produced
#check Fastpq.Security.PlanBounds.authenticated
#print axioms Fastpq.Security.PlanBounds.authenticated
#check Fastpq.Security.PlanBounds.tape_witness
#print axioms Fastpq.Security.PlanBounds.tape_witness
#check Fastpq.Security.PlanBounds.tape_event
#print axioms Fastpq.Security.PlanBounds.tape_event
#check Fastpq.Security.PlanBounds.retained
#print axioms Fastpq.Security.PlanBounds.retained
#check Fastpq.Security.PlanBounds.archived
#print axioms Fastpq.Security.PlanBounds.archived
#check Fastpq.Security.PlanBounds.archive_witness
#print axioms Fastpq.Security.PlanBounds.archive_witness
#check Fastpq.Security.PlanBounds.archive_event
#print axioms Fastpq.Security.PlanBounds.archive_event
#check Fastpq.Security.PlanBounds.materialized
#print axioms Fastpq.Security.PlanBounds.materialized
#check Fastpq.Security.PlanBounds.materialized_witness
#print axioms Fastpq.Security.PlanBounds.materialized_witness
#check Fastpq.Security.PlanBounds.materialized_event
#print axioms Fastpq.Security.PlanBounds.materialized_event
#check Fastpq.Security.PlanBounds.captured
#print axioms Fastpq.Security.PlanBounds.captured
#check Fastpq.Security.PlanBounds.captured_witness
#print axioms Fastpq.Security.PlanBounds.captured_witness
#check Fastpq.Security.PlanBounds.captured_event
#print axioms Fastpq.Security.PlanBounds.captured_event
