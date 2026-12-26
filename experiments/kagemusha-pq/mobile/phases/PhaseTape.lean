import Joint

/-!
After fixing an identical prefix, each admissible earlier packet gives
one translation of the complete mask table. All three phase answers at
the newly selected point are preserved under that same translation.
-/
namespace RankTwo.Phases
open Setup Lean.Grind RankTwo.Coupled RankTwo.Rows RankTwo.AdaptiveLine
open scoped Classical
variable {K : Type u} [Field K]

/-- The root and witness distribution is outside this finite model. -/
private theorem permute (s : Conj K) (D : Matrix K) (hd : base s D)
    (masks : List (Matrix K)) (once : masks.Nodup)
    (all : ∀ m, m ∈ masks ↔ base s m) :
    (masks.map (plusMask D)).Perm masks := by
  have one : (masks.map (plusMask D)).Nodup := by
    unfold List.Nodup at *
    apply List.pairwise_map.mpr
    refine once.imp ?_
    intro x y h e
    apply h
    funext j i
    have a := congrFun (congrFun e j) i
    unfold plusMask at a
    grind
  apply List.perm_iff_count.mpr
  intro x
  have iff : x ∈ masks.map (plusMask D) ↔ x ∈ masks := by
    rw [List.mem_map,all]
    constructor
    · rintro ⟨m,hm,rfl⟩
      exact plusBase s hd ((all m).mp hm)
    · intro h
      have v := reversible s D x hd h
      exact ⟨minusMask x D,(all _).mpr v.2.1,v.2.2.2⟩
  rw [one.count,once.count]
  by_cases h : x ∈ masks
  · rw [if_pos h,if_pos (iff.mpr h)]
  · rw [if_neg h,if_neg (fun v => h (iff.mp v))]

abbrev Readout (K : Type u) := (Phase → List K) × (Phase → K)
abbrev Full (K : Type u) := Packet K × Readout K

variable (tau : K → K) (hash : K → Oracle K) (rho : Packet K → K)
  (w v : Table K 7) (z b : K)

def readAt (A M : Matrix K) (p : Packet K) : Readout K :=
  let rs := coins 7 (hash p.d) p.pairs
  let τ := tau p.d
  (fun i => lineCoeffs 15 (phaseRow i A M rs τ) z b,
   pieces A M rs (coords 15 z b (rho p)) τ)

def full (A M : Matrix K) : Full K :=
  let p := output tau hash w v z b A M
  (p, readAt tau hash rho z b A M p)

def good (s : Conj K) (p : Packet K) : Prop :=
  admissible tau hash s p ∧ ready (coins 7 (hash p.d) p.pairs).2 ∧
  normal 15 z b (rho p) ≠ 0

theorem shift (s : Conj K) (A B : Matrix K) (p : Packet K)
    (hp : good tau hash rho z b s p)
    (az : factor z b (s.app z) ≠ 0) (ab : factor z b (s.app b) ≠ 0)
    (ne : fourth (s.app b) - fourth (s.app z) ≠ 0)
    (same : joint 7 w v (cols 7 15 A z) (cols 7 15 A b) =
            joint 7 w v (cols 7 15 B z) (cols 7 15 B b)) :
    ∃ D : Matrix K, base s D ∧ ∀ M y,
      full tau hash rho w v z b B (plusMask D M) = (p,y) ↔
      full tau hash rho w v z b A M = (p,y) := by
  let rs := coins 7 (hash p.d) p.pairs
  obtain ⟨D,hd,h⟩ := allPhase s A B w v rs.1 rs.2 z b (tau p.d)
    hp.1.1 hp.1.2 hp.2.1 az ab ne same
  refine ⟨D,hd,?_⟩
  intro M y
  have shared : output tau hash w v z b B (plusMask D M) = p ↔
      output tau hash w v z b A M = p := by
    rw [characterize,characterize]
    have t := (h M).1
    have c := (h M).2.1
    have eta : (rs.1,rs.2) = coins 7 (hash p.d) p.pairs := rfl
    rw [eta] at t c
    simp only [t,c]
  have points : readAt tau hash rho z b B (plusMask D M) p =
      readAt tau hash rho z b A M p := by
    unfold readAt
    rw [Prod.mk.injEq]
    constructor
    · funext i
      have a := (h M).2.2.1 i
      have eta : (rs.1, rs.2) = coins 7 (hash p.d) p.pairs := rfl
      rw [eta] at a
      exact a
    · exact (h M).2.2.2 (rho p) hp.2.2
  simp only [full,Prod.mk.injEq]
  constructor
  · rintro ⟨e,hv⟩
    have eo := shared.mp e
    rw [e,points] at hv
    exact ⟨eo,by rw [eo,hv]⟩
  · rintro ⟨e,hv⟩
    have eo := shared.mpr e
    rw [e] at hv
    exact ⟨eo,by rw [eo,points,hv]⟩

variable {tau : K → K} {hash : K → Oracle K} {rho : Packet K → K}
  {w v : Table K 7} {z b : K} {s : Conj K} {A B : Matrix K}
  {masks : List (Matrix K)} (cfg : Common w v z b s A B masks)
include cfg

theorem count (p : Packet K) (hp : good tau hash rho z b s p) (y : Readout K) :
    (masks.map (full tau hash rho w v z b A)).count (p,y) =
    (masks.map (full tau hash rho w v z b B)).count (p,y) := by
  obtain ⟨D,hd,h⟩ := shift tau hash rho w v z b s A B p hp cfg.az cfg.ab cfg.ne cfg.same
  have perm := (permute s D hd masks cfg.once cfg.all).map (full tau hash rho w v z b B)
  rw [← perm.count_eq (p,y),List.map_map]
  simp only [List.count_eq_countP,List.countP_map]
  have same : ((· == (p,y)) ∘ (full tau hash rho w v z b B ∘ plusMask D)) =
       ((· == (p,y)) ∘ full tau hash rho w v z b A) := by
    funext m
    apply Bool.eq_iff_iff.mpr
    simp only [Function.comp_apply,beq_iff_eq,h]
  rw [same]

variable (keep : Full K → Bool)
    (ok : ∀ x, keep x → good tau hash rho z b s x.1)
include ok

theorem accepted :
    ((masks.map (full tau hash rho w v z b A)).filter keep).Perm
      ((masks.map (full tau hash rho w v z b B)).filter keep) := by
  apply List.perm_iff_count.mpr
  rintro ⟨p,y⟩
  by_cases k : keep (p,y)
  · rw [List.count_filter k,List.count_filter k,count cfg p (ok _ k) y]
  · have no (xs : List (Full K)) : (p,y) ∉ xs.filter keep :=
      fun e => k (List.mem_filter.mp e).2
    rw [List.count_eq_zero_of_not_mem (no _),List.count_eq_zero_of_not_mem (no _)]

/-- Equal natural counts for any observation of all retained messages
    and a single abort value. The readout can discard one answer. -/
theorem events (observe : Option (Full K) → Bool) :
    let test := fun x => if keep x then observe (some x) else observe none
    (masks.map (full tau hash rho w v z b A)).countP test =
    (masks.map (full tau hash rho w v z b B)).countP test := by
  have h := accepted cfg keep ok
  dsimp only
  rw [partition,partition,List.length_map,List.length_map,h.length_eq,
      h.countP_eq (fun x => observe (some x))]

#print axioms shift
#print axioms count
#print axioms accepted
#print axioms events
end RankTwo.Phases
