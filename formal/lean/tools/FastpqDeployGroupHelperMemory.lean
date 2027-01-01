import FastpqDeployGroupField
import FastpqGroupSchedule

/-! Memory for the last in-place point addition. The helper SP lies
192 bytes below group SP. X22 aliases X23, and X24 names a separate
point. Use byte addresses to justify each slot update, including updates
through the aliased destination. -/
namespace Fastpq.Security.DeployGroup.Helper
open IteratorMapping (Process)
open GroupScan (Field unpack)
open GroupSchedule (Memory write)
open GroupWords (Fits)
open GroupOps (Address)
open PlatformProcess (allow bytes)
open DeployPadReturn (patch patch_allow patch_read patch_away)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

/-- Address relative to the actual helper SP. Group offsets 160 and 288
become offsets 352 and 480 in the helper. -/
def address (h b off : Nat) :=
  h + (if b = 31 then 0 else if b = 24 then 480 else 352) + off

def addr (h : Nat) (p : Address) := address h p.base p.offset

def slot (b off : Nat) : Prop :=
  off % 32 = 0 ∧
    ((b = 31 ∧ off ≤ 160) ∨ ((b = 22 ∨ b = 23 ∨ b = 24) ∧ off ≤ 96))
  deriving Decidable

def cell (h p : Nat) : Prop :=
  (h ≤ p ∧ p+32 ≤ h+192) ∨ (h+352 ≤ p ∧ p+32 ≤ h+608)

theorem slot_cell (h : Nat) {b off : Nat} (v : slot b off) : cell h (address h b off) := by
  unfold slot at v
  unfold cell address
  repeat' first | split | omega

/-- X22 is the only point destination. SP writes affect only SP slots. -/
theorem aliases (h : Nat) {b off : Nat} {p : Address}
    (target : slot p.base p.offset) (dst : p.base = 22 ∨ p.base = 31 ∨ p.base = 24) (v : slot b off) :
    (off == p.offset && (b == p.base || (p.base == 22 && ((b == 23 && true) ||
      (b == 24 && false))))) = true ↔ address h b off = addr h p := by
  unfold slot at target v
  simp [addr,address]
  repeat' first | split | omega

theorem disjoint {h b off : Nat} {p : Address}
    (target : slot p.base p.offset) (v : slot b off)
    (apart : address h b off ≠ addr h p) :
    address h b off + 32 ≤ addr h p ∨ addr h p + 32 ≤ address h b off := by
  unfold slot at target v
  unfold addr address at apart ⊢
  repeat' first | split at apart | split | omega

/-- Only the six scratch fields and eight input fields need access. -/
def Allowed (h : Nat) (m : Process) : Prop :=
  ∀ p, cell h p → allow m true p 32 = true ∧ allow m false p 32 = true

def Represents (h : Nat) (m : Process) (mem : Memory) : Prop :=
  ∀ b off, slot b off → getField m (address h b off) = some (mem b off)

/-- Point stores and inversion scratch stores commute with the same
nested saves. Each inversion STR writes eight bytes. A pair of STPs is
coalesced only after both permission checks. -/
def region (h p k : Nat) :=
  (cell h p ∧ k = 32) ∨ (h+192 ≤ p ∧ p+k ≤ h+320 ∧ (k = 8 ∨ k = 32))

inductive Writes (h : Nat) : Process → Process → Prop
  | refl (m) : Writes h m m
  | store {m : Process} (p n k : Nat) (valid : region h p k) :
      Writes h m (patch m p (writeLE k n))
  | trans {m t u} : Writes h m t → Writes h t u → Writes h m u

variable {h : Nat} {m t : Process} {mem : Memory}

theorem Writes.perm (w : Writes h m t) : allow t = allow m := by
  induction w with
  | refl => rfl
  | store => exact patch_allow _ _ _
  | trans _ _ x y => exact y.trans x

theorem Writes.allowed (w : Writes h m t) (a : Allowed h m) : Allowed h t := by
  intro p pc
  rw [w.perm]
  exact a p pc

theorem put {p : Address} {f : Field}
    (access : Allowed h m) (reads : Represents h m mem)
    (target : slot p.base p.offset) (dst : p.base = 22 ∨ p.base = 31 ∨ p.base = 24)
    (fit : Fits f) :
    ∃ u, putField m (addr h p) f = some u ∧ Writes h m u ∧
      Represents h u (write true false mem p f) := by
  have valid : cell h (addr h p) := slot_cell h target
  obtain ⟨wr,rd⟩ := access _ valid
  let data := writeLE 32 (unpack f)
  have len : data.length = 32 := CompactFields.width ..
  let u := patch m (addr h p) data
  have perm : allow u = allow m := patch_allow m _ _
  refine ⟨u,putField_eq fit wr,.store _ _ _ (.inl ⟨valid,rfl⟩),?_⟩
  intro b off v
  simp only [write,aliases h target dst v]
  split
  · rename_i same
    rw [same]
    have stored := patch_read (m:=m) (p:=addr h p) (v:=data) (by rw [len]; exact wr)
    rw [len] at stored
    exact getField_eq fit (by rw [perm,rd]) stored
  · rename_i apart
    have outside := disjoint target v apart
    unfold u
    simp (disch := omega) only [getField,patch_allow,ChallengeStack.word,patch_away]
    exact reads b off v

#print axioms slot_cell
#print axioms aliases
#print axioms disjoint
#print axioms Writes.perm
#print axioms Writes.allowed
#print axioms put
end Fastpq.Security.DeployGroup.Helper
