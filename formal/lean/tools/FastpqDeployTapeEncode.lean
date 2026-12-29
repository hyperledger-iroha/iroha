import FastpqDeployTapePayload

/-! Write the active owned fields of a FastpqExecutionEffectKindV1.
The first scope discriminant selects transfers. The second scope word
has no meaning for None. Padding and inactive fields remain absent.
The 50 bytes of an AccountId can be read from the same image as the
scope, incarnation and definition. Each 40-byte quantity remains a
typed observation at its own address.
TODO: derive these layouts and the arbitrary-precision quantity reader
from the compiler and the backing of Numeric. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub enum FastpqExecutionEffectKindV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::impl<'a> From<&'a FastpqExecutionEffectV1> for FastpqExecutionEffectRefV1<'a> {
-- Rust: crates/iroha_data_model/src/account.rs::pub struct AccountId {
-- Rust: crates/iroha_data_model/src/account/commitment.rs::pub const ACCOUNT_ID_LEN: usize = 50;
-- Rust: crates/iroha_data_model/src/account/commitment.rs::pub struct AccountIdBytes([u8; ACCOUNT_ID_LEN]);
namespace Fastpq.Security.DeployTapeEncode
open DeployResult (Image)
open DeployContext (read64 encode readWritten)
open DeployTapePayload (Storage source original definition ownedKey scope)
open DeployTapeStorage (same)
open SourceAdmission (Hash)
open FundedTape (Quantity Values Op)
open GrantLookup (Key)
open TransactionAuth (Account)
open TransferWire (Definition)
set_option maxHeartbeats 650000
set_option maxRecDepth 8192

def tag (opt : Option UInt64) : Nat := if opt.isSome then 1 else 0

def balance (h : Hash) (k : Key) : Image := fun i =>
  if i < 8 then encode (tag k.scope) i
  else if i < 16 then k.scope.bind fun v => encode v.toNat (i-8)
  else if i < 48 then h.toList[i-16]?
  else if i < 64 then k.definition.toList[i-48]?
  else k.account.toList[i-64]?

def supply (arm : Nat) (h : Hash) (k : Key) : Image := fun i =>
  if i < 8 then encode arm i else balance h k (i-8)

def bytes : Op → Image
  | .transfer i l j r _ => fun d =>
      if d < 120 then balance i l d else balance j r (d-120)
  | .mint h k _ => supply 2 h k
  | .burn h k _ => supply 3 h k
  | .retire asset => fun d =>
      if d < 8 then encode 4 d
      else if d < 40 then asset.token.toList[d-8]?
      else asset.definition.toList[d-40]?

def account : Op → Nat → Account
  | .transfer _ l _ r _, i =>
      if i = 64 then l.account else if i = 184 then r.account else Vector.replicate 50 0
  | .mint _ k _, i | .burn _ k _, i =>
      if i = 72 then k.account else Vector.replicate 50 0
  | .retire _, _ => Vector.replicate 50 0

def quantities (start : Nat) (v : Values) (i : Nat) : Quantity :=
  if i = start then v.amount
  else if i = start + 40 then v.before₀
  else if i = start + 80 then v.after₀
  else if i = start + 120 then v.before₁
  else if i = start + 160 then v.after₁
  else ⟨0,0⟩

def quantity : Op → Nat → Quantity
  | .transfer _ _ _ _ v => quantities 240 v
  | .mint _ _ v | .burn _ _ v => quantities 128 v
  | .retire _ => fun _ => ⟨0,0⟩

def readAccount (x : Image) (ptr : Nat) : Account :=
  Vector.ofFn fun i => (x (ptr+i.val)).getD 0

def fromBytes (x : Image) (q : Nat → Quantity) : Storage := ⟨x,readAccount x,q⟩

theorem vector {n : Nat} {x : Image} {ptr : Nat} {v : Vector UInt8 n}
    (written : ∀ i, i < n → x (ptr+i) = v.toList[i]?) :
    (Vector.ofFn fun i : Fin n => (x (ptr+i.val)).getD 0) = v := by
  apply Vector.ext
  intro i hi
  simp [written i hi,hi]

variable {s : Storage} {a off : Nat} {op : Op}

theorem readValues {v : Values} (fit : off + 160 < 440)
    (q : ∀ i, i < 440 → s.quantity (a+i) = quantities off v i) :
    DeployTapePayload.values s a off = v := by
  rw [DeployTapePayload.values,q off (by omega),q _ (by omega),q _ (by omega),q _ (by omega),q _ (by omega)]
  simp [quantities]

theorem readDefinition {d : Definition}
    (b : ∀ j, j < 16 → source s a (off+j) = d.toList[j]?) :
    definition s (a+off) = d := by
  apply vector
  intro j hj
  rw [Nat.add_assoc]
  exact b j hj

/-- Only the selected account is consulted. Either a typed reader or
a direct read of its 50 initialized bytes gives that account. -/
theorem readBalance {h : Hash} {k : Key}
    (b : ∀ j, j < 120 → source s a (off+j) = balance h k j)
    (ac : s.account (a+(off+64)) = k.account ∨
      s.account (a+(off+64)) = readAccount s.bytes (a+(off+64))) :
    read64 (source s a) off < 2 ∧
    DeployTapeLoop.hash (source s a) (off+16) = h ∧
    ownedKey s a (source s a) off = k := by
  have small : tag k.scope < 2 := by unfold tag; split <;> decide
  have first : read64 (source s a) off = tag k.scope := by
    apply readWritten _ _ _ _ _ (by omega)
    intro j hj
    rw [b _ (by omega)]
    simp only [balance,hj,↓reduceIte]
  refine ⟨first ▸ small,?_,?_⟩
  · apply DeployTapeLoop.loaded
    intro j hj
    rw [Nat.add_assoc,b _ (by omega)]
    simp only [balance,show ¬16+j < 8 by omega,show ¬16+j < 16 by omega,
      show 16+j < 48 by omega,↓reduceIte,Nat.add_sub_cancel_left]
  · have id : s.account (a+(off+64)) = k.account := by
      rcases ac with ok|ok
      · exact ok
      rw [ok]
      apply vector
      intro j hj
      rw [Nat.add_assoc,Nat.add_assoc]
      change source s a (off+(64+j)) = _
      rw [b _ (by omega)]
      simp only [balance,show ¬64+j < 8 by omega,show ¬64+j < 16 by omega,
        show ¬64+j < 48 by omega,show ¬64+j < 64 by omega,↓reduceIte,
        Nat.add_sub_cancel_left]
    have d : definition s (a+(off+48)) = k.definition := by
      apply readDefinition
      intro j hj
      rw [Nat.add_assoc,b _ (by omega)]
      simp only [balance,show ¬48+j < 8 by omega,show ¬48+j < 16 by omega,
        show ¬48+j < 48 by omega,show 48+j < 64 by omega,↓reduceIte,
        Nat.add_sub_cancel_left]
    have sc : scope (read64 (source s a) off) (read64 (source s a) (off+8)) = k.scope := by
      rw [first]
      cases sel : k.scope with
      | none => rfl
      | some value =>
        have second : read64 (source s a) (off+8) = value.toNat := by
          apply readWritten _ _ _ _ _ value.toNat_lt
          intro j hj
          rw [Nat.add_assoc,b _ (by omega)]
          simp only [balance,show ¬8+j < 8 by omega,show 8+j < 16 by omega,
            ↓reduceIte,Nat.add_sub_cancel_left,sel,Option.bind_some]
        rw [second]
        simp [scope,tag]
    rw [ownedKey,id,d,sc]

theorem readSupply {n : Nat} {h : Hash} {k : Key} (hn : n ≤ 3)
    (b : same (source s a) (supply n h k) 440)
    (ac : s.account (a+72) = k.account ∨ s.account (a+72) = readAccount s.bytes (a+72)) :
    read64 (source s a) 0 = n ∧ DeployTapeLoop.hash (source s a) 24 = h ∧
    ownedKey s a (source s a) 8 = k := by
  refine ⟨readWritten _ _ _ _ ?_ (by omega),?_⟩
  · intro j hj
    rw [Nat.zero_add,b _ (by omega)]
    simp only [supply,hj,↓reduceIte]
  · apply (readBalance (h:=h) (off:=8) _ ac).2
    intro j hj
    rw [b _ (by omega)]
    simp only [supply,show ¬8+j < 8 by omega,↓reduceIte,Nat.add_sub_cancel_left]

theorem readRetire {asset : FundedKey.Asset}
    (b : same (source s a) (bytes (.retire asset)) 440) :
    read64 (source s a) 0 = 4 ∧ DeployTapeLoop.hash (source s a) 8 = asset.token ∧
    definition s (a+40) = asset.definition := by
  refine ⟨readWritten _ _ _ _ ?_ (by decide),DeployTapeLoop.loaded ?_,readDefinition ?_⟩
  · intro j hj
    rw [Nat.zero_add,b _ (by omega)]
    simp only [bytes,hj,↓reduceIte]
  · intro j hj
    rw [b _ (by omega)]
    simp only [bytes,show ¬8+j < 8 by omega,show 8+j < 40 by omega,
      ↓reduceIte,Nat.add_sub_cancel_left]
  · intro j hj
    rw [b _ (by omega)]
    simp only [bytes,show ¬40+j < 8 by omega,show ¬40+j < 40 by omega,
      ↓reduceIte,Nat.add_sub_cancel_left]

/-- A reader may use typed access or a projection of the same bytes
at each account. The proof only invokes it at active addresses. -/
theorem recoverWith
    (b : same (source s a) (bytes op) 440)
    (ac : ∀ i, i < 440 → s.account (a+i) = account op i ∨
      s.account (a+i) = readAccount s.bytes (a+i))
    (q : ∀ i, i < 440 → s.quantity (a+i) = quantity op i) :
    read64 (source s a) 0 ≤ 4 ∧ original s a = op := by
  cases op with
  | transfer i l j r v =>
    have left (d : Nat) (hd : d < 120) : source s a (0+d) = balance i l d := by
      rw [Nat.zero_add,b _ (by omega)]
      simp only [bytes,hd,↓reduceIte]
    have right (d : Nat) (hd : d < 120) : source s a (120+d) = balance j r d := by
      rw [b _ (by omega)]
      simp only [bytes,show ¬120+d < 120 by omega,↓reduceIte,Nat.add_sub_cancel_left]
    obtain ⟨small,lh,lk⟩ := readBalance left (ac 64 (by decide))
    obtain ⟨_,rh,rk⟩ := readBalance right (ac 184 (by decide))
    have vals := readValues (v:=v) (off:=240) (by decide) q
    refine ⟨by omega,?_⟩
    simp only [original,small,↓reduceIte]
    rw [lh,lk,rh,rk,vals]
  | mint h k v =>
    obtain ⟨arm,token,key⟩ := readSupply (n:=2) (h:=h) (k:=k)
      (by decide) b (ac 72 (by decide))
    have vals := readValues (v:=v) (off:=128) (by decide) q
    simp [original,arm,token,key,vals]
  | burn h k v =>
    obtain ⟨arm,token,key⟩ := readSupply (n:=3) (h:=h) (k:=k)
      (by decide) b (ac 72 (by decide))
    have vals := readValues (v:=v) (off:=128) (by decide) q
    simp [original,arm,token,key,vals]
  | retire asset =>
    obtain ⟨arm,token,key⟩ := readRetire b
    simp [original,arm,token,key]

theorem recover (b : same (source s a) (bytes op) 440)
    (ac : ∀ i, i < 440 → s.account (a+i) = account op i)
    (q : ∀ i, i < 440 → s.quantity (a+i) = quantity op i) :
    read64 (source s a) 0 ≤ 4 ∧ original s a = op :=
  recoverWith b (fun i hi => Or.inl (ac i hi)) q

theorem recoverBytes {x : Image} {q : Nat → Quantity}
    (b : same (source (fromBytes x q) a) (bytes op) 440)
    (qs : ∀ i, i < 440 → q (a+i) = quantity op i) :
    read64 (source (fromBytes x q) a) 0 ≤ 4 ∧ original (fromBytes x q) a = op :=
  recoverWith b (fun _ _ => Or.inr rfl) qs

#print axioms vector
#print axioms readValues
#print axioms readDefinition
#print axioms readBalance
#print axioms readSupply
#print axioms readRetire
#print axioms recoverWith
#print axioms recover
#print axioms recoverBytes
end Fastpq.Security.DeployTapeEncode
