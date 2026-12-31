import FastpqDeployMachFix
import FastpqAffineFrame

/-! Follow the first DATA rebase run and the ordinary binder stores.
Read the lazy pointers before any delayed call. The bound on the earlier
segment is independent of the size of its pointer list. -/
namespace Fastpq.Security.DeployBind
open WideStack (Stack get)
open DecoderRefinement (little writeLE)
open DeployMachFix (Plan Resolver plan scanned pinned relocate trace write eager deferred)
open DeployTapeRebase (execute writes interval span bounded)
open DeployTapeRebase.Linked (bytes15_0 span15_0 part15 constants)
set_option maxRecDepth 32768
set_option maxHeartbeats 2500000

/-- Memory after all rebases and eager binds, before lazy symbol resolution. -/
def before (p : Plan) (slide : Nat) (m : Stack) (resolve : Resolver) :=
  trace slide (trace slide m (relocate slide) p.rebases) resolve p.binds

def slot (i : Nat) := 0x117e8c000 + 8*i

private def remainder := writes 250 (bytes15_0 / 16777216) 0x117e8c8b0

/-- The first opcode is REBASE_OPCODE_DO_REBASE_ULEB_TIMES with
count 278. The rest of this segment starts above the entire run. -/
private theorem leading : part15.addresses = deferred ++ remainder ∧
    ∀ x ∈ remainder, 0x117e8c8b0 ≤ x := by
  have tail : span 250 (bytes15_0 / 16777216) 0x117e8c8b0 = some 0x117ed2220 := span15_0
  refine ⟨?_,fun x hx => ((bounded tail).2 x hx).1⟩
  change ((List.range 278).map fun i => 0x117e8c000+i*8) ++ remainder = _
  unfold deferred
  exact congrArg (fun xs => xs ++ remainder)
    (List.map_congr_left fun i _ => by rw [Nat.mul_comm])

private theorem joined (slide : Nat) (m : Stack) (f : Resolver) (xs ys : List Nat) :
    trace slide m f (xs ++ ys) = trace slide (trace slide m f xs) f ys :=
  List.foldl_append

private theorem kept (slide : Nat) (m : Stack) (f : Resolver) (a : Nat)
    {xs : List Nat} (away : ∀ x ∈ xs, x+8 ≤ a ∨ a+8 ≤ x) :
    get (trace slide m f xs) (slide+a) 8 = get m (slide+a) 8 := by
  induction xs generalizing m with
  | nil => rfl
  | cons x xs ih =>
    have sep := away x (List.mem_cons_self ..)
    change get (trace slide (write slide f m x) f xs) _ _ = _
    rw [ih _ (fun y hy => away y (List.mem_cons_of_mem _ hy))]
    exact AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];omega)

private theorem written (slide : Nat) (m : Stack) (f : Resolver) (a : Nat)
    {xs : List Nat} (away : ∀ x ∈ xs, x+8 ≤ a ∨ a+8 ≤ x) :
    get (trace slide m f (a::xs)) (slide+a) 8 =
      writeLE 8 (f (slide+a) m).toNat := by
  rw [show trace slide m f (a::xs) = trace slide (write slide f m a) f xs from rfl,
    kept _ _ _ _ away]
  exact AffineFrame.read _ _ _ _ (CompactFields.width ..)

private def run (n : Nat) := (List.range n).map slot

private theorem lower (slide : Nat) (m : Stack) (f : Resolver) (n i : Nat) (bound : n ≤ i) :
    get (trace slide m f (run n)) (slide+slot i) 8 = get m (slide+slot i) 8 := by
  apply kept
  intro x hx
  obtain ⟨j,hj,rfl⟩ := List.mem_map.mp hx
  have := List.mem_range.mp hj
  unfold slot
  omega

private theorem through (slide : Nat) (m : Stack) (f : Resolver) (n i : Nat) (bound : i < n) :
    get (trace slide m f (run n)) (slide+slot i) 8 =
      writeLE 8 (f (slide+slot i) (trace slide m f (run i))).toNat := by
  have split : run n = run i ++ slot i :: ((List.range (n-i-1)).map fun j => slot (i+(j+1))) := by
    unfold run
    conv => lhs; rw [show n = i + ((n-i-1)+1) by omega, List.range_add,
      List.range_succ_eq_map,List.map_cons,List.map_append,List.map_cons]
    simp only [List.map_map,Function.comp_def,Nat.add_zero]
  rw [split,joined]
  apply written
  intro x hx
  obtain ⟨j,_,rfl⟩ := List.mem_map.mp hx
  unfold slot;omega

private theorem eagerGap :
    ∀ x ∈ eager, x+8 ≤ 0x117e8c000 ∨ 0x117e8c8b0 ≤ x := by decide +kernel

private theorem rebase (slide : Nat) (m : Stack) (resolve : Resolver)
    (i : Nat) (hi : i < 278) :
    get (before pinned slide m resolve) (slide+slot i) 8 =
      writeLE 8 ((little (get m (slide+slot i) 8) + slide).toUInt64.toNat) := by
  have left : execute constants.code 0x117980000 =
      some (0x117e88b40,constants.addresses) := constants.valid
  have low : 0x117e8c000 ≤ slot i := by unfold slot;omega
  have high : slot i+8 ≤ 0x117e8c8b0 := by unfold slot;omega
  have one : ∀ x ∈ constants.addresses, x+8 ≤ slot i ∨ slot i+8 ≤ x := by
    intro x hx
    have := (interval left).2 x hx
    omega
  have two : ∀ x ∈ remainder, x+8 ≤ slot i ∨ slot i+8 ≤ x := by
    intro x hx
    have := leading.2 x hx
    omega
  have three : ∀ x ∈ eager, x+8 ≤ slot i ∨ slot i+8 ≤ x := by
    intro x hx
    have := eagerGap x hx
    omega
  change get (trace slide (trace slide m (relocate slide)
    (constants.addresses ++ part15.addresses)) resolve eager) _ _ = _
  rw [kept _ _ _ _ three,leading.1,joined,joined,kept _ _ _ _ two,
    show deferred = run 278 from rfl,through _ _ _ _ i hi,relocate,
    lower _ _ _ _ _ (Nat.le_refl _),kept _ _ _ _ one]

theorem helpers {p : Plan} (ok : plan = some p) (slide : Nat) (m : Stack) (resolve : Resolver)
    (fits : slide+DeployMach.endVM ≤ 2^64)
    (hz : get m (slide+0x117e8c288) 8 = writeLE 8 0x11209e860)
    (hc : get m (slide+0x117e8c4f0) 8 = writeLE 8 0x11209ebfc) :
    get (before p slide m resolve) (slide+0x117e8c288) 8 = writeLE 8 (slide+0x11209e860) ∧
    get (before p slide m resolve) (slide+0x117e8c4f0) 8 = writeLE 8 (slide+0x11209ebfc) := by
  have eq := Option.some.inj (ok.symm.trans scanned)
  subst p
  change slide+0x118d08000 ≤ 2^64 at fits
  have z := rebase slide m resolve 81 (by decide)
  have c := rebase slide m resolve 158 (by decide)
  rw [show slot 81 = 0x117e8c288 from rfl,hz,CompactFields.little_write _ _ (by decide),
    Nat.add_comm 0x11209e860 slide,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)] at z
  rw [show slot 158 = 0x117e8c4f0 from rfl,hc,CompactFields.little_write _ _ (by decide),
    Nat.add_comm 0x11209ebfc slide,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)] at c
  exact ⟨z,c⟩

private theorem binderStore (slide : Nat) (m : Stack) (resolve : Resolver) :
    get (trace slide m resolve eager) (slide+0x117e88b88) 8 =
      writeLE 8 (resolve (slide+0x117e88b88) (trace slide m resolve (eager.take 119))).toNat := by
  have atIndex : eager.drop 119 = 0x117e88b88 :: eager.drop 120 := by decide +kernel
  have apart : ∀ x ∈ eager.drop 120, x+8 ≤ 0x117e88b88 ∨ 0x117e88b88+8 ≤ x := by decide +kernel
  conv => lhs; rw [← List.take_append_drop 119 eager,atIndex,joined,written _ _ _ _ apart]

/-- The resolver sees the already rebased image and the effects of the
first 119 eager stores. Subsequent eager stores leave the binder intact. -/
theorem binderValue {p : Plan} (ok : plan = some p) (slide : Nat) (m : Stack)
    (resolve : Resolver) :
    get (before p slide m resolve) (slide+0x117e88b88) 8 =
      writeLE 8 (resolve (slide+0x117e88b88)
        (trace slide (trace slide m (relocate slide) p.rebases) resolve (p.binds.take 119))).toNat := by
  have eq := Option.some.inj (ok.symm.trans scanned)
  subst p
  exact binderStore slide (trace slide m (relocate slide) pinned.rebases) resolve

private theorem prefixRun (n : Nat) : deferred.take n = run (min n 278) := by
  rw [show deferred = (List.range 278).map slot from rfl,← List.map_take,List.take_range]
  rfl

/-- File-order lazy binding. At index i the resolver reads all preceding
writes. Prefixes ending before this slot leave its original bytes intact. -/
theorem delayedValue {p : Plan} (ok : plan = some p) (slide : Nat) (m : Stack)
    (resolve : Resolver) (n i : Nat) (hi : i < 278) :
    get (trace slide m resolve (p.later.take n)) (slide+slot i) 8 =
      if i < n then writeLE 8 (resolve (slide+slot i)
        (trace slide m resolve (p.later.take i))).toNat else get m (slide+slot i) 8 := by
  have eq := Option.some.inj (ok.symm.trans scanned)
  have same : p.later = deferred := by rw [eq];rfl
  rw [same,prefixRun,prefixRun,Nat.min_eq_left (Nat.le_of_lt hi)]
  split
  · exact through _ _ _ _ _ (by omega)
  · exact lower _ _ _ _ _ (by omega)

/-- The common binder survives every sequence of deferred destinations,
including repeated or skipped lazy writes. -/
theorem binderKept {p : Plan} (ok : plan = some p) (slide : Nat) (m : Stack)
    (resolve : Resolver) {xs : List Nat} (allowed : ∀ x ∈ xs, x ∈ p.later) :
    get (trace slide m resolve xs) (slide+0x117e88b88) 8 = get m (slide+0x117e88b88) 8 := by
  have eq := Option.some.inj (ok.symm.trans scanned)
  apply kept
  intro x hx
  have hit := allowed x hx
  rw [eq] at hit
  change x ∈ (List.range 278).map slot at hit
  obtain ⟨j,_,rfl⟩ := List.mem_map.mp hit
  unfold slot;omega

#print axioms helpers
#print axioms binderValue
#print axioms delayedValue
#print axioms binderKept
end Fastpq.Security.DeployBind
