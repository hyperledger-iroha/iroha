import FastpqDeployNormalStepCall

/-! Entry through the early tag exits or the selected call. The tests
describe bytes at this machine entry. No producer of the checked
transaction or return from either called function is assumed. -/
namespace Fastpq.Security.DeployFlow.Normal.Step
open GuardSave (CPU)
open WideStack (Stack get)
open DeployFile (instructions)
open DeployConsumer (Image)
open Digest (load)
set_option maxHeartbeats 680000
set_option maxRecDepth 24000

def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← beginning s a
  let c ← routes s b
  if c.pc = s+0x105bc709c then decision s c else some c

def Clear (sp p n : Nat) : Prop := p+n ≤ sp-96 ∨ sp ≤ p

structure Room (s : Nat) (a : CPU) : Prop where
  depth : 2736 ≤ a.sp
  fit : a.sp < 2^64
  aligned : a.sp%16 = 0
  off : a.sp ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp-2736
  checkFits : (a.reg 1).toNat+72 ≤ 2^64
  tagFits : (a.reg 2).toNat+140 ≤ 2^64
  txFits : (tx a.mem (a.reg 1).toNat).toNat+472 ≤ 2^64
  checkClear : Clear a.sp (a.reg 1).toNat 72
  tagClear : Clear a.sp ((a.reg 2).toNat+136) 4
  txClear : Clear a.sp ((tx a.mem (a.reg 1).toNat).toNat+464) 8

def verify (a : CPU) : Prop := kind a.mem (a.reg 2).toNat = 1000000000

def direct (a : CPU) : Prop :=
  load a.mem ((a.reg 1).toNat+64) = 0 ∨ single a.mem (a.reg 1).toNat = false

structure Selected (s : Nat) (a b : CPU) : Prop where
  sp : b.sp = a.sp-2736
  mem : b.mem = saved a
  x21 : b.reg 21 = tx a.mem (a.reg 1).toNat
  x22 : b.reg 22 = a.reg 1
  x28 : b.reg 28 = if single a.mem (a.reg 1).toNat then 1 else 0
  other : ¬verify a → b.pc = destination s (kind a.mem (a.reg 2).toNat)
  x23 : verify a → b.reg 23 = load a.mem ((a.reg 1).toNat+64)
  x27 : verify a → b.reg 27 = (b.sp+2168).toUInt64
  normal : verify a → direct a → b.pc = s+0x105bc3b3c ∧
    b.reg 30 = (s+0x105bc734c).toUInt64 ∧ b.reg 0 = (b.sp+2168).toUInt64 ∧
    b.reg 1 = tx a.mem (a.reg 1).toNat
  prepared : verify a → ¬direct a → b.pc = s+0x105bbc890 ∧
    b.reg 30 = (s+0x105bc70b8).toUInt64 ∧ b.reg 8 = (b.sp+2264).toUInt64 ∧
    b.reg 0 = a.reg 1

variable {a : CPU} {s h : Nat} {disk : Stack}

private theorem stable (r : Room s a) :
    let c := (a.reg 1).toNat
    tx (saved a) c = tx a.mem c ∧
    single (saved a) c = single a.mem c ∧
    kind (saved a) (a.reg 2).toNat = kind a.mem (a.reg 2).toNat ∧
    load (saved a) (c+64) = load a.mem (c+64) := by
  let c := (a.reg 1).toNat
  have clean : c+72 ≤ a.sp-96 ∨ a.sp ≤ c := r.checkClear
  have read (p n : Nat) (apart : Clear a.sp p n) : get (saved a) p n = get a.mem p n := by
    apply List.map_congr_left
    intro i hi
    exact outside a _ r.depth (by have := List.mem_range.mp hi;unfold Clear at apart;omega)
  have eq (p : Nat) (apart : Clear a.sp p 8) : load (saved a) p = load a.mem p := by
    unfold load;rw [read _ _ apart]
  have arg : tx (saved a) c = tx a.mem c := eq _ (by unfold Clear;omega)
  refine ⟨arg,?_,?_,eq (c+64) (by unfold Clear;omega)⟩
  · have matchKey : eligible (saved a) c = eligible a.mem c := by
      rw [eligible,eligible,eq c (by unfold Clear;omega),outside a (c+24) r.depth (by omega)]
    rw [single,single,matchKey,arg,eq _ r.txClear]
  · unfold kind word
    rw [read _ _ r.tagClear]

private theorem boundary (s v : Nat) :
    destination s v = s+0x105bc709c ↔ v = 1000000000 := by
  by_cases eq : v = 1000000000
  · subst v;exact iff_of_true rfl rfl
  · unfold destination
    rw [otherwiseBranch eq]
    split <;> omega

theorem executed (ok : check disk = true) (img : Image disk a.mem h s)
    (pos : a.pc = s+entry) (r : Room s a) :
    ∃ b, run s a = some b ∧ Selected s a b ∧ Image disk b.mem h s := by
  have image : Image disk (saved a) h s := by
    refine ⟨img.accepted,img.layout,img.text.afterReturn ?_⟩
    intro i lo hi
    exact outside a i r.depth (by have := r.off;omega)
  have next := fetched ok image
  obtain ⟨b,start,p⟩ := began (s:=s) (by rw [pos];exact (fetched ok img).first) next pos
  obtain ⟨c,route,q⟩ := routed (a:=b) (by rw [p.mem];exact next) p.pc
  obtain ⟨txeq,singleEq,kindEq,loadEq⟩ := stable r
  have mem := q.mem.trans p.mem
  have stk := q.sp.trans p.stack
  have x21 := q.x21.trans (p.x21.trans txeq)
  have x22 := q.x22.trans p.x22
  have x28 := q.x28.trans p.x28
  rw [singleEq] at x28
  have pc := q.pc
  rw [p.mem,p.x19,kindEq] at pc
  have path : c.pc = s+0x105bc709c ↔ verify a := by rw [pc,boundary];rfl
  unfold run
  rw [start,Option.bind_eq_bind,Option.bind_some,route,Option.bind_some]
  by_cases v : verify a
  · have atGate := path.mpr v
    rw [DeployStrictExit.selected atGate]
    obtain ⟨out,go,f⟩ := called (a:=c) (by rw [mem];exact next) atGate
    have ptr : pointer c = load a.mem ((a.reg 1).toNat+64) := by
      rw [pointer,mem,x22,loadEq]
    have choose : fallback c ↔ direct a := by
      rw [fallback,ptr,x28,direct]
      cases single a.mem (a.reg 1).toNat <;> simp
    refine ⟨out,go,⟨f.sp.trans stk,f.mem.trans mem,f.x21.trans x21,f.x22.trans x22,
      f.x28.trans x28,fun bad => False.elim (bad v),fun _ => f.x23.trans ptr,?_,?_,?_⟩,?_⟩
    · intro _
      rw [f.x27,q.x27 atGate,f.sp,q.sp]
    · intro _ yes
      rw [f.sp,← x21]
      exact f.tx (choose.mpr yes)
    · intro _ no
      rw [f.sp,← x22]
      exact f.key (fun y => no (choose.mp y))
    · rw [f.mem,mem];exact image
  · rw [otherwiseBranch (fun y => v (path.mp y))]
    have absurd {P : Prop} : verify a → P := fun z => False.elim (v z)
    exact ⟨c,rfl,⟨stk,mem,x21,x22,x28,fun _ => pc,absurd,absurd,absurd,absurd⟩,
      by rw [mem];exact image⟩

#print axioms executed
end Fastpq.Security.DeployFlow.Normal.Step
