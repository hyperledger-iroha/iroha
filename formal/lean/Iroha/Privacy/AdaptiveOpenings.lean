import Std

/-!
# Adaptive opening transcripts

Each query names an attempt and a point. A plan may repeat a point, interleave
attempts and stop according to earlier answers. For two response functions it
suffices to translate the coins at the positions on the realized path. This is
an opening-only statement. The interpolation hypothesis is separate from the
proof that translating by a path-dependent vector is invertible.

A commitment or side channel that changes the next query without being part of
the coupled view violates the plan hypothesis. No Fiat–Shamir or hash security
claim follows from this theorem.
-/

namespace Iroha.Privacy.AdaptiveOpenings

variable {Q A C : Type}

/-- A finite observer after conditioning on its own public random tape. -/
inductive Plan (Q A : Type) where
  | stop
  | ask (point : Q) (next : A → Plan Q A)

/-- Every visible opening in order, retaining repeats. -/
def view : Plan Q A → (Q → A) → List (Q × A)
  | .stop, _ => []
  | .ask q next, answer =>
      (q, answer q) :: view (next (answer q)) answer

/-- Agreement only on an actual path forces the same adaptive path. -/
theorem replay (plan : Plan Q A) (left right : Q → A)
    (agree : ∀ qa ∈ view plan left, right qa.1 = qa.2) :
    view plan right = view plan left := by
  induction plan with
  | stop => rfl
  | ask q next ih =>
    have h : right q = left q := agree (q, left q) (by simp [view])
    simp only [view, h]
    rw [ih (left q)]
    intro qa member
    exact agree qa (by simp [view, member])

/-- The two idealized fixed-opening experiments use the same coin space.
A translation is supplied for each transcript, including its query positions.
Its inverse on that same transcript is required independently of the coins. -/
structure Translation (plan : Plan Q A) (left right : C → Q → A) where
  forward : List (Q × A) → C → C
  backward : List (Q × A) → C → C
  cancelF : ∀ t c, backward t (forward t c) = c
  cancelB : ∀ t c, forward t (backward t c) = c
  opensF : ∀ c, ∀ qa ∈ view plan (left c),
    right (forward (view plan (left c)) c) qa.1 = qa.2
  opensB : ∀ c, ∀ qa ∈ view plan (right c),
    left (backward (view plan (right c)) c) qa.1 = qa.2

/-- A path-dependent translation still pairs the complete coin spaces
bijectively. For finite uniform independent coins this preserves the law of
the transcript including its stopping time. -/
theorem couple (plan : Plan Q A) (left right : C → Q → A)
    (maps : Translation plan left right) :
    ∃ f g : C → C,
      (∀ c, g (f c) = c) ∧ (∀ c, f (g c) = c) ∧
      (∀ c, view plan (right (f c)) = view plan (left c)) := by
  let f := fun c => maps.forward (view plan (left c)) c
  let g := fun c => maps.backward (view plan (right c)) c
  have sameF (c) : view plan (right (f c)) = view plan (left c) :=
    replay plan _ _ (maps.opensF c)
  have sameB (c) : view plan (left (g c)) = view plan (right c) :=
    replay plan _ _ (maps.opensB c)
  refine ⟨f, g, ?_, ?_, sameF⟩
  · intro c
    change maps.backward (view plan (right (f c))) (f c) = c
    rw [sameF]
    exact maps.cancelF _ _
  · intro c
    change maps.forward (view plan (left (g c))) (g c) = c
    rw [sameB]
    exact maps.cancelB _ _

/-! ## Repeated attempts with public failure or stopping decisions

This separate reduction uses finite distributions represented by lists of
equally likely tickets. States carry the full observable history and whatever
hidden oracle and session state a continuation uses. The relation `same`
must cover both. A stopped run repeats its terminal state on every remaining
ticket. A fresh attempt, including a failed retry, consumes a round.

The caller must supply correct marginals **at every pair of histories** and a
bound on loss of the relation at every related pair. The opening translation
above does not establish these premises for the proof system. -/
namespace Repeated

variable {L R X Y K : Type} {same : L × R → Bool}

/-- A coupling with a common denominator d and at most b bad tickets
when continuing from a matched prefix. Reordering tickets is permitted.
The two individual kernels cannot observe the other experiment's state. -/
structure Round (same : L × R → Bool) where
  left : L → List L
  right : R → List R
  joint : L × R → List (L × R)
  d : Nat
  b : Nat
  positive : 0 < d
  width : ∀ z, (joint z).length = d
  first : ∀ z, ((joint z).map Prod.fst).Perm (left z.1)
  second : ∀ z, ((joint z).map Prod.snd).Perm (right z.2)
  loss : ∀ z, same z → (joint z).countP (fun w => !same w) ≤ b

/-- Expand the full finite distribution, including repeated outcomes. -/
def run (step : K → X → List X) : List K → X → List X
  | [], x => [x]
  | k :: ks, x => (step k x).flatMap (run step ks)

def mass : List (Round same) → Nat
  | [] => 1
  | k :: ks => k.d * mass ks

/-- With denominator `mass`, this is the numerator of the sum of the
per-round fractions b/d. No assumption of independence between events. -/
def budget : List (Round same) → Nat
  | [] => 0
  | k :: ks => k.b * mass ks + k.d * budget ks

/-- Every still-matched pair has at least d−b good continuations. A
bound b larger than d gives no guarantee at that round. -/
def survivors : List (Round same) → Nat
  | [] => 1
  | k :: ks => (k.d - k.b) * survivors ks

/-- The maximum number of unmatched final tickets allowed by the product
of the conditional survival bounds. -/
def lossCap (ks : List (Round same)) : Nat := mass ks - survivors ks

/-- The survival bound never charges more than the sum of per-round losses. -/
theorem improvesUnion (ks : List (Round same)) : lossCap ks ≤ budget ks := by
  suffices mass ks ≤ budget ks + survivors ks by unfold lossCap; omega
  induction ks with
  | nil => simp [mass, budget, survivors]
  | cons k ks ih =>
    simp only [mass, budget, survivors]
    have split : k.d ≤ k.b + (k.d - k.b) := by omega
    calc
      _ ≤ (k.b + (k.d - k.b)) * mass ks := Nat.mul_le_mul_right _ split
      _ ≤ k.b * mass ks + (k.d - k.b) * (budget ks + survivors ks) := by
        rw [Nat.add_mul]
        exact Nat.add_le_add_left (Nat.mul_le_mul_left _ ih) _
      _ ≤ _ := by
        rw [Nat.mul_add, ← Nat.add_assoc]
        exact Nat.add_le_add_right
          (Nat.add_le_add_left (Nat.mul_le_mul_right _ (Nat.sub_le _ _)) _) _

private theorem project (f : X → Y) (joint : K → X → List X) (single : K → Y → List Y)
    (marginal : ∀ k x, ((joint k x).map f).Perm (single k (f x))) (ks : List K) (x : X) :
    ((run joint ks x).map f).Perm (run single ks (f x)) := by
  induction ks generalizing x with
  | nil => simp [run]
  | cons k ks ih =>
    simp only [run, List.map_flatMap]
    refine List.Perm.trans ?_ ((marginal k x).flatMap_right (run single ks))
    rw [List.flatMap_map]
    induction joint k x with
    | nil => simp
    | cons y ys rest =>
      simp only [List.flatMap_cons]
      exact (ih y).append rest

private theorem total (ks : List (Round same)) (z : L × R) :
    (run Round.joint ks z).length = mass ks := by
  induction ks generalizing z with
  | nil => rfl
  | cons k ks ih =>
    simp only [run, mass, ← k.width z]
    induction k.joint z with
    | nil => simp
    | cons y ys rest =>
      simp only [List.flatMap_cons, List.length_append, ih, rest, List.length_cons, Nat.succ_mul]
      omega

/-- Both marginal experiments have exactly the same nonzero total mass. -/
theorem pairedMass (ks : List (Round same)) (z : L × R) :
    0 < mass ks ∧ (run Round.left ks z.1).length = mass ks ∧
    (run Round.right ks z.2).length = mass ks := by
  have hl := (project Prod.fst Round.joint Round.left Round.first ks z).length_eq
  have hr := (project Prod.snd Round.joint Round.right Round.second ks z).length_eq
  simp only [List.length_map, total] at hl hr
  refine ⟨?_, hl.symm, hr.symm⟩
  clear hl hr
  induction ks with
  | nil => exact Nat.zero_lt_one
  | cons k ks ih => exact Nat.mul_pos k.positive ih

private theorem partition (p : X → Bool) (xs : List X) :
    xs.countP p + xs.countP (fun x => !p x) = xs.length := by
  induction xs with
  | nil => rfl
  | cons x xs ih => cases h : p x <;> simp [h] <;> omega

private theorem countTail (f : X → List X) (p : X → Bool) (xs : List X) (n : Nat)
    (bound : ∀ x, p x → n ≤ (f x).countP p) :
    xs.countP p * n ≤ (xs.flatMap f).countP p := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.flatMap_cons, List.countP_append, List.countP_cons, Nat.add_mul]
    cases h : p x with
    | false => simp; omega
    | true => have head := bound x h; simp; omega

/-- The number of related terminal histories is at least the product of
the per-round survivor counts. Each related prefix may use a different
coupling. No independence or recovery after a mismatch is required. -/
theorem survivingTickets (ks : List (Round same)) (z : L × R) (start : same z) :
    survivors ks ≤ (run Round.joint ks z).countP same := by
  induction ks generalizing z with
  | nil => simp [run, survivors, start]
  | cons k ks ih =>
    have h : k.d - k.b ≤ (k.joint z).countP same := by
      have t := partition same (k.joint z)
      rw [k.width] at t
      have bad := k.loss z start
      omega
    exact Nat.le_trans (Nat.mul_le_mul_right _ h)
      (countTail _ _ (k.joint z) _ ih)

private theorem event (same p q : X → Bool) (equal : ∀ x, same x → p x = q x)
    (xs : List X) :
    xs.countP p ≤ xs.countP q + xs.countP (fun w => !same w) := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.countP_cons]
    cases h : same x with
    | true => simp [equal x h] <;> omega
    | false => simp <;> split <;> omega

/-- Every test of the visible transcript, including whether or when to stop,
has probability gap at most lossCap/mass in these two experiments. -/
theorem adaptiveGap (ks : List (Round same)) (z : L × R) (start : same z)
    (p : L → Bool) (q : R → Bool) (equal : ∀ w, same w → p w.1 = q w.2) :
    (run Round.left ks z.1).countP p ≤ (run Round.right ks z.2).countP q + lossCap ks ∧
    (run Round.right ks z.2).countP q ≤ (run Round.left ks z.1).countP p + lossCap ks := by
  rw [← (project Prod.fst Round.joint Round.left Round.first ks z).countP_eq p,
      ← (project Prod.snd Round.joint Round.right Round.second ks z).countP_eq q,
      List.countP_map, List.countP_map]
  have h := survivingTickets ks z start
  have part := partition same (run Round.joint ks z)
  rw [total] at part
  unfold lossCap
  have l := event same (p ∘ Prod.fst) (q ∘ Prod.snd) equal (run Round.joint ks z)
  have r := event same (q ∘ Prod.snd) (p ∘ Prod.fst)
    (fun w hw => (equal w hw).symm) (run Round.joint ks z)
  omega

private theorem splitCount (xs : List X) (take answer : X → Bool) :
    xs.countP (fun x => take x && answer x) + xs.countP (fun x => take x && !answer x) =
      xs.countP take := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    cases ht : take x <;> cases ha : answer x <;> simp [ht, ha] <;> omega

private theorem crossBound {x u y v b : Nat} (hit : x ≤ y + b) (miss : v ≤ u + b) :
    x * (y + v) ≤ y * (x + u) + b * (x + u) := by
  calc
    x * (y + v) ≤ x * (y + (u + b)) :=
      Nat.mul_le_mul_left _ (Nat.add_le_add_left miss _)
    _ = x * y + x * u + x * b := by simp only [Nat.mul_add, Nat.add_assoc]
    _ ≤ x * y + (y + b) * u + x * b :=
      Nat.add_le_add_right (Nat.add_le_add_left (Nat.mul_le_mul_right _ hit) _) _
    _ = y * (x + u) + b * (x + u) := by
      simp only [Nat.add_mul, Nat.mul_add]
      ac_rfl

/-- Applying the one-sided estimate to the complementary event in
the opposite direction also bounds the same numerator. -/
private theorem bothDenominators {x u y v b : Nat} (hit : x ≤ y + b) (miss : v ≤ u + b) :
    x * (y + v) ≤ y * (x + u) + b * min (x + u) (y + v) := by
  rcases Nat.le_total (x + u) (y + v) with h | h
  · rw [Nat.min_eq_left h]
    exact crossBound hit miss
  · rw [Nat.min_eq_right h]
    have complement := crossBound miss hit
    rw [Nat.add_comm v y, Nat.add_comm u x] at complement
    simp only [Nat.mul_add, Nat.mul_comm v x, Nat.mul_comm u y,
      Nat.mul_comm v u, Nat.mul_comm y x] at complement ⊢
    omega

/-- Restricting to a public event such as success or stopping at a particular
attempt can amplify the gap. If the two retained counts m and n are positive,
division by m*n bounds the conditional gap by lossCap/max(m,n). A zero count
does not define a conditional law. -/
theorem selectedGap (ks : List (Round same)) (z : L × R) (start : same z)
    (keepL p : L → Bool) (keepR q : R → Bool)
    (select : ∀ w, same w → keepL w.1 = keepR w.2)
    (equal : ∀ w, same w → p w.1 = q w.2) :
    let left := run Round.left ks z.1
    let right := run Round.right ks z.2
    let m := left.countP keepL
    let n := right.countP keepR
    let x := left.countP (fun w => keepL w && p w)
    let y := right.countP (fun w => keepR w && q w)
    x * n ≤ y * m + lossCap ks * min m n ∧
    y * m ≤ x * n + lossCap ks * min m n := by
  have hit := adaptiveGap ks z start (fun w => keepL w && p w) (fun w => keepR w && q w)
    (fun w hw => by simp only [select w hw, equal w hw])
  have miss := adaptiveGap ks z start (fun w => keepL w && !p w) (fun w => keepR w && !q w)
    (fun w hw => by simp only [select w hw, equal w hw])
  dsimp only
  rw [← splitCount _ keepL p, ← splitCount _ keepR q]
  refine ⟨bothDenominators hit.1 miss.2, ?_⟩
  rw [Nat.min_comm]
  exact bothDenominators hit.2 miss.1

/-! Synthetic controls. A refusal is visible as `none`. On a successful
ticket, stop and disclose a side-dependent bit. There are four equiprobable
tickets per attempted call. Stopped histories are padded unchanged. -/
private abbrev History := List (Option Bool)

private def attempt (h : History) (ticket : Option Bool) : History :=
  if h.any Option.isSome then h else ticket :: h

private def retry : Round (fun z : History × History => z.1 == z.2) where
  left h := attempt h (some true) :: List.replicate 3 (attempt h none)
  right h := attempt h (some false) :: List.replicate 3 (attempt h none)
  joint z := (attempt z.1 (some true), attempt z.2 (some false)) ::
    List.replicate 3 (attempt z.1 none, attempt z.2 none)
  d := 4
  b := 1
  positive := by decide
  width _ := rfl
  first _ := .refl _
  second _ := .refl _
  loss := by
    rintro ⟨x, y⟩ h
    obtain rfl : x = y := eq_of_beq h
    simp [List.countP_cons]
    split <;> decide

/-- Seven of sixteen tapes stop with a response. The unconditional gap is
7/16, attaining the product bound and below the union bound 8/16.
Keeping successes alone gives gap 1. -/
example :
    let ks := [retry, retry]
    let l := run Round.left ks []
    let r := run Round.right ks []
    mass ks = 16 ∧ budget ks = 8 ∧ survivors ks = 9 ∧ lossCap ks = 7 ∧
    l.countP (fun h => h.any Option.isSome) = 7 ∧
    r.countP (fun h => h.any Option.isSome) = 7 ∧
    l.countP (fun h => h.contains (some true)) = 7 ∧
    r.countP (fun h => h.contains (some true)) = 0 ∧
    l.countP (· == [some true]) = 4 ∧ l.countP (· == [some true, none]) = 3 ∧
    l.countP (· == [none, none]) = 9 := by decide

/-- With three matched refusals or releases and one mismatch, one side
retains three tickets and the other retains two. The selected gap 1/3
attains the stronger bound. Retaining a ticket is itself observable. -/
example :
    let a : List (Option Bool) := [none, some false, some false, some true]
    let b : List (Option Bool) := [none, some false, some false, none]
    let loss := (a.zip b).countP (fun z => z.1 != z.2)
    let m := a.countP Option.isSome
    let n := b.countP Option.isSome
    let x := a.countP (· == some true)
    let y := b.countP (· == some true)
    loss = 1 ∧ m = 3 ∧ n = 2 ∧ x * n = y * m + loss * min m n := by decide

/-- Matching single-call marginals cannot replace conditional agreement.
The two observations disagree half the time only for fresh independent bits. -/
example :
    let fresh := [(false, false), (false, true), (true, false), (true, true)]
    let reused := [(false, false), (false, false), (true, true), (true, true)]
    fresh.countP Prod.fst = reused.countP Prod.fst ∧
    fresh.countP Prod.snd = reused.countP Prod.snd ∧
    fresh.countP (fun z => z.1 != z.2) = 2 ∧
    reused.countP (fun z => z.1 != z.2) = 0 := by decide

end Repeated

end Iroha.Privacy.AdaptiveOpenings
