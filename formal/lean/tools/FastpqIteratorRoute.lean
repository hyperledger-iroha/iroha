import FastpqIteratorLink
import FastpqIteratorMachine

/-! From the two local compact-bundle loops to separately linked Rust
provider code. The two images have independent slides. Exact symbol
resolution into this provider is an explicit premise. The caller's LR
is the address saved by BL, including on paths that reach the panic stub. -/
namespace Fastpq.Security.IteratorRoute
open Native.Abi (Relation)
open IteratorLink (External Resolver)
open IteratorMachine (Triple Result execute)
set_option maxRecDepth 8192
set_option maxHeartbeats 1400000

def symbol : External → String
  | .next => IteratorImage.nextName
  | .deref => IteratorImage.derefName

def offset : External → Nat
  | .next => 1560
  | .deref => 1728

def index : External → Nat
  | .next => 26
  | .deref => 68

def address (base : Nat) (x : External) := UInt64.ofNat (base+offset x)

theorem identity (x : External) : IteratorLink.name x = symbol x ∧
    offset x = 1456+4*index x ∧ index x < 72 := by
  cases x <;> exact ⟨rfl,rfl,by decide⟩

/-- The range includes the text, the overflow stub and the 24-byte
location object at 16384. Only the two named lookups are constrained. -/
structure Linked (slide : UInt64) (base : Nat) (lookup : Resolver) : Prop where
  caller : Link.NativeLoading.placement slide
  aligned : base%4096 = 0
  room : base+16384+24 ≤ 2^64
  resolves : ∀ x, lookup (symbol x) = some (address base x)

variable {slide : UInt64} {base : Nat} {lookup : Resolver}

/-- Every provider lookup in the interpreter agrees with the address-
based fetch, including lookup failure outside the retained text. -/
theorem reads (base : Nat) (aligned : base%4096 = 0) (i : Nat) :
    IteratorImage.fetch base (base+1456+4*i) = IteratorImage.code[i]? := by
  by_cases hi : i < 72
  · exact IteratorImage.read base i aligned hi
  have beyond : ¬base+1456+4*i < base+1744 := by omega
  have miss : IteratorImage.code[i]? = none :=
    List.getElem?_eq_none (by rw [IteratorImage.total.1]; omega)
  simp [IteratorImage.fetch,guard,beyond,miss]

theorem valid (x : External) (h : Linked slide base lookup) :
    (address base x).toNat = base+1456+4*index x := by
  have room := h.room
  have shape := identity x
  rw [address,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]
  omega

/-- The symbol requested through the rebased helper is the provider's
own label. BL's continuation uses the caller's slide. -/
theorem dispatch (r : Relation) (x : External) (h : Linked slide base lookup) :
    IteratorLink.ask r x slide =
      some (IteratorLink.cell x+slide.toNat,symbol x,IteratorLink.lr r x slide) ∧
    IteratorLink.dispatch r x slide lookup =
      some (address base x,IteratorLink.lr r x slide) := by
  rw [IteratorLink.ask_eq r x slide h.caller,IteratorLink.dispatch_eq r x slide h.caller,
    (identity x).1,h.resolves x]
  exact ⟨rfl,rfl⟩

/-- Derive the program index from the actual target PC. The body
interpreter reads the table characterized by reads. -/
def executeAt (base : Nat) (pc : UInt64) (d : Triple) : Option Result := do
  let _ ← IteratorImage.fetch base pc.toNat
  return execute ((pc.toNat-(base+1456))/4) d

theorem execute_at (x : External) (d : Triple) (h : Linked slide base lookup) :
    executeAt base (address base x) d = some (execute (index x) d) := by
  have present : ∃ w, IteratorImage.code[index x]? = some w := by
    have hi : index x < IteratorImage.code.length := by
      rw [IteratorImage.total.1]
      exact (identity x).2.2
    exact ⟨_,List.getElem?_eq_getElem hi⟩
  obtain ⟨w,hw⟩ := present
  have delta : (base+1456+4*index x-(base+1456))/4 = index x := by omega
  simp only [executeAt,valid x h,reads base h.aligned,hw,delta,bind,Option.bind_some]
  rfl

def invoke (r : Relation) (x : External) (slide : UInt64) (base : Nat)
    (lookup : Resolver) (d : Triple) : Option Result := do
  let (pc,_) ← IteratorLink.dispatch r x slide lookup
  executeAt base pc d

theorem invoke_eq (r : Relation) (x : External) (d : Triple) (h : Linked slide base lookup) :
    invoke r x slide base lookup d = some (execute (index x) d) := by
  simp only [invoke,(dispatch r x h).2,bind,Option.bind_some]
  exact execute_at x d h

theorem missing (r : Relation) (x : External) (d : Triple)
    (hs : Link.NativeLoading.placement slide) (base : Nat) (miss : lookup (symbol x) = none) :
    invoke r x slide base lookup d = none := by
  simp only [invoke,IteratorLink.dispatch_eq r x slide hs lookup,(identity x).1,miss]
  rfl

theorem deref (r : Relation) (d : Triple) (h : Linked slide base lookup) :
    invoke r .deref slide base lookup d = some (.returned d (.word d.middle) (.word d.last)) := by
  rw [invoke_eq r .deref d h]
  exact congrArg some (IteratorMachine.deref d)

theorem next (r : Relation) (d : Triple) (h : Linked slide base lookup) :
    invoke r .next slide base lookup d = some (IteratorMachine.eval
      (.fork (d.first == d.middle) (IteratorMachine.branches d 0)
        (IteratorMachine.branches (IteratorMachine.bump d) d.first))) := by
  rw [invoke_eq r .next d h]
  exact congrArg (fun tree => some (IteratorMachine.eval tree)) (IteratorMachine.expansion d)

def cached (r : Relation) (x : External) (slide : UInt64) (base : Nat)
    (m : IteratorLink.Pointers) (d : Triple) : Option Result := do
  let (pc,_) ← IteratorLink.bound r x slide m
  executeAt base pc d

/-- After either caller installs a binding, either caller enters the
same function without looking the name up again. The other slot keeps
its previous value. -/
theorem cached_eq (r s : Relation) (x y : External) (different : y ≠ x)
    (m : IteratorLink.Pointers) (h : Linked slide base lookup) :
    ∃ m',
      IteratorLink.resolveOnce r x slide lookup m =
        some (m',address base x,IteratorLink.lr r x slide) ∧
      IteratorLink.bound s x slide m' = some (address base x,IteratorLink.lr s x slide) ∧
      IteratorLink.bound s y slide m' = IteratorLink.bound s y slide m ∧
      ∀ d, cached s x slide base m' d = some (execute (index x) d) := by
  have found : lookup (IteratorLink.name x) = some (address base x) := by
    rw [(identity x).1,h.resolves]
  obtain ⟨m',first,warm,other,_⟩ := IteratorLink.resolved r s x y different slide h.caller
    lookup m _ found
  refine ⟨m',first,warm,other,?_⟩
  intro d
  simp only [cached,warm,bind,Option.bind_some]
  exact execute_at x d h

end Fastpq.Security.IteratorRoute
