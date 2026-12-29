import FastpqDispatchTransit

/-! The metered instruction closure fits five little-endian words. The
lifecycle wrapper adds a sixth word for State. Its two adjacent 48-byte
slots share a boundary. The five memcpy calls before thunk entry
use offsets derived from the four intervening frames.
The incoming thunk theorem also accepts a memory supplied independently
of that model. -/
namespace Fastpq.Security.DispatchPacket
open Fastpq.Security.DispatchCopy

structure Fields where
  custody : Nat
  executor : Nat
  signer : Nat
  item : Nat
  ordinal : Nat
  /-- Content of the external custody slot, separate from the five captured pointers. -/
  niche : Nat

def Fits (f : Fields) : Prop :=
  f.custody < 2^64 ∧ f.executor < 2^64 ∧ f.signer < 2^64 ∧
  f.item < 2^64 ∧ f.ordinal < 2^64

def Has (h : Nat → Nat) (addr : Nat) (f : Fields) : Prop :=
  h addr = f.custody ∧ h (addr+8) = f.executor ∧ h (addr+16) = f.signer ∧
  h (addr+24) = f.item ∧ h (addr+32) = f.ordinal

/-- The ordinal field carries a pointer, maintained without dereferencing it. -/
def pack (m : Bytes) (addr : Nat) (f : Fields) : Bytes :=
  let m := store m addr f.custody
  let m := store m (addr+8) f.executor
  let m := store m (addr+16) f.signer
  let m := store m (addr+24) f.item
  store m (addr+32) f.ordinal

def capture (m : Bytes) (sp : Nat) (f : Fields) : Bytes :=
  pack (store m f.custody f.niche) (sp+6584) f

def direct (m : Bytes) (sp l : Nat) (f : Fields) : Bytes :=
  copy (capture m sp f) (l+104) (sp+6584) 40

def staged (m : Bytes) (sp l state : Nat) (f : Fields) : Bytes :=
  let m := copy (capture m sp f) (l+336) (sp+6584) 40
  let m := store m (l+376) state
  copy m (l+288) (l+336) 48

/-- The 40-byte thunk spill leaves the incoming State slot intact. -/
def thunk (m : Bytes) (t u : Nat) : Bytes := copy m (t+24) u 40

/-- Pass the bytes through catch_unwind, do_call and AssertUnwindSafe
before executing the thunk's own 40-byte copy. -/
def wrapped (m : Bytes) (sp l t u state : Nat) (f : Fields) : Bytes :=
  thunk (DispatchUnwind.forward t (staged m sp l state f)) t u

theorem pack_ok (m : Bytes) (addr : Nat) (f : Fields) (fit : Fits f) :
    Has (word (pack m addr f)) addr f := by
  obtain ⟨c,e,s,i,o⟩ := fit
  unfold Has pack
  refine ⟨?_, ?_, ?_, ?_, ?_⟩
  all_goals
    repeat rw [word_store_other _ _ _ _ (by omega)]
    rw [word_store, Nat.mod_eq_of_lt (by assumption)]

private theorem pack_before (m : Bytes) (addr : Nat) (f : Fields) (p : Nat)
    (before : p+8 ≤ addr) : word (pack m addr f) p = word m p := by
  unfold pack
  repeat rw [word_store_other _ _ _ _ (by omega)]

theorem capture_ok (m : Bytes) (sp : Nat) (f : Fields) (fit : Fits f)
    (custody : f.custody = sp+824) :
    Has (word (capture m sp f)) (sp+6584) f ∧ word (capture m sp f) f.custody = f.niche % 2^64 := by
  refine ⟨pack_ok _ _ _ fit, ?_⟩
  unfold capture
  rw [pack_before _ _ _ _ (by omega), word_store]

private theorem move_fields (m : Bytes) (dst src n : Nat) (f : Fields)
    (apart : dst+n ≤ src ∨ src+n ≤ dst) (room : 40 ≤ n)
    (h : Has (word m) src f) : Has (word (copy m dst src n)) dst f := by
  obtain ⟨c,e,s,i,o⟩ := h
  exact ⟨(word_copy m dst src n 0 apart (by omega)).trans c,
    (word_copy m dst src n 8 apart (by omega)).trans e,
    (word_copy m dst src n 16 apart (by omega)).trans s,
    (word_copy m dst src n 24 apart (by omega)).trans i,
    (word_copy m dst src n 32 apart (by omega)).trans o⟩

private theorem add_state (m : Bytes) (addr state : Nat) (f : Fields)
    (h : Has (word m) addr f) : Has (word (store m (addr+40) state)) addr f := by
  unfold Has
  repeat rw [word_store_other _ _ _ _ (by omega)]
  exact h

theorem direct_ok (m : Bytes) (sp l : Nat) (f : Fields) (fit : Fits f)
    (base : sp = l+608) (custody : f.custody = sp+824) :
    Has (word (direct m sp l f)) (l+104) f ∧ word (direct m sp l f) f.custody = f.niche % 2^64 := by
  obtain ⟨fields, held⟩ := capture_ok m sp f fit custody
  unfold direct
  refine ⟨move_fields _ _ _ _ _ (by omega) (by decide) fields, ?_⟩
  rw [word_copy_other _ _ _ _ _ (by omega), held]

theorem staged_ok (m : Bytes) (sp l state : Nat) (f : Fields) (fit : Fits f)
    (base : sp = l+608) (custody : f.custody = sp+824) (limit : state < 2^64) :
    Has (word (staged m sp l state f)) (l+288) f ∧
      word (staged m sp l state f) f.custody = f.niche % 2^64 ∧
      word (staged m sp l state f) (l+328) = state := by
  obtain ⟨fields, held⟩ := capture_ok m sp f fit custody
  let first := copy (capture m sp f) (l+336) (sp+6584) 40
  have moved : Has (word first) (l+336) f :=
    move_fields _ _ _ _ _ (by omega) (by decide) fields
  have populated := add_state first (l+336) state f moved
  unfold staged
  refine ⟨move_fields _ _ _ _ _ (by omega) (by decide) populated, ?_, ?_⟩
  · rw [word_copy_other _ _ _ _ _ (by omega), word_store_other _ _ _ _ (by omega),
      word_copy_other _ _ _ _ _ (by omega), held]
  · exact (word_copy _ (l+288) (l+336) 48 40 (by omega) (by decide)).trans
      ((word_store first (l+376) state).trans (Nat.mod_eq_of_lt limit))

/-- Entry can come from any catch transport that presents these words. -/
theorem thunk_ok (m : Bytes) (t u state : Nat) (f : Fields)
    (lo : t+80 ≤ u) (hi : u+48 ≤ f.custody)
    (fields : Has (word m) u f) (held : word m f.custody = f.niche % 2^64)
    (incoming : word m (u+40) = state) :
    Has (word (thunk m t u)) (t+24) f ∧ word (thunk m t u) f.custody = f.niche % 2^64 ∧
      word (thunk m t u) (u+40) = state := by
  unfold thunk
  refine ⟨move_fields _ _ _ _ _ (by omega) (by decide) fields, ?_, ?_⟩
  · rw [word_copy_other _ _ _ _ _ (by omega), held]
  · rw [word_copy_other _ _ _ _ _ (by omega), incoming]

theorem wrapped_ok (m : Bytes) (sp l t u state : Nat) (f : Fields) (fit : Fits f)
    (base : sp = l+608) (custody : f.custody = sp+824)
    (frames : l = DispatchUnwind.l t) (arg : u = DispatchUnwind.u t) (limit : state < 2^64) :
    Has (word (wrapped m sp l t u state f)) (t+24) f ∧
      word (wrapped m sp l t u state f) f.custody = f.niche % 2^64 ∧
      word (wrapped m sp l t u state f) (u+40) = state := by
  obtain ⟨fields, held, slot⟩ := staged_ok m sp l state f fit base custody limit
  unfold wrapped
  subst u l
  apply thunk_ok _ _ _ _ _ (by unfold DispatchUnwind.u DispatchUnwind.a; omega)
    (by unfold DispatchUnwind.l at base; unfold DispatchUnwind.u DispatchUnwind.a; omega)
  · obtain ⟨a,b,c,d,e⟩ := fields
    have h := DispatchTransit.preserved (staged m sp (DispatchUnwind.l t) state f) t
    exact ⟨(h 0 (by decide)).trans a, (h 8 (by decide)).trans b,
      (h 16 (by decide)).trans c, (h 24 (by decide)).trans d, (h 32 (by decide)).trans e⟩
  · exact (DispatchTransit.outside _ _ _ (by omega)).trans held
  · exact (DispatchTransit.preserved _ _ 40 (by decide)).trans slot

#print axioms pack_ok
#print axioms capture_ok
#print axioms direct_ok
#print axioms staged_ok
#print axioms thunk_ok
#print axioms wrapped_ok

end Fastpq.Security.DispatchPacket
