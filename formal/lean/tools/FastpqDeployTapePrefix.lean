import FastpqDeployTapeEncode

/-! Decode an owned operation without constraining its quantity headers
to the empty bytes of the earlier layout. The five quantity projections
start after the balance data. Retirement has no quantity reads. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionTransferV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionSupplyChangeV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub enum FastpqExecutionEffectKindV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::impl<'a> From<&'a FastpqExecutionEffectV1> for FastpqExecutionEffectRefV1<'a> {
namespace Fastpq.Security.DeployTapePrefix
open DeployResult (Image)
open DeployContext (read64 readWritten)
open DeployTapeStorage (same)
open DeployTapePayload (Storage source original ownedKey)
open DeployTapeEncode (bytes fromBytes quantity quantities balance supply readBalance readRetire)
open FundedTape (Quantity Values Op)
set_option maxHeartbeats 500000
set_option maxRecDepth 8192

def width : Op → Nat
  | .transfer .. => 240
  | .mint .. | .burn .. => 128
  | .retire .. => 440

def base (op : Op) := width op

theorem bounded {op : Op} {j : Nat} (slot : j < 5) (active : base op < 440) :
    width op ≤ base op + 40*j ∧ base op + 40*j + 40 ≤ 440 := by
  cases op <;> simp only [base,width] at * <;> omega

variable {x : Image} {q : Nat → Quantity} {a : Nat} {op : Op}

/-- The reader only observes the five object addresses. Bytes inside
each object may contain a length, pointer, sign or scale. -/
theorem five {s : Storage} {i : Nat} {v : Values}
    (qs : ∀ j : Nat, j < 5 → s.quantity (a+(i+40*j)) = quantities i v (i+40*j)) :
    DeployTapePayload.values s a i = v := by
  have t := qs 0 (by decide)
  have l := qs 1 (by decide)
  have l' := qs 2 (by decide)
  have r := qs 3 (by decide)
  have r' := qs 4 (by decide)
  simp [quantities] at t l l' r r'
  rw [DeployTapePayload.values,t,l,l',r,r']

theorem balanceAtEight {n : Nat} {h : SourceAdmission.Hash} {k : GrantLookup.Key}
    (hn : n ≤ 3) (b : same (source (fromBytes x q) a) (supply n h k) 128) :
    read64 (source (fromBytes x q) a) 0 = n ∧
    DeployTapeLoop.hash (source (fromBytes x q) a) 24 = h ∧
    ownedKey (fromBytes x q) a (source (fromBytes x q) a) 8 = k := by
  refine ⟨readWritten _ _ _ _ ?_ (by omega),?_⟩
  · intro j hj
    rw [Nat.zero_add,b _ (by omega)]
    simp only [supply,hj,↓reduceIte]
  · have span (j : Nat) (hj : j < 120) :
        source (fromBytes x q) a (8+j) = balance h k j := by
      rw [b _ (by omega)]
      simp only [supply,show ¬8+j < 8 by omega,↓reduceIte,Nat.add_sub_cancel_left]
    exact (readBalance span (Or.inr rfl)).2

theorem recover
    (b : same (source (fromBytes x q) a) (bytes op) (width op))
    (qs : ∀ j : Nat, j < 5 → base op < 440 →
      q (a+(base op+40*j)) = quantity op (base op+40*j)) :
    read64 (source (fromBytes x q) a) 0 ≤ 4 ∧ original (fromBytes x q) a = op := by
  cases op with
  | transfer i l j r v =>
    simp only [width] at b
    have left (d : Nat) (hd : d < 120) :
        source (fromBytes x q) a (0+d) = balance i l d := by
      rw [Nat.zero_add,b _ (by omega)]
      simp only [bytes,hd,↓reduceIte]
    have right (d : Nat) (hd : d < 120) :
        source (fromBytes x q) a (120+d) = balance j r d := by
      rw [b _ (by omega)]
      simp only [bytes,show ¬120+d < 120 by omega,↓reduceIte,Nat.add_sub_cancel_left]
    obtain ⟨small,lh,lk⟩ := readBalance left (Or.inr rfl)
    obtain ⟨_,rh,rk⟩ := readBalance right (Or.inr rfl)
    have vs := five (s:=fromBytes x q) (a:=a) (i:=240) (v:=v)
      (fun d hd => qs d hd (by simp [base,width]))
    refine ⟨by omega,?_⟩
    simp only [original,small,↓reduceIte]
    rw [lh,lk,rh,rk,vs]
  | mint h k v =>
    obtain ⟨arm,token,key⟩ := balanceAtEight (n:=2) (h:=h) (k:=k) (by decide) b
    have vs := five (s:=fromBytes x q) (a:=a) (i:=128) (v:=v)
      (fun d hd => qs d hd (by simp [base,width]))
    simp [original,arm,token,key,vs]
  | burn h k v =>
    obtain ⟨arm,token,key⟩ := balanceAtEight (n:=3) (h:=h) (k:=k) (by decide) b
    have vs := five (s:=fromBytes x q) (a:=a) (i:=128) (v:=v)
      (fun d hd => qs d hd (by simp [base,width]))
    simp [original,arm,token,key,vs]
  | retire asset =>
    obtain ⟨arm,token,key⟩ := readRetire (asset:=asset) b
    simp [original,arm,token,key]

#print axioms bounded
#print axioms five
#print axioms balanceAtEight
#print axioms recover
end Fastpq.Security.DeployTapePrefix
