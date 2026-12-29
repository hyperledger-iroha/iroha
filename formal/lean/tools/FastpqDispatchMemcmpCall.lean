import FastpqDispatchMemcmpLayout
import FastpqDispatchMemcmpStub
import FastpqDispatchMemcmpProcess

/-! Follow the comparison call in one address space. The executable and
shared cache have distinct slides. The only modeled binding write is
the lazy pointer. A missing Option needs its tag alone.

TODO: derive this map and these borrows for the running node, including
concurrent resolution and restoration of the caller by the binder. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
namespace Fastpq.Security.DispatchMemcmpCall
open IteratorMapping (Process fetch readR)
open DispatchMemcmpLayout (hashPC hashCode codes)
open DispatchMemcmpCore (stubPC)
open DispatchMemcmpBranches (sections routes pc)
open DispatchMemcmpStub (cold bound branch)
open DispatchMemcmpProcess (Ready checked)
open DispatchMemcmp (Correct Result)
open DispatchCompare (Kind Rep)
open DispatchCopy (Bytes)
open SourceAdmission (Hash)
noncomputable section
set_option maxHeartbeats 750000
set_option maxRecDepth 16384

structure Image (m : Process) (slide cache : Nat) : Prop where
  valid : DispatchMemcmpStub.Valid slide cache
  core : DispatchMemcmpBranches.Mapped m slide
  stub : DispatchMemcmpStub.Mapped m slide cache
  platform : DispatchMemcmpLink.Mapped m cache

variable {m : Process} {slide cache : Nat} {x y : Bytes} {p q : Nat}

def start (m : Process) (slide cache : Nat) (lazy : Bool) :=
  if lazy then cold m slide else bound m slide cache

theorem preserve (h : Image m slide cache) (lazy : Bool) :
    DispatchMemcmpBranches.Mapped (start m slide cache lazy) slide ∧
    DispatchMemcmpLink.Mapped (bound m slide cache) cache := by
  refine ⟨?_,DispatchMemcmpLink.retained h.platform
    (fun _ _ atP ro => DispatchMemcmpStub.readonly h.stub atP ro)⟩
  intro a ha
  have block := h.core a ha
  refine ⟨block.align,block.limit,?_⟩
  intro j hj
  obtain ⟨_,_,hi,_⟩ := DispatchMemcmpBranches.fit ha
  have sep : slide + a.1 + j < slide + DispatchMemcmpCore.slot := by
    unfold DispatchMemcmpCore.slot; omega
  cases lazy <;> simp [start,cold,bound,IteratorProcess.store,Nat.not_le.mpr sep,block.cells j hj]

/-- Recover every retained word, including the caller windows,
guards, branch islands, stub and two helpers, after slot writes. -/
theorem fetched (h : Image m slide cache) (lazy : Bool) :
    (∀ a ∈ sections, ContextLink.words (start m slide cache lazy) (slide+a.1) a.2.length =
      some a.2) ∧
    (∀ r ∈ routes, DispatchMemcmpBranches.call (start m slide cache lazy)
      (slide+pc r) r.jumps.length = some (slide+r.dest,slide+pc r+4)) := by
  have ready := (preserve h lazy).1
  refine ⟨?_,DispatchMemcmpBranches.called ready⟩
  intro a ha
  apply DispatchMemcmpProcess.assemble
  intro i hi
  rw [List.getElem?_eq_getElem hi]
  exact DispatchMemcmpLink.fetched (ready _ ha) (List.getElem?_eq_getElem hi)
    ((DispatchMemcmpBranches.fit ha).2.2.2 _ (List.getElem_mem hi))

/-- Fetch BL, enter the stub, resolve on first use, then follow the
bound pointer. Carry the link register from BL to the abstract return. -/
def invoke (m : Process) (slide cache : Nat) (lazy : Bool) (k : Kind) (p q : Nat) :
    Option (Result × Nat) := do
  let before := start m slide cache lazy
  let (dst,lr) ← DispatchMemcmpBranches.call before (slide+(hashPC k+16)) 0
  let after ← (if lazy then DispatchMemcmpStub.bind before dst slide cache else some before)
  let target ← branch after dst
  guard (target = DispatchMemcmpLink.entry cache)
  let r ← checked after cache p q
  return (r,lr)

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

private theorem finish (x : Option Result) (lr addr : Nat) :
    (do guard (addr = addr); let r ← x; return (r,lr)) = x.map (fun r => (r,lr)) := by
  simp only [guard,↓reduceIte,Option.bind_eq_bind,Option.pure_def,Option.bind_some]
  cases x <;> rfl

theorem enters (h : Image m slide cache) (lazy : Bool) (k : Kind) (p q : Nat) :
    invoke m slide cache lazy k p q =
      (checked (bound m slide cache) cache p q).map (fun r => (r,slide+(hashPC k+16)+4)) := by
  have hit : DispatchMemcmpBranches.call (start m slide cache lazy)
      (slide+(hashPC k+16)) 0 = some (slide+stubPC,slide+(hashPC k+16)+4) :=
    (fetched h lazy).2 _ (codes k).2.2.2.2.1
  have bind : (if lazy then
      DispatchMemcmpStub.bind (start m slide cache lazy) (slide+stubPC) slide cache
      else some (start m slide cache lazy)) = some (bound m slide cache) := by
    cases lazy
    · rfl
    · exact DispatchMemcmpStub.first h.valid h.stub
  unfold invoke
  refine chain hit ?_
  refine chain bind ?_
  refine chain (DispatchMemcmpStub.hot h.valid h.stub) ?_
  exact finish (checked (bound m slide cache) cache p q) (slide+(hashPC k+16)+4)
    (DispatchMemcmpLink.entry cache)

def Away (slide p n : Nat) : Prop :=
  p+n ≤ slide+DispatchMemcmpCore.slot ∨ slide+DispatchMemcmpCore.slot+8 ≤ p

structure Borrow (m : Process) (slide : Nat) (x : Bytes) (p : Nat) : Prop where
  ready : Ready m x p
  away : Away slide p 32

theorem stable (left : Borrow m slide x p) (cache : Nat) :
    Ready (bound m slide cache) x p := by
  refine ⟨left.ready.1,?_⟩
  intro i hi
  have sep := left.away
  unfold Away at sep
  rw [DispatchMemcmpStub.outside (by omega)]
  exact left.ready.2 i hi

theorem compared (h : Image m slide cache) (lazy : Bool) (k : Kind)
    (left : Borrow m slide x p) (right : Borrow m slide y q) :
    ∃ r, invoke m slide cache lazy k p q = some (r,slide+(hashPC k+16)+4) ∧
      UInt32.ofNat r.x0 = DispatchMemcmp.compare x p y q 32 ∧ Correct x p y q r := by
  obtain ⟨r,out,word,ok⟩ := DispatchMemcmpProcess.receipt (preserve h lazy).2
    (stable left cache) (stable right cache)
  rw [enters h,out]
  exact ⟨r,rfl,word,ok⟩

#print axioms preserve
#print axioms fetched
#print axioms enters
#print axioms stable
#print axioms compared
end
end Fastpq.Security.DispatchMemcmpCall
