import FastpqDeployNativeCredit
import FastpqDeployBalance
import FastpqDeployView
import FastpqDeploySelection

/-! Relate the decoded public bytes to a charged payment through Core's
recovery path. Only the success tag of the bundle call is used on the
failure branch. Error payloads and unwinds are outside this projection.

TODO: supply the concrete segment verifier, materialization and decoder
executions, and the identity of the authenticated transaction and the
durable job. A comparison of public fields is not an identity test for
the entire transaction. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::pub(in crate::backend) fn verify(
-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
namespace Fastpq.Security.DeployChecked
open DeployCredit (Receipt Environment install)
open DeployBinding (Context)
open DeployRecover (Observation)
open DeployResult (Image ones)
open DeploySelection (Represents Fields child offered tree native)
open EffectPublic (projected)
open IteratorExecution (Request)
open NoritoProof (Bytes)
open FieldRealization FixedAirInputs
open PaymentChildren (decoder)
open ComputedPayment (budget)
open ChargedSelection (context)
set_option maxRecDepth 16384
set_option maxHeartbeats 1400000
noncomputable section

/-- The error returns in unit 07 write -1 to the first eight bytes.
Only a path past the independent comparison can use the remaining
bundle result. Failure of those later calls can still reject it. -/
def bundle (rest : DeployArtifact.Child → Image) (v : DeployView.Calls)
    (arg : DeployArtifact.Child) : Image :=
  if DeployView.verify arg v then rest arg else fun i => if i < 8 then some 255 else none

/-- The two stages borrow the same memory and interpret the selected
source pointer in that memory. -/
def shared (c : Context) (v : DeployView.Calls) : DeployView.Calls :=
  { v with m := c.m, atAddr := c.image }

def invoke (c : Context) (v : DeployView.Calls) : Context :=
  { c with verify := { c.verify with bundle := bundle c.verify.bundle (shared c v) } }

theorem proceed (rest : DeployArtifact.Child → Image) (v : DeployView.Calls)
    (arg : DeployArtifact.Child) :
    ¬ ones (bundle rest v arg) 0 8 ↔
    DeployView.verify arg v = true ∧ ¬ ones (rest arg) 0 8 := by
  unfold bundle
  split
  · next ok => simp only [ok,true_and]
  · next err =>
    have tag : ones (fun i => if i < 8 then some 255 else none) 0 8 := by
      intro i
      simp [i.isLt]
    exact ⟨fun no => (no tag).elim,fun yes => (err yes.1).elim⟩

def frame (c : Context) (env : Environment) (o : Observation) :=
  DeployBinding.frame (install c env) o

theorem entered {c v env o e} (h : Receipt (invoke c v) env o e) :
    DeployView.verify (DeployArtifact.child (frame (invoke c v) env o)) (shared c v) = true := by
  let x := frame (invoke c v) env o
  have tags := (DeployArtifact.nested x h.bound.checks).2.2.2.2.2.1
  exact ((proceed c.verify.bundle (shared c v) (DeployArtifact.child x)).mp tags).1

/-- The outer artifact digest and the inner bounded writer have
different return layouts. They have to match at every byte. -/
theorem digests {c v env o e} (h : Receipt (invoke c v) env o e) (i : Fin 32) :
    let x := frame (invoke c v) env o
    let arg := DeployArtifact.child x
    let inner := v.digest arg.view (DeployView.clamp arg.publicPolicy).bytes
    inner (8+i.val) = DeployArtifact.digest x (2+i.val) ∧
      inner (8+i.val) = (DeployArtifact.finalArgs x).digest i.val := by
  intro x arg inner
  have ok := entered h
  simp only [DeployView.verify,Bool.and_eq_true] at ok
  have before := ok.1.1.2
  simp only [DeployView.before,Bool.and_eq_true] at before
  have fields := (DeployEquality.byteComparison ..).mp before.2
  simp only [DeployEquality.field,List.map_inj_left,List.mem_range] at fields
  have read : inner (8+i.val) = arg.input (48+i.val) := by
    rw [show 48+i.val = 16+(32+i.val) by omega]
    exact fields i.val i.isLt
  have src := read.trans (h.bound.matchEntry.statement i)
  exact ⟨src.trans (h.bound.matchEntry.digest i).symm,
    src.trans (h.bound.matchEntry.finalDigest i).symm⟩

theorem compared {c v env o e} (h : Receipt (invoke c v) env o e)
    (i : Fin 152) :
    DeployArtifact.decoded (frame (invoke c v) env o) (176+i.val) =
      child (invoke c v) env o (80+i.val) := by
  let x := frame (invoke c v) env o
  have src := DeployView.childAgreement (DeployArtifact.child x) (shared c v) (entered h) i
  have used := (DeployOperand.viewBytes (DeployArtifact.decoded x) x.artifactAddr).2.2
    ⟨i.val,by omega⟩
  exact used.symm.trans src

theorem bytes {c v env o e} (h : Receipt (invoke c v) env o e)
    (i : Fin 152) :
    DeployArtifact.decoded (frame (invoke c v) env o) (176+i.val) =
      DeploySettlement.publicByte (offered (invoke c v) env o) (tree (invoke c v) env e) i.val :=
  (compared h i).trans (DeploySelection.origin h i)

def Decoded (c : Context) (env : Environment) (o : Observation) (p : EffectPublic.Public) :=
  ∀ i : Fin 152, DeployArtifact.decoded (frame c env o) (176+i.val) = native p i.val

/-- Check the decoded statement against the Norito public field of a
charged payment. The criterion uses only the two roots returned from
the tree and four fields of the decoded source leaf. -/
theorem criterion {c v env o e} (h : Receipt (invoke c v) env o e) (q : Request) :
    Decoded (invoke c v) env o (projected q) ↔
      Fields (offered (invoke c v) env o) (tree (invoke c v) env e) (projected q) := by
  rw [← DeploySelection.compare h q]
  unfold Decoded Represents
  simp only [compared h]

theorem payment {σ : Type} (profile : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : Request) (calls : Oracle.Table)
    {d cfg ptr s state c v env o r started slot}
    (ok : ChargedSelection.execute profile p h code f (decoder (budget cfg) ptr s)
      q calls = some (d,state))
    (run : DeployDurable.Normal (install (invoke c v) env) o r started slot)
    (valid : DeployBinding.Addressable (install (invoke c v) env) o)
    (chain : DeployCredit.Chain (invoke c v) env)
    (live : ∀ e, DeployBinding.selected (install (invoke c v) env) o = some e →
      DeployCredit.owner (invoke c v) env e.pool < 2^64)
    (store : DeployRecover.decision o = 198) :
    ∃ e a t, Receipt (invoke c v) env o e ∧
      IteratorExecution.Verified profile p h code f q calls a t d state ∧
      PaymentEvidence.Bound (budget cfg) ptr s (context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths (context a t).request q.candidate.source.fixed.statement d ∧
      LocatedPayment.EveryWitness profile h q a t d ∧
      EffectPublic.read q.data.inputs = some (projected q) ∧
      (Decoded (invoke c v) env o (projected q) ↔
        Fields (offered (invoke c v) env o) (tree (invoke c v) env e) (projected q)) := by
  obtain ⟨e,receipt⟩ := DeployCredit.collected run valid store chain live
  obtain ⟨a,t,verified,bound,paths,witness,parsed,_⟩ :=
    DeploySelection.authorized profile p h code f q calls ok receipt
  exact ⟨e,a,t,receipt,verified,bound,paths,witness,parsed,criterion receipt q⟩

/-- A successful arm64 cursor store binds the native transfer of the
reservation, the balance law and the independent comparison to one
entry. The charged request supplies the authorization and witness
facts. The six-field criterion is a conclusion in both directions. -/
theorem nativePayment {σ : Type} (profile : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : Request) (calls : Oracle.Table)
    {d cfg ptr s state c v env o r started slot}
    (ok : ChargedSelection.execute profile p h code f (decoder (budget cfg) ptr s)
      q calls = some (d,state))
    (run : DeployDurable.Normal (install (invoke c v) env) o r started slot)
    (valid : DeployBinding.Addressable (install (invoke c v) env) o)
    (chain : DeployCredit.Chain (invoke c v) env)
    (live : ∀ e, DeployBinding.selected (install (invoke c v) env) o = some e →
      DeployCredit.owner (invoke c v) env e.pool < 2^64)
    (m : DeployNativeCursor.View) (rep : DeployNativeCursor.Represents m o)
    (ready : DeployRecover.Ready o) (done : o.verifyReturned = true)
    (pos : o.cursor < o.count) (limit : o.count < 2^64)
    (store : DeployNativeCursor.outcome m = some (.write 79392 8 (o.cursor+1))) :
    let ctx := invoke c v
    ∃ e a t, Receipt ctx env o e ∧
      PaymentEvidence.Bound (budget cfg) ptr s (context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths (context a t).request q.candidate.source.fixed.statement d ∧
      LocatedPayment.EveryWitness profile h q a t d ∧
      EffectPublic.read q.data.inputs = some (projected q) ∧
      (Decoded ctx env o (projected q) ↔ Fields (offered ctx env o) (tree ctx env e) (projected q)) ∧
      let w := DeployBinding.work (install ctx env) e
      let n := DeployDemand.total w
      let route := DeployCredit.owner ctx env e.pool
      let reply := DeployCredit.reserve ctx env e.pool n
      let after := (DeployCredit.materialize (DeployCredit.plan ctx env e n)).2
      let x := DeployCredit.allocation ctx env e.pool n
      DeployNativeCredit.target reply = some 0x146968 ∧
      DeployNativeCredit.transfer reply after =
        some (⟨route,n⟩,⟨route,DeployContext.read64 w.second 8⟩) ∧
      ∀ control before, DeployBalance.Aligned x before → DeployBalance.Accounting x control before →
        (x.scope ≠ 0 → (DeployReserve.snapshot x).toNat ≤ before.word) →
        DeployBalance.Conserved x env.locking control before n := by
  have checks := (DeployNativeCursor.exactStore run m rep ready done pos limit).mp store
  have decision := (DeployDurable.exactStore run).mpr ⟨ready,done,checks⟩
  obtain ⟨e,a,t,receipt,_,bound,paths,witness,parsed,test⟩ :=
    payment profile p h code f q calls ok run valid chain live decision
  obtain ⟨i,ri,transfer⟩ :=
    (DeployNativeCredit.cursor run valid chain live m rep ready done pos limit).mp store
  obtain ⟨j,rj,conservation⟩ := DeployBalance.cursor run valid decision chain live
  have ie := DeploySettlement.unique ri receipt
  have je := DeploySettlement.unique rj receipt
  subst i
  subst j
  exact ⟨e,a,t,receipt,bound,paths,witness,parsed,test,transfer.1,transfer.2,conservation.2⟩

#print axioms nativePayment
#print axioms proceed
#print axioms entered
#print axioms digests
#print axioms compared
#print axioms bytes
#print axioms criterion
#print axioms payment
end
end Fastpq.Security.DeployChecked
