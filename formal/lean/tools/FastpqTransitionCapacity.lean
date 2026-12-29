import FastpqTransitionMaterial

/-! Work ceilings in materialize.rs::TransferSmtBuildLimits and
materialize/funded_tree.rs::counts and preflight on a 64-bit target.
The counters count occupied levels, emitted siblings and internal hashes.
The 33 fixed pad hashes are outside the node-hash counter. Allocation
layouts, pool ownership, and allocation failures are separate checks. -/
namespace Fastpq.Security.TransitionCapacity
open FundedTape (Tape Result prepare keys)
open FundedDictionary (ordered locate)
open TransitionMaterial (Made)
set_option maxHeartbeats 1300000
set_option maxRecDepth 8192

structure Limits where
  updates : UInt64
  uniqueKeys : UInt64
  retainedNodes : UInt64
  siblingHashes : UInt64
  nodeHashes : UInt64
  deriving DecidableEq

structure Work where
  updates : Nat
  uniqueKeys : Nat
  retainedNodes : Nat
  siblingHashes : Nat
  nodeHashes : Nat
  deriving DecidableEq

def checked (n : Nat) := if n < 2^64 then some n else none

theorem checked_iff {n k} : checked n = some k ↔ n < 2^64 ∧ n = k := by
  unfold checked
  split <;> simp [*]

def forUpdates (n : UInt64) : Option Limits := do
  let nodes ← checked (n.toNat * 33)
  let siblings ← checked (n.toNat * 32)
  let hashes ← checked (n.toNat * 64)
  return ⟨n,n,nodes.toUInt64,siblings.toUInt64,hashes.toUInt64⟩

theorem derived_iff {n : UInt64} {l : Limits} : forUpdates n = some l ↔
    n.toNat * 64 < 2^64 ∧ l = ⟨n,n,(n.toNat * 33).toUInt64,
      (n.toNat * 32).toUInt64,(n.toNat * 64).toUInt64⟩ := by
  simp only [forUpdates,Option.bind_eq_bind,Option.pure_def,Option.bind_eq_some_iff,
    checked_iff,Option.some.injEq]
  constructor
  · rintro ⟨_,⟨_,rfl⟩,_,⟨_,rfl⟩,_,⟨ok,rfl⟩,rfl⟩
    exact ⟨ok,rfl⟩
  · rintro ⟨bound,rfl⟩
    exact ⟨_,⟨by omega,rfl⟩,_,⟨by omega,rfl⟩,_,⟨bound,rfl⟩,rfl⟩

theorem overflow (n : UInt64) : forUpdates n = none ↔ 2^64 ≤ n.toNat * 64 := by
  cases h : forUpdates n with
  | none =>
    simp only [true_iff]
    by_cases fit : n.toNat * 64 < 2^64
    · have yes := derived_iff.mpr (And.intro fit rfl)
      rw [h] at yes
      contradiction
    · omega
  | some l =>
    have := (derived_iff.mp h).1
    simp only [reduceCtorEq,false_iff]
    omega

def counts (l : Limits) (n k : Nat) : Option Nat := do
  if n > l.updates.toNat then none else
  if k > l.uniqueKeys.toNat then none else
  if k > l.retainedNodes.toNat then none else
  if n % 2 ≠ 0 ∨ ¬(n = 0 ↔ k = 0) then none else
    let siblings ← checked (n * 32)
    if siblings > l.siblingHashes.toNat then none else some siblings

def Counted (l : Limits) (n k : Nat) : Prop :=
  n ≤ l.updates.toNat ∧ k ≤ l.uniqueKeys.toNat ∧ k ≤ l.retainedNodes.toNat ∧
  n % 2 = 0 ∧ (n = 0 ↔ k = 0) ∧ n * 32 ≤ l.siblingHashes.toNat

theorem counts_iff {l n k s} : counts l n k = some s ↔ Counted l n k ∧ s = n * 32 := by
  unfold counts Counted
  split
  · simp only [reduceCtorEq,false_iff];omega
  split
  · simp only [reduceCtorEq,false_iff];omega
  split
  · simp only [reduceCtorEq,false_iff];omega
  split
  · simp only [reduceCtorEq,false_iff];omega
  rw [Option.bind_eq_bind,Option.bind_eq_some_iff]
  constructor
  · rintro ⟨v,h,ok⟩
    obtain ⟨_,rfl⟩ := checked_iff.mp h
    split at ok
    · contradiction
    · cases ok;omega
  · rintro ⟨good,rfl⟩
    have := l.siblingHashes.toNat_lt
    refine ⟨_,checked_iff.mpr ⟨by omega,rfl⟩,?_⟩
    split
    · omega
    · rfl

def sorted (ps : List UInt32) := ps.mergeSort (fun a b => decide (a.toNat ≤ b.toNat))

def windows : List UInt32 → Bool
  | [] | [_] => true
  | a::b::ps => a != b && windows (b::ps)

private theorem ordered_paths (ps : List UInt32) :
    (sorted ps).Pairwise (fun a b => a.toNat ≤ b.toNat) := by
  have h := List.pairwise_mergeSort (le := fun a b : UInt32 => decide (a.toNat ≤ b.toNat))
    (by intros; simp only [decide_eq_true_eq] at *;omega)
    (by intros;simp only [Bool.or_eq_true,decide_eq_true_eq];omega) ps
  simpa only [decide_eq_true_eq,sorted] using h

private theorem adjacent {ps : List UInt32}
    (order : ps.Pairwise (fun a b => a.toNat ≤ b.toNat)) : windows ps = true ↔ ps.Nodup := by
  induction ps with
  | nil => simp [windows]
  | cons a ps ih =>
    cases ps with
    | nil => simp [windows]
    | cons b ps =>
      obtain ⟨first,tail⟩ := List.pairwise_cons.mp order
      have le := first b List.mem_cons_self
      rw [windows,Bool.and_eq_true,bne_iff_ne,ih tail,List.nodup_cons (a := a)]
      constructor
      · rintro ⟨ne,nd⟩
        refine ⟨fun mem => ?_,nd⟩
        rcases List.mem_cons.mp mem with eq|mem
        · exact ne eq
        have ge := (List.pairwise_cons.mp tail).1 _ mem
        exact ne (UInt32.toNat_inj.mp (Nat.le_antisymm le ge))
      · rintro ⟨absent,nd⟩
        exact ⟨fun eq => absent (by simp [eq]),nd⟩

theorem windows_iff (ps : List UInt32) : windows (sorted ps) = true ↔ ps.Nodup :=
  (adjacent (ordered_paths ps)).trans (List.mergeSort_perm ps _).nodup_iff

/-- Level 32 shifts in a widened word and always visits parent zero. -/
def parent (p : UInt32) (level : Nat) := p.toNat >>> level

theorem parent_root (p : UInt32) : parent p 32 = 0 :=
  (Nat.shiftRight_eq_div_pow ..).trans (Nat.div_eq_of_lt p.toNat_lt)

def runs (level : Nat) (prev : Option Nat) : List UInt32 → List Nat
  | [] => []
  | p::ps =>
    let x := parent p level
    if prev = some x then runs level prev ps else x :: runs level (some x) ps

def events (ps : List UInt32) := (List.range 33).flatMap fun j => runs j none ps
def nodes (ps : List UInt32) := (events (sorted ps)).length

theorem runs_le (ps : List UInt32) (j : Nat) (prev : Option Nat) :
    (runs j prev ps).length ≤ ps.length := by
  induction ps generalizing prev with
  | nil => exact Nat.le_refl _
  | cons x xs ih =>
    rw [runs,List.length_cons]
    split
    · exact Nat.le.step (ih _)
    · exact Nat.succ_le_succ (ih _)

private theorem zero_runs {ps : List UInt32} (nd : ps.Nodup) (prev : Option Nat)
    (fresh : ∀ q ∈ ps, prev ≠ some q.toNat) : runs 0 prev ps = ps.map UInt32.toNat := by
  induction ps generalizing prev with
  | nil => rfl
  | cons x xs ih =>
    obtain ⟨notin,tail⟩ := List.nodup_cons.mp nd
    rw [runs,List.map_cons]
    have absent := fresh x List.mem_cons_self
    simp only [parent,Nat.shiftRight_zero,absent,↓reduceIte]
    refine congrArg (List.cons _) (ih tail _ ?_)
    intro q mem eq
    have same := UInt32.toNat_inj.mp (Option.some.inj eq)
    exact notin (same.symm ▸ mem)

private theorem bounded_levels (ps : List UInt32) (js : List Nat) :
    (js.flatMap fun j => runs j none ps).length ≤ js.length * ps.length := by
  induction js with
  | nil => simp
  | cons j js ih =>
    rw [List.flatMap_cons,List.length_append,List.length_cons,Nat.succ_mul,Nat.add_comm]
    exact Nat.add_le_add ih (runs_le ps j none)

theorem node_bounds {ps : List UInt32} (nd : ps.Nodup) :
    ps.length ≤ nodes ps ∧ nodes ps ≤ 33 * ps.length := by
  have distinct : (sorted ps).Nodup := (List.mergeSort_perm ps _).nodup_iff.mpr nd
  have len : (sorted ps).length = ps.length := List.length_mergeSort _
  constructor
  · rw [nodes,events,List.range_succ_eq_map,List.flatMap_cons,List.length_append,
      zero_runs distinct none (by simp),List.length_map,len]
    exact Nat.le_add_right _ _
  · have all := bounded_levels (sorted ps) (List.range 33)
    rw [List.length_range,len] at all
    exact all

/-- One checked increment for each new parent in the sorted level scan.
There is no charge for another key having that same parent. -/
def tally (limit : UInt64) (n : Nat) : List Nat → Option Nat
  | [] => some n
  | _ :: xs => do
    let next ← checked (n + 1)
    if next > limit.toNat then none else tally limit next xs

theorem tally_iff {limit n xs out} (start : n ≤ UInt64.toNat limit) :
    tally limit n xs = some out ↔ n + xs.length ≤ limit.toNat ∧ out = n + xs.length := by
  induction xs generalizing n with
  | nil => simp [tally,start,eq_comm]
  | cons x xs ih =>
    rw [tally,Option.bind_eq_bind,Option.bind_eq_some_iff,List.length_cons]
    constructor
    · rintro ⟨v,check,h⟩
      obtain ⟨_,rfl⟩ := checked_iff.mp check
      split at h
      · contradiction
      have := (ih (n := n+1) (by omega)).mp h
      omega
    · rintro ⟨bound,eq⟩
      have := limit.toNat_lt
      refine ⟨_,checked_iff.mpr ⟨by omega,rfl⟩,?_⟩
      split
      · omega
      · exact (ih (by omega)).mpr (by omega)

def preflight (l : Limits) (pairs rows : Nat) (paths : List UInt32) : Option Work := do
  let n ← checked (pairs * 2)
  let siblings ← counts l n paths.length
  if n ≠ rows then none else
    let sortedPaths := sorted paths
    if !windows sortedPaths then none else
      let retained ← tally l.retainedNodes 0 (events sortedPaths)
      let hashes ← checked (retained - paths.length + siblings)
      if hashes > l.nodeHashes.toNat then none else
        some ⟨n,paths.length,retained,siblings,hashes⟩

def measure (pairs : Nat) (ps : List UInt32) : Work :=
  ⟨pairs * 2,ps.length,nodes ps,pairs * 2 * 32,nodes ps - ps.length + pairs * 2 * 32⟩

def Allowed (l : Limits) (pairs rows : Nat) (ps : List UInt32) : Prop :=
  Counted l (pairs * 2) ps.length ∧ pairs * 2 = rows ∧ ps.Nodup ∧
    nodes ps ≤ l.retainedNodes.toNat ∧
    nodes ps - ps.length + pairs * 2 * 32 ≤ l.nodeHashes.toNat

theorem preflight_iff {l pairs rows ps w} :
    preflight l pairs rows ps = some w ↔ Allowed l pairs rows ps ∧ w = measure pairs ps := by
  unfold preflight
  constructor
  · intro ok
    obtain ⟨_,inc,ok⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨_,rfl⟩ := checked_iff.mp inc
    obtain ⟨_,limits,ok⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨counted,rfl⟩ := counts_iff.mp limits
    split at ok
    · contradiction
    rename_i len
    dsimp only at ok
    split at ok
    · contradiction
    rename_i unique
    have nd := (windows_iff ps).mp (by simpa using unique)
    obtain ⟨retained,tallied,ok⟩ := Option.bind_eq_some_iff.mp ok
    have actual : nodes ps ≤ l.retainedNodes.toNat ∧ retained = nodes ps := by
      simpa only [Nat.zero_add,nodes] using (tally_iff (Nat.zero_le _)).mp tallied
    obtain ⟨fit,rfl⟩ := actual
    obtain ⟨_,safe,ok⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨_,rfl⟩ := checked_iff.mp safe
    split at ok
    · contradiction
    rename_i hashes
    cases ok
    exact ⟨⟨counted,by omega,nd,fit,Nat.le_of_not_gt hashes⟩,rfl⟩
  · rintro ⟨⟨counted,len,nd,fit,hashes⟩,rfl⟩
    have size := Nat.lt_of_le_of_lt counted.1 l.updates.toNat_lt
    have total := Nat.lt_of_le_of_lt hashes l.nodeHashes.toNat_lt
    have scanned : tally l.retainedNodes 0 (events (sorted ps)) = some (nodes ps) :=
      (tally_iff (Nat.zero_le _)).mpr (by simpa only [Nat.zero_add,nodes,and_true] using fit)
    have inc := checked_iff.mpr ⟨size,rfl⟩
    have charge := counts_iff.mpr ⟨counted,rfl⟩
    have safe := checked_iff.mpr ⟨total,rfl⟩
    have unique := (windows_iff ps).mpr nd
    have neq : ¬ pairs * 2 ≠ rows := fun h => h len
    have allowed := Nat.not_lt_of_ge hashes
    simp only [inc,Option.bind_eq_bind,Option.bind_some,charge,neq,unique,Bool.not_true,
      Bool.false_eq_true,↓reduceIte,scanned,safe,allowed,measure]

theorem refused {l pairs rows ps} : preflight l pairs rows ps = none ↔ ¬Allowed l pairs rows ps := by
  cases ok : preflight l pairs rows ps with
  | some w => simp [(preflight_iff.mp ok).1]
  | none =>
    exact ⟨fun _ allowed => by
      have someWork := preflight_iff.mpr ⟨allowed,rfl⟩
      rw [ok] at someWork
      contradiction,fun _ => rfl⟩

/-- The sorted unique dictionary is the public key table. Here we take
its assigned paths, before the independent numeric path sort. -/
def paths (t : Tape) (o : Result) := (ordered (keys t)).filterMap (locate o.table)

private theorem packed {α β : Type} (xs : List α) (f : α → Option β)
    (full : ∀ a ∈ xs, (f a).isSome = true) : (xs.filterMap f).length = xs.length := by
  induction xs with
  | nil => rfl
  | cons a xs ih =>
    obtain ⟨_,found⟩ := Option.isSome_iff_exists.mp (full a List.mem_cons_self)
    rw [List.filterMap_cons,found]
    exact congrArg Nat.succ (ih (fun x mem => full _ (List.mem_cons_of_mem _ mem)))

private theorem compressed (xs : List NoritoProof.Bytes) :
    xs.eraseDups.length ≤ xs.length := by
  match xs with
  | [] => exact Nat.le_refl _
  | x :: ys =>
    rw [List.eraseDups_cons,List.length_cons,List.length_cons]
    exact Nat.succ_le_succ (Nat.le_trans (compressed _) (List.length_filter_le ..))
termination_by xs.length
decreasing_by
  simp only [List.length_cons]
  exact Nat.lt_succ_of_le (List.length_filter_le ..)

variable {t : Tape} {o : Result} {lim : FundedTape.Limits}

theorem assigned (pass : prepare t lim = some o) :
    (paths t o).Nodup ∧ (paths t o).length = (ordered (keys t)).length ∧
      (paths t o).length ≤ t.length * 2 ∧ (t.length * 2 = 0 ↔ (paths t o).length = 0) := by
  obtain ⟨valid,all⟩ := FundedDictionary.built (FundedTape.prepared pass).1
  have packedAll : (paths t o).length = (ordered (keys t)).length := by
    apply packed
    intro k mem
    simp only [locate,Option.isSome_map,all]
    simpa [ordered] using mem
  have le : (ordered (keys t)).length ≤ t.length * 2 := by
    unfold ordered
    have bound := compressed ((keys t).mergeSort fun a b => decide (a ≤ b))
    rw [List.length_mergeSort,FundedTape.count] at bound
    omega
  refine ⟨?_,packedAll,packedAll ▸ le,?_⟩
  · have nd : (ordered (keys t)).Nodup := FundedWalk.distinct _
    apply List.Pairwise.filterMap (locate o.table) _ nd
    intro a b ne x left y right eq
    subst y
    exact ne (FundedDictionary.disjoint valid left right)
  · have same : ∀ k, k ∈ ordered (keys t) ↔ k ∈ keys t := by simp [ordered]
    rw [packedAll]
    constructor
    · intro zero;omega
    · intro zero
      have empty := List.eq_nil_of_length_eq_zero zero
      have nil : keys t = [] := by
        cases eq : keys t with
        | nil => rfl
        | cons h hs =>
          have mem := (same h).mpr (by rw [eq]; exact List.mem_cons_self)
          rw [empty] at mem
          contradiction
      have len := FundedTape.count t
      rw [nil,List.length_nil] at len
      omega

theorem bounds {n : UInt64} {l : Limits} (caps : forUpdates n = some l) :
    l.updates.toNat = n.toNat ∧ l.uniqueKeys.toNat = n.toNat ∧
    l.retainedNodes.toNat = n.toNat * 33 ∧ l.siblingHashes.toNat = n.toNat * 32 ∧
    l.nodeHashes.toNat = n.toNat * 64 := by
  obtain ⟨fit,rfl⟩ := derived_iff.mp caps
  exact ⟨rfl,rfl,by simp only [Nat.toUInt64,UInt64.toNat_ofNat'];omega,
    by simp only [Nat.toUInt64,UInt64.toNat_ofNat'];omega,
    by simp only [Nat.toUInt64,UInt64.toNat_ofNat'];omega⟩

theorem prepared {n : UInt64} {l : Limits} (pass : prepare t lim = some o)
    (caps : forUpdates n = some l) (fits : 2*t.length ≤ n.toNat) :
    preflight l t.length (TransitionRows.rows t o).length (paths t o) =
      some (measure t.length (paths t o)) := by
  obtain ⟨nd,_,le,empty⟩ := assigned pass
  obtain ⟨lower,upper⟩ := node_bounds nd
  obtain ⟨updates,keysLimit,retained,siblings,hashes⟩ := bounds caps
  rw [TransitionRows.length pass]
  apply preflight_iff.mpr
  refine ⟨⟨?_,by omega,nd,by omega,by omega⟩,rfl⟩
  exact ⟨by omega,by omega,by omega,by omega,empty,by omega⟩

variable {leaf : SourceAdmission.Leaf} {d : EffectTape.Data} {l : TransitionLimits.Limits}
    {max : UInt64} {p : TransitionMaterial.Product}

/-- Whenever the chosen update ceiling admits its checked expansion,
every successful materialization fits all five work ceilings. -/
theorem sufficient (made : Made leaf d lim l max p) (fits : max.toNat * 64 < 2^64) :
    ∃ caps, forUpdates max = some caps ∧
      preflight caps d.effects.length (TransitionMaterial.build leaf d p).transitions.length
        (paths d.effects p.out) = some (measure d.effects.length (paths d.effects p.out)) := by
  have caps := derived_iff.mpr ⟨fits,rfl⟩
  exact ⟨_,caps,prepared made.prepared caps made.updatesFit⟩

/-- The public u32 row-count check guarantees representability of the
conservative limits computed directly from the required update count. -/
theorem exact_count (made : Made leaf d lim l max p) :
    ∃ caps, forUpdates (2*d.effects.length).toUInt64 = some caps ∧
      preflight caps d.effects.length (TransitionMaterial.build leaf d p).transitions.length
        (paths d.effects p.out) = some (measure d.effects.length (paths d.effects p.out)) := by
  have bound := made.limits.2.1
  have size : (2*d.effects.length).toUInt64.toNat = 2*d.effects.length := by
    simp only [Nat.toUInt64,UInt64.toNat_ofNat']
    omega
  have fit : (2*d.effects.length).toUInt64.toNat * 64 < 2^64 := by omega
  have caps := derived_iff.mpr ⟨fit,rfl⟩
  exact ⟨_,caps,prepared made.prepared caps (by omega)⟩


/-- The public dictionary occupies exactly the leaf addresses used by
the chronological tree, including repeated effects and self ports. -/
theorem same_paths (pass : prepare t lim = some o) (x : UInt32) :
    x ∈ paths t o ↔ x ∈ FundedHistory.paths o.rows := by
  simp only [paths,List.mem_filterMap,ordered,List.mem_eraseDups,List.mem_mergeSort,
    keys,List.mem_flatMap,FundedTape.Effect.keys,List.mem_cons,List.not_mem_nil,or_false,
    FundedHistory.paths]
  constructor
  · rintro ⟨k,⟨e,mem,eq⟩,found⟩
    obtain ⟨i,hit⟩ := List.mem_iff_getElem?.mp mem
    obtain ⟨_,u,row,d,_⟩ := FundedTape.selected pass hit
    obtain ⟨_,_,left,right⟩ := FundedSlice.addresses d
    refine ⟨u,List.mem_iff_getElem?.mpr ⟨i,row⟩,?_⟩
    rcases eq with rfl|rfl
    · exact Or.inl (Option.some.inj (found.symm.trans left))
    · exact Or.inr (Option.some.inj (found.symm.trans right))
  · rintro ⟨u,mem,eq⟩
    obtain ⟨i,row⟩ := List.mem_iff_getElem?.mp mem
    have lt := (List.getElem?_eq_some_iff.mp row).choose
    have size := (FundedTape.indexed (FundedTape.prepared pass).2).1
    have hit := List.getElem?_eq_getElem (l := t) (i := i) (by omega)
    obtain ⟨_,_,idx,d,_⟩ := FundedTape.selected pass hit
    rw [row] at idx
    cases idx
    obtain ⟨_,_,left,right⟩ := FundedSlice.addresses d
    have seen := List.mem_iff_getElem?.mpr ⟨i,hit⟩
    rcases eq with rfl|rfl
    · exact ⟨_,⟨_,seen,Or.inl rfl⟩,left⟩
    · exact ⟨_,⟨_,seen,Or.inr rfl⟩,right⟩

private theorem layer {ps : List UInt32} (j : Nat)
    (order : ps.Pairwise (fun a b => parent a j ≤ parent b j)) (prev : Option Nat)
    (first : ∀ m, prev = some m → ∀ q ∈ ps, m ≤ parent q j) :
    (runs j prev ps).Nodup ∧ ∀ v, v ∈ runs j prev ps ↔
      prev ≠ some v ∧ ∃ q ∈ ps, parent q j = v := by
  induction ps generalizing prev with
  | nil => simp [runs]
  | cons p ps ih =>
    obtain ⟨head,tail⟩ := List.pairwise_cons.mp order
    obtain ⟨nd,spec⟩ := ih tail (some (parent p j)) (by
      intro m eq; cases eq;exact head)
    rw [runs]
    split
    · rename_i eq
      subst prev
      refine ⟨nd,fun v => ?_⟩
      rw [spec]
      simp only [List.mem_cons]
      constructor
      · rintro ⟨ne,q,mem,eq⟩
        exact ⟨ne,q,Or.inr mem,eq⟩
      · rintro ⟨ne,q,rfl|mem,eq⟩
        · exact (ne (congrArg some eq)).elim
        · exact ⟨ne,q,mem,eq⟩
    · rename_i neq
      refine ⟨List.nodup_cons.mpr ⟨fun mem => ((spec _).mp mem).1 rfl,nd⟩,fun v => ?_⟩
      rw [List.mem_cons,spec]
      constructor
      · rintro (rfl|⟨ne,q,mem,rfl⟩)
        · exact ⟨neq,p,List.mem_cons_self,rfl⟩
        · refine ⟨fun eq => ?_,q,List.mem_cons_of_mem _ mem,rfl⟩
          exact ne (congrArg some (Nat.le_antisymm (head _ mem) (first _ eq p List.mem_cons_self)))
      · rintro ⟨_,q,mem,rfl⟩
        rcases List.mem_cons.mp mem with rfl|tail
        · exact Or.inl rfl
        by_cases eq : parent q j = parent p j
        · exact Or.inl eq
        · exact Or.inr ⟨fun h => eq (Option.some.inj h).symm,q,tail,rfl⟩

/-- The level scan visits each occupied shifted parent exactly once. -/
theorem occupied (ps : List UInt32) (j : Nat) :
    (runs j none (sorted ps)).Nodup ∧ ∀ v, v ∈ runs j none (sorted ps) ↔
      ∃ q ∈ ps, parent q j = v := by
  have ordered : (sorted ps).Pairwise (fun a b => parent a j ≤ parent b j) := by
    apply (ordered_paths ps).imp
    intro a b le
    rw [parent,parent,Nat.shiftRight_eq_div_pow,Nat.shiftRight_eq_div_pow]
    exact Nat.div_le_div_right le
  simpa [sorted] using layer j ordered none (by simp)

end Fastpq.Security.TransitionCapacity
