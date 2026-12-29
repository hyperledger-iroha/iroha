import FastpqFundedPositions
import FastpqTransitionWire

/-! Moving normalized execution-effect rows to `FastpqStateTransition`
in `execution_effect/funded_preparation.rs`. A reference stores the
original ordinal and leg as one flattened index. The pair array is
filled in sorted order and contains the inverse of that permutation.
Projection retains each occurrence, including repeated keys. -/
namespace Fastpq.Security.TransitionRows
open NoritoProof (Bytes)
open FundedTape (Tape Effect Result prepare keys)
open FundedPositions (second)
open FundedKey (encode)
open EffectExecution (Entry)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

def side (u : Entry) (leg : Fin 2) : EffectExecution.Row :=
  if leg.val = 0 then u.first else u.second

def port (e : Effect) (leg : Fin 2) :=
  if leg.val = 0 then e.op.ports.1 else e.op.ports.2

def origin (i : Nat) (leg : Fin 2) := 2*i + leg.val

/-- The pair array has two slots per effect. The counter is the number
of rows already pushed when this pair entry is updated. -/
def writePairs : List FundedSort.Row → Nat → (Nat → Nat) → (Nat → Nat)
  | [], _, pairs => pairs
  | x :: xs, j, pairs =>
    writePairs xs (j+1) (fun i => if i = x.1 then j else pairs i)

def position (t : Tape) (i : Nat) (leg : Fin 2) :=
  writePairs (second t) 0 (fun _ => 2^64-1) (origin i leg)

private theorem other {xs : List FundedSort.Row} {i : Nat} (absent : i ∉ xs.map Prod.fst)
    (n : Nat) (f : Nat → Nat) : writePairs xs n f i = f i := by
  induction xs generalizing n f with
  | nil => rfl
  | cons x xs ih =>
    simp only [List.map_cons,List.mem_cons,not_or] at absent
    rw [writePairs,ih absent.2]
    simp [absent.1]

theorem recorded {xs : List FundedSort.Row} {j x} (nd : (xs.map Prod.fst).Nodup)
    (hit : xs[j]? = some x) (n : Nat) (f : Nat → Nat) : writePairs xs n f x.1 = n+j := by
  induction xs generalizing j n f with
  | nil => simp at hit
  | cons y ys ih =>
    obtain ⟨absent,tail⟩ := List.nodup_cons.mp nd
    cases j with
    | zero =>
      cases hit
      rw [writePairs,other absent]
      simp
    | succ j =>
      rw [writePairs,ih tail (j := j) (by simpa using hit)]
      omega

variable {t : Tape} {o : Result} {lim : FundedTape.Limits}
    {i j : Nat} {e : Effect} {u : Entry}

theorem reference (hit : t[i]? = some e) (leg : Fin 2) :
    (second t)[position t i leg]? = some (origin i leg,encode (port e leg)) := by
  have h : FundedSort.Sorted (keys t) (second t) := FundedSort.sorted (keys t) (FundedTape.rank t)
  have old : (keys t)[origin i leg]? = some (encode (port e leg)) := by
    have pair := FundedSlice.pair hit
    rcases (show leg = 0 ∨ leg = 1 by omega) with rfl|rfl
    · exact pair.1
    · exact pair.2
  obtain ⟨j,found⟩ := List.mem_iff_getElem?.mp ((FundedSort.lookup h).mpr old)
  have placed : position t i leg = j := (recorded (FundedSort.indices h) found 0 _).trans
    (Nat.zero_add _)
  rw [placed]
  exact found

theorem distinct {i i' : Nat} {e e' : Effect} (left : t[i]? = some e) (right : t[i']? = some e')
    (a b : Fin 2) : position t i a = position t i' b ↔ i = i' ∧ a = b := by
  constructor
  · intro eq
    have first := reference left a
    rw [eq,reference right b] at first
    have same := congrArg Prod.fst (Option.some.inj first)
    change origin i' b = origin i a at same
    unfold origin at same
    omega
  · rintro ⟨rfl,rfl⟩
    rfl

theorem inverse {x : FundedSort.Row} (hit : (second t)[j]? = some x) :
    ∃ i e, ∃ leg : Fin 2, t[i]? = some e ∧ position t i leg = j ∧
      x = (origin i leg,encode (port e leg)) := by
  have h : FundedSort.Sorted (keys t) (second t) := FundedSort.sorted (keys t) (FundedTape.rank t)
  have old : (keys t)[x.1]? = some x.2 := (FundedSort.lookup h).mp
    (List.mem_iff_getElem?.mpr ⟨j,hit⟩)
  have lt := (List.getElem?_eq_some_iff.mp old).choose
  rw [FundedTape.count] at lt
  let leg : Fin 2 := ⟨x.1%2,by omega⟩
  have eff := List.getElem?_eq_getElem (l := t) (i := x.1/2) (by omega)
  have placed : position t (x.1/2) leg = j := by
    rw [position,show origin (x.1/2) leg = x.1 by change 2*(x.1/2)+x.1%2 = x.1;omega,
      recorded (FundedSort.indices h) hit,Nat.zero_add]
  refine ⟨_,_,leg,eff,placed,?_⟩
  have eq := reference eff leg
  rw [placed,hit] at eq
  exact Option.some.inj eq

open TransitionWire (Transition operation)

/-- `Transition` retains the complete key and both quantity frames.
The ordinal, leg, amount, path and key index stay in the prepared data. -/
def transition (e : Effect) (u : Entry) (leg : Fin 2) : Transition :=
  ⟨encode (port e leg),FundedLeaf.quantity (side u leg).before,
    FundedLeaf.quantity (side u leg).afterValue,operation e.op.kind⟩

def emit (o : Result) (x : FundedSort.Row) : Option Transition := do
  let u ← o.rows[x.1/2]?
  let v := side u ⟨x.1%2,by omega⟩
  return ⟨x.2,FundedLeaf.quantity v.before,FundedLeaf.quantity v.afterValue,operation u.kind⟩

def rows (t : Tape) (o : Result) : List Transition := (second t).filterMap (emit o)

private theorem intact {α β : Type} {xs : List α} {f : α → Option β}
    (complete : ∀ x ∈ xs, ∃ y, f x = some y) :
    (xs.filterMap f).length = xs.length ∧
      ∀ i : Nat, (xs.filterMap f)[i]? = xs[i]?.bind f := by
  induction xs with
  | nil => exact ⟨rfl,by simp⟩
  | cons x xs ih =>
    obtain ⟨y,found⟩ := complete _ List.mem_cons_self
    obtain ⟨size,each⟩ := ih (fun z h => complete z (List.mem_cons_of_mem _ h))
    rw [List.filterMap_cons,found]
    refine ⟨congrArg Nat.succ size,?_⟩
    rintro (_|i)
    · exact found.symm
    · exact each i

theorem emitted (pass : prepare t lim = some o) (hit : t[i]? = some e)
    (entry : o.rows[i]? = some u) (leg : Fin 2) :
    emit o (origin i leg,encode (port e leg)) = some (transition e u leg) := by
  obtain ⟨_,_,idx,d,_⟩ := FundedTape.selected pass hit
  rw [entry] at idx
  cases idx
  have kind := (FundedSlice.addresses d).2.1
  have a : origin i leg / 2 = i := by unfold origin; omega
  have b : origin i leg % 2 = leg.val := by unfold origin; omega
  simp only [emit,a,entry,Option.bind_eq_bind,Option.bind_some,b,kind,transition]
  rfl

theorem complete (pass : prepare t lim = some o) :
    ∀ x ∈ second t, ∃ y, emit o x = some y := by
  intro x mem
  obtain ⟨j,idx⟩ := List.mem_iff_getElem?.mp mem
  obtain ⟨i,e,leg,hit,_,rfl⟩ := inverse idx
  obtain ⟨_,u,entry,_⟩ := FundedTape.selected pass hit
  exact ⟨_,emitted pass hit entry leg⟩

theorem length (pass : prepare t lim = some o) : (rows t o).length = 2*t.length := by
  have h : FundedSort.Sorted (keys t) (second t) := FundedSort.sorted _ _
  rw [rows,(intact (complete pass)).1,← List.length_map (f := Prod.snd),
    (FundedSort.keys h).length_eq,FundedTape.count]

theorem at_position (pass : prepare t lim = some o) (hit : t[i]? = some e)
    (entry : o.rows[i]? = some u) (leg : Fin 2) :
    (rows t o)[position t i leg]? = some (transition e u leg) := by
  rw [rows,(intact (complete pass)).2,reference hit leg,Option.bind_some,emitted pass hit entry]

theorem coverage (pass : prepare t lim = some o) {x : Transition} (row : (rows t o)[j]? = some x) :
    ∃ i e u, ∃ leg : Fin 2, t[i]? = some e ∧ o.rows[i]? = some u ∧
      e.ordinal.toNat = i ∧ position t i leg = j ∧ x = transition e u leg := by
  rw [rows,(intact (complete pass)).2] at row
  obtain ⟨ref,idx,read⟩ := Option.bind_eq_some_iff.mp row
  obtain ⟨i,e,leg,hit,whereAt,rfl⟩ := inverse idx
  obtain ⟨ordinal,u,entry,_⟩ := FundedTape.selected pass hit
  exact ⟨i,e,u,leg,hit,entry,ordinal,whereAt,
    Option.some.inj (read.symm.trans (emitted pass hit entry leg))⟩

private theorem compared {x y : FundedSort.Row} (a : (second t)[i]? = some x)
    (b : (second t)[j]? = some y) (order : i ≤ j) :
    FundedSort.cmp (FundedTape.rank t) x y = true := by
  rcases Nat.lt_or_eq_of_le order with lt|rfl
  · obtain ⟨hi,ex⟩ := List.getElem?_eq_some_iff.mp a
    obtain ⟨hj,ey⟩ := List.getElem?_eq_some_iff.mp b
    have cmp : (second t).Pairwise (fun x y => FundedSort.cmp (FundedTape.rank t) x y = true) :=
      List.pairwise_mergeSort (FundedSort.trans _) (FundedSort.total _) _
    rw [← ex,← ey]
    exact List.pairwise_iff_getElem.mp cmp i j hi hj lt
  · cases Option.some.inj (a.symm.trans b)
    simp [FundedSort.cmp]

theorem comparison {x y : FundedSort.Row} (a : (second t)[i]? = some x)
    (b : (second t)[j]? = some y) : i ≤ j ↔ FundedSort.cmp (FundedTape.rank t) x y = true := by
  refine ⟨compared a b,fun ab => ?_⟩
  by_cases le : i ≤ j
  · exact le
  have ba := compared b a (by omega)
  simp only [FundedSort.cmp,decide_eq_true_eq] at ab ba
  have keysEq := Std.le_antisymm ab.1 ba.1
  obtain ⟨forward,first⟩ := ab.2 keysEq
  obtain ⟨backward,last⟩ := ba.2 keysEq.symm
  have ranks := Nat.le_antisymm forward backward
  have eq := Nat.le_antisymm (first ranks) (last ranks.symm)
  have sorted : FundedSort.Sorted (keys t) (second t) := FundedSort.sorted _ _
  have prior := recorded (FundedSort.indices sorted) a 0 (fun _ => 0)
  rw [eq,recorded (FundedSort.indices sorted) b] at prior
  omega

theorem operation_rank (e : Effect) :
    TransitionWire.rank (operation e.op.kind) = e.op.rank := by
  cases e.op <;> rfl

/-- Rust sorts by complete key bytes, operation rank, original ordinal
and leg. The final two fields are not part of a serialized transition. -/
def Before (x y : Transition) (a b : UInt32) (l r : Fin 2) :=
  x.key ≤ y.key ∧ (x.key = y.key →
    TransitionWire.rank x.operation ≤ TransitionWire.rank y.operation ∧
    (TransitionWire.rank x.operation = TransitionWire.rank y.operation →
      a.toNat < b.toNat ∨ (a = b ∧ l.val ≤ r.val)))

theorem order {e' : Effect} (pass : prepare t lim = some o) (a : t[i]? = some e)
    (b : t[j]? = some e') (l r : Fin 2) (u v : Entry) :
    position t i l ≤ position t j r ↔
      Before (transition e u l) (transition e' v r) e.ordinal e'.ordinal l r := by
  have ordinal := (FundedTape.selected pass a).1
  have ordinal' := (FundedTape.selected pass b).1
  rw [comparison (reference a l) (reference b r)]
  have orig : origin i l ≤ origin j r ↔ i < j ∨ (i = j ∧ l.val ≤ r.val) := by
    unfold origin;omega
  simp only [FundedSort.cmp,decide_eq_true_eq,Before,transition,operation_rank,
    ← UInt32.toNat_inj,ordinal,ordinal',orig]
  rw [origin,origin,FundedSlice.axes a _ l.isLt,FundedSlice.axes b _ r.isLt]

/-- Hash the two serialized quantity values and combine each with
the same key hash, as in the construction of `PublicUpdate`. -/
def leaf (k value : Bytes) :=
  let digest := HashWriter.newFromChunks PaymentDigest.payment
    [FundedLeaf.tag "fastpq:quantity:v1:smt:value|",value]
  FundedLeaf.limbs (HashWriter.newFromChunks PaymentDigest.payment
    [FundedLeaf.tag "fastpq:v1:smt:leaf|",(FundedLeaf.key k).toList,digest.toList])

def update (x : Transition) (path : UInt32) : SmtFixedRows.Update :=
  ⟨leaf x.key x.pre,leaf x.key x.post,path⟩

theorem path (pass : prepare t lim = some o) (hit : t[i]? = some e)
    (entry : o.rows[i]? = some u) (leg : Fin 2) :
    o.table.raw (side u leg).path.toNat = some (encode (port e leg)) := by
  obtain ⟨_,_,assignment,_⟩ := (FundedPositions.positions pass).slots
  have found := FundedPositions.row pass assignment hit entry
  rcases (show leg = 0 ∨ leg = 1 by omega) with rfl|rfl
  · exact found.leftKey
  · exact found.rightKey

theorem public_update (pass : prepare t lim = some o) (hit : t[i]? = some e)
    (entry : o.rows[i]? = some u) (leg : Fin 2) :
    (rows t o)[position t i leg]?.map (fun x => update x (side u leg).path) =
      some (EffectExecution.pair (FundedDictionary.commitment o.table) u leg) := by
  rw [at_position pass hit entry leg,Option.map_some]
  change some (update (transition e u leg) (side u leg).path) =
    some (EffectExecution.update (FundedDictionary.commitment o.table) (side u leg))
  simp only [EffectExecution.update,FundedDictionary.commitment,path pass hit entry leg,
    Option.getD_some]
  rfl

/-- The order has no remaining unstable ties between distinct references.
Any implementation producing a sorted permutation gives exactly the same
positions and transition sequence. -/
theorem unique {out : List FundedSort.Row} (perm : out.Perm (FundedSort.rows (keys t)))
    (sorted : out.Pairwise fun x y => FundedSort.cmp (FundedTape.rank t) x y = true) :
    out = second t := by
  have h : FundedSort.Sorted (keys t) (second t) := FundedSort.sorted _ _
  refine List.Perm.eq_of_pairwise ?_ sorted
    (List.pairwise_mergeSort (FundedSort.trans _) (FundedSort.total _) _)
    (perm.trans h.perm.symm)
  intro x y _ _ a b
  simp only [FundedSort.cmp,decide_eq_true_eq] at a b
  have eq := Std.le_antisymm a.1 b.1
  obtain ⟨forward,first⟩ := a.2 eq
  obtain ⟨backward,last⟩ := b.2 eq.symm
  have ranks := Nat.le_antisymm forward backward
  exact Prod.ext (Nat.le_antisymm (first ranks) (last ranks.symm)) eq

theorem at_ordinal (pass : prepare t lim = some o) (hit : t[i]? = some e)
    (entry : o.rows[i]? = some u) (leg : Fin 2) :
    let j := position t e.ordinal.toNat leg
    j < (rows t o).length ∧
      (rows t o)[j]? = some (transition e u leg) ∧
      (rows t o)[j]?.map (fun x => update x (side u leg).path) =
        some (EffectExecution.pair (FundedDictionary.commitment o.table) u leg) := by
  rw [(FundedTape.selected pass hit).1]
  have found := at_position pass hit entry leg
  exact ⟨(List.getElem?_eq_some_iff.mp found).choose,found,public_update pass hit entry leg⟩

end Fastpq.Security.TransitionRows
