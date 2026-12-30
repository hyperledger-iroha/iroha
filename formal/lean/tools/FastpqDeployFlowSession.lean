import FastpqDeployFlowEntry
import FastpqDeployFlowLinks

/-! Compose the file check, mapping, transfer to the diagnostic
routines and their results at the validator return. The two cases
use the same memory for the instructions, constants and input. -/
namespace Fastpq.Security.DeployFlow
open WideStack (Stack put)
open DeployMapped (Placement Argument)
open DeployFile (Ready AtKey Source Outcome load check)
open DeployMach (fileSize)
open DeployDalekCaller (Volatile)
open DeployValidatorStatus (Returned)
open DeployFlowLinks (Installed)
open GuardSave (Bank)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 18000
set_option maxHeartbeats 500000

variable {disk m : Stack} {sp slide : Nat} {r : Bank} {k : Bytes} {x : UInt64}

def Decision (k : Bytes) (disk m : Stack) (sp slide : Nat) (r : Bank) (x : UInt64) :=
  Installed m slide ∧ ∀ v w : Volatile, ∃ u, run v w m sp slide r = some u ∧
    Returned m sp r u x ∧ Argument k u.mem sp r ∧ Ready disk slide u.mem ∧
    (∀ i, slide+0x100000000 ≤ i → i < slide+0x118d08000 → u.mem i = m i) ∧
    (GuardDecision.proceeds (u.reg 0) = true ↔ ∃ point, SignatureInput.decodePoint k = some point)

theorem decision (h : Ready disk slide m) (p : Placement sp slide) (arg : Argument k m sp r)
    (q : Outcome k disk m sp slide r x) : Decision k disk m sp slide r x := by
  refine ⟨DeployFlowLinks.links h p,fun v w => ?_⟩
  obtain ⟨z,e⟩ := agrees h p arg v w
  rw [e]
  exact q z w

def VerifiedKey (k : Bytes) (x : UInt64) (disk : Stack) :=
  ∀ sp slide, Placement sp slide → ∀ m resolve,
    ∃ t, load fileSize disk slide m resolve = some t ∧
      (∀ r, Argument k t sp r → Decision k disk t sp slide r x) ∧
      ∀ r, Source sp slide r → Decision k disk (put t (r 0).toNat k) sp slide r x

theorem verifiedKey (h : AtKey k x disk) (len : k.length = 32) : VerifiedKey k x disk := by
  intro sp slide p m resolve
  obtain ⟨t,loaded,img,present,copied⟩ := h sp slide p m resolve
  refine ⟨t,loaded,fun r arg => decision img p arg (present r arg),?_⟩
  intro r src
  obtain ⟨ready,out⟩ := copied r src
  exact decision ready p (DeployFile.stage img.imageBytes src len).2 out

theorem validator (test : check fileSize disk = true) (len : k.length = 32) :
    VerifiedKey k (DeployDalekTotal.status k) disk :=
  verifiedKey (DeployFile.validator test len) len

structure Session (raw : Bytes) (d : Evidence) : Prop extends DeployFile.Session raw d where
  arbitrary : ∀ disk (key : Bytes), check fileSize disk = true → key.length = 32 →
    VerifiedKey key (DeployDalekTotal.status key) disk
  transfer : ∃ a, SignedWire.decode raw = some a ∧ d.tx.payloadBytes = a.payload ∧
    d.tx.signature = a.signature ∧ d.tx.witness = .ed25519 a.key ∧
    PaymentDigest.identity a.key = d.tx.payload.authority.toList ∧
    ∀ disk, check fileSize disk = true → VerifiedKey a.key 0xffffffffffffffff disk

theorem session {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Session raw d := by
  have prev := DeployFile.session h
  obtain ⟨_,a,w,b,sig,key,authority,exec,tag,_⟩ := DeployDalekWorkspace.verified h
  refine ⟨prev,fun _ _ test len => validator test len,a,w,b,sig,key,authority,fun _ test => ?_⟩
  rw [← tag]
  exact validator test ((DeployDalekExecution.iff_width _).mp exec)

#print axioms decision
#print axioms verifiedKey
#print axioms validator
#print axioms session
end Fastpq.Security.DeployFlow
