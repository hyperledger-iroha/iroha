import FastpqDispatchOrigin
import FastpqDispatchOriginLayout
import FastpqDispatchOriginWords

/-! Origin selection in the retained arm64 object. Each function has a
private stack and its own indirect result. Relative addresses name slots in
that frame. The fallback reads only the active origin fields. Inactive bytes
and the stale word in the narrowing frame are arbitrary.
TODO: derive the getter result, stack ownership and call targets from the
loaded image and establish the representation of the caller's State. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn derived_trigger_lifecycle_origin(
namespace Fastpq.Security.DispatchSelect
open DispatchOriginLayout (Raw Fits Rep Opt unpack unpack_low)
open DispatchScope (Origin)
open DispatchOriginWords
set_option maxRecDepth 16384
set_option maxHeartbeats 900000

/-- A byte store at offset 0 preserves offsets 1 through 3. -/
private def tagged (head tag : Nat) := head % 2^32 / 256 * 256 + tag % 256

private theorem tagged_ok (head tag : Nat) (bound : tag < 256) :
    tagged head tag < 2^32 ∧ tagged head tag % 256 = tag := by
  unfold tagged
  omega

/-- The aligned, nonnull World pointer loaded from State leads to the
trigger set. The saved X8 and the getter's own X8 are different slots. -/
def getterArgs (sp state dst : Nat) (heap : Nat → Nat) : Option (Nat × Nat × Nat × Nat) := do
  guard (derivedEntry.take 6 =
    [0xd10103ff,0xa9037bfd,0x9100c3fd,0xf90007e8,0xf950b408,0xf9000be8])
  let world := heap (state+0x2168)
  let fp := sp+48
  guard (derivedEntry.drop 6 =
    [0x92400908,0xb4000048,0x14000006,0xf9400be8,0xf1000108,0x1a9f17e8,0x36000108,0x14000011])
  guard (world % 8 = 0 ∧ world ≠ 0)
  guard (derivedReadPC = derivedEntryPC+80 ∧ derivedRead.take 3 = [0xf9400be8,0x91130100,0xd10033a8])
  let target ← DispatchCapture.target derivedReadPC derivedRead 3 getterPC
  return (target,world+0x4c0,fp-12,dst)

theorem getterCall (sp state dst : Nat) (heap : Nat → Nat)
    (aligned : heap (state+0x2168) % 8 = 0) (live : heap (state+0x2168) ≠ 0) :
    getterArgs sp state dst heap = some (getterPC,heap (state+0x2168)+0x4c0,sp+36,dst) := by
  have off : sp+48-12 = sp+36 := by omega
  unfold getterArgs
  simp only [guard,aligned,live,ne_eq,not_false_eq_true,and_self,↓reduceIte,pure_bind,off]
  rfl

/-- Slots 24–29 test the Option niche. At slot 33, CBZ sends a
direct origin to the same arm as the missing case. SUBS and B.EQ at
slots 38 and 39 distinguish Derived from InvocationPolicy. -/
private def dispatch (tag : Nat) : Option Nat := do
  guard (derivedFinishPC = derivedEntryPC+132 ∧
    (derivedRead.drop 4).take 4 = [0x385f43a8,0x53001d08,0x7103fd08,0x9a9f07e8])
  let t ← derivedRead[8]?
  let b ← derivedRead[9]?
  guard (t = 0x370000a8 ∧ b = 0x1400000d)
  let x8 := if tag % 256 = 255 then 0 else 1
  let pc := if x8 % 2 = 1 then 28+t/32%2^14 else 29+b%2^26
  if pc ≠ 33 then return pc
  guard (derivedFinish.take 2 = [0x385f43a8,0xf90003e8])
  let cbz ← derivedFinish[2]?
  guard (cbz = 0xb40000e8)
  if tag = 0 then return 35+cbz/32%2^19
  guard ((derivedFinish.drop 3).take 3 = [0x14000001,0xf94003e8,0xf1000508])
  let eq ← derivedFinish[6]?
  guard (eq = 0x540000a0)
  if tag = 1 then return 39+eq/32%2^19
  guard (derivedFinish[7]? = some 0x14000001)
  let branch ← derivedFinish[8]?
  guard (branch / 2^26 = 5)
  return 41+branch%2^26

/-- Pair of slots at FP-20 and FP-16. A missing callback stores only
a zero discriminant. The second slot retains its previous contents. -/
private def pair (pc mid last spill : Nat) : Option (Nat × Nat) := do
  let fields := derivedFinish.drop (pc-33)
  match pc with
  | 42 =>
    guard (fields.take 2 = [0xb81ec3bf,0x1400000b])
    return (0,spill % 2^32)
  | 44 =>
    guard (fields.take 5 = [0xb85f83a9,0xb85fc3a8,0xb81ec3a9,0xb81f03a8,0x14000006])
    return (mid,last)
  | 49 =>
    guard (fields.take 5 = [0xb85f83a8,0xb81f03a8,0x52800028,0xb81ec3a8,0x14000001])
    return (1,mid)
  | _ => none

/-- Slot 54 reloads the caller's X8 into X9. W10 and W8 store the
callback pair at +4 and +8 before STRB places the derived tag at +0. -/
def derive (journal prior : Raw) (spill : Nat) : Option Raw := do
  let pc ← dispatch journal.tag
  let (x10,x8) ← pair pc journal.mid journal.last spill
  guard (derivedFinish.drop 21 = [0xf94007e9,0xb85ec3aa,0xb85f03a8,0xb900052a,
    0xb9000928,0x52800028,0x39000128,0xa9437bfd,0x910103ff,0xd65f03c0])
  return ⟨tagged prior.head 1,x10,x8⟩

/-- A missing journal or direct item drops the callback. A derived
origin keeps its Option, and a policy supplies an unconditional callback. -/
theorem derived {journal : Raw} {o : Option Origin} (valid : Opt journal o)
    (fit : Fits journal) (prior : Raw) (spill : Nat) :
    ∃ fallback, derive journal prior spill = some fallback ∧ Fits fallback ∧
      Rep fallback (DispatchOrigin.derived o) := by
  obtain ⟨width,one⟩ := tagged_ok prior.head 1 (by decide)
  have stale : spill % 2^32 < 2^32 := Nat.mod_lt _ (by decide)
  unfold derive
  rcases o with (_ | (i | (_ | i) | ⟨i,p⟩))
  · rw [show journal.tag = 255 from valid]
    exact ⟨⟨tagged prior.head 1,0,spill % 2^32⟩,rfl,⟨width,show 0 < 2^32 by decide,stale⟩,one,rfl⟩
  · rw [show journal.tag = 0 from valid.1]
    exact ⟨⟨tagged prior.head 1,0,spill % 2^32⟩,rfl,⟨width,show 0 < 2^32 by decide,stale⟩,one,rfl⟩
  · rw [show journal.tag = 1 from valid.1]
    exact ⟨⟨tagged prior.head 1,journal.mid,journal.last⟩,rfl,⟨width,fit.2⟩,one,valid.2⟩
  · rw [show journal.tag = 1 from valid.1]
    exact ⟨⟨tagged prior.head 1,journal.mid,journal.last⟩,rfl,⟨width,fit.2⟩,one,valid.2⟩
  · rw [show journal.tag = 2 from valid.1]
    exact ⟨⟨tagged prior.head 1,1,journal.mid⟩,rfl,⟨width,show 1 < 2^32 by decide,fit.2.1⟩,one,rfl,valid.2.1⟩

/-- Little-endian subword stores into the eight-byte Result slot.
A successful conversion leaves three padding bytes unchanged. Failure
writes the error code into byte 1, leaving the high six bytes alone. -/
private def insert (old v scale modulus : Nat) :=
  old % scale + (v % modulus)*scale + old / (scale*modulus) * (scale*modulus)

private def convert (saved pc stale : Nat) : Option Nat := do
  let arm := tryIndex.drop pc
  let slot ← if pc = 5 then do
      guard (arm.take 5 = [0x14000001,0xf94003e8,0xb9000fe8,0x390023ff,0x14000006])
      let high := insert stale saved (2^32) (2^32)
      pure (insert high 0 1 256)
    else do
      guard (pc = 10 ∧ arm.take 5 = [0x52800048,0x390027e8,0x52800028,0x390023e8,0x14000001])
      let code := insert stale 2 256 256
      pure (insert code 1 1 256)
  guard (tryIndex.drop 15 = [0xf94007e0,0x910043ff,0xd65f03c0])
  return slot

/-- MOV W8,#-1 zero-extends the u32 maximum. SUBS and B.HI compare
the original usize with that limit as unsigned 64-bit values. -/
def narrow (index stale : Nat) : Option Nat := do
  guard (tryIndex.take 4 = [0xd10043ff,0xf90003e0,0x12800008,0xeb080008])
  let b ← tryIndex[4]?
  guard (b = 0x540000c8)
  let next := if 2^32-1 < index then 4+b/32%2^19 else 5
  convert index next (stale % 2^64)

theorem narrowed (index stale : Nat) (width : index < 2^64) :
    ∃ x0, narrow index stale = some x0 ∧ x0 < 2^64 ∧
      (if index < 2^32 then x0 % 256 = 0 ∧ x0 / 2^32 = index
       else x0 % 256 = 1 ∧ x0 / 256 % 256 = 2) := by
  change ∃ x0, convert index (if 2^32-1 < index then 10 else 5) (stale % 2^64) = some x0 ∧ _
  split
  · refine ⟨insert (insert (stale % 2^64) 2 256 256) 1 1 256,rfl,?_⟩
    unfold insert
    split <;> omega
  · refine ⟨insert (insert (stale % 2^64) index (2^32) (2^32)) 0 1 256,rfl,?_⟩
    unfold insert
    split <;> omega

/-- The closure stores W0 at X8+4 and zero at X8. It does not touch
bytes 1–3 or the final word of the caller's object. -/
def construct (w0 : Nat) (prior : Raw) : Option Raw := do
  guard (makeDirect = [0xb9000500,0x3900011f,0xd65f03c0])
  let middle := w0 % 2^32
  return ⟨tagged prior.head 0,middle,prior.last % 2^32⟩

/-- The error arm reloads the saved destination and fallback pointers.
The copies are an eight-byte load/store followed by four bytes at +8.
The other arm loads the index at SP+28 and calls the closure via BL. -/
private def mapBody (tag index : Nat) (fallback prior : Raw) : Option Raw := do
  let pc ← DispatchCapture.branch mapOr 11 tag
  let result ← if pc = 13 then do
      guard ((mapOr.drop pc).take 8 =
        [0xf94007e9,0xf9400be8,0x381ff3bf,0xf940010a,0xf900012a,0xb9400908,0xb9000928,0x14000006])
      pure (unpack fallback.low fallback.last)
    else do
      guard (pc = 21 ∧ (mapOr.drop pc).take 2 = [0xf94007e8,0xb9401fe0])
      let callee ← DispatchCapture.target mapOrPC mapOr 23 makeDirectPC
      guard (callee = makeDirectPC ∧ (mapOr.drop 24).take 2 = [0x14000001,0x14000001])
      construct index prior
  guard (mapOr[26]? = some 0x394063e8)
  let tail ← DispatchCapture.branch mapOr 27 tag
  guard (tail = 30 ∨ (tail = 29 ∧ mapOr[29]? = some 0x14000001))
  guard (mapOr.drop 30 = [0xa9437bfd,0x910103ff,0xd65f03c0])
  return result

/-- map_or saves X0 at FP-16, then copies it to SP+24. Its byte
discriminant and the item word are read from that same eight-byte slot. -/
def choose (x0 : Nat) (fallback prior : Raw) : Option Raw := do
  guard (mapOr.take 11 =
    [0xd10103ff,0xa9037bfd,0x9100c3fd,0xf90007e8,0xf9000be1,0xf81f03a0,
     0xf85f03a8,0xf9000fe8,0x52800028,0x381ff3a8,0x394063e8])
  mapBody (x0 % 256) (x0 / 2^32) fallback prior

theorem select {fallback : Raw} {v : Origin} (repr : Rep fallback v) (fit : Fits fallback)
    (index stale : Nat) (prior : Raw) (width : index < 2^64) :
    ∃ x0 result, narrow index stale = some x0 ∧ x0 < 2^64 ∧
      choose x0 fallback prior = some result ∧ Fits result ∧
      Rep result (if index < 2^32 then .directNetworkInstruction (UInt32.ofNat index) else v) := by
  obtain ⟨x0,ran,room,fields⟩ := narrowed index stale width
  have args : choose x0 fallback prior = mapBody (x0 % 256) (x0 / 2^32) fallback prior := rfl
  refine ⟨x0,?_⟩
  by_cases small : index < 2^32
  · simp only [small,↓reduceIte] at fields ⊢
    obtain ⟨width0,zero⟩ := tagged_ok prior.head 0 (by decide)
    rw [args,fields.1,fields.2]
    refine ⟨⟨tagged prior.head 0,index % 2^32,prior.last % 2^32⟩,ran,room,rfl,
      ⟨width0,Nat.mod_lt _ (by decide),Nat.mod_lt _ (by decide)⟩,zero,?_⟩
    exact UInt32.toNat_ofNat'.symm
  · simp only [small,↓reduceIte] at fields ⊢
    rw [args,fields.1]
    refine ⟨fallback,ran,room,?_,fit,repr⟩
    exact (show mapBody 1 (x0/2^32) fallback prior = some (unpack fallback.low fallback.last)
      from rfl).trans (congrArg some (unpack_low fit))

def Verified : Prop :=
  (∀ sp state dst (heap : Nat → Nat), heap (state+0x2168) % 8 = 0 →
    heap (state+0x2168) ≠ 0 →
    getterArgs sp state dst heap = some (getterPC,heap (state+0x2168)+0x4c0,sp+36,dst)) ∧
  (∀ {journal o}, Opt journal o → Fits journal → ∀ prior spill,
    ∃ fallback, derive journal prior spill = some fallback ∧ Fits fallback ∧
      Rep fallback (DispatchOrigin.derived o)) ∧
  (∀ index stale, index < 2^64 →
    ∃ x0, narrow index stale = some x0 ∧ x0 < 2^64 ∧
      (if index < 2^32 then x0 % 256 = 0 ∧ x0 / 2^32 = index
       else x0 % 256 = 1 ∧ x0 / 256 % 256 = 2)) ∧
  (∀ {fallback v}, Rep fallback v → Fits fallback → ∀ index stale prior, index < 2^64 →
    ∃ x0 result, narrow index stale = some x0 ∧ x0 < 2^64 ∧
      choose x0 fallback prior = some result ∧ Fits result ∧
      Rep result (if index < 2^32 then .directNetworkInstruction (UInt32.ofNat index) else v))

theorem verified : Verified := ⟨getterCall,@derived,narrowed,@select⟩

#print axioms getterCall
#print axioms derived
#print axioms narrowed
#print axioms select
#print axioms verified

end Fastpq.Security.DispatchSelect
