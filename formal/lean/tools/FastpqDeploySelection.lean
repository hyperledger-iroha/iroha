import FastpqDeploySettlement
import FastpqEffectPublic
import FastpqPaymentAuthorization

/-! Compare the child verification input in the deploy layout with the
public input of a charged signed payment. A bytewise test on the two
source objects is necessary and sufficient. The representation of the
data space ID includes eight bytes that have no field in the leaf.

TODO: instantiate the comparison with one native execution, including
authenticated origin of the leaf, the tree reply, and the signed input.
A successful charge and a successful recovery in isolation need not
refer to the same transaction. -/

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub fn materialize_source_execution_effect_statement<'a>(
-- Rust: crates/iroha_data_model/src/fastpq/source_statement.rs::pub struct FastpqOrdinarySourceStatementLeafV1
namespace Fastpq.Security.DeploySelection
open DeployCredit (Receipt Environment install plan owner)
open DeployResult (Image)
open DeployPrepare (Entry)
open DeployBinding (Context)
open DeployRecover (Observation)
open DeployContext (read64)
open DeploySettlement (publicByte)
open EffectPublic (Public projected)
open SourceAdmission (Leaf)
open DecoderRefinement (writeLE)
open IteratorExecution (Request)
open NoritoProof (Bytes)
open FieldRealization FixedAirInputs
open PaymentChildren (decoder)
open ComputedPayment (budget)
open ChargedSelection (context)
set_option maxRecDepth 16384
set_option maxHeartbeats 1400000
noncomputable section

def tree (c : Context) (env : Environment) (e : Entry) : Image :=
  let w := DeployBinding.work (install c env) e
  let x := plan c env e (DeployDemand.total w)
  (DeployMaterial.work x ⟨owner c env e.pool,read64 w.first 8⟩).witness

def offered (c : Context) (env : Environment) (o : Observation) : Image :=
  DeployArtifact.offered (DeployBinding.frame (install c env) o)

def child (c : Context) (env : Environment) (o : Observation) : Image :=
  (DeployArtifact.child (DeployBinding.frame (install c env) o)).input

theorem origin {c env o e} (h : Receipt c env o e) (i : Fin 152) :
    child c env o (80+i.val) = publicByte (offered c env o) (tree c env e) i.val := by
  have field : DeployEquality.between (offered c env o) (c.image e.leaf) 40 237 :=
    ((DeployEquality.coverage _ _).mp h.bound.matchEntry.source).2.2
  have actual : child c env o (80+i.val) = publicByte (c.image e.leaf) (tree c env e) i.val :=
    DeploySettlement.submitted h i
  rw [actual]
  unfold publicByte
  split
  · rfl
  · split
    · exact (field _ (by omega) (by omega)).symm
    · split
      · exact (field _ (by omega) (by omega)).symm
      · split
        · rfl
        · exact (field _ (by omega) (by omega)).symm

/-- Field order in memory differs from the Norito wire order. -/
def native (p : Public) (i : Nat) : Option UInt8 :=
  if i < 32 then p.oldRoot.toList[i]?
  else if i < 64 then p.newRoot.toList[i-32]?
  else if i < 96 then p.inputs.permissionRoot.toList[i-64]?
  else if i < 128 then p.inputs.txSetHash.toList[i-96]?
  else if i < 144 then p.inputs.dataSpace[i-128]?
  else (writeLE 8 p.inputs.slot.toNat)[i-144]?

def Represents (dst : Image) (p : Public) :=
  ∀ i : Fin 152, dst (80+i.val) = native p i.val

def span (img : Image) (base width : Nat) (bytes : Bytes) : Prop :=
  ∀ i : Fin width, img (base + i.val) = bytes[i.val]?

/-- Only these six spans must be compared. No padding, refund state or
placeholder root is included. Offsets refer to the two input objects. -/
structure Fields (src roots : Image) (p : Public) : Prop where
  old : span roots 112 32 p.oldRoot.toList
  new : span roots 144 32 p.newRoot.toList
  permission : span src 160 32 p.inputs.permissionRoot.toList
  transactions : span src 192 32 p.inputs.txSetHash.toList
  space : span src 112 8 p.inputs.dataSpace
  slot : span src 152 8 (writeLE 8 p.inputs.slot.toNat)

theorem necessary (src roots : Image) (p : Public)
    (same : ∀ i : Fin 152, publicByte src roots i.val = native p i.val) : Fields src roots p := by
  constructor
  · intro j
    have h := same ⟨j.val,by omega⟩
    simpa only [publicByte,native,j.isLt,show j.val < 64 by omega,ite_true] using h
  · intro j
    have h := same ⟨32+j.val,by omega⟩
    simpa only [publicByte,native,show ¬32+j.val < 32 by omega,show 32+j.val < 64 by omega,
      ite_true,ite_false,Nat.add_sub_cancel_left,← Nat.add_assoc] using h
  · intro j
    have h := same ⟨64+j.val,by omega⟩
    simpa only [publicByte,native,show ¬64+j.val < 32 by omega,show ¬64+j.val < 64 by omega,
      show 64+j.val < 96 by omega,show 64+j.val < 128 by omega,ite_true,ite_false,
      Nat.add_sub_cancel_left] using h
  · intro j
    have h := same ⟨96+j.val,by omega⟩
    simpa only [publicByte,native,show ¬96+j.val < 32 by omega,show ¬96+j.val < 64 by omega,
      show ¬96+j.val < 96 by omega,show 96+j.val < 128 by omega,ite_true,ite_false,
      Nat.add_sub_cancel_left,show 160+(96+j.val-64) = 192+j.val by omega] using h
  · intro j
    have h := same ⟨128+j.val,by omega⟩
    simpa only [publicByte,native,show ¬128+j.val < 32 by omega,show ¬128+j.val < 64 by omega,
      show ¬128+j.val < 96 by omega,show ¬128+j.val < 128 by omega,show 128+j.val < 136 by omega,
      show 128+j.val < 144 by omega,ite_true,ite_false,Nat.add_sub_cancel_left] using h
  · intro j
    have h := same ⟨144+j.val,by omega⟩
    simpa only [publicByte,native,show ¬144+j.val < 32 by omega,show ¬144+j.val < 64 by omega,
      show ¬144+j.val < 96 by omega,show ¬144+j.val < 128 by omega,show ¬144+j.val < 136 by omega,
      show ¬144+j.val < 144 by omega,ite_true,ite_false,Nat.add_sub_cancel_left] using h

theorem zeroes (q : Request) (i : Nat) (lo : 136 ≤ i) (hi : i < 144) :
    (projected q).inputs.dataSpace[i-128]? = some 0 := by
  have h := congrArg (fun b : Bytes => b[i-136]?)
    (SourceAdmission.data_space q.offered.entry.dataSpace).2.2
  change ((SourceAdmission.dsid q.offered.entry.dataSpace).drop 8)[i-136]? =
    (List.replicate 8 (0 : UInt8))[i-136]? at h
  rw [List.getElem?_drop,show 8+(i-136) = i-128 by omega,List.getElem?_replicate] at h
  simp only [show i-136 < 8 by omega,ite_true] at h
  exact h

theorem sufficient (src roots : Image) (q : Request) (f : Fields src roots (projected q))
    (i : Fin 152) : publicByte src roots i.val = native (projected q) i.val := by
  unfold publicByte native
  by_cases h : i.val < 32
  · simp only [h,show i.val < 64 by omega,ite_true]
    exact f.old ⟨i.val,h⟩
  simp only [h,ite_false]
  split
  · rw [show 112+i.val = 144+(i.val-32) by omega]
    exact f.new ⟨i.val-32,by omega⟩
  · split
    · split
      · exact f.permission ⟨i.val-64,by omega⟩
      · rw [show 160+(i.val-64) = 192+(i.val-96) by omega]
        exact f.transactions ⟨i.val-96,by omega⟩
    · split
      · simp only [show ¬i.val < 96 by omega,show i.val < 144 by omega,ite_true,ite_false]
        exact f.space ⟨i.val-128,by omega⟩
      · split
        · simp only [show ¬i.val < 96 by omega,ite_false]
          exact (zeroes q i.val (by omega) (by omega)).symm
        · simp only [show ¬i.val < 96 by omega,ite_false]
          exact f.slot ⟨i.val-144,by omega⟩

theorem compare {c env o e} (h : Receipt c env o e) (q : Request) :
    Represents (child c env o) (projected q) ↔
      Fields (offered c env o) (tree c env e) (projected q) := by
  unfold Represents
  simp only [origin h]
  exact ⟨necessary _ _ _,sufficient _ _ q⟩

theorem authorized {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : Request) (calls : Oracle.Table)
    {d cfg ptr s state c env o e}
    (ok : ChargedSelection.execute v p h code f (decoder (budget cfg) ptr s)
      q calls = some (d,state)) (receipt : Receipt c env o e) :
    ∃ a t, IteratorExecution.Verified v p h code f q calls a t d state ∧
      PaymentEvidence.Bound (budget cfg) ptr s (context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths (context a t).request q.candidate.source.fixed.statement d ∧
      LocatedPayment.EveryWitness v h q a t d ∧
      EffectPublic.read q.data.inputs = some (projected q) ∧
      (Represents (child c env o) (projected q) ↔
        Fields (offered c env o) (tree c env e) (projected q)) := by
  obtain ⟨a,t,_,verified,bound,paths,_,witness,_⟩ :=
    PaymentAuthorization.submitted v p h code f q calls ok
  exact ⟨a,t,verified,bound,paths,witness,(EffectPublic.selected verified).2.2,compare receipt q⟩

#print axioms origin
#print axioms necessary
#print axioms zeroes
#print axioms sufficient
#print axioms compare
#print axioms authorized
end
end Fastpq.Security.DeploySelection
