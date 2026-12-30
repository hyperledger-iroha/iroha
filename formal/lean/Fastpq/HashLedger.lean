import Fastpq.AirEvaluator

/-! Compilation of the selected hash expression IDs for each physical phase and
each fixed output slot. Missing equations and source literal zeroes contribute
nothing. Equal IDs share a phase mask; equal masks share their stored runs. -/

-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn group_phase<
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn compile()
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn from_set(set:
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn insert(&mut self, phase:
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn contains(self, phase:
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn evaluate<F: IntegerAirField>(&self, prefixes:
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn mask_values<
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn evaluate_masks_with_scratch<

namespace Fastpq.HashLedger
open Lean.Grind Fastpq.AirEvaluator
variable {F : Type u} [Field F]

private def total (xs : List A) (f : A → F) : F := xs.foldr (fun i s => f i + s) 0

private theorem foldTotal (xs : List A) (f : A → F) (z : F) :
    xs.foldl (fun s i => s + f i) z = z + total xs f := by
  induction xs generalizing z with
  | nil => simp [total, Semiring.add_zero]
  | cons i xs ih => simp only [List.foldl_cons, total, List.foldr_cons, ih, AddCommMonoid.add_assoc]

private theorem total_map (xs : List A) (g : A → B) (f : B → F) :
    total (xs.map g) f = total xs (fun x => f (g x)) := by simp [total, List.foldr_map]

private theorem total_add (xs : List A) (f g : A → F) :
    total xs (fun i => f i + g i) = total xs f + total xs g := by
  induction xs with
  | nil => simp [total, Semiring.add_zero]
  | cons a xs ih =>
    change _ + total xs _ = (f a + total xs f) + (g a + total xs g)
    rw [ih]
    grind

private theorem total_zero (xs : List A) : total xs (fun _ => (0:F)) = 0 := by
  induction xs with
  | nil => rfl
  | cons a xs ih => change 0 + total xs _ = 0; rw [ih, Semiring.add_zero]

private theorem total_scale (xs : List A) (f : A → F) (k : F) :
    k * total xs f = total xs (fun i => k * f i) := by
  induction xs with
  | nil => exact Semiring.mul_zero k
  | cons a xs ih =>
    change k * (f a + total xs f) = k*f a + total xs _
    rw [Semiring.left_distrib, ih]

private theorem total_swap (xs : List A) (ys : List B) (f : A → B → F) :
    total xs (fun a => total ys (f a)) = total ys (fun b => total xs (fun a => f a b)) := by
  induction xs with
  | nil => exact (total_zero ys).symm
  | cons a xs ih =>
    change total ys (f a) + total xs _ = total ys (fun b => f a b + total xs (fun c => f c b))
    rw [ih, total_add]

private theorem finRangeDistinct (n : Nat) : (List.finRange n).Nodup := by
  apply List.pairwise_iff_getElem.mpr
  intro i j hi hj lt
  simp only [List.getElem_finRange, ne_eq]
  intro eq
  have h := congrArg Fin.val eq
  change i = j at h
  omega

private theorem total_select [DecidableEq A] (xs : List A) (distinct : xs.Nodup) (a : A) (v : F) :
    total xs (fun b => if a = b then v else 0) = if a ∈ xs then v else 0 := by
  induction xs with
  | nil => simp [total]
  | cons b xs ih =>
    change (if a = b then v else 0) + total xs _ = _
    rw [ih (List.nodup_cons.mp distinct).2]
    by_cases h : a = b
    · subst a
      simp [((List.nodup_cons.mp distinct).1), Semiring.add_zero]
    · simp [h, AddCommMonoid.zero_add]

private theorem prefix_next (w : Fin 512 → F) (p : Fin 512) :
    phasePrefix w p.succ = phasePrefix w p.castSucc + w p := by
  simp only [phasePrefix, Fin.val_succ, Fin.val_castSucc]
  rw [List.take_succ_eq_append_getElem (by simp), List.foldl_append]
  simp only [List.foldl_cons, List.foldl_nil, List.getElem_finRange]
  rfl

private def prepend (p : Fin 512) : List Run → List Run
  | [] => [(p.castSucc, p.succ)]
  | r :: rs => if p.succ = r.1 then (p.castSucc, r.2) :: rs else (p.castSucc, p.succ) :: r :: rs

private def maskRuns (keep : Fin 512 → Bool) : List (Fin 512) → List Run
  | [] => []
  | p::ps => let rest := maskRuns keep ps; if keep p then prepend p rest else rest

private def difference (w : Fin 512 → F) (r : Run) : F := phasePrefix w r.2 - phasePrefix w r.1

private theorem prepend_eval (p : Fin 512) (rs : List Run) (w : Fin 512 → F) :
    total (prepend p rs) (difference w) = w p + total rs (difference w) := by
  cases rs with
  | nil => simp only [prepend, total, List.foldr_cons, List.foldr_nil, difference, prefix_next]; grind
  | cons r rs =>
    simp only [prepend]
    split
    · rename_i eq
      simp only [total, List.foldr_cons, difference, ← eq, prefix_next]
      grind
    · simp only [total, List.foldr_cons, difference, prefix_next]
      grind

private theorem runs_eval (ps : List (Fin 512)) (keep : Fin 512 → Bool) (w : Fin 512 → F) :
    total (maskRuns keep ps) (difference w) = total ps (fun p => if keep p then w p else 0) := by
  induction ps with
  | nil => rfl
  | cons p ps ih =>
    change total (maskRuns keep (p :: ps)) _ =
      (if keep p then w p else 0) + total ps _
    simp only [maskRuns]
    split
    · rw [prepend_eval, ih]
    · rw [ih, AddCommMonoid.zero_add]

abbrev Selected (n : Nat) := Fin 512 → Option (Fin n)
abbrev Group (n : Nat) := Fin n × List Run

private def groupOne (choices : Selected n) (e : Fin n) : Option (Group n) :=
  let runs := maskRuns (fun p => choices p == some e) (List.finRange 512)
  if runs.isEmpty then none else some (e,runs)

/-- The BTreeMap yields occurring expression IDs in ascending order, each with
the maximal half-open runs of its selected phases. -/
def groups (choices : Selected n) : List (Group n) :=
  (List.finRange n).filterMap (groupOne choices)

private theorem filterTotal (xs : List A) (f : A → Option B) (g : B → F) :
    total (xs.filterMap f) g = total xs (fun a => (f a).elim 0 g) := by
  induction xs with
  | nil => rfl
  | cons a xs ih =>
    rw [List.filterMap_cons]
    cases h : f a <;> simp only [h, total, List.foldr_cons, Option.elim, AddCommMonoid.zero_add]
    · exact ih
    · exact congrArg (g _ + ·) ih

private theorem group_value (choices : Selected n) (e : Fin n) (v : Fin n → F) (w : Fin 512 → F) :
    (groupOne choices e).elim 0 (fun t => v t.1 * total t.2 (difference w)) =
      v e * total (List.finRange 512) (fun p => if choices p = some e then w p else 0) := by
  let keep := fun p => choices p == some e
  have h := runs_eval (List.finRange 512) keep w
  simp only [keep, beq_iff_eq] at h
  rw [← h]
  unfold groupOne
  cases eq : maskRuns (fun p => choices p == some e) (List.finRange 512) with
  | nil => simp [total, Semiring.mul_zero]
  | cons r rs => rfl

/-- Direct reference contraction of a single slot against the physical phase selectors. -/
def direct (choices : Selected n) (v : Fin n → F) (w : Fin 512 → F) : F :=
  total (List.finRange 512) (fun p => (choices p).elim 0 (fun e => v e*w p))

theorem group_correct (choices : Selected n) (v : Fin n → F) (w : Fin 512 → F) :
    total (groups choices) (fun t => v t.1 * total t.2 (difference w)) = direct choices v w := by
  rw [groups, filterTotal]
  have one (p : Fin 512) :
      total (List.finRange n) (fun e => v e * (if choices p = some e then w p else 0)) =
      (choices p).elim 0 (fun e => v e*w p) := by
    cases h : choices p with
    | none => simpa [Semiring.mul_zero] using total_zero (F := F) (List.finRange n)
    | some e =>
      have point (i : Fin n) : v i * (if some e = some i then w p else 0) =
          if e = i then v e*w p else 0 := by
        by_cases eq : e = i <;> simp [eq, Semiring.mul_zero]
      simp only [point, total_select _ (finRangeDistinct n) e, List.mem_finRange, if_true, Option.elim]
  calc
    _ = total (List.finRange n) (fun e => v e * total (List.finRange 512)
        (fun p => if choices p = some e then w p else 0)) :=
      congrArg (total (List.finRange n)) (funext (fun e => group_value choices e v w))
    _ = total (List.finRange n) (fun e => total (List.finRange 512) (fun p =>
        v e * (if choices p = some e then w p else 0))) :=
      congrArg (total (List.finRange n)) (funext (fun e => total_scale _ _ _))
    _ = total (List.finRange 512) (fun p => total (List.finRange n)
        (fun e => v e * (if choices p = some e then w p else 0))) := total_swap _ _ _
    _ = _ := congrArg (total (List.finRange 512)) (funext one)

abbrev Slot := Sum (Fin 597) (Fin 83)
abbrev Equations (n : Nat) := Slot → Selected n

/-- Ordered expressions from one phase of the source gadget. A literal zero
is represented by none. A phase without a transition supplies an empty list. -/
structure PhaseEquations (n : Nat) where
  localSlots : List (Option (Fin n))
  edges : List (Option (Fin n))
  localWidth : localSlots.length ≤ 597
  edgeWidth : edges.length ≤ 83

/-- The Rust phase loop visits the returned residues in slot order and leaves
every omitted slot at zero, including the tail of a short local row. -/
def selected (source : Fin 512 → PhaseEquations n) : Equations n
  | .inl i, p => (source p).localSlots[i.val]?.join
  | .inr i, p => (source p).edges[i.val]?.join

private def allSlots : List Slot :=
  (List.finRange 597).map Sum.inl ++ (List.finRange 83).map Sum.inr

private theorem memSlots (s : Slot) : s ∈ allSlots := by cases s <;> simp [allSlots]

@[irreducible] private def pool (eqs : Equations n) : List (List Run) :=
  (allSlots.flatMap (fun s => (groups (eqs s)).map Prod.snd)).eraseDups

private theorem inPool (eqs : Equations n) (s : Slot) (t : Group n) (h : t ∈ groups (eqs s)) :
    t.2 ∈ pool eqs := by
  unfold pool
  exact List.mem_eraseDups.mpr (List.mem_flatMap_of_mem (memSlots s) (List.mem_map.mpr ⟨t,h,rfl⟩))

private def ref (pool : List (List Run)) (runs : List Run) (mem : runs ∈ pool) : Fin pool.length :=
  ⟨pool.idxOf runs, List.idxOf_lt_length_of_mem mem⟩

private theorem lookup (pool : List (List Run)) (runs : List Run) (mem : runs ∈ pool) :
    pool[ref pool runs mem] = runs := by
  apply beq_iff_eq.mp
  exact List.findIdx_getElem (xs := pool) (p := (· == runs)) (w := List.idxOf_lt_length_of_mem mem)

private def terms (eqs : Equations n) (s : Slot) : List (Fin n × Fin (pool eqs).length) :=
  (groups (eqs s)).attach.map (fun t => (t.val.1, ref (pool eqs) t.val.2 (inPool eqs s _ t.property)))

/-- Local slots are interned before transition slots. Within each slot the term
order follows increasing expression ID. The same run list indexes the same mask. -/
def compile (p : Program n) (eqs : Equations n) : Ledger where
  count := n
  program := p
  masks := pool eqs
  localTerms i := terms eqs (.inl i)
  edgeTerms i := terms eqs (.inr i)

def lookupTerms (l : Ledger) : Slot → List (Fin l.count × Fin l.masks.length) :=
  Sum.elim l.localTerms l.edgeTerms

/-- The two nested zero-initialized accumulator loops of the compiled evaluator. -/
def evaluateSlot (l : Ledger) (input : Fin 620 → F) (phases : Fin 512 → F) (s : Slot) : F :=
  AirEvaluator.slot l input phases (lookupTerms l s)

private theorem expandTerms (eqs : Equations n) (s : Slot) (v : Fin n → F) (w : Fin 512 → F) :
    total (terms eqs s) (fun t => v t.1 * total (pool eqs)[t.2] (difference w)) =
      total (groups (eqs s)) (fun t => v t.1 * total t.2 (difference w)) := by
  rw [terms, total_map]
  simp only [lookup, total]
  exact List.foldr_attach (f := fun (t : Group n) z => v t.1 * total t.2 (difference w) + z)

/-- All 597 local and 83 transition slot values are the direct sum of their
selected phase equations, for arbitrary (including extension-field) selectors. -/
theorem compiled_slot (p : Program n) (eqs : Equations n) (input : Fin 620 → F)
    (w : Fin 512 → F) (s : Slot) :
    evaluateSlot (compile p eqs) input w s = direct (eqs s) (Program.denote input p) w := by
  have look : lookupTerms (compile p eqs) s = terms eqs s := by cases s <;> rfl
  simp only [evaluateSlot, AirEvaluator.slot, maskValue, look, foldTotal, AddCommMonoid.zero_add]
  change total (terms eqs s) (fun t => Program.execute input p t.1 * total (pool eqs)[t.2]
    (difference w)) = _
  rw [expandTerms, group_correct, show Program.execute input p = Program.denote input p
    from funext (graph_correct input p)]

def hashInputs (fixed : Inputs F) (cur next : Fin 301 → F) (i : Fin 620) : F :=
  AirEvaluator.hashInput (reconstruct cur fixed.publicCurrent) (reconstruct next fixed.publicNext) i

private theorem evaluator_split (p : Program n) (eqs : Equations n) (statement : Statement)
    (fixed : Inputs F) (cur next : Fin 301 → F) :
    let v := Program.denote (hashInputs fixed cur next) p
    ∃ smt : Fin 243 → F, residues (compile p eqs) statement fixed cur next =
      ordered (fun i => direct (eqs (.inl i)) v fixed.phases)
        (fun i => direct (eqs (.inr i)) v fixed.phases) smt := by
  intro v
  have h (s : Slot) := compiled_slot p eqs (hashInputs fixed cur next) fixed.phases s
  have localEq := funext (fun (i : Fin 597) => h (.inl i))
  have edgeEq := funext (fun (i : Fin 83) => h (.inr i))
  dsimp only [v]
  rw [← localEq, ← edgeEq]
  exact ⟨_, rfl⟩

/-- The first 680 actual outputs of the verifier agree with the ungrouped
equations on every current and next opening and every choice of selectors. -/
theorem evaluator_prefix (p : Program n) (eqs : Equations n) (statement : Statement)
    (fixed : Inputs F) (cur next : Fin 301 → F) :
    let v := Program.denote (hashInputs fixed cur next) p
    (residues (compile p eqs) statement fixed cur next).take 680 =
      List.ofFn (fun i : Fin 597 => direct (eqs (.inl i)) v fixed.phases) ++
      List.ofFn (fun i : Fin 83 => direct (eqs (.inr i)) v fixed.phases) := by
  obtain ⟨smt, h⟩ := evaluator_split p eqs statement fixed cur next
  rw [h, ordered, List.take_left' (by simp only [List.length_append, List.length_ofFn])]

end Fastpq.HashLedger
