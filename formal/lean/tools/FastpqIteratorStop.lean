import FastpqIteratorFlat

/-! Exhaustion does not touch the data bank outside the 112-byte stack.
Replay the stop path with this stronger postcondition. Its x0 result is
the old stack word at +64. The caller branches only on the null x1. -/
namespace Fastpq.Security.IteratorStop
open IteratorFlat
set_option maxHeartbeats 2800000
set_option maxRecDepth 16384

variable {b sp ptr : Nat}

def Outside (sp : Nat) (old now : Bank) :=
  ∀ k, (k < sp ∨ sp+112 ≤ k) → now k = old k

private theorem readSet (m : Bank) (a v k : Nat) :
    set m a v k = if k = a then v else m k := rfl

@[local simp] private theorem kept (old : Bank) : Outside sp old old := fun _ _ => rfl

@[local simp↓] private theorem stored (old m : Bank) (a x : Nat)
    (inside : sp ≤ a ∧ a < sp+112) : Outside sp old (set m a x) ↔ Outside sp old m := by
  unfold Outside
  apply forall_congr'
  intro k
  apply forall_congr'
  intro hk
  simp only [readSet,show k ≠ a by omega,↓reduceIte]

private theorem done (base : Nat) (post : Post) (p : Nat) (s : State) :
    executes base post [] p s = post p s := rfl

-- Each instruction equation reduces against the retained provider text.
@[local simp] private theorem at0 : op 0 = .sub 31 31 32 := by rfl
@[local simp] private theorem at1 : op 1 = .store 0 31 0 false := by rfl
@[local simp] private theorem at2 : op 2 = .load 8 0 0 false := by rfl
@[local simp] private theorem at3 : op 3 = .store 8 31 8 false := by rfl
@[local simp] private theorem at4 : op 4 = .load 8 0 8 false := by rfl
@[local simp] private theorem at5 : op 5 = .store 8 31 16 false := by rfl
@[local simp] private theorem at6 : op 6 = .jump 1 := by rfl
@[local simp] private theorem at7 : op 7 = .load 8 31 8 false := by rfl
@[local simp] private theorem at8 : op 8 = .load 9 31 16 false := by rfl
@[local simp] private theorem at9 : op 9 = .subReg := by rfl
@[local simp] private theorem at10 : op 10 = .eq 7 := by rfl
@[local simp] private theorem at17 : op 17 = .store 31 31 24 false := by rfl
@[local simp] private theorem at18 : op 18 = .jump 7 := by rfl
@[local simp] private theorem at22 : op 22 = .load 0 31 24 false := by rfl
@[local simp] private theorem at23 : op 23 = .add 31 31 32 := by rfl
@[local simp] private theorem at24 : op 24 = .ret := by rfl
@[local simp] private theorem at25 : op 25 = .jump 67108861 := by rfl
@[local simp] private theorem at26 : op 26 = .sub 31 31 80 := by rfl
@[local simp] private theorem at27 : op 27 = .stp := by rfl
@[local simp] private theorem at28 : op 28 = .add 29 31 64 := by rfl
@[local simp] private theorem at29 : op 29 = .store 0 31 24 false := by rfl
@[local simp] private theorem at30 : op 30 = .call 67108834 := by rfl
@[local simp] private theorem at31 : op 31 = .store 0 29 8 true := by rfl
@[local simp] private theorem at32 : op 32 = .load 8 29 8 true := by rfl
@[local simp] private theorem at33 : op 33 = .subZero := by rfl
@[local simp] private theorem at34 : op 34 = .cset := by rfl
@[local simp] private theorem at35 : op 35 = .tbnz 2 := by rfl
@[local simp] private theorem at36 : op 36 = .jump 14 := by rfl
@[local simp] private theorem at50 : op 50 = .store 31 31 40 false := by rfl
@[local simp] private theorem at51 : op 51 = .jump 1 := by rfl
@[local simp] private theorem at52 : op 52 = .load 0 31 32 false := by rfl
@[local simp] private theorem at53 : op 53 = .load 1 31 40 false := by rfl
@[local simp] private theorem at54 : op 54 = .ldp := by rfl
@[local simp] private theorem at55 : op 55 = .add 31 31 80 := by rfl
@[local simp] private theorem at56 : op 56 = .ret := by rfl

theorem exhausted (a : Placement b sp ptr) (m r : Bank) (endPos : m ptr = m (ptr+8)) :
    executes b (fun ret s => restored r sp ret s ∧ s.reg 0 = m (sp+64) ∧ s.reg 1 = 0 ∧
      triple s.mem ptr = triple m ptr ∧ Outside sp m s.mem) stopPath (pc b 26) (enter m r sp ptr) := by
  have start := a.aligned
  obtain ⟨_,_,_,_,_,_,_⟩ := a
  have a1 (j : Nat) (hj : j < 112) : (ptr = sp+j) = False := by apply eq_false; omega
  have a2 (i j : Nat) (hi : i < 24) (hj : j < 112) : (ptr+i = sp+j) = False := by apply eq_false; omega
  have a3 (i : Nat) (hi : i < 24) : (ptr+i = sp) = False := by apply eq_false; omega
  have a4 (i j : Nat) (hi : i < 24) (hj : j < 112) : (sp+j = ptr+i) = False := by apply eq_false; omega
  have a5 (j : Nat) (hj : j < 112) : (sp+j = ptr) = False := by apply eq_false; omega
  have a6 (i : Nat) (hi : i < 24) : (sp = ptr+i) = False := by apply eq_false; omega
  have a7 : (sp = ptr) = False := by apply eq_false; omega
  have a8 : (ptr = sp) = False := by apply eq_false; omega
  have s96 : (sp+96)%2^64 = sp+96 := Nat.mod_eq_of_lt (by omega)
  have s32 : (sp+32)%2^64 = sp+32 := Nat.mod_eq_of_lt (by omega)
  have s112 : (sp+112)%2^64 = sp+112 := Nat.mod_eq_of_lt (by omega)
  simp (config := {maxSteps := 240000}) (disch := first | decide | omega) [step start,
    stopPath,Op.apply,put,readSet,enter,restored,done,safe,write,IteratorMachine.relative,
    triple, *,Nat.add_assoc]
  <;> omega

end Fastpq.Security.IteratorStop
