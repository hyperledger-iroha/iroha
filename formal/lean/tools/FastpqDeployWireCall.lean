import FastpqDeployWireBytes
import FastpqDeployCallerSigned

/-! Relate the original envelope to the bytes actually read at the
linked verifier entry in the staged adapter model. Equality concerns
byte values. It makes no assertion of aliasing or allocator ownership. -/
namespace Fastpq.Security.DeployWire
open DeployService (Locations Space resolver)
open DeployConsumer (stageAdapter adapterRegs accepts AtVerifier toVerifier)
open WideStack (Stack get)
open GuardSave (CPU)
open SignedWire (Envelope)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open SignatureInput (Point decodePoint)
open SourceAdmission (Hash)
set_option maxHeartbeats 1400000
set_option maxRecDepth 20000
noncomputable section

/-- Hash only the payload, excluding the compact length and key. -/
def signedMessage (raw : Bytes) (n : Nat) : Hash :=
  HashWriter.new PaymentDigest.payment (slice raw n)

structure Reads (raw : Bytes) (n : Nat) (t : CPU) : Prop where
  signature : ∀ i, i < 64 → raw[14+2*i]? = some (t.mem ((t.reg 1).toNat+i))
  key : ∀ i, i < 32 → raw[raw.length-32+i]? = some (t.mem ((t.reg 0).toNat+64+i))
  digest : get t.mem (t.reg 2).toNat 32 = (signedMessage raw n).toList
  width : (t.reg 3).toNat = 32

theorem byteAt {m : Stack} {p n i : Nat} (lt : i < n) :
    (get m p n)[i]? = some (m (p+i)) := by
  rw [List.getElem?_eq_getElem (by simpa [WideStack.get] using lt)]
  simp only [WideStack.get,List.getElem_map,List.getElem_range]

variable {raw : Bytes} {e : Envelope} {d : Evidence}

theorem reads {p s : Nat} {t : CPU} {q : Point}
    (form : Layout raw e)
    (entry : AtVerifier e.key e.signature (signedMessage raw e.payload.length).toList
      (p+4096) s (adapterRegs p) q t) :
    Reads raw e.payload.length t := by
  obtain ⟨_,_,k⟩ := DeployVerify.unpack entry.key form.valid.2.2
  refine ⟨?_,?_,by simpa using entry.message,by simpa using entry.length⟩
  · intro i h
    rw [form.signature i h,← entry.signature]
    exact byteAt h
  · intro i h
    rw [form.key i h,← k]
    exact byteAt h

/-- The loaded caller reaches a linked entry and the same entry finishes
with acceptance. For each allowed placement the MIR observation and
the three byte ranges refer to that one CPU state. -/
def Accepted (raw : Bytes) (e : Envelope) : Prop :=
  let msg := signedMessage raw e.payload.length
  ∀ disk, DeployBind.check DeployMach.fileSize disk = true → ∀ s cache, Locations s cache →
    ∀ initial fallback, ∃ m,
      DeployVerify.load DeployMach.fileSize disk s initial (resolver s cache fallback) = some m ∧
      ∀ p, Space p s cache → ∀ (u : DeployVerify.Work) reg prior, ∃ out q t,
        let b := stageAdapter m p e.key e.signature msg.toList
        DeployCaller.executeAdapter b p s cache u reg prior = some out ∧
        decodePoint e.key = some q ∧
        toVerifier b (p+4096) s (adapterRegs p) u.first u.second u.slots u.scratch u.regs = some t ∧
        AtVerifier e.key e.signature msg.toList (p+4096) s (adapterRegs p) q t ∧
        (∃ al deep fit, DeployRelink.Linked disk s t (DeployRelink.mapped s cache t al deep fit prior)) ∧
        Reads raw e.payload.length t ∧
        DeployCaller.finish s cache u reg prior t = some out ∧ accepts out.mem (adapterRegs p) ∧
        (DeployMir.verdict e.signature e.key msg q).2 = true ∧
        ∀ owner, DeployMir.Observation disk p s cache prior e.key e.signature msg q t out owner

structure Submitted (raw : Bytes) (d : Evidence) (e : Envelope) : Prop where
  decoded : SignedWire.decode raw = some e
  form : Layout raw e
  payload : slice raw e.payload.length = d.tx.payloadBytes
  authority : PaymentDigest.identity (raw.drop (raw.length - 32)) = d.tx.payload.authority.toList
  message : signedMessage raw e.payload.length = SignatureRoute.message d
  accepted : Accepted raw e

theorem submitted (verified : DeployCaller.Verified raw d) :
    ∃ e, Submitted raw d e := by
  obtain ⟨e,wire,payload,_,_,authority,allowed,all⟩ := verified.submitted
  have form := layout wire
  have same : slice raw e.payload.length = d.tx.payloadBytes := form.payload.trans payload.symm
  have msg : signedMessage raw e.payload.length = SignatureRoute.message d := by
    rw [signedMessage,same,SignatureRoute.message]
  refine ⟨e,wire,form,same,by rw [form.suffix,authority],msg,?_⟩
  rw [← msg] at all
  intro disk ok s cache l initial fallback
  obtain ⟨m,load,calls⟩ := all disk ok s cache l initial fallback
  refine ⟨m,load,?_⟩
  intro p gap u reg prior
  obtain ⟨out,run,_,entered,mir,pass⟩ := calls p gap u reg prior
  obtain ⟨q,t,point,go,entry,linked,ret⟩ := entered.mpr allowed
  have seen := mir q t point go entry
  exact ⟨out,q,t,run,point,go,entry,linked,reads form entry,ret,pass,
    (seen 0).accepts_iff.mp pass,seen⟩

#print axioms byteAt
#print axioms reads
#print axioms submitted
end
end Fastpq.Security.DeployWire
