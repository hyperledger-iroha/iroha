import FastpqDeployVerifyCall
import FastpqDeployVerifyLoad

/-! Replay the signed transfer on any matching file with any valid slide.
The general result also covers signatures that fail either scalar
admission or comparison after the key and identity checks. -/
namespace Fastpq.Security.DeployVerify
open DeployConsumer
open GuardSave (CPU Bank)
open WideStack (Stack get)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open SignatureInput (Point decodePoint verifyEd)
open ScalarMachine (Caller)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000
variable {disk m : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig : Bytes} {msg : Hash} {q : Point}

open DeployMach (fileSize endVM)
open AuthenticatedExecution (Evidence)

def Signed (k sig : Bytes) (msg : Hash) : Prop :=
  ∀ disk, check fileSize disk = true → ∀ slide, slide%16384 = 0 → slide+endVM ≤ 2^64 →
    (∀ initial resolve, ∃ t p, load fileSize disk slide initial resolve = some t ∧
      DeployFile.load fileSize disk slide initial resolve = some t ∧
      Image disk (stageAdapter t p k sig msg.toList) (p+4096) slide ∧
      Args k sig msg.toList (stageAdapter t p k sig msg.toList) (p+4096) slide (adapterRegs p)) ∧
    ∀ m sp r, Image disk m sp slide → Args k sig msg.toList m sp slide r →
      ∀ u, ∃ out, execute m sp slide r u = some out ∧
        Verdict disk sp slide r k sig msg out ∧ accepts out.mem r

theorem signed (yes : verifyEd k msg sig = true) : Signed k sig msg := by
  obtain ⟨q,decoded,len,_⟩ := SignatureInput.terms.mp yes
  intro disk ok slide page cap
  have base := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp
    (Bool.and_eq_true_iff.mp ok).1).1).1
  refine ⟨?_,?_⟩
  · intro initial resolve
    obtain ⟨t,p,loaded,img,args⟩ := loadedAt (msg:=msg.toList) (sig:=sig) base page cap
      (SignatureInput.strict decoded).1 len (by simp) initial resolve
    exact ⟨t,p,(load_eq ..).trans loaded,loaded,img,args⟩
  intro m sp r h args u
  obtain ⟨out,e,v⟩ := executed h ok args u
  exact ⟨out,e,v,v.accepts_iff.mpr yes⟩

structure Verified (raw : Bytes) (d : Evidence) : Prop where
  prior : DeployConsumer.Verified raw d
  existsFile : ∀ other, check fileSize (DeployFile.overlay other observations) = true
  any : ∀ disk m sp slide r k sig (msg : Hash), Image disk m sp slide → check fileSize disk = true →
    Args k sig msg.toList m sp slide r → ∀ u, ∃ out,
      execute m sp slide r u = some out ∧ Verdict disk sp slide r k sig msg out
  submitted : ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    Signed e.key e.signature (SignatureRoute.message d)

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  obtain ⟨e,wire,p,sig,k,auth,pass,_⟩ := h.signed
  let effects : GuardBuffer.Effects :=
    ⟨fun _ _ => 0,fun _ _ => 0,fun _ => (0,0),fun _ _ => 0,fun _ => []⟩
  obtain ⟨mach,_⟩ := h.process e.key k (fun _ => 0) (fun _ => none) (fun _ => 0)
    (fun _ _ => 0) effects
  have valid := pass mach .graviola
  rw [SignatureRoute.exact_call,sig] at valid
  exact ⟨DeployConsumer.verified h,concrete,fun _ _ _ _ _ _ _ _ => executed,
    e,wire,p,sig,k,auth,signed valid⟩

#print axioms signed
#print axioms verified
end Fastpq.Security.DeployVerify
