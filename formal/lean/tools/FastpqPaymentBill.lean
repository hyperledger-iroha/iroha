import FastpqRecordDebit
import FastpqPaymentEvidence
import FastpqCompoundDebit

/-! End-to-end debit accounting for the successful compact reader.
The three compound codecs supply ordered debit requests and acceptance
tests. They have no direct access to the output store. An amount here is
a cumulative budget charge, not a peak allocation or a network fee. -/
namespace Fastpq.Security.PaymentBill
open NoritoProof (Bytes)
open FieldDebit (Tls)
open TransactionFields
open PaymentChildren (Compound Budget)
open CompoundDebit (Debit total run)
open PaymentWalk (ops)
open RecordDebit (Paid Bill Prices Tariff charges join taken applyBill)
open SignatureCharge (balances)
open TransactionBodies (Trace Realized)
set_option maxHeartbeats 1700000
set_option maxRecDepth 16384
noncomputable section

structure Plan where
  bases : PaymentScalars.Bases
  grant : Nat → Bool
  attempts : Compound → Bytes → List Debit
  valid : Compound → Nat → Bytes → Tls → Bool

def budget (d : Plan) : Budget :=
  ⟨d.bases,d.grant,fun k ptr bs s =>
    let r := run (d.attempts k bs) s.thread.store s.active.ids
    (r.1 && d.valid k ptr bs s,r.2)⟩

def bill (d : Plan) (k : Compound) (bs : Bytes) : Bill :=
  let c := total (d.attempts k bs)
  ⟨c.elements,c.bytes⟩

def price (d : Plan) : Prices
  | .authority, _ => ⟨50,50⟩
  | .instructions, bs => bill d .instruction bs
  | .fee, bs => bill d .fee bs
  | .metadata, bs => bill d .metadata bs
  | _, _ => 0

variable {d : Plan} {s t : Tls} {ptr : Nat} {bs : Bytes} {tr : Trace Bytes}

private theorem compound {k : Compound}
    (ok : PaymentChildren.compound (budget d) k ptr bs s = (some bs.length,t)) :
    Paid s t (bill d k bs) := by
  have uniq : s.active.ids.Nodup := Runtime.layers_nodup _ _
  have debit : (run (d.attempts k bs) s.thread.store s.active.ids).1 = true := by
    cases e : (run (d.attempts k bs) s.thread.store s.active.ids).1 with
    | true => rfl
    | false =>
      simp [PaymentChildren.compound,budget,PaymentChildren.consumeBody,e] at ok
  have agg := CompoundDebit.aggregate_eq uniq (Prod.ext debit rfl)
  have paid := CompoundDebit.aggregate_paid uniq (congrArg Prod.fst agg)
  rw [agg] at paid
  have changeState (x : Option Unit) (state : Tls)
      (eq : PaymentChildren.consumeBody x ptr bs state = (some bs.length,t)) :
      t.thread = state.thread ∧ t.start = state.start := by
    rw [← (Prod.mk.inj eq).2]
    split <;> exact ⟨rfl,rfl⟩
  obtain ⟨thread,start⟩ := changeState _ _ ok
  unfold Paid balances FieldDebit.Tls.active
  rw [thread,start]
  exact ⟨rfl,paid⟩

private theorem account
    (ok : PaymentChildren.child (budget d) .authority ptr bs s = (some bs.length,t)) :
    Paid s t ⟨50,50⟩ := by
  have spent := (PaymentChildren.authority ok).choose_spec.2.2
  have same : t.active.ids = s.active.ids := by
    have h := (Prod.mk.inj ok).2
    rw [← h]
    change (AccountSlice.readAt ptr s bs).2.active.ids = _
    unfold AccountSlice.readAt
    split
    · rfl
    · split <;> rfl
  refine ⟨same,?_⟩
  unfold balances
  rw [same]
  exact spent

theorem tariff (d : Plan) : Tariff (budget d) (price d) := by
  intro k mem ptr bs s t ok
  cases k with
  | authority => exact account ok
  | instructions => exact compound (k := .instruction) ok
  | fee => exact compound (k := .fee) ok
  | metadata => exact compound (k := .metadata) ok
  | signature | payload | multisig | witness => simp [payloadOrder] at mem
  | domain | ttl | nonce | attachments =>
    simp only [PaymentChildren.child,PaymentChildren.consumeBody,Prod.mk.injEq] at ok
    rw [← ok.2]
    split <;> exact RecordDebit.zero s
  | created =>
    obtain ⟨_,rfl⟩ := Prod.mk.inj ok
    exact RecordDebit.zero s

private theorem signature (h : TransactionBodies.Realized (ops (budget d)) ptr bs s tr) :
    Paid tr.sig.charged tr.sig.after ⟨64,64⟩ := by
  have sig := h.signature
  change ChargedPayment.tuple _ _ _ _ = _ at sig
  unfold ChargedPayment.tuple at sig
  split at sig
  · cases sig
  · split at sig
    · obtain ⟨found,last⟩ := Prod.mk.inj sig
      obtain ⟨xs,read,done⟩ := Option.bind_eq_some_iff.mp found
      split at done
      · rename_i size
        have paid := SignatureCharge.accepted_balances read
        rw [size] at paid
        have same : tr.sig.after.active.ids = tr.sig.charged.active.ids := by
          rw [← last]
          simp only [leave]
          unfold SignatureCharge.readAt
          split
          · rfl
          · split <;> rfl
        refine ⟨same,?_⟩
        unfold balances
        rw [same,← last]
        exact paid
      · contradiction
    · cases sig

def items (d : Plan) (tr : Trace Bytes) :=
  payload current (ops (budget d)) tr.pay.body.ptr tr.pay.body.bytes (PaymentEvidence.inner tr)

private theorem inner (h : TransactionBodies.Realized (ops (budget d)) ptr bs s tr) :
    Paid tr.pay.charged tr.pay.after (charges (price d) (items d tr).values) := by
  have paid := RecordDebit.payloadPaid (tariff d) h.inner_ok
  have source := h.ordered.pay.child
  have nonempty : tr.pay.body.bytes.isEmpty = false := List.isEmpty_eq_false_iff.mpr h.nonempty
  simp only [decode,codec,nonempty,Bool.false_eq_true,↓reduceIte,nested] at source
  obtain ⟨ok,last⟩ := Prod.mk.inj source
  rw [ok] at last
  rw [← last]
  exact paid

private theorem multi (h : TransactionBodies.Realized (ops (budget d)) ptr bs s tr) :
    Paid tr.multi.charged tr.multi.after 0 := by
  obtain ⟨out,call,after⟩ := h.multisig rfl
  obtain ⟨_,used⟩ := ChargedPayment.projected (i := PaymentChildren.inputs (budget d))
    (by decide : Role.multisig ≠ .signature) call
  simp only [PaymentChildren.inputs,PaymentChildren.child,PaymentChildren.consumeBody,
    Prod.mk.injEq] at used
  rw [after,← used.2]
  split <;> exact RecordDebit.zero _

private theorem key (h : TransactionBodies.Realized (ops (budget d)) ptr bs s tr) :
    Runtime.snapshot tr.wit.after.thread.store tr.wit.charged.active.ids =
      (balances tr.wit.charged).map (applyBill ⟨32,64⟩) := by
  obtain ⟨out,call,after⟩ := h.witness rfl
  obtain ⟨view,used⟩ := ChargedPayment.projected (i := PaymentChildren.inputs (budget d))
    (by decide : Role.witness ≠ .signature) call
  have paid := (PaymentChildren.witness (i := budget d) used view).2.2
  rw [after]
  exact paid

def amount (tr : Trace Bytes) (body : Bill) : Bill :=
  ⟨0,tr.sig.body.bytes.length⟩ + ⟨64,64⟩ +
  (⟨0,tr.pay.body.bytes.length⟩ + body) +
  (⟨0,tr.multi.body.bytes.length⟩ + 0) +
  ⟨0,tr.wit.body.bytes.length⟩ + ⟨32,64⟩

theorem cumulative (h : TransactionBodies.Realized (ops (budget d)) ptr bs s tr) :
    Runtime.snapshot tr.wit.after.thread.store s.active.ids = (balances s).map
      (applyBill (amount tr (charges (price d) (items d tr).values))) := by
  have sig := join (taken h.ordered.sig.taken) (signature h)
  rw [h.ordered.first] at sig
  have pay := join (taken h.ordered.pay.taken) (inner h)
  rw [h.ordered.guard] at pay
  have m := join (taken h.ordered.multi.taken) (multi h)
  rw [h.ordered.afterPay] at m
  have w := taken h.ordered.wit.taken
  rw [h.ordered.afterMulti] at w
  have before := join (join (join sig pay) m) w
  let out := {tr.wit.charged with thread := {tr.wit.charged.thread with
    store := tr.wit.after.thread.store}}
  have last : Paid tr.wit.charged out ⟨32,64⟩ := ⟨rfl,key h⟩
  have result := join before last
  rw [← result.1]
  exact result.2

def charge (d : Plan) (tr : Trace Bytes) (x : PayloadWire.Fields) : Bill :=
  amount tr (charges (price d) (List.zip payloadOrder (PayloadWire.parts x)))

theorem typed (h : TransactionBodies.Realized (ops (budget d)) ptr bs s tr)
    {x} (decoded : PayloadWire.parse tr.pay.body.bytes = some x)
    (size : tr.pay.body.bytes.length < 2^64) :
    Runtime.snapshot tr.wit.after.thread.store s.active.ids =
      (balances s).map (applyBill (charge d tr x)) := by
  obtain ⟨roles,values⟩ := PayloadValues.payload_fields
    (ChargedPayment.preserves (PaymentChildren.inputs (budget d))) h.inner_compact h.inner_ok
  have parts := Option.some.inj (values.symm.trans (PayloadWire.fields decoded size).1)
  unfold charge
  rw [← List.zip_of_prod roles parts]
  exact cumulative h

def widths (xs : List Bytes) := (xs.map List.length).sum

def compoundBill (d : Plan) (x : PayloadWire.Fields) :=
  bill d .instruction (TransferWire.encode x.call) +
  bill d .fee (FeeWire.encode x.fees) +
  bill d .metadata (ReplayFields.encode x.entries)

/-- The 146 elements are the signature, account and key. The 178 bytes
include an additional 32-byte key allocation. The field widths count
both levels of the record. -/
theorem breakdown (d : Plan) (tr : Trace Bytes) (x : PayloadWire.Fields) :
    charge d tr x =
      ⟨146,178 + widths [tr.sig.body.bytes,tr.pay.body.bytes,tr.multi.body.bytes,
        tr.wit.body.bytes] + widths (PayloadWire.parts x)⟩ + compoundBill d x := by
  have add (a b : Bill) : a + b = ⟨a.elems+b.elems,a.bytes+b.bytes⟩ := rfl
  have empty : (0 : Bill) = ⟨0,0⟩ := rfl
  simp only [charge,amount,payloadOrder,PayloadWire.parts,List.zip_cons_cons,
    List.zip_nil_left,charges,price,compoundBill,add,empty,widths,List.map_cons,List.map_nil,
    List.sum_cons,List.sum_nil,Bill.mk.injEq]
  constructor <;> omega

private theorem stepState {α} {svc : Services α} {r k e}
    (event : TransactionBodies.Decoded svc r k e) (usual : k ≠ .instructions)
    (c : Cursor α) (live : c.failed = none) (off : c.offset = e.start) (tls : c.tls = e.before) :
    let n := step methodRead newExact (nested current svc) r c k
    n.failed = none ∧ n.offset = e.body.stop ∧ n.tls = e.after := by
  simp only [step,live,Option.isSome_none,Bool.false_eq_true,↓reduceIte,usual,
    field,tls,off,event.taken,event.child]
  exact ⟨True.intro,True.intro,True.intro⟩

theorem finalStore {svc : Services Bytes} (h : TransactionBodies.Realized svc ptr bs s tr) :
    (signed current svc ptr bs s).tls.thread.store = tr.wit.after.thread.store := by
  let r := record ptr bs s
  let first := current (nested current svc) r [.signature] {tls := s}
  let guard := {first with tls := { first.tls with selected := some (sanitize r.flags) }}
  let next := step methodRead newExact (nested current svc) r
  have a : first.failed = none ∧ first.offset = tr.sig.body.stop ∧ first.tls = tr.sig.after :=
    stepState h.ordered.sig (by decide) {tls := s} rfl h.ordered.start.symm h.ordered.first.symm
  have b := stepState h.ordered.pay (by decide) guard a.1 (a.2.1.trans h.ordered.offPay.symm)
    (by change { first.tls with selected := some (sanitize r.flags) } = _
        rw [a.2.2,h.ordered.guard])
  have c := stepState h.ordered.multi (by decide) (next guard .payload) b.1
    (b.2.1.trans h.ordered.offMulti.symm) (b.2.2.trans h.ordered.afterPay.symm)
  have l := stepState h.ordered.wit (by decide) (next (next guard .payload) .multisig) c.1
    (c.2.1.trans h.ordered.offWit.symm) (c.2.2.trans h.ordered.afterMulti.symm)
  have restore (u : Cursor Bytes) (live : u.failed = none) :
      (layout r.flags (fun v => finish r
        (current (nested current svc) r [.payload,.multisig,.witness] v)) u).tls.thread.store =
      (next (next (next {u with tls := {u.tls with selected := some (sanitize r.flags)}}
        .payload) .multisig) .witness).tls.thread.store := by
    unfold layout
    split
    · simp [live] at *
    · have clean (x : Cursor Bytes) : (finish r x).tls.thread.store = x.tls.thread.store := by
        unfold finish
        split
        · rfl
        · split <;> rfl
      exact clean _
  exact (restore first a.1).trans (congrArg (fun u : Tls => u.thread.store) l.2.2)

theorem authenticated {c raw src e}
    (ok : ChargedPayment.admit (PaymentChildren.decoder (budget d) ptr s) c raw src = some e) :
    PaymentEvidence.Bound (budget d) ptr s c raw e ∧
    ∃ tr x, TransactionBodies.Realized (ops (budget d)) (ptr+1) (raw.drop 1) s tr ∧
      tr.pay.body.bytes = e.tx.payloadBytes ∧ PayloadWire.parse tr.pay.body.bytes = some x ∧
      PayloadWire.project x = e.tx.payload ∧
      Runtime.snapshot (signed current (ops (budget d)) (ptr+1) (raw.drop 1) s).tls.thread.store
        s.active.ids =
        (balances s).map (applyBill (charge d tr x)) := by
  have auth := PaymentEvidence.bound ok
  obtain ⟨tr,x,_,walk,parse,project,bytes,_⟩ := auth.trace
  obtain ⟨env,wire,pay,_⟩ := auth.authenticated.signed
  have size := (SignedWire.decode_iff.mp wire).1.2.1
  rw [← pay,← bytes] at size
  exact ⟨auth,tr,x,walk,bytes,parse,project,by rw [finalStore walk];exact typed walk parse size⟩

end
end Fastpq.Security.PaymentBill
