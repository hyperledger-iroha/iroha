import FastpqDispatchCompare
import FastpqDispatchIdentity
import FastpqDispatchGuardFrame

/-! The three digest tests in direct_trigger_lifecycle_origin. A successful
memo reply supplies the 32 bytes written through X8. The selector constructs
a fresh Some for each comparison, including the retagging through Hash::from.
The stack model retains the bytes of the last step across returning calls.

TODO: derive the layouts, live borrows, hash result stores and the frame
and memcmp contracts from a linked node execution. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn hash_as_entrypoint(
-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> From<HashOf<T>> for Hash
namespace Fastpq.Security.DispatchDigest
open SourceAdmission (Hash)
open DispatchCopy (Bytes copy byte_copy byte_copy_other)
open DispatchCompare (read Rep neWith Contract Memcmp ne_contract)
open DispatchIdentity (Replies)
open DispatchDecision (Saved slotPC)
open DispatchNative (Data)
open DispatchDigestWords
open DispatchCapture (target)
open DispatchOriginWords (originEntryHashPC originCallHashPC originTxHashPC)
open DispatchOrigin (Context)
open DispatchFootprint (Outside preserved)
open DispatchConstructor (Cpu returned)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

/-- Use the same test placements for the two data-model members as
DispatchCompare. The five sites keep their origin-relative offsets. -/
def Edges : Prop :=
  entryPrepPC = slotPC 100 ∧ entryPrepPC+44 = originEntryHashPC ∧
  callPrepPC = slotPC 113 ∧ callPrepPC+88 = originCallHashPC ∧
  txPrepPC = slotPC 137 ∧ txPrepPC+68 = originTxHashPC ∧
  target entryPrepPC entryPrep 10 entryNePC = some entryNePC ∧
  target callPrepPC callPrep 11 (0xc000000+fromEntryPC) = some (0xc000000+fromEntryPC) ∧
  target callPrepPC callPrep 21 (0xb000000+callNePC) = some (0xb000000+callNePC) ∧
  target txPrepPC txPrep 6 txHashPC = some txHashPC ∧
  target txPrepPC txPrep 16 txNePC = some txNePC

theorem edges : Edges := by unfold Edges; decide +kernel

structure Fields (m : Bytes) (state : Nat) (c : Context) : Prop where
  room : state+9975 ≤ 2^64
  network : Rep m (state+9909) c.network
  call : Rep m (state+9876) c.call
  tx : Rep m (state+9942) c.transaction

def Protected (ctor : Cpu) (state : Nat) : Prop :=
  ∀ p, state+9876 ≤ p → p < state+9975 → Outside ctor p

theorem fields {ctor : Cpu} {state c} (init : Nat → DispatchHandoff.Words)
    (ok : DispatchConstructor.Layout ctor) (safe : Protected ctor state)
    (atEntry : Fields ctor.mem state c) : Fields (returned init ctor).mem state c := by
  have keep (p : Nat) (lo : state+9876 ≤ p) (hi : p+33 ≤ state+9975) (v : Option Hash)
      (h : Rep ctor.mem p v) : Rep (returned init ctor).mem p v := by
    have tag := preserved init ctor ok p (safe p lo (by omega))
    cases v with
    | none => exact tag.trans h
    | some a =>
      refine ⟨tag.trans h.1,Eq.trans ?_ h.2⟩
      apply Vector.ext
      intro i bound
      simp only [DispatchCompare.read,Vector.getElem_ofFn]
      exact preserved init ctor ok _ (safe _ (by omega) (by omega))
  exact ⟨atEntry.room,keep _ (by omega) (by omega) _ atEntry.network,
    keep _ (by omega) (by omega) _ atEntry.call,keep _ (by omega) (by omega) _ atEntry.tx⟩

/-- The external hash return writes exactly one digest into the frame. -/
def result (s : Bytes) (p : Nat) (h : Hash) : Bytes :=
  fun a => if bound : p ≤ a ∧ a < p+32 then h[a-p]'(by omega) else s a

theorem written (s : Bytes) (p : Nat) (h : Hash) : read (result s p h) p = h := by
  apply Vector.ext
  intro i hi
  simp [DispatchCompare.read,result]

/-- Two disjoint Q transfers in increasing address order. -/
def pair (s : Bytes) (dst src : Nat) :=
  copy (copy s dst src 16) (dst+16) (src+16) 16

theorem copied (s : Bytes) (dst src : Nat) (apart : dst+32 ≤ src ∨ src+32 ≤ dst) :
    read (pair s dst src) dst = read s src := by
  apply Vector.ext
  intro i bound
  simp only [DispatchCompare.read,Vector.getElem_ofFn,pair]
  by_cases small : i < 16
  · rw [byte_copy_other _ _ _ _ _ (by omega)]
    exact byte_copy _ _ _ _ _ (by omega) small
  · rw [show dst+i = dst+16+(i-16) by omega,
        byte_copy _ _ _ _ _ (by omega) (by omega),byte_copy_other _ _ _ _ _ (by omega)]
    rw [show src+16+(i-16) = src+i by omega]

/-- Store the tag last, leaving all 32 payload bytes intact. -/
def pack (s : Bytes) (dst src : Nat) : Bytes :=
  let m := pair s (dst+1) src
  fun p => if p = dst then 1 else m p

theorem packed (s : Bytes) (dst src : Nat) (apart : dst+33 ≤ src ∨ src+32 ≤ dst) :
    Rep (pack s dst src) dst (some (read s src)) := by
  refine ⟨by simp [pack],Eq.trans ?_ (copied s (dst+1) src (by omega))⟩
  apply Vector.ext
  intro i bound
  simp only [DispatchCompare.read,Vector.getElem_ofFn,pack,(show dst+1+i ≠ dst by omega),↓reduceIte]

theorem retained (s : Bytes) (dst src : Nat) (prior : src+32 ≤ dst) :
    read (pack s dst src) src = read s src := by
  apply Vector.ext
  intro i bound
  simp only [DispatchCompare.read,Vector.getElem_ofFn,pack,pair,(show src+i ≠ dst by omega),↓reduceIte]
  rw [byte_copy_other _ _ _ _ _ (by omega),byte_copy_other _ _ _ _ _ (by omega)]

/-- The Q copies begin at SP+133, where DispatchSlot.request leaves X8.
These operations use the same saved X0 and the same transaction slot as
the pointer comparison. -/
def networkArg (sp : Nat) (y : Data) (s : Bytes) (r : Replies) :=
  pack (result s (sp+133) (r.entry (y.slot 56))) (sp+165) (sp+133)

def callArg (sp : Nat) (y : Data) (s : Bytes) :=
  let given := pair s (y.slot 40+105) (sp+133)
  let converted := pair given (y.reg 29-185) (y.reg 29-80)
  pack converted (sp+198) (y.slot 40)

def txArg (y : Data) (s : Bytes) (r : Replies) :=
  let out := result s (y.reg 29-120) (r.tx (y.slot 56))
  pack out (y.reg 29-153) (y.slot 40+65)

def network (cmp : Memcmp) (sp : Nat) (m : Bytes) (y : Data) (s : Bytes) : Option Bool := do
  guard (entryPrep == [0xf9402fe8,0x5284d6a9,0x8b090100,0x910297e1,0x3cc853e0,0x3c801020,
    0x3cc953e0,0x3c811020,0x52800028,0x390297e8,0x94000000])
  neWith cmp .network m (y.slot 88 + entryPrep[1]! / 32 % 65536) s (sp+165)

def call (cmp : Memcmp) (sp : Nat) (m : Bytes) (y : Data) (s : Bytes) : Option Bool := do
  guard (callPrep == [0xf94017e8,0xf9402fe9,0x5284d28a,0x8b0a0129,0xf9000be9,0x3cc853e0,
    0xd10143a0,0x3c869100,0x3cc953e0,0x3c879100,0xd102e7a8,0x94000000,
    0xf94017e8,0xf9400be0,0x91031be1,0x3cd473a0,0x3c801020,0x3dc00500,
    0x3c811020,0x52800028,0x39031be8,0x94000000])
  guard (fromEntry == [0x3dc00000,0x3d800100,0x3dc00400,0x3d800500,0xd65f03c0])
  neWith cmp .call m (y.slot 88 + callPrep[2]! / 32 % 65536) s (sp+198)

def tx (cmp : Memcmp) (m : Bytes) (y : Data) (s : Bytes) : Option Bool := do
  guard (txPrep == [0xf9401fe0,0xf9402fe8,0x5284dac9,0x8b090108,0xf90007e8,0xd101e3a8,
    0x94000000,0xf94017e8,0xf94007e0,0xd10267a1,0x3cc41100,0x3c801020,
    0x3cc51100,0x3c811020,0x52800028,0x381673a8,0x94000000])
  neWith cmp .tx m (y.slot 88 + txPrep[2]! / 32 % 65536) s (y.reg 29-153)

theorem tests {sp : Nat} {a y : Data} {m : Bytes} {c : Context} {cmp : Memcmp}
    (keep : Saved sp a y) (layout : Fields m (a.reg 0) c)
    (s : Bytes) (r : Replies) (h : Hash) (entry : r.entry (a.reg 1) = h)
    (second : r.tx (a.reg 1) = h) (contract : Contract cmp) :
    let e := networkArg sp y s r
    let b := callArg sp y e
    let t := txArg y b r
    network cmp sp m y e = some (decide (c.network ≠ some h)) ∧
    call cmp sp m y b = some (decide (c.call ≠ some h)) ∧
    tx cmp m y t = some (decide (c.transaction ≠ some h)) := by
  let e := networkArg sp y s r
  let b := callArg sp y e
  let t := txArg y b r
  have first : read e (sp+133) = h := by
    unfold e networkArg
    rw [retained _ _ _ (by omega),written,keep.tx,entry]
  have n : Rep e (sp+165) (some h) := by
    have ok := packed (result s (sp+133) (r.entry (y.slot 56))) (sp+165) (sp+133) (by omega)
    rw [written,keep.tx,entry] at ok
    simpa only [e,networkArg,keep.tx,entry] using ok
  have ca : Rep b (sp+198) (some h) := by
    unfold b callArg
    rw [keep.base,keep.fp,show sp+416-185 = sp+231 by omega,
      show sp+416-80 = sp+336 by omega,show sp+231+105 = sp+336 by omega]
    have ok := packed (pair (pair e (sp+336) (sp+133)) (sp+231) (sp+336))
      (sp+198) (sp+231) (by omega)
    rw [copied _ _ _ (by omega),copied _ _ _ (by omega),first] at ok
    exact ok
  have tr : Rep t (y.reg 29-153) (some h) := by
    unfold t txArg
    rw [keep.base,keep.fp,keep.tx,second,show sp+416-153 = sp+263 by omega,
      show sp+416-120 = sp+296 by omega,show sp+231+65 = sp+296 by omega]
    have ok := packed (result b (sp+296) h) (sp+263) (sp+296) (by omega)
    rw [written] at ok
    exact ok
  have left := layout.network
  have middle := layout.call
  have last := layout.tx
  rw [← keep.savedState] at left middle last
  exact ⟨ne_contract contract .network left n,ne_contract contract .call middle ca,
    ne_contract contract .tx last tr⟩

#print axioms edges
#print axioms fields
#print axioms written
#print axioms copied
#print axioms packed
#print axioms retained
#print axioms tests
end Fastpq.Security.DispatchDigest
