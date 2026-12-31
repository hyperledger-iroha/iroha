import FastpqDeployFileSession
import FastpqDeployDalekBranch

/-! Fetch direct transfers from the loaded Dalek code and the two
validator call sites. The 26-bit immediate is sign extended and added
to the address of the instruction. A BL sets X30, while the final B
in the equality comparison keeps its caller's X30. The return rule
describes a supplied X30 at the epilogue. Saving and restoring that
register across the body is a separate obligation. -/
namespace Fastpq.Security.DeployFlowLinks
open WideStack (Stack)
open DeployFile (Ready fetch)
open DeployMapped (Placement)
open DeployDalekGraph (Fn code entry limit)
open DeployDalekBranch (Edge edges pc placed base text destination expected)
set_option maxRecDepth 24000
set_option maxHeartbeats 450000

private theorem positive {p : Prop} [Decidable p] {α : Type} {x y : α} (h : p) :
    (if p then x else y) = x := by simp [h]

private theorem negative {p : Prop} [Decidable p] {α : Type} {x y : α} (h : ¬ p) :
    (if p then x else y) = y := by simp [h]

def relative (a w : Nat) :=
  let u := 4 * (w % 2^26)
  let offset := if u < 2^27 then u else 2^64 - 2^28 + u
  (a + offset) % 2^64

def transfer (a w : Nat) (lr : UInt64) : Option (Nat × UInt64) :=
  if w / 2^26 = 37 then some (relative a w, (a+4).toUInt64)
  else if w / 2^26 = 5 then some (relative a w, lr)
  else none

def step (m : Stack) (slide a : Nat) (lr : UInt64) :=
  (fetch m slide a).bind fun w => transfer a w lr

def ret (m : Stack) (slide a : Nat) (lr : UInt64) :=
  (fetch m slide a).bind fun w => if w = 0xd65f03c0 then some lr.toNat else none

def lastPC (slide : Nat) (f : Fn) := slide + entry f + 4 * ((code f).length - 1)

def finish (m : Stack) (slide : Nat) : Option (Nat × UInt64) → Option Nat
  | none => none
  | some (a,x) => ret m slide (a + 4 * ((code .blackBox).length - 1)) x

/-- Read only the final transfers. In ctEq the tail branch gives the
base address for the return instruction in blackBox. -/
def epilogue (m : Stack) (slide : Nat) (f : Fn) (lr : UInt64) : Option Nat :=
  if f = .ctEq then finish m slide (step m slide (lastPC slide f) lr)
  else ret m slide (lastPC slide f) lr

variable {disk m : Stack} {slide sp : Nat}

theorem displacement {a dst w : Nat} {bl : Bool}
    (res : DeployDalekBranch.resolves bl a dst w) (bound : dst < 2^64) :
    relative a w = dst := by
  have eq := res.2.2
  simp only [relative]
  split at eq <;> split <;> omega

theorem physical {a dst w : Nat} {bl : Bool} (lr : UInt64)
    (res : DeployDalekBranch.resolves bl a dst w) (bound : dst < 2^64) :
    transfer a w lr = some (dst, if bl then (a+4).toUInt64 else lr) := by
  rw [transfer,displacement res bound,res.2.1]
  cases bl <;> rfl

theorem atIndex (h : Ready disk slide m) (src : Option Fn) {i w : Nat}
    (eq : (text src)[i]? = some w) :
    fetch m slide (slide+base src+4*i) = some w := by
  have here : (base src,text src) ∈ DeployFile.routines := by
    cases src with
    | none => decide
    | some f => exact DeployFile.listed f
  obtain ⟨hi,rfl⟩ := List.getElem?_eq_some_iff.mp eq
  exact h.executable _ _ here _ hi

theorem branch (h : Ready disk slide m) (p : Placement sp slide)
    (e : Edge) (he : e ∈ edges) (lr : UInt64) :
    step m slide (pc (placed slide) e) lr = some (destination (placed slide) e,
      if e.link then (pc (placed slide) e + 4).toUInt64 else lr) ∧
    pc (placed slide) e + 4 < 2^64 ∧ destination (placed slide) e < 2^64 := by
  have g : slide%4096 = 0 := by have := p.page; omega
  have r : slide + limit ≤ 2^64 := by
    have := p.fits
    have : limit ≤ 0x118d08000 := by decide
    omega
  have ok := DeployDalekBranch.target slide g r e he
  refine ⟨?_,ok.1,ok.2.2.2⟩
  have facts := List.all_eq_true.mp DeployDalekBranch.pinned.2.1 e he
  simp only [Bool.and_eq_true] at facts
  have eq : DeployDalekBranch.read e = some (expected e) := by
    obtain ⟨w,hw⟩ := Option.isSome_iff_exists.mp facts.1.1.1
    rw [expected,hw]; rfl
  have atPC : fetch m slide (pc (placed slide) e) = some (expected e) :=
    atIndex h e.source eq
  rw [step,atPC,Option.bind_some]
  exact physical lr ((DeployDalekBranch.correct _ _ _ _).mp
    (DeployDalekBranch.relocated slide g e he)) ok.2.2.2

theorem ordinary (h : Ready disk slide m) (f : Fn) (normal : f ≠ .ctEq) (lr : UInt64) :
    ret m slide (lastPC slide f) lr = some lr.toNat := by
  have last := (DeployDalekGraph.balanced f).2
  rw [negative normal,List.getLast?_eq_getElem?] at last
  have read : fetch m slide (lastPC slide f) = some 0xd65f03c0 :=
    atIndex h (some f) (i := (code f).length - 1) last
  rw [ret,read]; rfl

theorem tail (h : Ready disk slide m) (p : Placement sp slide) (lr : UInt64) :
    step m slide (lastPC slide .ctEq) lr = some (slide + entry .blackBox,lr) := by
  have last := (DeployDalekGraph.balanced .ctEq).2
  rw [positive rfl,List.getLast?_eq_getElem?] at last
  have read : fetch m slide (lastPC slide .ctEq) = some 0x140018d3 :=
    atIndex h (some .ctEq) (i := (code .ctEq).length - 1) last
  have res : DeployDalekBranch.resolves false (lastPC slide .ctEq)
      (slide + entry .blackBox) 0x140018d3 := by
    have left : lastPC slide .ctEq = slide + 0x1000d71f4 + 4*213 := by
      rw [lastPC,show (code .ctEq).length - 1 = 213 by decide]
      rfl
    rw [left,show entry .blackBox = 0x1000dd894 by rfl]
    have := p.page
    refine ⟨by omega,rfl,?_⟩
    rw [positive (by decide)]
  have bound : slide + entry .blackBox < 2^64 := by
    have := p.fits
    rw [show entry .blackBox = 0x1000dd894 by rfl]
    omega
  rw [step,read,Option.bind_some]
  exact physical lr res bound

theorem returns (h : Ready disk slide m) (p : Placement sp slide) (f : Fn) (lr : UInt64) :
    epilogue m slide f lr = some lr.toNat := by
  by_cases eq : f = .ctEq
  · subst f
    rw [epilogue,positive rfl,tail h p,finish]
    exact ordinary h .blackBox (by decide) lr
  · rw [epilogue,negative eq]
    exact ordinary h f eq lr

theorem first (h : Ready disk slide m) (f : Fn) :
    ∃ w, (code f)[0]? = some w ∧ fetch m slide (slide+entry f) = some w := by
  have hi : 0 < (code f).length := by cases f <;> decide
  have eq := List.getElem?_eq_getElem hi
  refine ⟨_,eq,?_⟩
  exact atIndex h (some f) (i := 0) eq

theorem resume (h : Ready disk slide m) (e : Edge) (he : e ∈ edges) (bl : e.link = true) :
    ∃ w, (text e.source)[e.index+1]? = some w ∧
      fetch m slide (pc (placed slide) e+4) = some w := by
  have all : edges.all (fun t => !t.link || decide (t.index+1 < (text t.source).length)) =
      true := by decide +kernel
  have bound := List.all_eq_true.mp all e he
  simp only [bl,Bool.not_true,Bool.false_or,decide_eq_true_eq] at bound
  have eq := List.getElem?_eq_getElem bound
  refine ⟨_,eq,?_⟩
  have pos : pc (placed slide) e + 4 = slide + base e.source + 4 * (e.index+1) :=
    by simp only [pc,placed]; omega
  rw [pos]
  exact atIndex h e.source (i := e.index+1) eq

/-- At every recorded site the physical instruction selects the callee's
first word. Linked transfers give the next word of the caller after RET.
The tail edge instead passes through the original link. -/
def Installed (m : Stack) (slide : Nat) : Prop :=
  ∀ e ∈ edges, ∀ lr : UInt64, ∃ dst x,
    step m slide (pc (placed slide) e) lr = some (dst,x) ∧
    dst = destination (placed slide) e ∧ dst < 2^64 ∧
    (∃ w, (code e.dest)[0]? = some w ∧ fetch m slide dst = some w) ∧
    epilogue m slide e.dest x = some x.toNat ∧
    (if e.link then x.toNat = pc (placed slide) e+4 ∧
      ∃ w, (text e.source)[e.index+1]? = some w ∧ fetch m slide x.toNat = some w
    else x = lr)

theorem links (h : Ready disk slide m) (p : Placement sp slide) : Installed m slide := by
  intro e he lr
  obtain ⟨taken,cap,bound⟩ := branch h p e he lr
  refine ⟨_,_,taken,rfl,bound,first h e.dest,returns h p _ _,?_⟩
  split
  · rename_i bl
    have link : (pc (placed slide) e+4).toUInt64.toNat = pc (placed slide) e+4 :=
      UInt64.toNat_ofNat'.trans (Nat.mod_eq_of_lt cap)
    rw [link]
    exact ⟨rfl,resume h e he bl⟩
  · rfl

#print axioms displacement
#print axioms physical
#print axioms atIndex
#print axioms branch
#print axioms ordinary
#print axioms tail
#print axioms returns
#print axioms first
#print axioms resume
#print axioms links
end Fastpq.Security.DeployFlowLinks
