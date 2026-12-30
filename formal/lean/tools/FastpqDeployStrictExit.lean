import FastpqGuardPowerCaller

/-! The deployed strict verifier's return sequence on the absolute stack.
SP is the base after both allocations. The restored pairs occupy 96 bytes,
above 720 bytes of locals. No bytes outside this range are required to
match the prologue's stores. SP and PC are natural numbers, as in GuardSave. -/
namespace Fastpq.Security.DeployStrictExit
open WideStack (Stack get)
open GuardSave (Bank CPU set)
open DeployWords (strict strictEntry)
open ReturnSave (load)
set_option maxRecDepth 16384
set_option maxHeartbeats 750000

def Intact (s : Stack) (sp : Nat) (r : Bank) (m : Stack) : Prop :=
  ∀ i, sp+720 ≤ i → i < sp+816 → m i = GuardPowerCaller.save .strict s sp r i

private theorem kept (s m : Stack) (sp p : Nat)
    (h : ∀ i, sp+720 ≤ i → i < sp+816 → m i = s i)
    (lo : sp+720 ≤ p) (hi : p+16 ≤ sp+816) : load m p = load s p := by
  have word (a : Nat) (a0 : p ≤ a) (a1 : a+8 ≤ p+16) : get m a 8 = get s a 8 := by
    apply List.map_congr_left
    intro j hj
    have b := List.mem_range.mp hj
    exact h _ (by omega) (by omega)
  simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,word]

theorem recovered (s m : Stack) (sp : Nat) (r : Bank) (h : Intact s sp r m) :
    load m (sp+720+80) = (r 29,r 30) ∧ load m (sp+720+64) = (r 20,r 19) ∧
    load m (sp+720+48) = (r 22,r 21) ∧ load m (sp+720+32) = (r 24,r 23) ∧
    load m (sp+720+16) = (r 26,r 25) ∧ load m (sp+720) = (r 28,r 27) := by
  unfold Intact at h
  simp (disch := omega) only [kept _ _ _ _ h,GuardPowerCaller.save,GuardPowerCaller.scratch,
    ReturnSave.stored,ReturnSave.disjoint,and_self]

def closing : List GuardKeyFrame.Op :=
  [.plain (.addSP 31 720),.plain (.ldp 29 30 80),.plain (.ldp 20 19 64),
   .plain (.ldp 22 21 48),.plain (.ldp 24 23 32),.plain (.ldp 26 25 16),
   .post 28 27 96,.plain (.ret 30)]

theorem sites : (strict.drop 493).mapM GuardKeyFrame.decode = some closing := rfl

def reload (last r : Bank) := GuardKeyFrame.reload last (GuardKeyFrame.pairs r)

theorem restored (last r : Bank) :
    reload last r 0 = last 0 ∧ ∀ i, 19 ≤ i → i ≤ 30 → reload last r i = r i := by
  refine ⟨rfl,?_⟩
  intro i lo hi
  have hs : i = 19 ∨ i = 20 ∨ i = 21 ∨ i = 22 ∨ i = 23 ∨ i = 24 ∨
      i = 25 ∨ i = 26 ∨ i = 27 ∨ i = 28 ∨ i = 29 ∨ i = 30 := by omega
  rcases hs with h|h|h|h|h|h|h|h|h|h|h|h <;> subst i <;> rfl

theorem selected {c : Prop} [Decidable c] (hc : c) {α : Type} {x y : α} :
    (if c then x else y) = x := by simp [hc]

private theorem ignored {c : Prop} [Decidable c] (hc : ¬c) {α : Type} {x y : α} :
    (if c then x else y) = y := by simp [hc]

theorem unchanged (last r : Bank) (i : Nat) (h : i < 19 ∨ 30 < i) :
    reload last r i = last i := by
  change set (set (set (set (set (set (set (set (set (set (set (set last
    29 (r 29)) 30 (r 30)) 20 (r 20)) 19 (r 19)) 22 (r 22)) 21 (r 21))
    24 (r 24)) 23 (r 23)) 26 (r 26)) 25 (r 25)) 28 (r 28)) 27 (r 27) i = _
  simp (disch := omega) only [GuardSave.set,ignored]

theorem raw (s : Stack) (r : Bank) (t : CPU) (saved : Intact s t.sp r t.mem) :
    GuardKeyFrame.run t (strict.drop 493) =
      some ⟨t.sp+816,(r 30).toNat,reload t.reg r,t.mem⟩ := by
  obtain ⟨a,b,c,d,e,f⟩ := recovered s t.mem t.sp r saved
  rw [GuardKeyFrame.run,sites]
  simp only [Option.map_some,closing,List.foldl_cons,List.foldl_nil,GuardKeyFrame.step,
    GuardSave.step,↓reduceIte,Nat.add_zero,a,b,c,d,e,f]
  rfl

def run (slide : Nat) (t : CPU) : Option CPU :=
  if t.pc = slide+strictEntry+4*493 then GuardKeyFrame.run t (strict.drop 493) else none

theorem exit (s : Stack) (r : Bank) (slide : Nat) (t : CPU)
    (atExit : t.pc = slide+strictEntry+4*493) (saved : Intact s t.sp r t.mem) :
    run slide t = some ⟨t.sp+816,(r 30).toNat,reload t.reg r,t.mem⟩ := by
  rw [run,selected atExit,raw s r t saved]

/-- Unshifted MOVZ Wd, #imm16. The destination is zero-extended to 64 bits. -/
def movz (w : Nat) : Option (Nat × Nat) :=
  if w/2^21 = 0x52800000/2^21 ∧ w%32 < 31 then some (w%32,w/32%65536) else none

theorem refusalSite : strict[492]?.bind movz = some (0,0) := rfl

def zero (t : CPU) : Option CPU :=
  (strict[492]?.bind movz).map fun arg =>
    {t with reg := set t.reg arg.1 arg.2.toUInt64, pc := t.pc+4}

theorem cleared (t : CPU) :
    zero t = some {t with reg := set t.reg 0 0, pc := t.pc+4} := by
  rw [zero,refusalSite]; rfl

def refuse (slide : Nat) (t : CPU) : Option CPU :=
  if t.pc = slide+strictEntry+4*492 then (zero t).bind (run slide) else none

theorem refused (s : Stack) (r : Bank) (slide : Nat) (t : CPU)
    (atZero : t.pc = slide+strictEntry+4*492) (saved : Intact s t.sp r t.mem) :
    refuse slide t = some ⟨t.sp+816,(r 30).toNat,reload (set t.reg 0 0) r,t.mem⟩ := by
  rw [refuse,selected atZero,cleared,Option.bind_some]
  exact exit s r slide {t with reg := set t.reg 0 0, pc := t.pc+4}
    (by change t.pc+4 = _; rw [atZero]) saved

#print axioms kept
#print axioms recovered
#print axioms sites
#print axioms restored
#print axioms selected
#print axioms ignored
#print axioms unchanged
#print axioms raw
#print axioms exit
#print axioms refusalSite
#print axioms cleared
#print axioms refused
end Fastpq.Security.DeployStrictExit
