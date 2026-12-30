import FastpqDeployStrictBranches

/-! Calling the strict verifier from validate in the deployed image.
SP denotes the bottom of validate's 400-byte frame, hence the stack
pointer presented to strict. An odd W0 takes the direct success return.
An even W0 branches into the diagnostic path at word 9. Its remaining
instructions are outside this module. -/
namespace Fastpq.Security.DeployValidate
open GuardSave (Bank CPU set saved save reload)
open DeployWords (validate validateEntry strictEntry)
open WideStack (Stack)
open DeployStrictExit (decode holds selected)
set_option maxRecDepth 16384
set_option maxHeartbeats 650000

def opening : List GuardSave.Op :=
  [.subSP 400,.stp 20 19 368,.stp 29 30 384,.addSP 29 384,.mov 19 0,.call 252]

/-- Unshifted MOVN Xd, #imm16. -/
def movn (w : Nat) : Option (Nat × UInt64) :=
  if w/2^21 = 0x92800000/2^21 ∧ w%32 < 31 then
    some (w%32,(2^64-1-w/32%65536).toUInt64)
  else none

structure Linked : Prop where
  first : (validate.take 6).mapM GuardSave.decode = some opening
  test : validate[6]?.bind decode = some (.tbz 0 0,3)
  value : validate[7]?.bind movn = some (0,0xffffffffffffffff)
  jump : validate[8]?.bind decode = some (.always,56)
  last : (validate.drop 64).mapM GuardSave.decode = some GuardSave.closing

theorem sites : Linked := ⟨rfl,rfl,rfl,rfl,rfl⟩

def resume (slide : Nat) := slide+validateEntry+4*6

def active (r : Bank) (sp slide : Nat) : Bank :=
  set (set (set r 29 (sp+384).toUInt64) 19 (r 0)) 30 (resume slide).toUInt64

def enter (s : Stack) (sp slide : Nat) (r : Bank) : Option CPU :=
  GuardSave.run ⟨sp+400,slide+validateEntry,r,s⟩ (validate.take 6)

theorem entered (s : Stack) (sp slide : Nat) (r : Bank) :
    enter s sp slide r =
      some ⟨sp,slide+strictEntry,active r sp slide,save s sp (saved r)⟩ := by
  rw [enter,GuardSave.run,sites.first]
  simp only [Option.map_some,opening,List.foldl_cons,List.foldl_nil,GuardSave.step,
    Nat.add_sub_cancel,Nat.add_assoc,↓reduceIte,show (29 : Nat) ≠ 31 by decide]
  rfl

theorem active_link (r : Bank) (sp slide : Nat) (fits : resume slide < 2^64) :
    (active r sp slide 30).toNat = resume slide := by
  change (resume slide).toUInt64.toNat = _
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt fits]

theorem bounds (r : Bank) (sp slide : Nat) (stack : sp+400 < 2^64)
    (code : slide+strictEntry < 2^64) (aligned : (sp+400)%16 = 0) :
    active r sp slide 0 = r 0 ∧ active r sp slide 19 = r 0 ∧ active r sp slide 20 = r 20 ∧
    (active r sp slide 29).toNat = sp+384 ∧ (active r sp slide 30).toNat = resume slide ∧
    sp%16 = 0 ∧ resume slide < 2^64 ∧ slide+validateEntry+4*68 = slide+strictEntry := by
  have fits : resume slide < 2^64 := by
    unfold resume validateEntry; unfold strictEntry at code; omega
  refine ⟨rfl,rfl,rfl,?_,active_link r sp slide fits,by omega,fits,rfl⟩
  change (sp+384).toUInt64.toNat = _
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]

def Intact (s : Stack) (sp : Nat) (r : Bank) (m : Stack) : Prop :=
  ∀ i, sp+368 ≤ i → i < sp+400 → m i = save s sp (saved r) i

def leave (slide : Nat) (t : CPU) : Option CPU :=
  if t.pc = slide+validateEntry+4*64 then GuardSave.run t (validate.drop 64) else none

theorem left (s : Stack) (r : Bank) (slide : Nat) (t : CPU)
    (atExit : t.pc = slide+validateEntry+4*64) (h : Intact s t.sp r t.mem) :
    leave slide t = some ⟨t.sp+400,(r 30).toNat,reload t.reg (saved r),t.mem⟩ := by
  rw [leave,selected atExit,GuardSave.run,sites.last]
  have rest := GuardSave.restore_range s t.sp (saved r) t.mem h
  change some (CPU.mk (t.sp+400) (GuardSave.restore t.mem t.sp).x30.toNat
    (reload t.reg (GuardSave.restore t.mem t.sp)) t.mem) = _
  rw [rest]
  rfl

/-- TBZ and B at words 6 and 8 are independent of NZCV. -/
def jump (i : Nat) (t : CPU) : Option CPU :=
  (validate[i]?.bind decode).map fun arg =>
    {t with pc := t.pc+4*(if holds false t.reg arg.1 then arg.2 else 1)}

theorem accepted (t : CPU) (ok : (t.reg 0).toNat%2 = 1) :
    jump 6 t = some {t with pc := t.pc+4} := by
  rw [jump,sites.test]
  simp only [Option.map_some,holds,Nat.pow_zero,Nat.div_one,ok]
  rfl

theorem diagnostic (slide : Nat) (t : CPU) (atResume : t.pc = resume slide)
    (bad : (t.reg 0).toNat%2 = 0) :
    jump 6 t = some {t with pc := slide+validateEntry+4*9} := by
  rw [jump,sites.test]
  simp only [Option.map_some,holds,Nat.pow_zero,Nat.div_one,bad,atResume]
  rfl

def write (t : CPU) : Option CPU :=
  (validate[7]?.bind movn).map fun arg => {t with pc := t.pc+4,reg := set t.reg arg.1 arg.2}

theorem written (t : CPU) :
    write t = some {t with pc := t.pc+4,reg := set t.reg 0 0xffffffffffffffff} := by
  rw [write,sites.value]; rfl

theorem jumped (t : CPU) :
    jump 8 t = some {t with pc := t.pc+4*56} := by
  rw [jump,sites.jump]; rfl

def suffix (slide : Nat) (u : CPU) : Option CPU :=
  if u.pc = slide+validateEntry+4*7 then (write u).bind (jump 8) else none

theorem onward (slide : Nat) (u : CPU) (pc : u.pc = slide+validateEntry+4*7) :
    suffix slide u =
      some {u with pc := slide+validateEntry+4*64,reg := set u.reg 0 0xffffffffffffffff} := by
  rw [suffix,selected pc,written,Option.bind_some,jumped]
  simp only [pc]


def route (slide : Nat) (t : CPU) : Option CPU :=
  if t.pc = resume slide then (jump 6 t).bind (suffix slide) else none

theorem routed (slide : Nat) (t : CPU) (atResume : t.pc = resume slide)
    (ok : (t.reg 0).toNat%2 = 1) :
    route slide t =
      some {t with pc := slide+validateEntry+4*64,reg := set t.reg 0 0xffffffffffffffff} := by
  have next : t.pc+4 = slide+validateEntry+4*7 := by rw [atResume];rfl
  rw [route,selected atResume,accepted t ok,Option.bind_some]
  exact onward slide {t with pc := t.pc+4} next

def finish (slide : Nat) (t : CPU) : Option CPU :=
  (route slide t).bind (leave slide)

theorem success (s : Stack) (r : Bank) (slide : Nat) (t : CPU)
    (atResume : t.pc = resume slide) (ok : (t.reg 0).toNat%2 = 1)
    (h : Intact s t.sp r t.mem) :
    finish slide t = some ⟨t.sp+400,(r 30).toNat,
      reload (set t.reg 0 0xffffffffffffffff) (saved r),t.mem⟩ := by
  rw [finish,routed slide t atResume ok,Option.bind_some]
  exact left s r slide
    {t with pc := slide+validateEntry+4*64,reg := set t.reg 0 0xffffffffffffffff} rfl h

theorem restored (last r : Bank) :
    let out := reload (set last 0 0xffffffffffffffff) (saved r)
    out 0 = 0xffffffffffffffff ∧ out 19 = r 19 ∧ out 20 = r 20 ∧ out 29 = r 29 ∧
    out 30 = r 30 ∧ ∀ i, 21 ≤ i → i ≤ 28 → out i = last i := by
  refine ⟨rfl,rfl,rfl,rfl,rfl,?_⟩
  intro i lo hi
  have a : i ≠ 0 := by omega
  have b : i ≠ 19 := by omega
  have c : i ≠ 20 := by omega
  have d : i ≠ 29 := by omega
  have e : i ≠ 30 := by omega
  simp only [GuardSave.reload,GuardSave.set,a,b,c,d,e,↓reduceIte]

#print axioms sites
#print axioms entered
#print axioms active_link
#print axioms bounds
#print axioms left
#print axioms accepted
#print axioms diagnostic
#print axioms written
#print axioms jumped
#print axioms onward
#print axioms routed
#print axioms success
#print axioms restored
end Fastpq.Security.DeployValidate
