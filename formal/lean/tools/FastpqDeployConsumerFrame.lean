import FastpqDeployConsumerWords
import FastpqDeployPhysicalLinked

/-! The fixed-width signature adapter reserves 480 bytes and saves
twelve registers in its upper 96 bytes. Every load on return uses the
current memory. Only this saved strip must survive the body. -/
namespace Fastpq.Security.DeployConsumerFrame
open DeployConsumer (words pc entry)
open DeployFile (instructions)
open WideStack (Stack get)
open GuardSave (Bank CPU Op set)
open ReturnSave (load store)
set_option maxRecDepth 18000
set_option maxHeartbeats 480000

def opening : List Op :=
  [.subSP 480,.stp 28 27 384,.stp 26 25 400,.stp 24 23 416,.stp 22 21 432,
   .stp 20 19 448,.stp 29 30 464,.addSP 29 464,
   .mov 22 3,.mov 23 2,.mov 24 1,.mov 25 0,.mov 19 8]

def closing : List Op :=
  [.ldp 29 30 464,.ldp 20 19 448,.ldp 22 21 432,.ldp 24 23 416,
   .ldp 26 25 400,.ldp 28 27 384,.addSP 31 480,.ret 30]

theorem sites :
    ((words.drop 0).take 13).mapM GuardSave.decode = some opening ∧
    ((words.drop 578).take 8).mapM GuardSave.decode = some closing := ⟨rfl,rfl⟩

def enter (m : Stack) (base slide : Nat) (r : Bank) : Option CPU :=
  (instructions m slide (pc slide 0) 13).bind
    (GuardSave.run ⟨base+480,pc slide 0,r,m⟩)

def leave (slide : Nat) (a : CPU) : Option CPU :=
  (instructions a.mem slide a.pc 8).bind (GuardSave.run a)

def active (r : Bank) (base : Nat) : Bank :=
  let a := set r 29 (base+464).toUInt64
  let b := set (set a 22 (r 3)) 23 (r 2)
  set (set (set b 24 (r 1)) 25 (r 0)) 19 (r 8)

def save (m : Stack) (base : Nat) (r : Bank) : Stack :=
  let t := store m (base+384) (r 28,r 27)
  let t := store t (base+400) (r 26,r 25)
  let t := store t (base+416) (r 24,r 23)
  let t := store t (base+432) (r 22,r 21)
  let t := store t (base+448) (r 20,r 19)
  store t (base+464) (r 29,r 30)

def Intact (m : Stack) (base : Nat) (r : Bank) (t : Stack) : Prop :=
  ∀ i, base+384 ≤ i → i < base+480 → t i = save m base r i

variable {m : Stack} {base slide : Nat} {r : Bank} {a : CPU}

theorem entered (f : instructions m slide (pc slide 0) 13 = some ((words.drop 0).take 13))
    (r : Bank) : enter m base slide r = some ⟨base,pc slide 13,active r base,save m base r⟩ := by
  rw [enter,f,Option.bind_some,GuardSave.run,sites.1]
  simp only [Option.map_some,opening,List.foldl_cons,List.foldl_nil,GuardSave.step,
    Nat.add_sub_cancel,↓reduceIte,show (29 : Nat) ≠ 31 by decide]
  rfl

theorem values (r : Bank) (base : Nat) :
    active r base 0 = r 0 ∧ active r base 19 = r 8 ∧ active r base 22 = r 3 ∧
    active r base 23 = r 2 ∧ active r base 24 = r 1 ∧ active r base 25 = r 0 ∧
    active r base 29 = (base+464).toUInt64 := ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

theorem outside (m : Stack) (base : Nat) (r : Bank) (i : Nat)
    (h : i < base+384 ∨ base+480 ≤ i) : save m base r i = m i := by
  simp (disch := simp only [CompactFields.width]; omega) only
    [save,store,ChallengeStack.pair,WideStack.outside]

theorem Intact.read {t : Stack} (h : Intact m base r t) (p : Nat)
    (lo : base+384 ≤ p) (hi : p+16 ≤ base+480) : load t p = load (save m base r) p := by
  have eq (q : Nat) (l : p ≤ q) (u : q+8 ≤ p+16) : get t q 8 = get (save m base r) q 8 := by
    apply List.map_congr_left
    intro i hmem
    have := List.mem_range.mp hmem
    exact h _ (by omega) (by omega)
  simp (disch := omega) only [load,ChallengeStack.word,eq]

def pair (r : Bank) (x y : Nat) (row : ReturnSave.Row) := set (set r x row.1) y row.2

def reload (t : Stack) (base : Nat) (u : Bank) : Bank :=
  let v := pair u 29 30 (load t (base+464))
  let v := pair v 20 19 (load t (base+448))
  let v := pair v 22 21 (load t (base+432))
  let v := pair v 24 23 (load t (base+416))
  let v := pair v 26 25 (load t (base+400))
  pair v 28 27 (load t (base+384))

theorem restored {t : Stack} (h : Intact m base r t) (u : Bank) :
    reload t base u 0 = u 0 ∧ ∀ i, 19 ≤ i → i ≤ 30 → reload t base u i = r i := by
  simp (disch := omega) only [reload,h.read,save,ReturnSave.stored,ReturnSave.disjoint]
  refine ⟨rfl,?_⟩
  intro i lo hi
  have cases : i = 19 ∨ i = 20 ∨ i = 21 ∨ i = 22 ∨ i = 23 ∨ i = 24 ∨
      i = 25 ∨ i = 26 ∨ i = 27 ∨ i = 28 ∨ i = 29 ∨ i = 30 := by omega
  rcases cases with h|h|h|h|h|h|h|h|h|h|h|h <;> subst i <;> rfl

theorem left (pos : a.pc = pc slide 578) (stk : a.sp = base)
    (f : instructions a.mem slide a.pc 8 = some ((words.drop 578).take 8))
    (h : Intact m base r a.mem) :
    ∃ b, leave slide a = some b ∧ b.sp = base+480 ∧ b.pc = (r 30).toNat ∧
      b.mem = a.mem ∧ b.reg 0 = a.reg 0 ∧ ∀ i, 19 ≤ i → i ≤ 30 → b.reg i = r i := by
  rw [pos] at f
  rw [leave,pos,f,Option.bind_some,GuardSave.run,sites.2]
  subst base
  have out := restored h a.reg
  exact ⟨⟨a.sp+480,(reload a.mem a.sp a.reg 30).toNat,reload a.mem a.sp a.reg,a.mem⟩,
    rfl,rfl,congrArg UInt64.toNat (out.2 30 (by decide) (by decide)),rfl,out⟩

#print axioms sites
#print axioms entered
#print axioms values
#print axioms outside
#print axioms Intact.read
#print axioms restored
#print axioms left
end Fastpq.Security.DeployConsumerFrame
