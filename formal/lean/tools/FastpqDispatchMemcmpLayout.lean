import FastpqDispatchMemcmpBranches
import FastpqDispatchMemcmp

/-! Relate the linked Core test to the object windows used in the
selector proof. The three Option fields move together. The comparison
below makes no assertion about any other part of State. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
namespace Fastpq.Security.DispatchMemcmpLayout
open DispatchMemcmpCore
open DispatchMemcmpBranches (Route routes)
open DispatchCopy (Bytes)
open DispatchCompare (Kind Rep neWith ne_contract)
open DispatchOrigin (Context)
open DispatchMemcmp (contract)
open DispatchDigest (networkArg callArg txArg)
open DispatchNative (Data)
open DispatchIdentity (Replies)
open SourceAdmission (Hash)
set_option maxHeartbeats 750000
set_option maxRecDepth 16384

def prep : Kind → List Nat
  | .network => entryPrep | .call => callPrep | .tx => txPrep

def idx : Kind → Nat
  | .network => 1 | .call => 2 | .tx => 2

def offset (k : Kind) := (prep k)[idx k]! / 32 % 65536

def field (c : Context) : Kind → Option Hash
  | .network => c.network | .call => c.call | .tx => c.transaction

def slot : Kind → Nat
  | .network => 165 | .call => 198 | .tx => 263

def tagPC : Kind → Nat
  | .network => entryNePC | .call => callNePC | .tx => txNePC

def equalityPC : Kind → Nat
  | .network => entryEqPC | .call => callEqPC | .tx => txEqPC

def hashPC : Kind → Nat
  | .network => entryBytesPC | .call => callBytesPC | .tx => txBytesPC

def tagCode : Kind → List Nat
  | .network => entryNe | .call => callNe | .tx => txNe

def equalityCode : Kind → List Nat
  | .network => entryEq | .call => callEq | .tx => txEq

def hashCode : Kind → List Nat
  | .network => entryBytes | .call => callBytes | .tx => txBytes

def normalize (ws : List Nat) :=
  ws.map fun w => if w / 2^26 = 37 then 0x94000000 else w

def adjusted (k : Kind) :=
  (normalize (prep k)).set (idx k) ((prep k)[idx k]! - 8*32)

theorem windows :
    adjusted .network = DispatchDigestWords.entryPrep ∧
    adjusted .call = DispatchDigestWords.callPrep ∧
    adjusted .tx = DispatchDigestWords.txPrep ∧
    fromEntry = DispatchDigestWords.fromEntry ∧
    originEntryHash = DispatchOriginWords.originEntryHash ∧
    originCallHash = DispatchOriginWords.originCallHash ∧
    originTxHash = DispatchOriginWords.originTxHash ∧
    entryPrepPC = originPC+400 ∧ callPrepPC = originPC+452 ∧ txPrepPC = originPC+548 ∧
    entryPrepPC+44 = originEntryHashPC ∧ callPrepPC+88 = originCallHashPC ∧
    txPrepPC+68 = originTxHashPC ∧
    offset .network = 9917 ∧ offset .call = 9884 ∧ offset .tx = 9950 := by decide +kernel

theorem codes (k : Kind) :
    normalize (tagCode k) = k.neCode ∧ normalize (equalityCode k) = k.eqCode ∧
    normalize (hashCode k) = k.hashCode ∧ (hashCode k)[2]! / 32 % 65536 = 32 ∧
    (⟨(hashPC k,hashCode k),4,[],stubPC⟩ : Route) ∈ routes ∧
    (tagPC k,tagCode k) ∈ DispatchMemcmpBranches.callers ∧
    (equalityPC k,equalityCode k) ∈ DispatchMemcmpBranches.callers := by
  cases k <;> decide +kernel

structure View (m : Bytes) (state : Nat) (c : Context) : Prop where
  room : state+9983 ≤ 2^64
  rep : ∀ k, Rep m (state+offset k) (field c k)

/-- The change of base applies only to the digest projection. -/
theorem fields {m state c} : View m state c ↔ DispatchDigest.Fields m (state+8) c := by
  constructor
  · intro h
    exact ⟨h.room,h.rep .network,h.rep .call,h.rep .tx⟩
  · intro h
    refine ⟨h.room,?_⟩
    intro k
    cases k
    · exact h.network
    · exact h.call
    · exact h.tx

def argument (sp : Nat) (y : Data) (s : Bytes) (r : Replies) (k : Kind) : Bytes :=
  let e := networkArg sp y s r
  let b := callArg sp y e
  match k with
  | .network => e
  | .call => b
  | .tx => txArg y b r

open DispatchDigest (packed pair copied written result)
open DispatchCompare (read)

theorem arguments {sp : Nat} {a y : Data} (keep : DispatchDecision.Saved sp a y)
    (s : Bytes) (r : Replies) (h : Hash) (entry : r.entry (a.reg 1) = h)
    (second : r.tx (a.reg 1) = h) (k : Kind) :
    Rep (argument sp y s r k) (sp+slot k) (some h) := by
  let e := networkArg sp y s r
  let b := callArg sp y e
  let t := txArg y b r
  have first : read e (sp+133) = h := by
    unfold e networkArg
    rw [DispatchDigest.retained _ _ _ (by omega),written,keep.tx,entry]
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
  cases k
  · exact n
  · exact ca
  · rw [keep.fp,show sp+416-153 = sp+263 by omega] at tr
    exact tr

/-- These are the three operations used by DispatchGuards.select.
The machine calls can short circuit. They need not all take place. -/
def objectTest (sp : Nat) (m : Bytes) (y : Data) (s : Bytes) (r : Replies) (k : Kind) :=
  let b := argument sp y s r k
  match k with
  | .network => DispatchDigest.network DispatchMemcmp.compare sp m y b
  | .call => DispatchDigest.call DispatchMemcmp.compare sp m y b
  | .tx => DispatchDigest.tx DispatchMemcmp.compare m y b

theorem agree {sp : Nat} {a y : Data} {m n : Bytes} {c : Context} {state : Nat}
    (keep : DispatchDecision.Saved sp a y) (layout : DispatchDigest.Fields m (a.reg 0) c)
    (view : View n state c) (s : Bytes) (r : Replies) (h : Hash)
    (entry : r.entry (a.reg 1) = h) (second : r.tx (a.reg 1) = h) (k : Kind) :
    let b := argument sp y s r k
    objectTest sp m y s r k = neWith DispatchMemcmp.compare k n (state+offset k) b (sp+slot k) ∧
    objectTest sp m y s r k = some (decide (field c k ≠ some h)) := by
  have eq : objectTest sp m y s r k = some (decide (field c k ≠ some h)) := by
    obtain ⟨f,g,j⟩ := DispatchDigest.tests keep layout s r h entry second contract
    cases k
    · exact f
    · exact g
    · exact j
  exact ⟨eq.trans (ne_contract contract k (view.rep k)
    (arguments keep s r h entry second k)).symm,eq⟩

#print axioms windows
#print axioms codes
#print axioms fields
#print axioms arguments
#print axioms agree
end Fastpq.Security.DispatchMemcmpLayout
