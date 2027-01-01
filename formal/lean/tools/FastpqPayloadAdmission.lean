import FastpqPayloadTyped
import FastpqPayloadSlot

/-! Combine the typed writer and the unprepared single-key projection.
No operation here creates the transaction descriptors, services a
receipt, or selects a prepared key. The image must already meet the
post-finalizer register and layout conditions. -/
namespace Fastpq.Security.PayloadStream
open NoritoProof (Bytes)
open DeployFlow DeployFlow.Normal
open GuardSave (CPU)
open WideStack (Stack get)
open DeployService (Locations)
open DeployWire (Ledger slice)
open IteratorExecution (Request)
open DeployLedgerExecution (Published Result)
open AuthenticatedExecution (Evidence)
open LedgerRows (Columns)
open FieldRealization (Base Extension)
open SignedWire (Envelope)
set_option maxHeartbeats 1400000
set_option maxRecDepth 18000

def stage (cs : List Child) (a : CPU) : Option CPU :=
  match finish cs with
  | .error _ => none
  | .ok (_,h) => some (fill a h)

theorem discarded (left right : List Child) {c : Child} {reason : ExactWriter.Stop}
    (fail : accept c = .error reason) (a : CPU) :
    stage (left ++ c::right) a = none := by
  obtain ⟨r,refusal⟩ := refused left right fail
  rw [stage,refusal]

variable {q : Request} {z : Result} {d : Evidence} {e : Envelope}
  {cost : FundedTape.Limits} {v : Verifier.Profile Base Extension} {cols : Columns}

structure Same (d : Evidence) (e : Envelope) : Prop where
  payload : d.tx.payloadBytes = e.payload
  key : d.tx.witness = .ed25519 e.key
  sig : d.tx.signature = e.signature

theorem same (pub : Published q cost z d) (decoded : SignedWire.decode q.signedBytes = some e) :
    Same d e := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,link,_⟩ := pub
  obtain ⟨a,wire,bytes,sig,key⟩ := link.wire
  change SignedWire.decode q.signedBytes = some a at wire
  cases Option.some.inj (wire.symm.trans decoded)
  exact ⟨bytes,key,sig⟩

structure Buffers (raw : Bytes) (a : CPU) (kp sigp : UInt64) : Prop where
  tag : a.mem kp.toNat = 0
  key : ∀ i, i < 32 → raw[raw.length-32+i]? = some (a.mem (kp.toNat+1+i))
  sig : ∀ i, i < 64 → raw[14+2*i]? = some (a.mem (sigp.toNat+i))

theorem buffers {raw k : Bytes} {disk s cache a kp sigp tx} (form : DeployWire.Layout raw e)
    (eq : Same d e) (witness : d.tx.witness = .ed25519 k)
    (r : Pending disk s cache a kp sigp tx k d.tx.signature) :
    Buffers raw a kp sigp := by
  cases TransactionAuth.Witness.ed25519.inj (eq.key.symm.trans witness)
  have x := pending_iff.mp r
  have tag := DeployWire.byteAt (m:=a.mem) (p:=kp.toNat) (n:=33) (i:=0) (by decide)
  rw [x.tagged] at tag
  refine ⟨Option.some.inj tag.symm,?_,?_⟩
  · intro i hi
    have atByte := DeployWire.byteAt (m:=a.mem) (p:=kp.toNat) (n:=33) (i:=i+1) (by omega)
    rw [x.tagged,show kp.toNat+(i+1) = kp.toNat+1+i by omega] at atByte
    rw [form.key i hi]
    exact atByte
  · intro i hi
    rw [form.signature i hi,← eq.sig,← x.signature]
    exact DeployWire.byteAt hi

noncomputable section

def Connected (raw : Bytes) (d : Evidence) (e : Envelope) (x : PayloadWire.Fields) : Prop :=
  Same d e ∧ (∀ schedule, Produced raw e x schedule) ∧
  ∀ disk, HashReturn.check disk = true → ∀ s cache, Locations s cache →
    ∀ (a : CPU) kp sigp tx k, d.tx.witness = .ed25519 k →
    Pending disk s cache a kp sigp tx k d.tx.signature →
    Buffers raw a kp sigp ∧ ∀ schedule, ∃ b,
      stage (children x schedule) a = some b ∧
      Buffers raw b kp sigp ∧
      get b.mem (a.sp+208) 32 = (Digest.original raw e.payload.length).toList ∧
      Normal.Accepted raw e disk s cache b kp sigp tx

theorem connected (pub : Published q cost z d)
    (decoded : SignedWire.decode q.signedBytes = some e)
    (ledger : Ledger v q z d cols (slice q.signedBytes e.payload.length))
    (ordinary : Normal.Confirmed q.signedBytes e) :
    Connected q.signedBytes d e z.recd.message := by
  have form := DeployWire.layout decoded
  have eq := same pub decoded
  have out := produced form ledger
  refine ⟨eq,out,?_⟩
  intro disk ok s cache loc a kp sigp tx k wit layout
  refine ⟨buffers form eq wit layout,?_⟩
  intro sched
  let h := Digest.original q.signedBytes e.payload.length
  have p := filled ok layout h
  have kept := buffers form eq wit (pending p)
  have sig := eq.sig
  have key := TransactionAuth.Witness.ed25519.inj (wit.symm.trans eq.key)
  rw [sig,key] at p
  refine ⟨fill a h,?_,kept,fill_read a h,ordinary disk ok s cache loc _ _ _ _ p⟩
  have sent := (out sched).result
  unfold compute at sent
  rw [stage,sent]

#print axioms discarded
#print axioms same
#print axioms buffers
#print axioms connected
end
end Fastpq.Security.PayloadStream
