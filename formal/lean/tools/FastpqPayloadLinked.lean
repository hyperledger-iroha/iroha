import FastpqPayloadNative
import FastpqPayloadPlace

/-! Distinguish the streams the open encoder could return from the
streams selected by the modeled ledger. The machine projection applies
to all streams. The ordinary acceptance theorem is specialized only
after proving equality to the submitted payload slice. -/
namespace Fastpq.Security.PayloadNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DeployFlow
open DeployService (Locations)
open DeployWire (Ledger slice)
open IteratorExecution (Request)
open DeployLedgerExecution (Published Result)
open AuthenticatedExecution (Evidence)
open LedgerRows (Columns)
open FieldRealization (Base Extension)
open SignedWire (Envelope)
open PaymentDigest (payment)
set_option maxHeartbeats 1320000
set_option maxRecDepth 25000

variable {disk : Stack} {s cache f : Nat} {a : CPU} {kp sigp tx : UInt64}
  {k sig raw : Bytes} {e : Envelope} {q : Request} {z : Result} {d : Evidence}
  {cost : FundedTape.Limits} {v : Verifier.Profile Base Extension} {cols : Columns}

theorem buffers (form : DeployWire.Layout raw e)
    (key : get a.mem kp.toNat 33 = 0 :: e.key)
    (signature : get a.mem sigp.toNat 64 = e.signature) :
    PayloadStream.Buffers raw a kp sigp := by
  have tag := DeployWire.byteAt (m:=a.mem) (p:=kp.toNat) (n:=33) (i:=0) (by decide)
  rw [key] at tag
  refine ⟨Option.some.inj tag.symm,?_,?_⟩
  · intro i hi
    have atByte := DeployWire.byteAt (m:=a.mem) (p:=kp.toNat) (n:=33) (i:=i+1) (by omega)
    rw [key,show kp.toNat+(i+1) = kp.toNat+1+i by omega] at atByte
    rw [form.key i hi]
    exact atByte
  · intro i hi
    rw [form.signature i hi,← signature]
    exact DeployWire.byteAt hi

theorem sent {x : PayloadWire.Fields} {cuts : PayloadStream.Cuts} {ws : List Bytes}
    (p : PayloadStream.Produced raw e x cuts)
    (bytes : PayloadStream.send (PayloadStream.children x cuts) = .ok ws) :
    ws.flatten = slice raw e.payload.length := by
  obtain ⟨u,run,eq,_⟩ := p.output
  cases Except.ok.inj (run.symm.trans bytes)
  exact eq

noncomputable section

def ResultAt (raw : Bytes) (e : Envelope) (x : PayloadWire.Fields)
    (disk : Stack) (s cache : Nat) (kp sigp tx : UInt64) (ws : List Bytes) (a : CPU) : Prop :=
  Normal.HashReturn.Input disk s cache a kp sigp tx e.key e.signature
    (HashWriter.oneShot payment ws.flatten) ∧
  PayloadStream.Buffers raw a kp sigp ∧
  (ws.flatten = slice raw e.payload.length → Normal.Accepted raw e disk s cache a kp sigp tx) ∧
  ∀ cuts, PayloadStream.send (PayloadStream.children x cuts) = .ok ws →
    get a.mem (a.sp+208) 32 = (Digest.original raw e.payload.length).toList ∧
    Normal.Accepted raw e disk s cache a kp sigp tx

/-- A single entry supplies both the key gate and the encoder argument.
The successful-path conclusion requires no prefilled digest slot. -/
def Projected (raw : Bytes) (e : Envelope) (x : PayloadWire.Fields)
    (disk : Stack) (s cache f : Nat) (a : CPU) (kp sigp tx : UInt64) : Prop :=
  PayloadStream.Buffers raw a kp sigp ∧
  Run disk s cache f a kp sigp tx e.key e.signature (ResultAt raw e x disk s cache kp sigp tx)

theorem projected {x : PayloadWire.Fields} (form : DeployWire.Layout raw e)
    (produced : ∀ cuts, PayloadStream.Produced raw e x cuts)
    (ordinary : Normal.Confirmed raw e) (ok : Checked disk) (loc : Locations s cache)
    (start : Start disk s cache f a kp sigp tx e.key e.signature) :
    Projected raw e x disk s cache f a kp sigp tx := by
  refine ⟨buffers form start.tagged start.signature,project ok start ?_⟩
  intro ws b input
  have accept (eq : ws.flatten = slice raw e.payload.length) :
      Normal.Accepted raw e disk s cache b kp sigp tx := by
    rw [eq] at input
    exact ordinary disk ok.base s cache loc b kp sigp tx input
  refine ⟨input,buffers form input.tagged input.signature,accept,?_⟩
  intro cuts run
  have eq := sent (produced cuts) run
  exact ⟨by rw [input.raw,eq];rfl,accept eq⟩

def Linked (raw : Bytes) (d : Evidence) (e : Envelope) (x : PayloadWire.Fields) : Prop :=
  PayloadStream.Same d e ∧ (∀ cuts, PayloadStream.Produced raw e x cuts) ∧
  ∀ disk, Checked disk → ∀ s cache, Locations s cache →
    (∀ f a kp sigp tx k, d.tx.witness = .ed25519 k →
      Start disk s cache f a kp sigp tx k d.tx.signature →
      Projected raw e x disk s cache f a kp sigp tx) ∧
    ∀ initial fallback, ∃ (m : Stack) (f : Nat) (a : CPU) (kp sigp tx : UInt64),
      DeployVerify.load DeployMach.fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      Fresh s m f a tx ∧ Start disk s cache f a kp sigp tx e.key e.signature ∧
      Projected raw e x disk s cache f a kp sigp tx

theorem linked (pub : Published q cost z d)
    (decoded : SignedWire.decode q.signedBytes = some e)
    (ledger : Ledger v q z d cols (slice q.signedBytes e.payload.length))
    (ordinary : Normal.Confirmed q.signedBytes e) :
    Linked q.signedBytes d e z.recd.message := by
  have form := DeployWire.layout decoded
  have same := PayloadStream.same pub decoded
  have typed := PayloadStream.produced form ledger
  refine ⟨same,typed,?_⟩
  intro disk ok s cache loc
  constructor
  · intro f a kp sigp tx k wit x
    have key := TransactionAuth.Witness.ed25519.inj (wit.symm.trans same.key)
    rw [key,same.sig] at x
    exact projected form typed ordinary ok loc x
  · intro initial fallback
    obtain ⟨m,f,a,kp,sigp,tx,go,x,fresh⟩ :=
      placed ok.base loc initial fallback form.valid.2.2 form.valid.1
    exact ⟨m,f,a,kp,sigp,tx,go,fresh,x,projected form typed ordinary ok loc x⟩

#print axioms buffers
#print axioms sent
#print axioms projected
#print axioms linked
end
end Fastpq.Security.PayloadNative
