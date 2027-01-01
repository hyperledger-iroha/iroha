import FastpqDeployGroupHelperKeep
import FastpqDeployGroupHelperPoint
import FastpqDeployGroupInvAccess

/-! The 16 scratch words belong to the same process as the accumulator
and the register saves. A successful access uses its actual width.
The bank records only the aligned words between SP and SP+127. -/
namespace Fastpq.Security.DeployGroup.Inversion
open IteratorMapping (Process)
open ReturnFrame (groupSP)
open InvColumns (Bank)
open PlatformProcess (allow bytes)
open DeployPadReturn (Access Space patch patch_allow patch_away patch_read helperLayout)
open DecoderRefinement (writeLE)
open ChallengeStack (word)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

def Rights (base : Nat) (m : Process) : Prop :=
  192 ≤ base ∧ ∀ w off k, off+k ≤ 128 → allow m w (base+off) k = true

theorem rights {a : ScalarMachine.Caller} {s cache : Nat} {m : Process}
    (r : Space a s cache) (acc : Access a m) : Rights (groupSP a) m := by
  have := helperLayout r
  exact ⟨by omega,fun w off k inside => acc _ _ _ (by omega) (by omega)⟩

structure Effect (base : Nat) (m t : Process) : Prop where
  writes : Helper.Writes (base-192) m t
  outside : ∀ p, base+128 ≤ p → getField t p = getField m p

def image (base : Nat) (m : Process) (off : Nat) : Int :=
  (word (bytes m) (base+off)).toNat

def Maps (base : Nat) (m : Process) (b : Bank) :=
  ∀ off, slot off → image base m off = b off

def ldr (base : Nat) (m : Process) (off : Nat) : Option Int := do
  guard (allow m false (base+off) 8)
  return image base m off

def str (base : Nat) (m : Process) (off : Nat) (x : Int) : Option Process := do
  guard (allow m true (base+off) 8)
  return patch m (base+off) (writeLE 8 x.toNat)

variable {base off : Nat} {m t u : Process} {b : Bank}

theorem Effect.refl (base : Nat) (m : Process) : Effect base m m :=
  ⟨.refl _,fun _ _ => rfl⟩

theorem Effect.trans (e : Effect base m t) (f : Effect base t u) : Effect base m u :=
  ⟨e.writes.trans f.writes,fun p h => (f.outside p h).trans (e.outside p h)⟩

theorem Effect.rights (e : Effect base m t) (r : Rights base m) : Rights base t := by
  unfold Rights
  rw [e.writes.perm]
  exact r

theorem Effect.point (e : Effect base m t) {p : GroupPointBase.Extended}
    (r : Rights base m) (h : Helper.ReadPoint (base-192) m p) :
    Helper.ReadPoint (base-192) t p := by
  have := r.1
  simp (disch := omega) only [Helper.ReadPoint,e.outside]
  exact h

theorem effect_patch (r : Rights base m) {k : Nat} (inside : off+k ≤ 128)
    (size : k = 8 ∨ k = 32) (x : Nat) :
    Effect base m (patch m (base+off) (writeLE k x)) := by
  have start := r.1
  refine ⟨.store _ _ _ (.inr ⟨by omega,by omega,size⟩),?_⟩
  intro p hp
  have := CompactFields.width k x
  simp (disch := omega) only [getField,word,patch_allow,patch_away]

theorem image_away {k i : Nat} (x : Nat) (sep : i+8 ≤ off ∨ off+k ≤ i) :
    image base (patch m (base+off) (writeLE k x)) i = image base m i := by
  have := CompactFields.width k x
  simp (disch := omega) only [image,word,patch_away]

theorem ldr_eq (r : Rights base m) (mps : Maps base m b) (i : slot off) :
    ldr base m off = some (b off) := by
  have sz : off+8 ≤ 128 := by unfold slot at i; omega
  simp only [ldr,r.2 false off 8 sz,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some,mps _ i]

theorem str_eq {x : Int} (r : Rights base m) (mps : Maps base m b)
    (i : slot off) (fit : InvLinear.Word x) :
    ∃ t, str base m off x = some t ∧ Effect base m t ∧ Maps base t (InvColumns.put b off x) := by
  have sz : off+8 ≤ 128 := by unfold slot at i; omega
  have wr := r.2 true off 8 sz
  refine ⟨_,?_,effect_patch r sz (.inl rfl) x.toNat,?_⟩
  · simp only [str,wr,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]
  intro j ok
  unfold InvColumns.put
  split
  · subst j
    have hit := patch_read (m:=m) (p:=base+off) (v:=writeLE 8 x.toNat)
      (by rw [CompactFields.width]; exact wr)
    rw [CompactFields.width] at hit
    have lt : x.toNat < 2^64 := by unfold InvLinear.Word at fit; omega
    rw [image,word,hit,CompactFields.little_write _ _ lt,Nat.toUInt64,UInt64.toNat_ofNat',
      Nat.mod_eq_of_lt lt,Int.toNat_of_nonneg fit.1]
  · rw [image_away _ (by unfold slot at i ok; omega)]
    exact mps j ok

#print axioms rights
#print axioms Effect.refl
#print axioms Effect.trans
#print axioms Effect.rights
#print axioms Effect.point
#print axioms effect_patch
#print axioms image_away
#print axioms ldr_eq
#print axioms str_eq
end Fastpq.Security.DeployGroup.Inversion
