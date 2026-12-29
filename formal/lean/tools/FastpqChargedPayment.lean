import FastpqPayloadValues
import FastpqSignedFields
import FastpqSignatureCharge
import FastpqStrictSource

/-! Success projection for the compact, minor-zero single Ed25519 payment.
The tuple inspector borrows the framed sequence. The sequence reader, not
the tuple inspector, charges for the owned bytes. Archive preparation,
depth admission, the other child codecs and attachment binding can refuse
or change counters. They cannot choose the projected key, signature, or
payload. Typed payload interpretation follows the ordered field walk.

TODO: derive the remaining callbacks and failure state from the generated
archive decoders and the node allocator, including unwinding. -/
namespace Fastpq.Security.ChargedPayment
open FieldDebit TransactionFields
open NoritoProof (Bytes digits)
open SignedWire (Envelope)
open AuthenticatedExecution (Evidence)
open TransactionAuth (Signed)
set_option maxHeartbeats 1500000
set_option maxRecDepth 16384
noncomputable section

structure Inputs where
  grant : Nat → Bool
  depth : Tls → Bool
  other : Role → Nat → Bytes → Tls → Option Nat × Tls
  bindAttachments : Bytes → Tls → Bool × Tls

def ceilingAt (s : Tls) := tightest s.thread.store (Runtime.visible s.active.chain)

def inner (ptr : Nat) (seq : Bytes) : Body :=
  let used := (digits 10 seq.length).length
  ⟨ptr+used,seq,used+seq.length⟩

/-- The tuple and sequence are borrowed from the original field.
Only the selected payment branch requires an Ed25519-sized result. -/
def tuple (i : Inputs) (ptr : Nat) (raw : Bytes) (s : Tls) : Option (Bytes × Nat) × Tls :=
  match CompactFields.one raw with
  | none => (none,s)
  | some seq =>
    if seq.length ≤ ceilingAt s ∧ i.depth s = true then
      let b := inner ptr seq
      let r := SignatureCharge.readAt b.ptr (enter s b) i.grant seq
      let out := leave s { r.2 with payload := mark b.ptr seq.length r.2.payload }
      ((r.1.bind fun sig => if sig.length = 64 then some (sig,raw.length) else none),out)
    else (none,s)

theorem tuple_ok {i ptr raw s sig used out}
    (h : tuple i ptr raw s = (some (sig,used),out)) :
    SignedFields.signature (ceilingAt s) i.grant raw = some sig ∧ used = raw.length := by
  unfold tuple at h
  split at h
  · cases h
  · rename_i seq eq
    split at h
    · have result := (Prod.mk.inj h).1
      obtain ⟨xs,read,done⟩ := Option.bind_eq_some_iff.mp result
      have valid := SignatureCharge.acceptedAt read
      split at done
      · rename_i size
        cases done
        refine ⟨Option.bind_eq_some_iff.mpr ⟨seq,eq,?_⟩,rfl⟩
        exact Option.bind_eq_some_iff.mpr ⟨sig,valid,by simp only [size,↓reduceIte]⟩
      · contradiction
    · cases h

def projection (r : Role) (bs : Bytes) : Option Bytes :=
  match r with
  | .multisig => if bs = [0] then some [] else none
  | .witness => SignedFields.witness bs
  | _ => some bs

def services (i : Inputs) : Services Bytes where
  decode := fun role ptr bs s =>
    if role = .signature then tuple i ptr bs s
    else
      let r := i.other role ptr bs s
      (r.1.bind (fun used => (projection role bs).map (fun v => (v,used))),r.2)
  empty := fun _ s => (none,s)
  archivedZero := fun _ => false
  construct := fun xs => CompactFields.pack (xs.map Prod.snd)
  bindAttachments := i.bindAttachments

theorem projected {i : Inputs} {role : Role} {ptr bs s x used out}
    (neq : role ≠ .signature)
    (h : (services i).decode role ptr bs s = (some (x,used),out)) :
    projection role bs = some x ∧ i.other role ptr bs s = (some used,out) := by
  simp only [services,neq,↓reduceIte,Prod.mk.injEq,Option.bind_eq_some_iff,
    Option.map_eq_some_iff] at h
  obtain ⟨⟨n,a,y,b,rfl,rfl⟩,endState⟩ := h
  exact ⟨b,Prod.ext a endState⟩

theorem preserves (i : Inputs) : PayloadValues.Preserves (services i) := by
  refine ⟨fun _ => rfl,?_,by intros; contradiction⟩
  intro role mem ptr bs s x used out h
  have neq : role ≠ .signature := by intro eq;subst role;simp [payloadOrder] at mem
  have ok := (projected neq h).1
  cases role <;> simp [payloadOrder,projection] at mem ok <;> exact ok.symm

def collect : List (Role × Bytes) → Option Envelope
  | [(.signature,sig),(.payload,pay),(.multisig,[]),(.witness,key)] => some ⟨sig,pay,key⟩
  | _ => none

def parse (i : Inputs) (ptr : Nat) (s : Tls) (raw : Bytes) : Option Envelope := do
  let 1::body := raw | none
  if s.effective = 2 then
    let c := signed current (services i) (ptr+1) body s
    if c.failed.isNone then collect c.values else none
  else none

structure Read (i : Inputs) (ptr : Nat) (s : Tls) (raw : Bytes) (e : Envelope) : Prop where
  wire : SignedWire.decode raw = some e
  present : SignatureCursor.present e.signature = true
  allocated : i.grant 64 = true
  fields : ∃ xs, CompactFields.read 9 e.payload = some xs
  trace : ∃ body t, raw = 1 :: body ∧
    TransactionBodies.Realized (services i) (ptr+1) body s t ∧
    t.sig.value = e.signature ∧ t.pay.body.bytes = e.payload ∧
    t.pay.value = e.payload ∧ t.wit.value = e.key ∧
    SignedFields.signature (ceilingAt t.sig.charged) i.grant t.sig.body.bytes = some e.signature

theorem parsed {i ptr s raw e} (ok : parse i ptr s raw = some e) : Read i ptr s raw e := by
  unfold parse at ok
  split at ok
  · rename_i body
    split at ok
    · rename_i flags
      dsimp only at ok
      split at ok
      · rename_i done
        have compact : s.effective &&& 2 != 0 := by rw [flags];decide
        obtain ⟨t,real⟩ := TransactionBodies.signed_exact (ops := services i)
          (ptr := ptr+1) (bs := body) compact rfl (Option.isNone_iff_eq_none.mp done)
        have sigCall : tuple i t.sig.body.ptr t.sig.body.bytes t.sig.charged =
            (some (t.sig.value,t.sig.body.bytes.length),t.sig.after) := real.signature
        have sig := (tuple_ok sigCall).1
        have pay := PayloadValues.pay_value real (preserves i)
        obtain ⟨_,m,_⟩ := real.multisig rfl
        obtain ⟨_,w,_⟩ := real.witness rfl
        have multi := (projected (by decide : Role.multisig ≠ .signature) m).1
        have wit := (projected (by decide : Role.witness ≠ .signature) w).1
        simp only [projection] at multi
        split at multi
        · rename_i absent
          have empty := (Option.some.inj multi).symm
          rw [real.values,empty,pay] at ok
          cases ok
          obtain ⟨wire,nonzero,_,grant⟩ := (SignedFields.fields_iff
            (body := body) (e := ⟨t.sig.value,t.pay.body.bytes,t.wit.value⟩)
            (limit := ceilingAt t.sig.charged) (grant := i.grant)).mp
            ⟨_,_,_,_,real.envelope,sig,rfl,absent,wit⟩
          exact ⟨wire,nonzero,grant,real.parts,body,t,rfl,real,rfl,rfl,pay,rfl,sig⟩
        · contradiction
      · contradiction
    · contradiction
  · contradiction

structure Decoder where
  inputs : Inputs
  ptr : Nat
  tls : Tls

def envelope (r : Decoder) (raw : Bytes) := parse r.inputs r.ptr r.tls raw

def interpret (c : PaymentInput.Context) (raw : Bytes) (src : StatementBinding.Source)
    (e : Envelope) : Option Evidence := do
  let p ← PayloadWire.decode e.payload
  let tx : Signed := ⟨p,e.payload,.ed25519 e.key,e.signature,none⟩
  let action ← PaymentInput.action tx
  let d := PaymentDigest.install (StrictSource.install
    ⟨c.env,tx,action,c.block,c.capture,c.archive,c.codec,c.selection,c.index,c.ordinal⟩)
  if PaymentInput.checks c raw d src then some d else none

def admit (r : Decoder) (c : PaymentInput.Context) (raw : Bytes) (src : StatementBinding.Source) :=
  (envelope r raw).bind (interpret c raw src)

theorem exact_gate {r c raw src d} : admit r c raw src = some d ↔
    (∃ e, envelope r raw = some e) ∧ StrictSource.admit c raw src = some d := by
  cases get : envelope r raw with
  | none => simp [admit,get]
  | some e =>
    have wire := (parsed get).wire
    have same : admit r c raw src = StrictSource.admit c raw src := by
      simp only [admit,get,StrictSource.admit,StrictSource.recover,PaymentInput.extract,
        wire,bind,Option.bind_some]
      cases ev : PayloadWire.decode e.payload with
      | none => simp [interpret,ev]
      | some p =>
        let tx : Signed := ⟨p,e.payload,.ed25519 e.key,e.signature,none⟩
        cases a : PaymentInput.action tx <;>
          simp [interpret,ev,show PaymentInput.action
            ⟨p,e.payload,.ed25519 e.key,e.signature,none⟩ = _ from a]
    simp [same]

structure Authenticated (r : Decoder) (c : PaymentInput.Context) (raw : Bytes)
    (d : Evidence) : Prop where
  recovered : ∃ e, envelope r raw = some e ∧ Read r.inputs r.ptr r.tls raw e ∧
    d.tx.payloadBytes = e.payload ∧ d.tx.signature = e.signature ∧
    d.tx.witness = .ed25519 e.key ∧ StrictSource.strict e.key = true ∧
    StrictSource.verifyEd e.key (HashWriter.new PaymentDigest.payment e.payload) e.signature = true
  signed : PaymentInput.Authenticated c raw d

theorem authenticated {r c raw src d} (ok : admit r c raw src = some d) :
    Authenticated r c raw d := by
  obtain ⟨⟨e,get⟩,pass⟩ := exact_gate.mp ok
  have read := parsed get
  obtain ⟨e',wire,pay,sig,wit,key,good⟩ := StrictSource.signed pass
  cases Option.some.inj (read.wire.symm.trans wire)
  rw [StrictSource.admit_eq] at pass
  exact ⟨⟨e,get,read,pay,sig,wit,key,good⟩,PaymentInput.authenticated pass⟩

open FieldRealization FixedAirInputs

theorem witness {r c raw src d} {v : Verifier.Profile Base Extension}
    {prog : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet} {cols}
    (ok : admit r c raw src = some d)
    (w : LedgerRows.Witness v prog sheet src.fixed.statement cols) :
    Authenticated r c raw d ∧
      BlockReader.Corresponds c.origin c.text raw d c.request v prog sheet src cols := by
  have pass := (exact_gate.mp ok).2
  rw [StrictSource.admit_eq] at pass
  exact ⟨authenticated ok,(PaymentInput.every_witness pass w).2⟩

end
end Fastpq.Security.ChargedPayment
