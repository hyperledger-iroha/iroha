import FastpqAuthorityGateSteps

/-! The four guards on a key constructor result, before the comparison.
The status error and bad format successors have distinct destinations. -/
namespace Fastpq.Security.AuthorityNative.Gate
open WideStack (Stack)
open GuardSave (CPU)
set_option maxHeartbeats 900000
set_option maxRecDepth 20000

def Valid (a : CPU) : Prop :=
  codeWord a = 0xfffffffffffffffe ∧ kind a = 0 ∧ length a = 33

structure Called (s : Nat) (a b : CPU) : Prop where
  sp : b.sp = a.sp
  mem : b.mem = a.mem
  pc : b.pc = s+0x10f820a48
  lr : b.reg 30 = (s+0x109e31148).toUInt64
  x0 : b.reg 0 = pointer a+1
  x1 : b.reg 1 = a.reg 23
  x2 : b.reg 2 = 32
  x21 : b.reg 21 = pointer a
  x24 : b.reg 24 = 33
  regs : ∀ i, 19 ≤ i → i ≤ 29 → i ≠ 21 → i ≠ 24 → b.reg i = a.reg i

variable {disk : Stack} {s h : Nat} {a : CPU}

theorem called (s : Nat) (v : Valid a) (size : a.reg 22 = 32) : Called s a (final a s) := by
  refine ⟨rfl,rfl,rfl,rfl,rfl,rfl,size,rfl,v.2.2,?_⟩
  intro i lo hi ni nj
  simp only [final,fourth,third,second,first,GuardSave.set,ni,nj,show i ≠ 0 by omega,
    show i ≠ 1 by omega,show i ≠ 2 by omega,show i ≠ 8 by omega,show i ≠ 9 by omega,
    show i ≠ 30 by omega,↓reduceIte]

private theorem stop0 {b : CPU}
    (h0 : block s 3 a = some b) (pc0 : b.pc ≠ s+0x109e31114) :
    run s a = some b := by
  simp only [run,h0, pc0,Option.pure_def,Option.bind_eq_bind,Option.bind_some,ne_eq,not_false_eq_true,↓reduceIte]

private theorem stop1 {b c : CPU}
    (h0 : block s 3 a = some b) (pc0 : b.pc = s+0x109e31114)
    (h1 : block s 2 b = some c) (pc1 : c.pc ≠ s+0x109e3111c) :
    run s a = some c := by
  simp only [run,h0, pc0, h1, pc1,Option.pure_def,Option.bind_eq_bind,Option.bind_some,ne_eq,not_false_eq_true,not_true_eq_false,↓reduceIte]

private theorem stop2 {b c d : CPU}
    (h0 : block s 3 a = some b) (pc0 : b.pc = s+0x109e31114)
    (h1 : block s 2 b = some c) (pc1 : c.pc = s+0x109e3111c)
    (h2 : block s 3 c = some d) (pc2 : d.pc ≠ s+0x109e31128) :
    run s a = some d := by
  simp only [run,h0, pc0, h1, pc1, h2, pc2,Option.pure_def,Option.bind_eq_bind,Option.bind_some,ne_eq,not_false_eq_true,not_true_eq_false,↓reduceIte]

private theorem stop3 {b c d e : CPU}
    (h0 : block s 3 a = some b) (pc0 : b.pc = s+0x109e31114)
    (h1 : block s 2 b = some c) (pc1 : c.pc = s+0x109e3111c)
    (h2 : block s 3 c = some d) (pc2 : d.pc = s+0x109e31128)
    (h3 : block s 4 d = some e) (pc3 : e.pc ≠ s+0x109e31138) :
    run s a = some e := by
  simp only [run,h0, pc0, h1, pc1, h2, pc2, h3, pc3,Option.pure_def,Option.bind_eq_bind,Option.bind_some,ne_eq,not_false_eq_true,not_true_eq_false,↓reduceIte]

private theorem yesAll {b c d e z : CPU}
    (h0 : block s 3 a = some b) (pc0 : b.pc = s+0x109e31114)
    (h1 : block s 2 b = some c) (pc1 : c.pc = s+0x109e3111c)
    (h2 : block s 3 c = some d) (pc2 : d.pc = s+0x109e31128)
    (h3 : block s 4 d = some e) (pc3 : e.pc = s+0x109e31138)
    (h4 : block s 4 e = some z) : run s a = some z := by
  simp only [run,h0, pc0, h1, pc1, h2, pc2, h3, pc3, h4,Option.pure_def,Option.bind_eq_bind,Option.bind_some,ne_eq,not_true_eq_false,↓reduceIte]

private theorem skipped {c : Prop} [Decidable c] (hc : ¬c) {α : Type} {x y : α} :
    (if c then x else y) = y := by simp [hc]

theorem executed (ok : check disk = true) (img : DeployConsumer.Image disk a.mem h s)
    (pc : a.pc = s+0x109e31108) (alg : a.reg 20 = 0) (size : a.reg 22 = 32) :
    ∃ b, run s a = some b ∧ ((Valid a ∧ Called s a b) ∨
      (¬Valid a ∧ (b.pc = s+0x109e311a8 ∨ b.pc = s+0x109e3114c))) := by
  have code := fetched ok img
  have p := status_eq code pc
  by_cases status : codeWord a = 0xfffffffffffffffe
  case neg =>
    rw [skipped status] at p
    have ne : (first a (s+0x109e311a8)).pc ≠ s+0x109e31114 := by change s+0x109e311a8 ≠ _;omega
    refine ⟨first a (s+0x109e311a8),?_,.inr ⟨fun v => status v.1,.inl rfl⟩⟩
    exact stop0 p ne
  rw [DeployStrictExit.selected status] at p
  have q := pair_eq a code
  have yes : (first a (s+0x109e31114)).pc = s+0x109e31114 := rfl
  by_cases empty : length a = 0
  · rw [DeployStrictExit.selected empty] at q
    have ne : (second a (s+0x109e3114c)).pc ≠ s+0x109e3111c := by change s+0x109e3114c ≠ _;omega
    refine ⟨second a (s+0x109e3114c),?_,.inr ⟨fun v => by exact (show (0:UInt64) ≠ 33 by decide) (empty.symm.trans v.2.2),.inr rfl⟩⟩
    exact stop1 p yes q ne
  rw [skipped empty] at q
  have r := kind_eq a code
  have pairPC : (second a (s+0x109e3111c)).pc = s+0x109e3111c := rfl
  by_cases high : 13 ≤ (kind a).toNat
  · rw [DeployStrictExit.selected high] at r
    have ne : (third a (s+0x109e3114c)).pc ≠ s+0x109e31128 := by change s+0x109e3114c ≠ _;omega
    refine ⟨third a (s+0x109e3114c),?_,.inr ⟨fun v => by rw [v.2.1] at high;exact (show ¬13 ≤ (0:UInt8).toNat by decide) high,.inr rfl⟩⟩
    exact stop2 p yes q pairPC r ne
  rw [skipped high] at r
  have t := valid_eq a code alg size
  have tagPC : (third a (s+0x109e31128)).pc = s+0x109e31128 := rfl
  by_cases hit : kind a = 0 ∧ length a = 33
  · rw [DeployStrictExit.selected hit] at t
    have validPC : (fourth a (s+0x109e31138)).pc = s+0x109e31138 := rfl
    refine ⟨_,?_,.inl ⟨⟨status,hit⟩,called s ⟨status,hit⟩ size⟩⟩
    exact yesAll p yes q pairPC r tagPC t validPC (call_eq a code)
  · rw [skipped hit] at t
    have ne : (fourth a (s+0x109e3114c)).pc ≠ s+0x109e31138 := by change s+0x109e3114c ≠ _;omega
    refine ⟨fourth a (s+0x109e3114c),?_,.inr ⟨fun v => hit v.2,.inr rfl⟩⟩
    exact stop3 p yes q pairPC r tagPC t ne

#print axioms called
#print axioms executed
end Fastpq.Security.AuthorityNative.Gate
