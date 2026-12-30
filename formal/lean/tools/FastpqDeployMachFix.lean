import FastpqDeployMachFixBytes
import FastpqDeployMach
import FastpqWideStack
import StreamFacts

/-! Preserve the daemon's executable segment across pointer fixups.
The destination lists come from the three retained dyld streams.
Rebases add the process slide to a little-endian word. Ordinary and lazy
binding may resolve to arbitrary values, even values computed from the
current memory. The frame result also permits repeated or partial traces.
TODO: relate the modeled stores and symbol resolution to the system dyld
implementation, including failure and concurrency. -/
namespace Fastpq.Security.DeployMachFix
set_option maxRecDepth 32768
set_option maxHeartbeats 5000000
open WideStack (Stack get put)
open DecoderRefinement (little writeLE)
open DeployTapeRebase (Code execute interval)
open DeployTapeRebase.Linked (constants part15 pointers)

/-- Find the high byte by binary search. The sentinel test below
rejects inputs wider than this search or missing their high 1. -/
def countBytes : Nat → Nat → Nat
  | 0,_ => 0
  | n+1,x =>
    let high := x >>> (8*2^n)
    if high = 0 then countBytes n x else 2^n + countBytes n high

def width (x : Nat) : Option Nat :=
  let n := countBytes 11 x
  if x >>> (8*n) = 1 then some n else none

def byteLength : Code → Option Nat
  | .block _ x => width x
  | .seq l r => do return (← byteLength l) + (← byteLength r)

/-- Account for the three-byte header, two-byte segment switch and
DONE with its one padding byte, as in DeployTapeRebase.Linked.decode. -/
def rebaseSize : Option Nat := do
  return 3 + (← byteLength constants.code) + 2 + (← byteLength part15.code) + 2

def lazySize : Option Nat := (lazyBytes.mapM width).map List.sum

theorem byteCounts :
    rebaseSize = some 180000 ∧ width eagerBytes = some 344 ∧ lazySize = some 6216 :=
  by decide +kernel

def eager : List Nat :=
  [0x117987c30] ++ (List.range 5).map (fun i => 0x117e88b40+8*i) ++
  (List.range 108).map (fun i => 0x117ed2e78+24*i) ++ [0x117ed3898] ++
  (List.range 9).map (fun i => 0x117e88b68+8*i)

def deferred : List Nat :=
  (List.range 278).map fun i => 0x117e8c000+8*i

theorem eagerRead : ordinary 64 eagerBytes {} = some eager := by decide +kernel
theorem lazyRead : lazyTargets lazyBytes = some deferred := by decide +kernel

theorem bindingRange :
    (eager ++ deferred).all (fun x => decide (fits x ∧ x%8 = 0)) = true := by decide +kernel

structure Plan where
  rebases : List Nat
  binds : List Nat
  later : List Nat

def Plan.targets (p : Plan) := p.rebases ++ (p.binds ++ p.later)

def pinned : Plan := ⟨pointers,eager,deferred⟩

/-- Select the retained file slices by offset and length. Their segment
addresses and writable extents are checked against the parsed commands.
A regenerated slice and the retained bytes must agree in the extractor. -/
def belongs (i : DeployMach.Image) (r a b : Nat) : Bool :=
  i.rebase == (401473536,r) && i.bind == (401653536,a) &&
  i.weakBind == (0,0) && i.lazyBind == (401653880,b) &&
  i.text.vm+i.text.span == 0x117980000 &&
  i.dataConst.vm == 0x117980000 && i.dataConst.vm+i.dataConst.size == 0x117e8c000 &&
  i.data.vm == 0x117e8c000 && i.data.vm+i.data.size == 0x117ee0000 &&
  i.dataConst.initProt == 3 && i.data.initProt == 3

def plan : Option Plan := do
  let i ← DeployMach.parse DeployMach.header
  let r ← rebaseSize
  let a ← width eagerBytes
  let b ← lazySize
  guard (belongs i r a b)
  return ⟨← DeployTapeRebase.Linked.image,← ordinary 64 eagerBytes {},← lazyTargets lazyBytes⟩

theorem scanned : plan = some pinned := by
  obtain ⟨r,a,b⟩ := byteCounts
  simp only [plan,DeployMach.parsed,r,a,b,
    DeployTapeRebase.Linked.decoded,eagerRead,lazyRead]
  rfl

theorem rebase {x : Nat} (h : x ∈ pointers) : fits x := by
  have l : execute constants.code 0x117980000 =
      some (0x117e88b40,constants.addresses) := constants.valid
  have r : execute part15.code 0x117e8c000 =
      some (0x117ed2220,part15.addresses) := part15.valid
  rcases List.mem_append.mp h with a | b
  · have := (interval l).2 x a
    exact .inl ⟨this.1,by omega⟩
  · have := (interval r).2 x b
    exact .inr ⟨this.1,by omega⟩

theorem safe {p : Plan} (ok : plan = some p) {x : Nat} (h : x ∈ p.targets) : fits x := by
  have same := Option.some.inj (ok.symm.trans scanned)
  subst p
  rcases List.mem_append.mp h with a | b
  · exact rebase a
  · exact (of_decide_eq_true (List.all_eq_true.mp bindingRange _ b)).1

theorem placed {p : Plan} (ok : plan = some p) {x slide : Nat} (h : x ∈ p.targets)
    (limit : slide+DeployMach.endVM ≤ 2^64) :
    slide+0x117980000 ≤ slide+x ∧ slide+x+8 ≤ 2^64 := by
  have mem := safe ok h
  change slide+0x118d08000 ≤ 2^64 at limit
  unfold fits at mem
  omega

abbrev Resolver := Nat → Stack → UInt64

def write (slide : Nat) (resolve : Resolver) (m : Stack) (x : Nat) :=
  put m (slide+x) (writeLE 8 (resolve (slide+x) m).toNat)

def trace (slide : Nat) (m : Stack) (resolve : Resolver) (xs : List Nat) :=
  xs.foldl (write slide resolve) m

/-- An arbitrary schedule of pointer stores, even one that revisits
some destinations or stops early, preserves all earlier addresses. -/
theorem unchanged {p : Plan} (ok : plan = some p) (slide : Nat) (m : Stack)
    (resolve : Resolver) {xs : List Nat} (allowed : ∀ x ∈ xs, x ∈ p.targets)
    (i : Nat) (hi : i < slide+0x117980000) : trace slide m resolve xs i = m i := by
  induction xs generalizing m with
  | nil => rfl
  | cons x xs ih =>
    have atX := safe ok (allowed x (List.mem_cons_self ..))
    have rest : ∀ y ∈ xs, y ∈ p.targets :=
      fun y hy => allowed y (List.mem_cons_of_mem _ hy)
    change trace slide (write slide resolve m x) resolve xs i = _
    rw [ih _ rest]
    unfold fits at atX
    exact WideStack.outside _ _ _ i (.inl (by omega))

def relocate (slide : Nat) : Resolver := fun a m =>
  ((little (get m a 8)) + slide).toUInt64

def applyPlan (p : Plan) (slide : Nat) (m : Stack) (resolve : Resolver) :=
  let rebased := trace slide m (relocate slide) p.rebases
  let bound := trace slide rebased resolve p.binds
  trace slide bound resolve p.later

def fixed (slide : Nat) (m : Stack) (resolve : Resolver) : Stack :=
  applyPlan (plan.get (by rw [scanned];rfl)) slide m resolve

theorem text (slide : Nat) (m : Stack) (resolve : Resolver)
    (i : Nat) (hi : i < slide+0x117980000) : fixed slide m resolve i = m i := by
  have eq : plan.get (by rw [scanned];rfl) = pinned := Option.get_of_eq_some _ scanned
  have l : ∀ x ∈ pinned.later, x ∈ pinned.targets :=
    fun x hx => List.mem_append_right _ (List.mem_append_right _ hx)
  have b : ∀ x ∈ pinned.binds, x ∈ pinned.targets :=
    fun x hx => List.mem_append_right _ (List.mem_append_left _ hx)
  have r : ∀ x ∈ pinned.rebases, x ∈ pinned.targets :=
    fun x hx => List.mem_append_left _ hx
  rw [fixed,eq,applyPlan,unchanged scanned _ _ _ l i hi,unchanged scanned _ _ _ b i hi,
    unchanged scanned _ _ _ r i hi]

#print axioms byteCounts
#print axioms eagerRead
#print axioms lazyRead
#print axioms bindingRange
#print axioms scanned
#print axioms rebase
#print axioms safe
#print axioms placed
#print axioms unchanged
#print axioms text
end Fastpq.Security.DeployMachFix
