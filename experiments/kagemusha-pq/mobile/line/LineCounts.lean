import AdaptiveLine

/-!
A finite uniform law is specified by listing each conjugation-fixed
mask matrix exactly once. No distribution on the entire extension
field or on the set of packets is assumed. Both experiments have
the same prefix, encoded in the same challenge and output functions.
-/
namespace RankTwo.AdaptiveLine
open Lean.Grind Setup RankTwo.Rows RankTwo.Coupled
open scoped Classical

private theorem bound {X : Type u} {P Q : X → Prop}
    (f : Subtype P → Subtype Q) (g : Subtype Q → Subtype P)
    (gf : ∀ m, g (f m) = m) (l r : List X) (nd : l.Nodup)
    (ok : ∀ x ∈ l, P x) (hit : ∀ m : Subtype P, m.val ∈ l → (f m).val ∈ r) :
    l.length ≤ r.length := by
  induction l generalizing r with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨fresh,tail⟩ := List.nodup_cons.mp nd
    let a : Subtype P := ⟨x,ok x List.mem_cons_self⟩
    have ha := hit a List.mem_cons_self
    have step : xs.length ≤ (r.erase (f a).val).length := by
      refine ih _ tail (fun y hy => ok y (List.mem_cons_of_mem _ hy)) ?_
      intro m hm
      have ne : (f m).val ≠ (f a).val := by
        intro eq
        have h : m = a := by rw [← gf m,← gf a,show f m = f a from Subtype.ext eq]
        rw [h] at hm
        exact fresh hm
      exact (List.mem_erase_of_ne ne).mpr (hit m (List.mem_cons_of_mem _ hm))
    rw [List.length_erase_of_mem ha] at step
    have positive := List.length_pos_of_mem ha
    rw [List.length_cons]
    omega

private theorem counts {X : Type u} {Y : Type v} (masks : List X)
    (base : X → Prop) (nd : masks.Nodup) (all : ∀ m, m ∈ masks ↔ base m)
    (a b : X → Y) (p : Y)
    (f : {x // base x ∧ a x = p} → {x // base x ∧ b x = p})
    (g : {x // base x ∧ b x = p} → {x // base x ∧ a x = p})
    (gf : ∀ m, g (f m) = m) (fg : ∀ m, f (g m) = m) :
    (masks.map a).count p = (masks.map b).count p := by
  have selected (u : X → Y) (x : X) :
      x ∈ masks.filter ((· == p) ∘ u) ↔ base x ∧ u x = p := by
    rw [List.mem_filter, all]
    simp only [Function.comp_apply,beq_iff_eq]
  simp only [List.count_eq_length_filter,List.filter_map,List.length_map]
  apply Nat.le_antisymm
  · exact bound f g gf _ _ (nd.sublist List.filter_sublist)
      (fun x hx => (selected a x).mp hx) (fun m _ => (selected b _).mpr (f m).property)
  · exact bound g f fg _ _ (nd.sublist List.filter_sublist)
      (fun x hx => (selected b x).mp hx) (fun m _ => (selected a _).mpr (g m).property)

/-- Partition into surviving packets and one common abort output.
    This identity counts aborts even if they collide with other observed values. -/
theorem partition {X : Type u} (keep yes : X → Bool) (abort : Bool) (xs : List X) :
    xs.countP (fun x => if keep x then yes x else abort) =
      (xs.filter keep).countP yes +
        (if abort then xs.length - (xs.filter keep).length else 0) := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    have h := List.length_filter_le keep xs
    rw [List.countP_cons,ih]
    cases a : keep x <;> cases abort <;>
      simp only [List.countP_cons,List.filter_cons, List.length_cons,a,
        Bool.false_eq_true, if_false, if_true] <;> omega

variable {K : Type u} [Field K]

/-- Common public inputs and the same scalar answer. Both outputs below
    call the same tau and hash, with the common prefix already absorbed. -/
structure Common (w v : Table K 7)
    (z b : K) (s : Conj K) (A B : Matrix K) (masks : List (Matrix K)) : Prop where
  once : masks.Nodup
  all : ∀ m, m ∈ masks ↔ base s m
  az : factor z b (s.app z) ≠ 0
  ab : factor z b (s.app b) ≠ 0
  ne : fourth (s.app b) - fourth (s.app z) ≠ 0
  same : joint 7 w v (cols 7 15 A z) (cols 7 15 A b) =
         joint 7 w v (cols 7 15 B z) (cols 7 15 B b)

def admissible (tau : K → K) (hash : K → Oracle K) (s : Conj K) (p : Packet K) :=
  tau p.d ≠ 0 ∧ (coins 7 (hash p.d) p.pairs).1 -
    s.app (coins 7 (hash p.d) p.pairs).1 ≠ 0

variable {tau : K → K} {hash : K → Oracle K} {w v : Table K 7} {z b : K}
  {s : Conj K} {A B : Matrix K} {masks : List (Matrix K)}
  (cfg : Common w v z b s A B masks)
include cfg

theorem positive : 0 < masks.length :=
  List.length_pos_of_mem ((cfg.all (fun _ _ => 0)).mpr (fun _ _ => s.zero))

theorem packet_count (p : Packet K) (hp : admissible tau hash s p) :
    (masks.map (output tau hash w v z b A)).count p =
    (masks.map (output tau hash w v z b B)).count p := by
  obtain ⟨f,g,gf,fg⟩ := coupled tau hash w v z b s A B p hp.1 hp.2
    cfg.az cfg.ab cfg.ne cfg.same
  exact counts masks (base s) cfg.once cfg.all _ _ p f g gf fg

variable (keep : Packet K → Bool) (good : ∀ p, keep p → admissible tau hash s p)
include good

theorem selected_perm :
    ((masks.map (output tau hash w v z b A)).filter keep).Perm
      ((masks.map (output tau hash w v z b B)).filter keep) := by
  apply List.perm_iff_count.mpr
  intro p
  by_cases k : keep p
  · rw [List.count_filter k,List.count_filter k,packet_count cfg p (good p k)]
  · have no (xs : List (Packet K)) : p ∉ xs.filter keep :=
      fun e => k (List.mem_filter.mp e).2
    rw [List.count_eq_zero_of_not_mem (no _),List.count_eq_zero_of_not_mem (no _)]

/-- Any deterministic postprocessor can incorporate a fresh line
    challenge computed from the packet and the common prefix. -/
theorem post_count {Y : Type v} (post : Option (Packet K) → Y) (event : Y → Bool) :
    let observe := fun p => if keep p then event (post (some p)) else event (post none)
    (masks.map (output tau hash w v z b A)).countP observe =
    (masks.map (output tau hash w v z b B)).countP observe := by
  have h := selected_perm cfg keep good
  dsimp only
  rw [partition,partition,List.length_map,List.length_map,h.length_eq,
      h.countP_eq (fun p => event (post (some p)))]

theorem abort_count :
    (masks.map (output tau hash w v z b A)).countP (fun p => !keep p) =
    (masks.map (output tau hash w v z b B)).countP (fun p => !keep p) := by
  have h := post_count cfg keep good (fun q => q.isNone) id
  have e : (fun p => if keep p then id (Option.isNone (some p))
      else id (Option.isNone (none : Option (Packet K)))) = (fun p => !keep p) := by
    funext p
    cases h : keep p <;> rfl
  exact e ▸ h

#print axioms partition
#print axioms positive
#print axioms packet_count
#print axioms selected_perm
#print axioms post_count
#print axioms abort_count
end RankTwo.AdaptiveLine
