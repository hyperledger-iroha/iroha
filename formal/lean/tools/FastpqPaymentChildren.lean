import FastpqChargedPayment
import FastpqPaymentScalars
import FastpqWitnessCharge

/-! Concrete reader services for the compact transfer branch. The three
compound children retain resource effects, while their accepted bytes must
pass the typed decoders. No callback chooses attachment binding or a decoded
field. The grant names the actual nonempty signature or key allocation.

ComputedPayment derives the three resource traces from compact transfer
bytes. TODO: connect archive preparation, error paths and allocator actions
outside the synchronous return model to the running node. -/
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::impl<'a> norito::core::DecodeFromSlice<'a> for model::TransactionPayload {
-- Rust: crates/iroha_data_model/src/transaction/signed/ordered_intent.rs::pub fn validate_signed_attachments_v1(
namespace Fastpq.Security.PaymentChildren
open NoritoProof (Bytes)
open FieldDebit (Tls mark)
open TransactionFields
open ChargedPayment (Inputs services)
open PaymentScalars (depth)
set_option maxHeartbeats 1200000
set_option maxRecDepth 12288

inductive Compound where
  | instruction | fee | metadata

structure Budget where
  bases : PaymentScalars.Bases
  grant : Nat → Bool
  effects : Compound → Nat → Bytes → Tls → Bool × Runtime.Store

def consumeBody {α : Type} (x : Option α) (ptr : Nat) (bs : Bytes) (s : Tls) :
    Option Nat × Tls :=
  (x.map (fun _ => bs.length),
    if x.isSome then { s with payload := mark ptr bs.length s.payload } else s)

def compound (i : Budget) (k : Compound) (ptr : Nat) (bs : Bytes) (s : Tls) :=
  let out := i.effects k ptr bs s
  let valid := match k with
    | .instruction => (TransferWire.decode bs).isSome
    | .fee => (FeeWire.decode bs).isSome
    | .metadata => (ReplayFields.parse bs).isSome
  consumeBody (if out.1 && valid then some () else none) ptr bs
    { s with thread := { s.thread with store := out.2 } }

/-- Each successful child consumes exactly its own body. For a borrowed
account the independent count is checked for exact use by the parent.
The nested payload and signature have dedicated paths in TransactionFields
and ChargedPayment. -/
def child (i : Budget) (role : Role) (ptr : Nat) (bs : Bytes) (s : Tls) : Option Nat × Tls :=
  let limit := SignatureCharge.limit s
  let read := consumeBody (α := Unit)
  match role with
  | .domain =>
    consumeBody (PaymentScalars.network limit (depth i.bases 2 s) bs) ptr bs s
  | .authority =>
    let r := AccountSlice.readAt ptr s bs
    (r.1.map Prod.snd,r.2)
  | .created => (if 8 ≤ bs.length then some 8 else none,s)
  | .instructions => compound i .instruction ptr bs s
  | .ttl => consumeBody (PaymentScalars.optional limit (depth i.bases 1 s) 8 bs) ptr bs s
  | .nonce => consumeBody (PaymentScalars.optional limit (depth i.bases 1 s) 4 bs) ptr bs s
  | .fee => compound i .fee ptr bs s
  | .metadata => compound i .metadata ptr bs s
  | .attachments | .multisig => read (if bs = [0] then some () else none) ptr bs s
  | .witness =>
    let r := WitnessCharge.readAt ptr s i.grant (depth i.bases 1) bs
    (r.1.map (fun _ => bs.length),r.2)
  | .payload | .signature => (none,s)

/-- The typed branch consists of one ordinary transfer and no descriptor.
The two privacy request variants inspected by ordered_intent are disjoint
from a transfer, so the no-attachment return is reached. -/
def bind (bs : Bytes) (s : Tls) : Bool × Tls :=
  ((PayloadWire.decode bs).isSome,s)

def inputs (i : Budget) : Inputs :=
  ⟨i.grant,depth i.bases 2,child i,bind⟩

def decoder (i : Budget) (ptr : Nat) (s : Tls) : ChargedPayment.Decoder :=
  ⟨inputs i,ptr,s⟩

theorem authority {i ptr bs s out}
    (ok : child i .authority ptr bs s = (some bs.length,out)) :
    ∃ a, TransferWire.accountOK a ∧ bs = TransferWire.account a ∧
      Runtime.snapshot out.thread.store s.active.ids =
        (SignatureCharge.balances s).map (fun b => NoritoScope.remaining b (SignatureCharge.usage 50)) := by
  simp only [child,Prod.mk.injEq,Option.map_eq_some_iff] at ok
  obtain ⟨⟨⟨a,n⟩,read,eq⟩,rfl⟩ := ok
  change n = bs.length at eq
  subst n
  obtain ⟨good,wire,_⟩ := AccountSlice.exact.mp read
  exact ⟨a,good,wire,AccountSlice.paid read⟩

theorem witness {i ptr bs s out key}
    (ok : child i .witness ptr bs s = (some bs.length,out))
    (view : SignedFields.witness bs = some key) :
    (WitnessCharge.readAt ptr s i.grant (depth i.bases 1) bs).1 = some key ∧
      i.grant 32 = true ∧ Runtime.snapshot out.thread.store s.active.ids =
        (SignatureCharge.balances s).map (fun b => NoritoScope.remaining b ⟨32,0,32,64,0⟩) := by
  simp only [child,Prod.mk.injEq,Option.map_eq_some_iff] at ok
  obtain ⟨⟨k,read,_⟩,rfl⟩ := ok
  cases Option.some.inj ((WitnessCharge.acceptedAt read).symm.trans view)
  exact ⟨read,WitnessCharge.accepted_balances read⟩

theorem time_iff (i : Budget) (ptr : Nat) (bs : Bytes) (s : Tls) :
    (child i .created ptr bs s).1 = some bs.length ↔ ∃ n, CompactFields.fixed 8 bs = some n := by
  simp only [child,CompactFields.fixed]
  split <;> split <;> simp_all <;> omega

theorem option_tag (i : Budget) (ptr : Nat) (bs : Bytes) (s : Tls) :
    (child i .multisig ptr bs s).1 = some bs.length ↔ bs = [0] := by
  by_cases c : bs = [0] <;> simp [child,consumeBody,c]

theorem depth_one (bases : PaymentScalars.Bases) (s : Tls) :
    depth bases 1 s = WitnessCharge.depthOK bases s := by
  have visible (i : Runtime.Address) : i ∈ s.active.ids ↔ i ∈ s.active.chain.flatten := by
    rw [FieldDebit.Active.ids,Runtime.layers_exact,Runtime.ordered,List.mem_append,
      or_comm,← List.mem_append,List.take_append_drop,Runtime.visible_mem]
  apply Bool.eq_iff_iff.mpr
  simp only [PaymentScalars.depth_iff,WitnessCharge.depthOK,Bool.and_eq_true,
    decide_eq_true_eq,List.all_eq_true,visible]

end Fastpq.Security.PaymentChildren
