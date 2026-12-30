import FastpqDeployStrictClose
import FastpqDeployValidate

/-! The two nested prologues and the strict caller's return address.
Here SP denotes the base of strict's 816-byte frame. The validator's
400-byte frame starts immediately above it. Below SP we leave room for
the 224-byte root frame and the 512 bytes touched by its power call. -/
namespace Fastpq.Security.DeployValidatorFrames
open GuardSave (Bank CPU set)
open WideStack (Stack)
open StrictField (Fp)
open DeployWords (unitEntry strictEntry)
open DeployPackSites (Mapped)
open DeployValidate (active)
set_option maxRecDepth 16384
set_option maxHeartbeats 210000

structure Layout (sp slide : Nat) : Prop where
  low : 736 ≤ sp
  room : sp+1216 < 2^64
  aligned : sp%16 = 0
  pages : slide%4096 = 0
  valid : slide+unitEntry+40 ≤ 2^64
  sep : slide+unitEntry+40 ≤ sp-736 ∨ sp+1216 ≤ slide+unitEntry

theorem Layout.strict {sp slide} (l : Layout sp slide) : DeployPackSites.Layout sp slide :=
  ⟨by have := l.low;omega,by have := l.room;omega,l.pages,l.valid,by have := l.sep;omega⟩

def outer (s : Stack) (sp : Nat) (r : Bank) := GuardSave.save s (sp+816) (GuardSave.saved r)
def bank (r : Bank) (sp slide : Nat) := active r (sp+816) slide

def frame (s : Stack) (sp slide : Nat) (r : Bank) : CPU :=
  ⟨sp,slide+strictEntry+32,set (bank r sp slide) 29 (sp+800).toUInt64,
    GuardPowerCaller.save .strict (outer s sp r) sp (bank r sp slide)⟩

def enter (s : Stack) (sp slide : Nat) (r : Bank) :=
  (DeployValidate.enter s (sp+816) slide r).bind fun t =>
    if t.pc = slide+strictEntry ∧ t.sp = sp+816
    then GuardPowerCaller.enter .strict t.mem sp slide t.reg else none

theorem entered (s : Stack) (sp slide : Nat) (r : Bank) :
    enter s sp slide r = some (frame s sp slide r) := by
  rw [enter,DeployValidate.entered,Option.bind_some,DeployStrictExit.selected (by exact ⟨rfl,rfl⟩)]
  exact GuardPowerCaller.formed ..

theorem untouched (s : Stack) (sp slide : Nat) (r : Bank) (i : Nat)
    (h : i < sp+720 ∨ sp+1216 ≤ i) : (frame s sp slide r).mem i = s i := by
  simp only [frame,outer]
  rw [GuardPowerCaller.outside _ _ _ _ _ (by
    simp only [GuardPowerCaller.frame,GuardPowerCaller.scratch];omega)]
  exact GuardSave.outside _ _ _ _ (by omega)

theorem link (r : Bank) (sp slide : Nat) (l : Layout sp slide) :
    (bank r sp slide 30).toNat = DeployValidate.resume slide := by
  have code : slide+strictEntry < 2^64 := by
    have v := l.valid
    unfold unitEntry at v
    unfold strictEntry
    omega
  exact (DeployValidate.bounds r (sp+816) slide l.room code
    (by have := l.aligned;omega)).2.2.2.2.1

private theorem ignored {c : Prop} [Decidable c] (hc : ¬c) {α : Type} {x y : α} :
    (if c then x else y) = y := by simp [hc]

theorem middle (r : Bank) (sp slide i : Nat) (lo : 21 ≤ i) (hi : i ≤ 28) :
    bank r sp slide i = r i := by
  simp (disch := omega) only [bank,DeployValidate.active,GuardSave.set,ignored]

/-- The interface between the end of the prologue and word 460.
TODO: derive this state from strict words 8 through 459. -/
structure Cut (a t : CPU) (sp slide : Nat) (x : Fp) : Prop where
  pos : t.pc = slide+strictEntry+4*460
  stack : t.sp = sp
  ready : GuardPowerCopy.Ready .strict sp t.reg
  arg : GuardPre.read t.mem (sp+544) = some x
  kept : ∀ i, i < sp-736 ∨ sp+720 ≤ i → t.mem i = a.mem i

/-- Exhibit an inhabitant of the interface for each operand, independently
of the caller's registers and memory. No interior execution is inferred. -/
def place (a : CPU) (sp slide : Nat) (x : Fp) : CPU :=
  ⟨sp,slide+strictEntry+4*460,set (set a.reg 20 (sp+288).toUInt64) 29 (sp+800).toUInt64,
    GuardPre.write a.mem (sp+544) x⟩

theorem placed (a : CPU) (sp slide : Nat) (x : Fp) :
    Cut a (place a sp slide x) sp slide x := by
  refine ⟨rfl,rfl,⟨rfl,rfl⟩,GuardPre.stored ..,?_⟩
  intro i hi
  apply WideStack.outside
  rw [GuardPre.width]
  omega

variable {s : Stack} {sp slide : Nat} {r : Bank} {x : Fp} {t : CPU}

theorem Cut.literal (c : Cut (frame s sp slide r) t sp slide x)
    (l : Layout sp slide) (lit : Mapped slide s) : Mapped slide t.mem := by
  refine Eq.trans ?_ lit
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  have := l.sep
  exact (c.kept _ (by omega)).trans (untouched s sp slide r _ (by omega))

theorem Cut.inner (c : Cut (frame s sp slide r) t sp slide x) :
    DeployStrictExit.Intact (outer s sp r) sp (bank r sp slide) t.mem :=
  fun i lo _ => c.kept i (.inr lo)

theorem Cut.outerSaved (c : Cut (frame s sp slide r) t sp slide x) :
    DeployValidate.Intact s (sp+816) r t.mem := by
  intro i lo hi
  refine (c.kept i (by omega)).trans ?_
  exact GuardPowerCaller.outside .strict (outer s sp r) sp (bank r sp slide) i
    (.inr (show sp+816 ≤ i by omega))

#print axioms entered
#print axioms untouched
#print axioms link
#print axioms middle
#print axioms placed
#print axioms Cut.literal
#print axioms Cut.inner
#print axioms Cut.outerSaved
end Fastpq.Security.DeployValidatorFrames
