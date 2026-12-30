import FastpqDeployTapeMagnitude
import FastpqDeployTapeBacking

/-! ChargedBuffer<u64> on the first binary mantissa visit. Before scale
and width validation, the BigInt parser can admit 64 digits. A successful
Quantity uses at most eight. Empty vectors reserve and split zero bytes
without calling the global allocator. Nonempty null returns refund the
original charge. The caller supplies observations of the pool and alloc.

TODO: extract the observed allocator and pool transitions from the daemon.
The grant model starts after the codec accepts the mantissa's work cost. -/

-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn decode_payload_retained(
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn bind_complete(digits: ChargedBuffer<NativeBigDigit>, scale: u32) -> ChargedQuantity {
-- Rust: crates/iroha_primitives/src/bigint.rs::pub(crate) struct CanonicalNativeDigits {
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn new(capacity: usize, budget: &AllocationBudget)
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::fn allocate(
namespace Fastpq.Security.DeployTapeDigitGrant
open DeployTapeBacking (Input Failure base issue failed refund reserve)
open DeployTapeStorage (Region valid apart)
open DeployTapeDigits (pack)
open DeployTapeMagnitude (limbs)
open FundedTape (Quantity)
set_option maxRecDepth 8192
set_option maxHeartbeats 550000

structure Lease where
  ptr : Nat
  owner : Nat
  bytes : Nat
  deriving DecidableEq

def acquire (x : Input) (count : Nat) : Except Failure Lease :=
  if 2^63 ≤ 8*count then .error .demandOverflow
  else
    match issue x (8*count) with
    | .error why => .error why
    | .ok paid =>
      let p := base x count
      if p = 0 then .error (failed x paid)
      else if p % 8 = 0 ∧ p + 8*count ≤ 2^64 then .ok ⟨p,paid.owner,paid.remaining⟩
      else .error .invalidPointer

variable {x : Input} {n : Nat} {w : Lease}

theorem grant (h : acquire x n = .ok w) :
    8*n < 2^63 ∧ (reserve x (8*n)).exit = .returned .grant ∧
    x.splitStrong.toNat < 9223372036854775807 ∧
    w = ⟨base x n,DeployReserve.route x.reserve,8*n⟩ ∧
    0 < w.ptr ∧ w.ptr%8 = 0 ∧ w.ptr < 2^64 ∧ w.ptr+8*n ≤ 2^64 := by
  unfold acquire at h
  split at h
  · contradiction
  rename_i bound
  split at h
  · contradiction
  rename_i payment charged
  obtain ⟨grant,low,rfl⟩ := (DeployTapeBacking.issue_iff (by omega)).mp charged
  dsimp only at h
  split at h
  · contradiction
  rename_i live
  split at h
  · rename_i good
    cases h
    exact ⟨by omega,grant,low,rfl,Nat.pos_of_ne_zero live,good.1,
      DeployTapeBacking.baseFits x n,good.2⟩
  · contradiction

theorem empty (paid : (reserve x 0).exit = .returned .grant)
    (low : x.splitStrong.toNat < 9223372036854775807) :
    acquire x 0 = .ok ⟨8,DeployReserve.route x.reserve,0⟩ := by
  have z := (DeployTapeBacking.issue_iff (x := x) (bytes := 0) (by decide)).mpr ⟨paid,low,rfl⟩
  simp [acquire,base,z]

theorem null (bound : n ≤ 64) (pos : 0 < n)
    (paid : (reserve x (8*n)).exit = .returned .grant)
    (low : x.splitStrong.toNat < 9223372036854775807) (zero : x.pointer = 0)
    {c : DeployRefund.Credit}
    (done : (refund x (DeployReserve.route x.reserve) (8*n)).outcome = some c) :
    let owner := DeployReserve.route x.reserve
    acquire x n = .error (.allocator (8*n) c) ∧
    DeployRefund.updates (refund x owner (8*n)) = DeployRefund.expected (some c) ∧
    DeployRefund.targets (owner+16) (x.reserve.m (owner+8)) (8*n) c := by
  have z := (DeployTapeBacking.issue_iff (x := x) (bytes := 8*n) (by omega)).mpr
    ⟨paid,low,rfl⟩
  have no : base x n = 0 := by simp [base,Nat.ne_of_gt pos,zero]
  have law := DeployTapeBacking.refundLaw x (DeployReserve.route x.reserve) (8*n)
  refine ⟨?_,law.1.trans (by rw [done]),?_⟩
  · simp only [acquire,show ¬ 2^63 ≤ 8*n by omega,z,no,↓reduceIte,failed,done]
  · rcases law.2 c done with bad | valid
    · have := bad.1
      omega
    · exact valid.2

theorem denied (bound : n ≤ 64) {why : Failure} (refusal : issue x (8*n) = .error why) :
    acquire x n = .error why := by
  simp only [acquire,show ¬ 2^63 ≤ 8*n by omega,↓reduceIte,refusal]

theorem extent {q : Quantity} (success : acquire x (pack q).length = .ok w) :
    valid (limbs (base x (pack q).length) q) ∧
    w.bytes = 8*(pack q).length ∧ w.ptr = base x (pack q).length ∧
    w.owner = DeployReserve.route x.reserve := by
  obtain ⟨fit,_,_,rfl,pos,al,_,hi⟩ := grant success
  exact ⟨⟨pos,al,hi,fit⟩,rfl,rfl,rfl⟩

theorem finalSize {q : Quantity} (good : EffectQuantity.Valid q)
    (success : acquire x (pack q).length = .ok w) :
    w.bytes ≤ 64 ∧ w.bytes = 8*((DeployTapeDigits.used (DeployTapeDigits.scratch q)+7)/8) ∧
      (w.bytes = 0 → w.ptr = 8) := by
  obtain ⟨len,small,_⟩ := DeployTapeDigits.packed good
  obtain ⟨_,bytes,ptr,_⟩ := extent success
  exact ⟨by omega,by rw [bytes,len],fun z => by rw [ptr,show (pack q).length = 0 by omega];rfl⟩

theorem vacant (r : Region) (ok : valid r) (q : Quantity) (z : (pack q).length = 0) :
    apart (limbs 8 q) r := by
  obtain ⟨pos,aligned,_⟩ := ok
  left
  change 8+8*(pack q).length ≤ r.base
  omega

#print axioms grant
#print axioms empty
#print axioms null
#print axioms denied
#print axioms extent
#print axioms finalSize
#print axioms vacant
end Fastpq.Security.DeployTapeDigitGrant
