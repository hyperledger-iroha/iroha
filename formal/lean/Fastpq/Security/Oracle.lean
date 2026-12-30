import Fastpq.Security.Game

/-! Appendix C.3. Typed addresses, backward resolution and the two-sided
change of the bad-database predicate. Contexts and whole payloads are
represented by injective natural number labels. An answer retains its
oracle tag, so equal bit strings from different tapes never collide. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn chain(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(

namespace Fastpq.Security.Oracle

inductive Tag where
  | digest
  | tape (round : Nat)
  deriving DecidableEq

abbrev Key := Tag × Nat

/-- The position label includes tree, level and index. OOD payloads
are leaves in their own domain. Tape ordinals are one-based. -/
inductive Address where
  | leaf (ctx pos payload : Nat)
  | parent (ctx pos left right : Nat)
  | chain (ctx round tape root : Nat)
  | draw (ctx round predecessor : Nat)
  deriving DecidableEq

def tag : Address → Tag
  | .draw _ i _ => .tape i
  | _ => .digest

def refs : Address → List Key
  | .leaf .. => []
  | .parent _ _ l r => [(.digest,l), (.digest,r)]
  | .chain _ i t r => [(.tape i,t), (.digest,r)]
  | .draw _ _ s => [(.digest,s)]

abbrev Cell := Address × Nat
abbrev Table := List Cell

def output (c : Cell) : Key := (tag c.1, c.2)
def exposed (d : Table) := d.flatMap fun c => output c :: refs c.1

theorem exposed_size (d : Table) : (exposed d).length ≤ 3*d.length := by
  induction d with
  | nil => simp [exposed]
  | cons c d ih =>
    have h : (refs c.1).length ≤ 2 := by cases c.1 <;> simp [refs]
    simp only [exposed, List.flatMap_cons, List.length_append, List.length_cons] at ih ⊢
    omega

theorem mentioned {a : Address} {d : Table} {y : Nat} {k : Key}
    (mem : (a,y) ∈ d) (ref : k ∈ refs a) : k ∈ exposed d :=
  List.mem_flatMap.mpr ⟨(a,y), mem, .tail _ ref⟩

/-- Expand child digests and earlier tapes, retaining missing markers.
A client can check the expected context, shape and tags in this view.
Depth truncation makes the lookup total even for malformed records. -/
inductive View where
  | absent
  | node (addr : Address) (children : List View)

def earlier (round : Nat) : Tag → Bool
  | .digest => true
  | .tape j => decide (j < round)

def recover (d : Table) (round : Nat) : Nat → Key → View
  | 0, _ => .absent
  | n+1, k =>
    if earlier round k.1 then
      match d.find? (fun c => decide (output c = k)) with
      | none => .absent
      | some c => .node c.1 ((refs c.1).map (recover d round n))
    else .absent

/-- Induct on the depth of a lookup, including failed lookups. -/
theorem unchanged (d : Table) (c : Cell) (i : Nat)
    (safe : output c ∉ exposed d ∨ earlier i (output c).1 = false)
    (n : Nat) (k : Key) (known : k ∈ exposed d ∨ earlier i (output c).1 = false) :
    recover (c::d) i n k = recover d i n k := by
  induction n generalizing k with
  | zero => rfl
  | succ n ih =>
    rw [recover, recover]
    split
    next prior =>
      have ne : output c ≠ k := by
        intro eq
        rw [← eq] at prior
        rcases safe with h|h
        · rcases known with h'|h'
          · exact h (eq.symm ▸ h')
          · simp [prior] at h'
        · simp [prior] at h
      rw [List.find?_cons_of_neg (by simp [ne])]
      cases lookup : d.find? (fun z => decide (output z = k)) with
      | none => rfl
      | some z =>
        apply congrArg (View.node z.1)
        apply List.map_congr_left
        intro j hj
        exact ih j (.inl (mentioned (List.mem_of_find?_eq_some lookup) hj))
    next => rfl

/-- Twenty chain edges and up to 24 levels suffice on the q77 path.
Only the predecessor digest seeds recovery. -/
def previous (d : Table) : Address → View
  | .draw _ i s => recover d i 44 (.digest,s)
  | _ => .absent

theorem own (d : Table) (a : Address) (y : Nat) :
    previous ((a,y)::d) a = previous d a := by
  cases a with
  | draw ctx i s =>
    have h : earlier i (output (.draw ctx i s,y)).1 = false := by simp [earlier, output, tag]
    exact unchanged d _ i (.inr h) 44 _ (.inr h)
  | _ => rfl

theorem prior (d : Table) (c z : Cell) (clean : output c ∉ exposed d) (mem : z ∈ d) :
    previous (c::d) z.1 = previous d z.1 := by
  rcases z with ⟨a,y⟩
  cases a with
  | draw ctx i s =>
    exact unchanged d c i (.inl clean) 44 (.digest,s) (.inl (mentioned mem (.head _)))
  | _ => rfl

/-- This is the interface to the interactive analysis. The predicate tests
the first exception for a recovered public context and the next raw value.
An invalid or incomplete prefix can always be assigned the empty event. -/
abbrev Test := Address → View → Nat → Bool

def flagged (test : Test) (d : Table) : Prop :=
  ¬ (d.map output).Nodup ∨ ∃ c ∈ d, test c.1 (previous d c.1) c.2 = true

theorem empty (test : Test) : ¬ flagged test [] := by simp [flagged]

theorem stable (test : Test) (d : Table) (a : Address) (y : Nat)
    (clean : output (a,y) ∉ exposed d) (ok : test a (previous d a) y = false) :
    flagged test ((a,y)::d) ↔ flagged test d := by
  have new : output (a,y) ∉ d.map output := by
    intro h
    obtain ⟨z,mem,eq⟩ := List.mem_map.mp h
    apply clean
    exact List.mem_flatMap.mpr ⟨z,mem, List.mem_cons.mpr (.inl eq.symm)⟩
  simp only [flagged, List.map_cons, List.nodup_cons, new, not_false_eq_true, true_and]
  apply or_congr_right
  constructor
  · rintro ⟨c,mem,h⟩
    rcases List.mem_cons.mp mem with rfl|m
    · simp [own, ok] at h
    · rw [prior d _ c clean m] at h
      exact ⟨c,m,h⟩
  · rintro ⟨c,m,h⟩
    exact ⟨c,.tail _ m,by rw [prior d _ c clean m]; exact h⟩

noncomputable def changes (test : Test) (d : Table) (a : Address) (y : Nat) : Bool := by
  classical
  exact decide (¬ (flagged test ((a,y)::d) ↔ flagged test d))

private theorem hits (xs : List Nat) (a : Address) (targets : List Key)
    (nd : xs.Nodup) :
    xs.countP (fun y => decide (output (a,y) ∈ targets)) ≤ targets.length := by
  induction targets with
  | nil => simp
  | cons k ks ih =>
    have aux (ys : List Nat) :
        ys.countP (fun y => decide (output (a,y) ∈ k::ks)) ≤
        ys.countP (fun y => decide (output (a,y) ∈ ks)) + ys.count k.2 := by
      induction ys with
      | nil => simp
      | cons y ys h =>
        simp only [List.countP_cons, List.count_cons]
        by_cases eq : output (a,y) = k
        · have hk : y = k.2 := congrArg Prod.snd eq
          simp only [beq_iff_eq, hk, if_true] at *
          split <;> omega
        · simp only [List.mem_cons, eq, false_or] at *
          omega
    have h := aux xs
    rw [nd.count] at h
    simp only [List.length_cons]
    split at h <;> omega

theorem change_count (test : Test) (d : Table) (a : Address) (xs : List Nat)
    (nd : xs.Nodup) :
    xs.countP (changes test d a) ≤ xs.countP (test a (previous d a)) + 3*d.length := by
  classical
  have aux (ys : List Nat) :
      ys.countP (changes test d a) ≤ ys.countP (test a (previous d a)) +
        ys.countP (fun y => decide (output (a,y) ∈ exposed d)) := by
    induction ys with
    | nil => simp
    | cons y ys ih =>
      have h : changes test d a y = true →
          test a (previous d a) y = true ∨ output (a,y) ∈ exposed d := by
        intro ct
        by_cases clean : output (a,y) ∈ exposed d
        · exact .inr clean
        cases eq : test a (previous d a) y with
        | true => exact .inl rfl
        | false => simp [changes,stable test d a y clean eq] at ct
      simp only [List.countP_cons, decide_eq_true_eq]
      split <;> split <;> split <;> first | omega | grind
  exact Nat.le_trans (aux xs) (Nat.add_le_add_left
    (Nat.le_trans (hits xs a _ nd) (exposed_size d)) _)


/-- Uniform output alphabets, with the complete raw tape encoded as a
single label. The minimum size covers both 32-byte oracles. -/
structure Alphabet where
  values : Address → List Nat
  unique : ∀ a, (values a).Nodup
  size : ∀ a, 2^256 ≤ (values a).length

def localRate (o : Alphabet) (test : Test) (ε : Rat) : Prop :=
  ∀ d a, ((o.values a).countP (test a (previous d a)) : Rat) ≤
    ((o.values a).length : Rat) * ε

/-- Two-sided insertion rate, capped even for budgets beyond the alphabet. -/
def delta (ε : Rat) (t : Nat) : Rat := min 1 (ε + ((3*(t-1) : Nat) : Rat) / 2^256)

theorem insertion {o : Alphabet} {test : Test} {ε : Rat} (rare : localRate o test ε)
    (a : Address) (d : Table) {t : Nat} (small : d.length < t) :
    ((o.values a).countP (changes test d a) : Rat) ≤
      ((o.values a).length : Rat) * delta ε t := by
  have bound := Rat.natCast_le_natCast.mpr (change_count test d a _ (o.unique a))
  rw [Rat.natCast_add] at bound
  have r := rare d a
  have n : ((3*d.length : Nat) : Rat) ≤ ((3*(t-1) : Nat) : Rat) :=
    Rat.natCast_le_natCast.mpr (by omega)
  have m := Rat.natCast_le_natCast.mpr (o.size a)
  rw [Rat.natCast_pow] at m
  have m' : (2:Rat)^256 ≤ ((o.values a).length : Rat) := m
  have sub := Rat.mul_le_mul_of_nonneg_right m' (Rat.natCast_nonneg (a := 3*(t-1)))
  have div : ((3*(t-1) : Nat) : Rat) ≤ ((o.values a).length : Rat) *
      (((3*(t-1) : Nat) : Rat) / 2^256) := by
    apply Rat.le_of_mul_le_mul_right _ (show (0:Rat) < 2^256 by decide +kernel)
    rw [Rat.mul_assoc, Rat.div_mul_cancel (by decide +kernel), Rat.mul_comm]
    exact sub
  rw [delta,Rat.min_def]
  split
  · rw [Rat.mul_one]
    exact Rat.natCast_le_natCast.mpr List.countP_le_length
  · grind

/-- A lazy-sampled run. Repeated reads are deterministic and contracted.
New query addresses may depend on all previous answers. The last rule is
the interface to verifier record recovery on a false statement. -/
inductive Run (o : Alphabet) (test : Test) : Nat → Table → Game.Tree Nat → Prop where
  | finish {n d b} (record : b = true → flagged test d) : Run o test n d (.stop b)
  | ask {n d next} (a : Address) (pos : 0 < (o.values a).length)
      (fresh : a ∉ d.map Prod.fst)
      (branches : ∀ y ∈ o.values a, Run o test n ((a,y)::d) (next y)) :
      Run o test (n+1) d (.read (o.values a) pos next)

theorem budget {o : Alphabet} {test : Test} {ε : Rat} (rare : localRate o test ε)
    {d tree n t} (run : Run o test n d tree)
    (remain : d.length + n ≤ t) (clear : ¬flagged test d) :
    Game.Safe tree (List.replicate n (delta ε t)) := by
  classical
  induction run with
  | @finish n d b record =>
    cases b
    · exact .reject _
    · exact False.elim (clear (record rfl))
  | @ask n d next a pos _ branches ih =>
    rw [List.replicate_succ]
    apply Game.Safe.step (insertion rare a d (t := t) (by omega))
    intro y hy same
    simp only [changes, decide_eq_false_iff_not] at same
    exact ih y hy (by simp; omega) (fun h => clear ((Classical.byContradiction same).mp h))

private theorem sumRep (x : Rat) (t : Nat) :
    (List.replicate t x).sum = (t : Rat)*x := by
  induction t with
  | zero => simp
  | succ t ih =>
    rw [List.replicate_succ, List.sum_cons, ih, Rat.natCast_add]
    grind

theorem classical {o : Alphabet} {test : Test} {ε : Rat} (rare : localRate o test ε)
    {tree t} (run : Run o test t [] tree) (positive : 0 ≤ ε) :
    Game.prob tree ≤ (t : Rat) * delta ε t := by
  rw [← sumRep]
  apply Game.sound (budget rare run (by simp) (empty _))
  intro e mem
  have h := (List.mem_replicate.mp mem).2
  subst e
  rw [delta,Rat.min_def]
  split
  · decide
  apply Rat.add_nonneg positive
  rw [Rat.div_def]
  exact Rat.mul_nonneg Rat.natCast_nonneg (by decide +kernel)

set_option maxRecDepth 8192 in
set_option maxHeartbeats 2000000 in
theorem classical_example {o : Alphabet} {test : Test}
    (rare : localRate o test Game.costs.sum) {tree} (run : Run o test (2^40) [] tree) :
    Game.prob tree < 1/2^157 :=
  Std.lt_of_le_of_lt (classical rare run (by decide +kernel)) (by decide +kernel)

end Fastpq.Security.Oracle
