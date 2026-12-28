import FastpqFundedTree

/-! Logical searches in FundedPaths. Each descent carries the same optional
last match as the Rust loop. Only the inclusive predecessor can select an
occupied base. Overflow consults the first span, without joining the two
ends of the path space. The resulting candidate includes the lookup charge
for the two subsequent neighbour searches. -/

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_paths.rs

namespace Fastpq.Security.FundedSearch
open FundedTree
set_option maxHeartbeats 1100000
set_option maxRecDepth 8192

def predLoop (p : Nat) (inc : Bool) : Tree → Option Span → Option Span
  | .nil,found => found
  | .node l x r,found =>
    if x.lo < p ∨ inc = true ∧ x.lo = p then predLoop p inc r (some x)
    else predLoop p inc l found

def succLoop (p : Nat) : Tree → Option Span → Option Span
  | .nil,found => found
  | .node l x r,found =>
    if p ≤ x.lo then succLoop p l (some x)
    else succLoop p r found

def predecessor (t : Tree) (p : Nat) (inc : Bool) := predLoop p inc t none
def successor (t : Tree) (p : Nat) := succLoop p t none
def first (t : Tree) := minimum t

private theorem carry_pred (p inc t f) :
    predLoop p inc t f = (predecessor t p inc).or f := by
  induction t generalizing f with
  | nil => rfl
  | node l x r il ir =>
    simp only [predecessor,predLoop]
    split
    · rw [ir (some x)]
      cases predecessor r p inc <;> rfl
    · exact il f

private theorem carry_succ (p t f) :
    succLoop p t f = (successor t p).or f := by
  induction t generalizing f with
  | nil => rfl
  | node l x r il ir =>
    simp only [successor,succLoop]
    split
    · rw [il (some x)]
      cases successor l p <;> rfl
    · exact ir f

private theorem split_tree {l x r} (ord : Ordered (.node l x r)) :
    Ordered l ∧ Ordered r ∧ (∀ y ∈ items l, y.lo < x.lo) ∧ (∀ y ∈ items r, x.lo < y.lo) := by
  simp only [Ordered,items,List.pairwise_append,List.pairwise_cons] at ord
  exact ⟨ord.1,ord.2.1.2,fun y mem => ord.2.2 y mem x (by simp), ord.2.1.1⟩

private theorem pred_step (l x r p inc) :
    predecessor (.node l x r) p inc =
      if x.lo < p ∨ inc = true ∧ x.lo = p then (predecessor r p inc).or (some x)
      else predecessor l p inc := by
  simp only [predecessor,predLoop]
  split
  · exact carry_pred ..
  · rfl

private theorem succ_step (l x r p) :
    successor (.node l x r) p =
      if p ≤ x.lo then (successor l p).or (some x) else successor r p := by
  simp only [successor,succLoop]
  split
  · exact carry_succ ..
  · rfl

private def Below (p : Nat) (inc : Bool) (x : Span) := x.lo < p ∨ inc = true ∧ x.lo = p

private theorem down {p inc x y} (a : Below p inc x) (b : y.lo < x.lo) :
    Below p inc y := by
  unfold Below at *
  omega

private theorem pred_search {t : Tree} (ord : Ordered t) (p inc) :
    match predecessor t p inc with
    | none => ∀ y ∈ items t, ¬ Below p inc y
    | some x => x ∈ items t ∧ Below p inc x ∧
        ∀ y ∈ items t, Below p inc y → y.lo ≤ x.lo := by
  induction t with
  | nil => simp [predecessor,predLoop,items]
  | node l x r il ir =>
    obtain ⟨lo,ro,left,right⟩ := split_tree ord
    specialize il lo
    specialize ir ro
    rw [pred_step,items]
    by_cases pass : x.lo < p ∨ inc = true ∧ x.lo = p
    · simp only [pass,↓reduceIte]
      cases h : predecessor r p inc <;> rw [h] at ir
      · refine ⟨by simp,pass,?_⟩
        intro y mem good
        rcases List.mem_append.mp mem with before | rest
        · exact Nat.le_of_lt (left y before)
        rcases List.mem_cons.mp rest with rfl|after
        · exact Nat.le_refl _
        exact False.elim (ir y after good)
      · rename_i z
        have gt := right z ir.1
        refine ⟨by simp [ir.1],ir.2.1,?_⟩
        intro y mem good
        rcases List.mem_append.mp mem with before | rest
        · exact Nat.le_of_lt (Nat.lt_trans (left y before) gt)
        rcases List.mem_cons.mp rest with rfl|after
        · exact Nat.le_of_lt gt
        exact ir.2.2 y after good
    · simp only [pass,↓reduceIte]
      have skip : ∀ y ∈ x :: items r, ¬ Below p inc y := by
        intro y mem good
        rcases List.mem_cons.mp mem with rfl|after
        · exact pass good
        exact pass (down good (right y after))
      cases h : predecessor l p inc <;> rw [h] at il
      · intro y mem
        exact (List.mem_append.mp mem).elim (il y) (skip y)
      · refine ⟨List.mem_append_left _ il.1,il.2.1,?_⟩
        intro y mem good
        exact (List.mem_append.mp mem).elim (fun m => il.2.2 y m good)
          (fun m => False.elim (skip y m good))

private theorem succ_search {t : Tree} (ord : Ordered t) (p : Nat) :
    match successor t p with
    | none => ∀ y ∈ items t, ¬ p ≤ y.lo
    | some x => x ∈ items t ∧ p ≤ x.lo ∧
        ∀ y ∈ items t, p ≤ y.lo → x.lo ≤ y.lo := by
  induction t with
  | nil => simp [successor,succLoop,items]
  | node l x r il ir =>
    obtain ⟨lo,ro,left,right⟩ := split_tree ord
    specialize il lo
    specialize ir ro
    rw [succ_step,items]
    by_cases pass : p ≤ x.lo
    · simp only [pass,↓reduceIte]
      cases h : successor l p <;> rw [h] at il
      · refine ⟨by simp,pass,?_⟩
        intro y mem good
        rcases List.mem_append.mp mem with before | rest
        · exact False.elim (il y before good)
        rcases List.mem_cons.mp rest with rfl|after
        · exact Nat.le_refl _
        exact Nat.le_of_lt (right y after)
      · rename_i z
        have lt := left z il.1
        refine ⟨List.mem_append_left _ il.1,il.2.1,?_⟩
        intro y mem good
        rcases List.mem_append.mp mem with before | rest
        · exact il.2.2 y before good
        rcases List.mem_cons.mp rest with rfl|after
        · exact Nat.le_of_lt lt
        exact Nat.le_of_lt (Nat.lt_trans lt (right y after))
    · simp only [pass,↓reduceIte]
      have prior : ∀ y ∈ items l, ¬ p ≤ y.lo := by
        intro y mem good
        exact pass (Nat.le_of_lt (Nat.lt_of_le_of_lt good (left y mem)))
      cases h : successor r p <;> rw [h] at ir
      · intro y mem
        rcases List.mem_append.mp mem with before | rest
        · exact prior y before
        rcases List.mem_cons.mp rest with rfl|after
        · exact pass
        exact ir y after
      · refine ⟨by simp [ir.1],ir.2.1,?_⟩
        intro y mem good
        rcases List.mem_append.mp mem with before | rest
        · exact False.elim (prior y before good)
        rcases List.mem_cons.mp rest with rfl|after
        · exact False.elim (pass good)
        exact ir.2.2 y after good

variable {t : Tree} {p : Nat} {inc : Bool} {x : Span}

theorem pred_ok (ord : Ordered t) (h : predecessor t p inc = some x) :
    x ∈ items t ∧ (x.lo < p ∨ inc = true ∧ x.lo = p) ∧
    ∀ y ∈ items t, (y.lo < p ∨ inc = true ∧ y.lo = p) → y.lo ≤ x.lo := by
  have good := pred_search ord p inc
  rw [h] at good
  exact good

theorem succ_ok (ord : Ordered t) (h : successor t p = some x) :
    x ∈ items t ∧ p ≤ x.lo ∧ ∀ y ∈ items t, p ≤ y.lo → x.lo ≤ y.lo := by
  have good := succ_search ord p
  rw [h] at good
  exact good

theorem pred_none (ord : Ordered t) :
    predecessor t p inc = none ↔ ∀ y ∈ items t, ¬ (y.lo < p ∨ inc = true ∧ y.lo = p) := by
  constructor
  · intro h
    have good := pred_search ord p inc
    rw [h] at good
    exact good
  · intro h
    cases eq : predecessor t p inc with
    | none => rfl
    | some y =>
      obtain ⟨mem,good,_⟩ := pred_ok ord eq
      exact False.elim (h y mem good)

theorem succ_none (ord : Ordered t) :
    successor t p = none ↔ ∀ y ∈ items t, ¬ p ≤ y.lo := by
  constructor
  · intro h
    have good := succ_search ord p
    rw [h] at good
    exact good
  · intro h
    cases eq : successor t p with
    | none => rfl
    | some y =>
      obtain ⟨mem,good,_⟩ := succ_ok ord eq
      exact False.elim (h y mem good)

theorem first_eq (tree : Tree) : first tree = successor tree 0 := by
  induction tree with
  | nil => rfl
  | node l x r il _ =>
    simp only [succ_step,Nat.zero_le,↓reduceIte,← il]
    rfl

theorem first_ok (ord : Ordered t) (h : first t = some x) :
    x ∈ items t ∧ ∀ y ∈ items t, x.lo ≤ y.lo := by
  rw [first_eq] at h
  obtain ⟨mem,_,best⟩ := succ_ok ord h
  exact ⟨mem,fun y hy => best y hy (Nat.zero_le _)⟩

theorem first_none (ord : Ordered t) : first t = none ↔ items t = [] := by
  rw [first_eq,succ_none ord]
  cases items t with
  | nil => simp
  | cons y ys => simp; exact ⟨y,fun h => False.elim (h rfl)⟩

open FundedIntervals (Table Valid top)
variable {tab : Table}

/-- Keep the inclusive predecessor only when its end still covers the base. -/
def covering (tree : Tree) (b : Nat) : Option Span :=
  (predecessor tree b true).filter fun y => decide (b ≤ y.hi)

/-- At overflow the Rust code takes the minimum, keeping only a zero start. -/
def initial (tree : Tree) : Option Span :=
  (first tree).filter fun y => decide (y.lo = 0)

theorem hit (cov : Covers t tab) (h : covering t p = some x) :
    x ∈ items t ∧ x.lo ≤ p ∧ p ≤ x.hi ∧ tab.raw p ≠ none ∧ x.hi = tab.stop p := by
  simp [covering] at h
  obtain ⟨mem,before,_⟩ := pred_ok cov.ordered h.1
  have lower : x.lo ≤ p := by omega
  obtain ⟨used,stop⟩ := cov.stop x mem p lower h.2
  exact ⟨mem,lower,h.2,used,stop.symm⟩

theorem miss (cov : Covers t tab) : covering t p = none ↔ tab.raw p = none := by
  constructor
  · intro missing
    apply Classical.byContradiction
    intro used
    obtain ⟨y,mem,lo,hi⟩ := cov.complete p used
    have before : y.lo < p ∨ true = true ∧ y.lo = p := by simpa using Nat.lt_or_eq_of_le lo
    cases eq : predecessor t p true with
    | none => exact (pred_none cov.ordered).mp eq y mem before
    | some z =>
      obtain ⟨found,incl,best⟩ := pred_ok cov.ordered eq
      have after := best y mem before
      have zs := (cov.stop z found z.lo (Nat.le_refl _) (cov.bounds z found).1).2
      have ys := (cov.stop y mem z.lo after (by omega)).2
      have upper : p ≤ z.hi := by omega
      simp [covering,eq] at missing
      exact Nat.not_lt_of_le upper missing
  · intro vacant
    cases eq : covering t p with
    | none => rfl
    | some y => exact False.elim ((hit cov eq).2.2.2.1 vacant)

theorem initial_hit (cov : Covers t tab) (h : initial t = some x) :
    x ∈ items t ∧ x.lo = 0 ∧ tab.raw 0 ≠ none ∧ x.hi = tab.stop 0 := by
  simp [initial] at h
  have mem := (first_ok cov.ordered h.1).1
  obtain ⟨used,stop⟩ := cov.stop x mem 0 (Nat.le_of_eq h.2) (Nat.zero_le _)
  exact ⟨mem,h.2,used,stop.symm⟩

theorem initial_miss (cov : Covers t tab) : initial t = none ↔ tab.raw 0 = none := by
  constructor
  · intro missing
    apply Classical.byContradiction
    intro used
    obtain ⟨y,mem,lo,_⟩ := cov.complete 0 used
    cases eq : first t with
    | none =>
      rw [(first_none cov.ordered).mp eq] at mem
      contradiction
    | some z =>
      have least := (first_ok cov.ordered eq).2 y mem
      have zero : z.lo = 0 := by omega
      simp [initial,eq,zero] at missing
  · intro vacant
    cases eq : initial t with
    | none => rfl
    | some y => exact False.elim ((initial_hit cov eq).2.2.1 vacant)

def candidate (tree : Tree) (b : Nat) : Option (Nat × Nat) :=
  match covering tree b with
  | none => some (b,3)
  | some y =>
    if y.hi = top then
      match initial tree with
      | none => some (0,4)
      | some z => if z.hi = top then none else some (z.hi+1,4)
    else some (y.hi+1,3)

private theorem last_or_lt (ok : Valid tab) (used : tab.raw p ≠ none) :
    tab.stop p = top ↔ ¬ tab.stop p < top := by
  obtain ⟨key,found⟩ := Option.ne_none_iff_exists'.mp used
  have le := (ok.extent _ key found).2.1
  omega

theorem candidate_eq (cov : Covers t tab) (ok : Valid tab) (b : Nat) :
    candidate t b = FundedIntervals.candidate tab b := by
  unfold candidate FundedIntervals.candidate
  cases h : covering t b with
  | none => simp [(miss cov).mp h]
  | some y =>
    obtain ⟨_,_,_,used,stop⟩ := hit cov h
    simp only [used,↓reduceIte,stop,last_or_lt ok used]
    by_cases room : tab.stop b < top
    · simp [room]
    simp only [room,not_false_eq_true,↓reduceIte]
    cases e : initial t with
    | none => simp [(initial_miss cov).mp e]
    | some z =>
      obtain ⟨_,_,zero,finish⟩ := initial_hit cov e
      simp only [zero,↓reduceIte,finish,last_or_lt ok zero]
      by_cases fit : tab.stop 0 < top <;> simp [fit]

end Fastpq.Security.FundedSearch
