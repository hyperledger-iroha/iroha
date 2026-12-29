import FastpqDispatchScope
import FastpqDispatchCopy

/-! In-memory arm64 layout of the lifecycle origin and its outer Option.
Only the active fields constrain the bytes. In particular the final word
of a direct origin is padding and a missing origin fixes only one byte.
This is the layout of the retained object, independent of Norito. -/

-- Rust: crates/iroha_data_model/src/block/trigger_lifecycle.rs::pub enum TriggerLifecycleOriginV1
-- Rust: crates/iroha_data_model/src/block/trigger_lifecycle.rs::pub enum TriggerLifecyclePolicyV1
namespace Fastpq.Security.DispatchOriginLayout
open DispatchScope (Origin Policy)
open DispatchCopy (Bytes word store word_store word_store_other readLE writeLE)
set_option maxHeartbeats 450000

structure Raw where
  head : Nat
  mid : Nat
  last : Nat

def Raw.tag (a : Raw) := a.head % 256
def Raw.low (a : Raw) := a.head + 2^32 * a.mid

def Fits (a : Raw) : Prop := a.head < 2^32 ∧ a.mid < 2^32 ∧ a.last < 2^32

def policy : Policy → Nat
  | .consumeRepeat => 0
  | .removeDepleted => 1
  | .clearTimeRetry => 2
  | .advanceTimeRetry => 3
  | .exhaustTimeRetry => 4
  | .quarantinePipeline => 5
  | .consumeTimeProgress => 6

def Rep (a : Raw) : Origin → Prop
  | .directNetworkInstruction i => a.tag = 0 ∧ a.mid = i.toNat
  | .derived none => a.tag = 1 ∧ a.mid = 0
  | .derived (some i) => a.tag = 1 ∧ a.mid = 1 ∧ a.last = i.toNat
  | .invocationPolicy i p => a.tag = 2 ∧ a.mid = i.toNat ∧ (a.head / 256) % 256 = policy p

def Opt (a : Raw) : Option Origin → Prop
  | none => a.tag = 255
  | some o => Rep a o

def unpack (lo hi : Nat) : Raw := ⟨lo % 2^32, lo / 2^32, hi⟩
def read (m : Bytes) (p : Nat) := unpack (word m p) (readLE m (p+8) 4)
def write (m : Bytes) (p : Nat) (a : Raw) := writeLE 4 (store m p a.low) (p+8) (a.last % 2^32)

variable {a : Raw}

theorem unpack_low (fit : Fits a) : unpack a.low a.last = a := by
  rcases a with ⟨h,m,t⟩
  simp only [unpack,Raw.low,Raw.mk.injEq,and_true]
  simp only [Fits] at fit
  omega

theorem low_lt (fit : Fits a) : a.low < 2^64 := by
  unfold Raw.low
  unfold Fits at fit
  omega

theorem fits_read (m : Bytes) (p : Nat) : Fits (read m p) := by
  have := DispatchCopy.word_lt m p
  have hi : readLE m (p+8) 4 < 2^32 := DispatchCopy.read_lt m (p+8) 4
  unfold Fits read unpack
  simp only
  omega

theorem tag_read (m : Bytes) (p : Nat) : (read m p).tag = (m p).toNat := by
  change word m p % 2^32 % 256 = _
  have lt := (m p).toNat_lt
  rw [word,readLE]
  omega

theorem byte_write_other (m : Bytes) (dst : Nat) (a : Raw) (p : Nat)
    (outside : p < dst ∨ dst+12 ≤ p) : write m dst a p = m p := by
  unfold write
  rw [DispatchCopy.write_other, DispatchCopy.byte_store_other] <;> omega

theorem word_write_other (m : Bytes) (dst : Nat) (a : Raw) (p : Nat)
    (outside : p+8 ≤ dst ∨ dst+12 ≤ p) : word (write m dst a) p = word m p := by
  apply DispatchCopy.same_read
  intro i h
  exact byte_write_other m dst a (p+i) (by omega)

theorem word_write (fit : Fits a) (m : Bytes) (p : Nat) :
    word (write m p a) p = a.low := by
  have h : word (write m p a) p = word (store m p a.low) p := by
    apply DispatchCopy.same_read
    intro i hi
    exact DispatchCopy.write_other _ _ _ _ _ (by omega)
  rw [h,word_store,Nat.mod_eq_of_lt (low_lt fit)]

theorem last_write (fit : Fits a) (m : Bytes) (p : Nat) :
    readLE (write m p a) (p+8) 4 = a.last := by
  unfold write
  rw [DispatchCopy.read_write 4 _ _ _ (Nat.mod_lt _ (by decide)),Nat.mod_eq_of_lt fit.2.2]

theorem read_write (fit : Fits a) (m : Bytes) (p : Nat) : read (write m p a) p = a := by
  rw [read,word_write fit,last_write fit,unpack_low fit]

theorem read_write_other (m : Bytes) (dst : Nat) (a : Raw) (p : Nat)
    (outside : p+12 ≤ dst ∨ dst+12 ≤ p) : read (write m dst a) p = read m p := by
  unfold read
  rw [word_write_other m dst a p (by omega)]
  congr 1
  apply DispatchCopy.same_read
  intro i h
  exact byte_write_other m dst a (p+8+i) (by omega)

theorem read_low (m : Bytes) (p : Nat) : (read m p).low = word m p := by
  exact Nat.mod_add_div _ _

theorem some_tag {o : Origin} (repr : Rep a o) : a.tag ≠ 255 := by
  rcases o with _ | (_ | _) | _ <;> simp only [Rep] at repr <;> omega

theorem option_tag {o : Option Origin} (repr : Opt a o) : a.tag = 255 ↔ o = none := by
  cases o with
  | none => exact iff_of_true repr rfl
  | some o => simp [some_tag (o := o) repr]

theorem unique {x y : Origin} (hx : Rep a x) (hy : Rep a y) : x = y := by
  have inj : ∀ p q, policy p = policy q → p = q := by
    intro p q; cases p <;> cases q <;> simp [policy]
  rcases x with i | (_ | i) | ⟨i,p⟩ <;> rcases y with j | (_ | j) | ⟨j,q⟩ <;>
    simp only [Rep] at hx hy <;> first | omega | rfl |
    (have e := UInt32.toNat_inj.mp (hx.2.symm.trans hy.2); rw [e]) |
    (have e := UInt32.toNat_inj.mp (hx.2.2.symm.trans hy.2.2); rw [e]) |
    (have e := UInt32.toNat_inj.mp (hx.2.1.symm.trans hy.2.1)
     have f := inj _ _ (hx.2.2.symm.trans hy.2.2)
     rw [e,f])

#print axioms unpack_low
#print axioms low_lt
#print axioms fits_read
#print axioms tag_read
#print axioms byte_write_other
#print axioms word_write_other
#print axioms word_write
#print axioms last_write
#print axioms read_write
#print axioms read_write_other
#print axioms read_low
#print axioms some_tag
#print axioms option_tag
#print axioms unique
end Fastpq.Security.DispatchOriginLayout
