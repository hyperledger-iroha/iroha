import FastpqPaymentWalk
import FastpqChargedSelection
import FastpqIteratorContinuity

/-! An accepted payment determines the authority and public key from two
actual child invocations. Their cumulative charges are relative to the
state after their own prefixes. The signed transaction and submission
have a common origin, including the selected proof's ordinal. -/
namespace Fastpq.Security.PaymentEvidence
open NoritoProof (Bytes)
open FieldDebit (Tls)
open TransactionFields
open PaymentChildren (Budget inputs decoder)
open PaymentWalk (Located ops start)
open TransactionBodies (Trace)
open AuthenticatedExecution (Evidence)
open FieldRealization FixedAirInputs
set_option maxHeartbeats 1400000
set_option maxRecDepth 16384
noncomputable section

def inner (t : Trace Bytes) := enter t.pay.charged t.pay.body
def recd (t : Trace Bytes) := record t.pay.body.ptr t.pay.body.bytes (inner t)
def keyState (t : Trace Bytes) := enter t.wit.charged t.wit.body

def KeyRead (i : Budget) (t : Trace Bytes) :=
  WitnessCharge.readAt t.wit.body.ptr (keyState t) i.grant (PaymentScalars.depth i.bases 1)
    t.wit.body.bytes

/-- The published account is read at the actual cursor position reached
after the domain. The key is read from the fourth envelope field. -/
def AccountRead (i : Budget) (t : Trace Bytes) (a : TransactionAuth.Account) : Prop :=
  ∃ pre rest b charged, payloadOrder = pre ++ .authority::rest ∧
    let c := current (ops i) (recd t) pre (start (inner t))
    c.failed = none ∧ takeField methodRead (recd t) c.offset c.tls = ⟨.ok b,charged⟩ ∧
    b.bytes = TransferWire.account a ∧
    let state := enter charged b
    let result := AccountSlice.readAt b.ptr state b.bytes
    result.1 = some (a,b.bytes.length) ∧
    Runtime.snapshot result.2.thread.store state.active.ids =
      (SignatureCharge.balances state).map (fun b => NoritoScope.remaining b (SignatureCharge.usage 50))

def Children (i : Budget) (t : Trace Bytes) (x : PayloadWire.Fields) :=
  ∀ kv ∈ List.zip payloadOrder (PayloadWire.parts x),
    Located i (recd t) (start (inner t)) payloadOrder kv

theorem account {i t x} (all : Children i t x) : AccountRead i t x.authority := by
  have hit : (Role.authority,TransferWire.account x.authority) ∈
      List.zip payloadOrder (PayloadWire.parts x) :=
    List.mem_cons_of_mem _ (List.mem_cons_self ..)
  obtain ⟨pre,rest,eq,live,b,charged,out,taken,same,call⟩ := all _ hit
  refine ⟨pre,rest,b,charged,eq,live,taken,same,?_⟩
  change PaymentChildren.child i .authority b.ptr (TransferWire.account x.authority)
    (enter charged b) = (some (TransferWire.account x.authority).length,out) at call
  obtain ⟨a,good,eqA,_⟩ := PaymentChildren.authority call
  have agree := congrArg TransferWire.readAccount eqA
  rw [TransferWire.read_account,TransferWire.read_account] at agree
  subst a
  simp only [PaymentChildren.child,Prod.mk.injEq,Option.map_eq_some_iff] at call
  obtain ⟨⟨⟨a,n⟩,decoded,used⟩,_⟩ := call
  change n = (TransferWire.account x.authority).length at used
  subst n
  have budget := (AccountSlice.exact.mp decoded).2.2
  have got : (AccountSlice.readAt b.ptr (enter charged b) b.bytes).1 =
      some (x.authority,b.bytes.length) :=
    AccountSlice.exact.mpr ⟨good,same,budget⟩
  exact ⟨got,AccountSlice.paid got⟩

def Key (i : Budget) (t : Trace Bytes) (key : Bytes) : Prop :=
  (KeyRead i t).1 = some key ∧ i.grant 32 = true ∧
    Runtime.snapshot (KeyRead i t).2.thread.store (keyState t).active.ids =
      (SignatureCharge.balances (keyState t)).map (fun b =>
        NoritoScope.remaining b ⟨32,0,32,64,0⟩)

theorem key {i ptr body s t}
    (real : TransactionBodies.Realized (ops i) ptr body s t) : Key i t t.wit.value := by
  obtain ⟨_,call,_⟩ := real.witness rfl
  obtain ⟨view,used⟩ := ChargedPayment.projected (i := inputs i)
    (by decide : Role.witness ≠ .signature) call
  have result := PaymentChildren.witness (i := i) used view
  exact ⟨result.1,WitnessCharge.accepted_balances result.1⟩

structure Bound (i : Budget) (ptr : Nat) (s : Tls) (c : PaymentInput.Context)
    (raw : Bytes) (d : Evidence) : Prop where
  authenticated : ChargedPayment.Authenticated (decoder i ptr s) c raw d
  trace : ∃ t x, raw = 1::raw.drop 1 ∧
    TransactionBodies.Realized (ops i) (ptr+1) (raw.drop 1) s t ∧
    PayloadWire.parse t.pay.body.bytes = some x ∧ PayloadWire.project x = d.tx.payload ∧
    t.pay.body.bytes = d.tx.payloadBytes ∧ t.sig.value = d.tx.signature ∧
    d.tx.witness = .ed25519 t.wit.value ∧ Children i t x ∧
    AccountRead i t d.tx.payload.authority ∧ Key i t t.wit.value ∧
    PaymentDigest.identity t.wit.value = d.tx.payload.authority.toList ∧
    StrictSource.verifyEd t.wit.value
      (HashWriter.new PaymentDigest.payment t.pay.body.bytes) t.sig.value = true

theorem bound {i ptr s c raw src d}
    (ok : ChargedPayment.admit (decoder i ptr s) c raw src = some d) :
    Bound i ptr s c raw d := by
  have auth := ChargedPayment.authenticated ok
  obtain ⟨e,_,read,pay,sig,wit,_,verified⟩ := auth.recovered
  obtain ⟨body,t,rfl,real,hSig,hPay,_,hKey,_⟩ := read.trace
  have accepted := (ChargedPayment.exact_gate.mp ok).2
  rw [StrictSource.admit_eq] at accepted
  have tx := (PaymentInput.recovered ((PaymentInput.exact_gate ..).mp accepted).1).1
  obtain ⟨f,get,more⟩ := Option.bind_eq_some_iff.mp tx
  cases Option.some.inj (read.wire.symm.trans get)
  obtain ⟨p,typed,eq⟩ := Option.bind_eq_some_iff.mp more
  have payload : p = d.tx.payload := congrArg TransactionAuth.Signed.payload (Option.some.inj eq)
  obtain ⟨x,parsed,project⟩ := Option.map_eq_some_iff.mp typed
  have size := (SignedWire.decode_iff.mp read.wire).1.2.1
  rw [← hPay] at parsed size
  have fields : Children i t x := fun _ hit =>
    PaymentWalk.fields real.inner_ok real.inner_compact parsed size hit
  have aligned := project.trans payload
  obtain ⟨other,wire,_,_,_,id,_⟩ := auth.signed
  cases Option.some.inj (read.wire.symm.trans wire)
  refine ⟨auth,t,x,rfl,real,parsed,aligned,hPay.trans pay.symm,hSig.trans sig.symm,
    by rw [hKey,wit],fields,?_,key real,by rw [hKey,id],by rw [hKey,hPay,hSig,verified]⟩
  rw [← aligned]
  exact account fields

end
end Fastpq.Security.PaymentEvidence
