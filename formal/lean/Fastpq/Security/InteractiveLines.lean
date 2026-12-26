import Fastpq.Security.InteractiveWidth
import Fastpq.Security.InteractiveTapes
import Fastpq.Security.PrivacyCRT

/-! Partition the full coefficient vector space into lines parallel to any
specified coordinate. On every line the verifier's actual zip/foldl mixture
has slope equal to the specified residue. The pivot may vary by candidate. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn combined_slots<
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const CONSTRAINTS:

namespace Fastpq.Security
namespace CandidateWidth
open Lean.Grind Fastpq.AirEvaluator Fastpq.OpeningPrivacy Fastpq.FixedAirInputs
open Fastpq.FixedColumnGeometry
open Fastpq.QuerySampler (modulus)
noncomputable section
variable {K : Type} [Field K]

private theorem mix_head (a r : K) (alpha rows : List K) :
    mix (a::alpha) (r::rows) = r*a + mix alpha rows := by
  let step := fun (acc : K) (p : K × K) => acc + p.1*p.2
  have shift (pairs : List (K × K)) (z c : K) :
      pairs.foldl step (c+z) = c + pairs.foldl step z := by
    induction pairs generalizing z with
    | nil => rfl
    | cons p ps ih =>
      simp only [List.foldl_cons,step,AddCommMonoid.add_assoc]
      exact ih _
  have h := shift (rows.zip alpha) 0 (r*a)
  simpa only [mix, List.zip_cons_cons, List.foldl_cons, step, Semiring.add_zero,
    AddCommMonoid.zero_add] using h

private def dot {n : Nat} (r a : Fin n → K) := mix (List.ofFn a) (List.ofFn r)

private theorem dot_head (r : Fin (n+1) → K) (a : K) (v : Fin n → K) :
    dot r (prepend a v) = r 0 * a + dot (fun i => r i.succ) v := by
  rw [dot,List.ofFn_succ,List.ofFn_succ (f := r),mix_head]
  rfl

/-- The list is a partition in the strong sense that summing *any*
nonnegative integer-valued function over the lines preserves its sum over
the original vectors. No division or choice of a chart is needed. -/
private theorem partition (coins : List K) (n : Nat) (r : Fin (n+1) → K)
    (pivot : Fin (n+1)) :
    ∃ lines : List (K → Fin (n+1) → K),
      lines.length = coins.length^n ∧
      (∀ f : (Fin (n+1) → K) → Nat, tally (vectors coins (n+1)) f =
        tally lines (fun line => tally coins (fun t => f (line t)))) ∧
      ∀ line ∈ lines, ∀ t, dot r (line t) = dot r (line 0) + t*r pivot := by
  have first (k : Nat) (row : Fin (k+1) → K) :
      ∃ lines : List (K → Fin (k+1) → K),
        lines.length = coins.length^k ∧
        (∀ f : (Fin (k+1) → K) → Nat, tally (vectors coins (k+1)) f =
          tally lines (fun line => tally coins (fun t => f (line t)))) ∧
        ∀ line ∈ lines, ∀ t, dot row (line t) = dot row (line 0) + t*row 0 := by
    refine ⟨(vectors coins k).map (fun tail t => prepend t tail),
      by rw [List.length_map,vectorCount],?_,?_⟩
    · intro f
      rw [vectors,Tapes.tally_flatMap,tally_map]
      simp only [tally_map]
      exact tally_swap coins (vectors coins k) (fun t tail => f (prepend t tail))
    · intro line hl t
      obtain ⟨tail,_,rfl⟩ := List.mem_map.mp hl
      rw [dot_head,dot_head,Semiring.mul_zero,AddCommMonoid.zero_add,
        CommSemiring.mul_comm,AddCommMonoid.add_comm]
  induction n with
  | zero =>
    have e : pivot = 0 := by omega
    subst pivot
    exact first 0 r
  | succ n ih =>
    induction pivot using Fin.cases with
    | zero => exact first _ r
    | succ i =>
      obtain ⟨lines, count, all, linear⟩ := ih (fun j => r j.succ) i
      let extend := fun (a : K) (line : K → Fin (n+1) → K) (t : K) => prepend a (line t)
      refine ⟨coins.flatMap (fun a => lines.map (extend a)), ?_, ?_, ?_⟩
      · rw [List.length_flatMap]
        simp only [List.length_map,count]
        change tally coins (fun _ => coins.length^n) = _
        rw [tally_const,Nat.pow_succ,Nat.mul_comm]
      · intro f
        rw [vectors,Tapes.tally_flatMap,Tapes.tally_flatMap]
        apply tally_congr
        intro a _
        rw [tally_map,tally_map]
        exact all (fun rest => f (prepend a rest))
      · intro line hl t
        obtain ⟨a,_,mem⟩ := List.mem_flatMap.mp hl
        obtain ⟨l,member,rfl⟩ := List.mem_map.mp mem
        unfold extend
        rw [dot_head,dot_head,linear l member t]
        exact (AddCommMonoid.add_assoc ..).symm

private theorem reindex (xs : List A) (f : A → Nat) :
    tally xs f = tally (List.finRange xs.length) (fun i => f (xs.get i)) := by
  have same : (List.finRange xs.length).map xs.get = xs := by
    rw [List.finRange,List.map_ofFn]
    exact List.ofFn_getElem
  exact (congrArg (fun ys => tally ys f) same).symm.trans (tally_map _ _ _)

/-- A single nonzero slot gives the precise coordinate-line witness for
uniform independent extension coefficients in the original slot order. -/
theorem mix_lines (coins : List K) (r : Fin (n+1) → K) (i : Fin (n+1)) (nz : r i ≠ 0) :
    Nonempty (CoordinateLines coins (vectors coins (n+1)) (coins.length^n)
      (fun a => mix (List.ofFn a) (List.ofFn r))) := by
  obtain ⟨ls,card,total,linear⟩ := partition coins n r i
  rw [← card]
  refine ⟨⟨ls.get,fun f => (total f).trans (reindex _ _),r i,nz,
    fun j => dot r (ls.get j 0),?_⟩⟩
  intro j x
  exact linear (ls.get j) (List.get_mem _ _) x

variable {B : Type} [Field B] [IsCharP B modulus] [DecidableEq K]

def slotsAt (m : Map B K) (d : PublicData K) (r : Row K) (h : K) :=
  residues d.ledger d.statement (d.checker m h) (r h) (r (m.apply (rotation : B)*h))

omit [DecidableEq K] in
private theorem on_list (coins : List K) (n : Nat) (rs : List K) (len : rs.length = n+1)
    (violation : ∃ v ∈ rs, v ≠ 0) :
    Nonempty (CoordinateLines coins (vectors coins (n+1)) (coins.length^n)
      (fun a => mix (List.ofFn a) rs)) := by
  let r := fun i : Fin (n+1) => rs[i.val]'(by omega)
  have eq : List.ofFn r = rs := by
    apply List.ext_getElem
    · rw [List.length_ofFn,len]
    intro i h _
    rw [List.getElem_ofFn]
  obtain ⟨v,hv,nz⟩ := violation
  rw [← eq] at hv ⊢
  obtain ⟨i,rfl⟩ := List.mem_ofFn.mp hv
  exact mix_lines coins r i nz

set_option exponentiation.threshold 924 in
/-- Instantiate the entire false-AIR premise, including the mixed width
and the coordinate partition. The only statement-specific data are the
subgroup point and one nonzero entry of the compiled residue vector there. -/
theorem uniform_false_air (m : Map B K) (d : PublicData K) {D coins : List K}
    {word : Row K} (card : coins.length = Game.k) (h : Row K → K)
    (roots : ∀ r, Candidate D word r → h r ^ 65536 = 1)
    (violation : ∀ r, Candidate D word r → ∃ v ∈ slotsAt m d r (h r), v ≠ 0) :
    Nonempty (FalseAir coins D word (vectors coins 923) (coins.length^922)
      (numerator m d)) := by
  have line (r) (c : Candidate D word r) :
      Nonempty (CoordinateLines coins (vectors coins 923) (coins.length^922)
        (fun a => numerator m d a r (h r))) :=
    on_list coins 922 (slotsAt m d r (h r)) (residues_length ..) (violation r c)
  have size : (vectors coins 923).length = Game.k * coins.length^922 := by
    rw [vectorCount,← card]
    exact Nat.pow_succ'
  have base : 0 < coins.length := by rw [card]; decide
  have pos : 0 < coins.length^922 := Nat.pow_pos base
  exact ⟨falseAir m d id size pos h roots (fun r c => Classical.choice (line r c))⟩

end
end CandidateWidth

namespace Tapes
open Sampling
noncomputable section
variable {A : Type}

private theorem splitTape (alphabet : List Nat) (m n : Nat) (g : List Nat → Nat) :
    tally (tapes alphabet (m+n)) g =
      tally (tapes alphabet m) (fun l => tally (tapes alphabet n) (fun r => g (l++r))) := by
  induction m generalizing g with
  | zero => simp [tapes]
  | succ m ih =>
    rw [Nat.succ_add,tally_tapes,tally_tapes alphabet m]
    apply tally_congr
    intro a _
    exact ih (fun t => g (a::t))

private theorem lengthOfTape {alphabet xs : List Nat} {m : Nat}
    (h : xs ∈ tapes alphabet m) : xs.length = m := by
  induction m generalizing xs with
  | zero => simp [tapes] at h; simp [h]
  | succ m ih =>
    rw [tapes] at h
    obtain ⟨a,_,mem⟩ := List.mem_flatMap.mp h
    obtain ⟨tail,htail,rfl⟩ := List.mem_map.mp mem
    rw [List.length_cons,ih htail]

def groupLimbs (encode : List Nat → A) : (n : Nat) → List Nat → Fin n → A
  | 0, _ => Fin.elim0
  | n+1, xs => prepend (encode (xs.take 4)) (groupLimbs encode n (xs.drop 4))

/-- Grouping the accepted limbs four at a time gives the very product
measure used by the coordinate-line argument. -/
theorem vector_law (encode : List Nat → A) (n : Nat) (f : (Fin n → A) → Nat) :
    tally (tapes (List.range Game.p) (4*n)) (fun l => f (groupLimbs encode n l)) =
      tally (vectors (canonical 4 encode) n) f := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [Nat.mul_succ,Nat.add_comm (4*n),splitTape,vectors,tally_flatMap]
    conv =>
      rhs
      arg 1
      unfold canonical outcomes
      rw [List.filterMap_eq_map']
    rw [tally_map]
    apply tally_congr
    intro head hh
    have len := lengthOfTape hh
    rw [tally_map]
    apply Eq.trans _ (ih (fun v => f (prepend (encode head) v)))
    apply tally_congr
    intro tail _
    have first : (head++tail).take 4 = head := by rw [← len,List.take_left]
    have rest : (head++tail).drop 4 = tail := by rw [← len,List.drop_left]
    rw [groupLimbs,first,rest]

theorem vector_measure (encode : List Nat → A) (n : Nat) (f : (Fin n → A) → Nat) :
    tally (canonical (4*n) (groupLimbs encode n)) f =
      tally (vectors (canonical 4 encode) n) f := by
  unfold canonical outcomes
  rw [List.filterMap_eq_map',tally_map]
  exact vector_law encode n f

/-- Full 923-vector challenge on 3698 raw words. Every vector includes
four canonical limbs per slot. A missing limb aborts the draw. -/
def vectorDraw (encode : List Nat → A) (n : Nat) :
    Draw (vectors (canonical 4 encode) n) := by
  let d : Draw (canonical (4*n) (groupLimbs encode n)) :=
    rawDraw (4*n) (fun l => some (groupLimbs encode n l))
  refine ⟨d.tapes, d.positive, d.decode, fun event => ?_⟩
  have lengths := vector_measure encode n (fun _ => 1)
  simp only [tally_const,Nat.mul_one] at lengths
  rw [← lengths, ← vector_measure]
  exact d.balanced event

def coefficientDraw (encode : List Nat → A) :
    Draw (vectors (canonical 4 encode) 923) := vectorDraw encode 923

end
end Tapes
end Fastpq.Security
