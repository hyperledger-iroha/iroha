import FastpqDispatchMemcmpCall

/-! The first call pushes two words before entering the resolver. Carry
both operands, the return address and the mapped comparison through
that push and through publication of the lazy slot. The caller supplies
live readable operands outside the helper's 16-byte scratch area.

TODO: refine the binder service to the dyld implementation, including
register restoration and concurrent use of a single slot. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
namespace Fastpq.Security.DispatchMemcmpFrame
open IteratorMapping (Process writable)
open DispatchMemcmpCore (stubPC)
open DispatchMemcmpStub (cold bound scratch Stack branch)
open DispatchMemcmpCall (Image Borrow invoke)
open DispatchMemcmpLayout (hashPC codes)
open DispatchMemcmpProcess (Ready checked)
open DispatchCopy (Bytes)
open DispatchCompare (Kind)
open DispatchMemcmp (Result)
open ImportBinder (Bank)
set_option maxHeartbeats 500000
set_option maxRecDepth 16384
noncomputable section

variable {m : Process} {slide cache sp p q : Nat} {x y : Bytes}

def Clear (sp p : Nat) := p+32 ≤ sp-16 ∨ sp ≤ p

def after (m : Process) (slide cache sp : Nat) :=
  bound (scratch (cold m slide) slide sp) slide cache

theorem readable (s : Stack m slide sp) (r : Borrow m slide x p)
    (away : Clear sp p) (cache : Nat) : Ready (after m slide cache sp) x p := by
  have keep := DispatchMemcmpCall.stable r cache
  refine ⟨keep.1,?_⟩
  intro i hi
  unfold Clear at away
  rw [after,DispatchMemcmpStub.projection s (by omega)]
  exact keep.2 i hi

/-- Neither the stack stores nor the slot write change a read-only byte. -/
theorem preserved (h : Image m slide cache) (s : Stack m slide sp)
    {addr : Nat} {c : IteratorMapping.Cell} (atC : m addr = some c)
    (ro : writable c.perm = false) : after m slide cache sp addr = m addr := by
  have room := s.room
  have sep : addr < sp-16 ∨ sp ≤ addr := by
    apply Classical.byContradiction
    intro wrong
    have writableAt : ∃ d, m addr = some d ∧ writable d.perm = true := by
      by_cases a : addr < sp-16+8
      · obtain ⟨d,atD,yes,_⟩ := s.low (addr-(sp-16)) (by omega)
        rw [Nat.add_sub_of_le (by omega)] at atD
        exact ⟨d,atD,yes⟩
      · obtain ⟨d,atD,yes,_⟩ := s.high (addr-(sp-16+8)) (by omega)
        rw [Nat.add_sub_of_le (by omega)] at atD
        exact ⟨d,atD,yes⟩
    obtain ⟨d,atD,yes⟩ := writableAt
    rw [atC,Option.some.injEq] at atD
    rw [← atD,ro] at yes
    contradiction
  exact (DispatchMemcmpStub.projection s sep).trans (DispatchMemcmpStub.readonly h.stub atC ro)

theorem platform (h : Image m slide cache) (s : Stack m slide sp) :
    DispatchMemcmpLink.Mapped (after m slide cache sp) cache :=
  DispatchMemcmpLink.retained h.platform (fun _ _ atC ro => preserved h s atC ro)

def regs (prior : Bank) (p q lr : Nat) : Bank := fun i =>
  if i = 0 then p else if i = 1 then q else if i = 2 then 32 else if i = 30 then lr else prior i

theorem arguments (m : Process) (slide cache sp : Nat) (prior : Bank) (p q lr : Nat) :
    let c := DispatchMemcmpStub.args m slide cache sp (regs prior p q lr)
    c.reg 0 = p ∧ c.reg 1 = q ∧ c.reg 2 = 32 ∧ c.reg 30 = lr := by
  exact ⟨rfl,rfl,rfl,rfl⟩

def invokeFirst (m : Process) (slide cache sp : Nat) (prior : Bank) (k : Kind)
    (p q : Nat) : Option (Result × Nat) := do
  let before := cold m slide
  let (dst,lr) ← DispatchMemcmpBranches.call before (slide+(hashPC k+16)) 0
  let mem ← DispatchMemcmpStub.run before dst slide cache sp (regs prior p q lr)
  let target ← branch mem dst
  guard (target = DispatchMemcmpLink.entry cache)
  let r ← checked mem cache p q
  return (r,lr)

private theorem chain {α β : Type} {v : Option α} {a : α} {f : α → Option β} {out : Option β}
    (head : v = some a) (tail : f a = out) : v.bind f = out := by rw [head]; exact tail

private theorem finish (a : Option Result) (addr lr : Nat) :
    (do guard (addr = addr); let r ← a; return (r,lr)) =
      a.map (fun r => (r,lr)) := by
  simp only [guard,↓reduceIte,Option.bind_eq_bind,Option.pure_def,Option.bind_some]
  cases a <;> rfl

theorem call (h : Image m slide cache) (s : Stack m slide sp) (prior : Bank) (k : Kind)
    (p q : Nat) : invokeFirst m slide cache sp prior k p q =
      (checked (after m slide cache sp) cache p q).map (fun r => (r,slide+(hashPC k+16)+4)) := by
  let lr := slide+(hashPC k+16)+4
  have hit : DispatchMemcmpBranches.call (cold m slide) (slide+(hashPC k+16)) 0 =
      some (slide+stubPC,lr) :=
    (DispatchMemcmpCall.fetched h true).2 _ (codes k).2.2.2.2.1
  have step := DispatchMemcmpStub.framed h.valid h.stub s (regs prior p q lr)
  have go := DispatchMemcmpStub.framedJump h.valid h.stub s (regs prior p q lr)
  rw [step,Option.bind_some] at go
  unfold invokeFirst
  refine chain hit ?_
  refine chain step ?_
  refine chain go ?_
  exact finish (checked (after m slide cache sp) cache p q) (DispatchMemcmpLink.entry cache) lr

/-- A subsequent call fetches the instruction, stub and slot from
the supplied memory. No setup, rebasing or slot write takes place. -/
def again (m : Process) (slide cache : Nat) (k : Kind) (p q : Nat) :
    Option (Result × Nat) := do
  let (dst,lr) ← DispatchMemcmpBranches.call m (slide+(hashPC k+16)) 0
  let target ← branch m dst
  guard (target = DispatchMemcmpLink.entry cache)
  let r ← checked m cache p q
  return (r,lr)

theorem code (h : Image m slide cache) (s : Stack m slide sp) :
    DispatchMemcmpBranches.Mapped (after m slide cache sp) slide := by
  intro a ha
  have current := h.core a ha
  refine ⟨current.align,current.limit,?_⟩
  intro j hj
  exact (preserved h s (current.cells j hj) (by
    change writable 5 = false
    decide)).trans (current.cells j hj)

theorem later (h : Image m slide cache) (s : Stack m slide sp)
    (k : Kind) (p q : Nat) :
    again (after m slide cache sp) slide cache k p q =
      (checked (after m slide cache sp) cache p q).map (fun r => (r,slide+(hashPC k+16)+4)) := by
  have hit : DispatchMemcmpBranches.call (after m slide cache sp) (slide+(hashPC k+16)) 0 =
      some (slide+stubPC,slide+(hashPC k+16)+4) :=
    DispatchMemcmpBranches.called (code h s) _ (codes k).2.2.2.2.1
  have go := DispatchMemcmpStub.framedJump h.valid h.stub s (fun _ => 0)
  rw [DispatchMemcmpStub.framed h.valid h.stub s,Option.bind_some] at go
  unfold again
  refine chain hit ?_
  refine chain go ?_
  exact finish (checked (after m slide cache sp) cache p q)
    (DispatchMemcmpLink.entry cache) (slide+(hashPC k+16)+4)

/-- The first binding supplies the very memory used by subsequent
calls. A new call may compare other operands through another site. -/
def Reusable (m : Process) (slide cache sp : Nat) (prior : Bank)
    (k : Kind) (p q : Nat) : Prop :=
  let post := after m slide cache sp
  DispatchMemcmpStub.run (cold m slide) (slide+stubPC) slide cache sp
    (regs prior p q (slide+(hashPC k+16)+4)) = some post ∧
  again post slide cache k p q = invokeFirst m slide cache sp prior k p q ∧
  ∀ (next : Kind) (x y : Bytes) (a b : Nat), Ready post x a → Ready post y b →
    ∃ r, again post slide cache next a b = some (r,slide+(hashPC next+16)+4) ∧
      UInt32.ofNat r.x0 = DispatchMemcmp.compare x a y b 32 ∧ DispatchMemcmp.Correct x a y b r

theorem reused (h : Image m slide cache) (s : Stack m slide sp)
    (prior : Bank) (k : Kind) (p q : Nat) : Reusable m slide cache sp prior k p q := by
  refine ⟨DispatchMemcmpStub.framed h.valid h.stub s _,
    (later h s k p q).trans (call h s prior k p q).symm,?_⟩
  intro next x y a b left right
  obtain ⟨r,run,word,ok⟩ := DispatchMemcmpProcess.receipt (platform h s) left right
  rw [later h s,run]
  exact ⟨r,rfl,word,ok⟩

/-- Agreement includes the signed result word, mismatch position and
return PC. It applies equally to repeated calls using the bound slot. -/
theorem agreement (h : Image m slide cache) (s : Stack m slide sp) (prior : Bank)
    (k : Kind) (left : Borrow m slide x p) (right : Borrow m slide y q)
    (a : Clear sp p) (b : Clear sp q) (lazy : Bool) :
    invokeFirst m slide cache sp prior k p q = invoke m slide cache lazy k p q := by
  obtain ⟨r,run,_,ok⟩ := DispatchMemcmpProcess.receipt (platform h s)
    (readable s left a cache) (readable s right b cache)
  obtain ⟨t,out,_,good⟩ := DispatchMemcmpCall.compared h lazy k left right
  rw [call h s,run,out,DispatchMemcmp.unique ok good]
  rfl

#print axioms readable
#print axioms preserved
#print axioms platform
#print axioms code
#print axioms later
#print axioms reused
#print axioms arguments
#print axioms call
#print axioms agreement
end
end Fastpq.Security.DispatchMemcmpFrame
