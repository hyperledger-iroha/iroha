import BasePair

/-!
After a common prefix, let each challenge depend on the messages so far.
For each admissible transcript the two sets of base masks producing it
are in explicit bijection. The result is conditional on identical prefix,
weights, points and joint answer. It models no source commitment or PCS.
-/
namespace RankTwo.AdaptiveLine
open Lean.Grind Setup RankTwo.Rows RankTwo.Translation RankTwo.Coupled
variable {K : Type u} [Field K]

abbrev Oracle (K : Type u) := List (K × K) → K
abbrev Tape (K : Type u) (n : Nat) := Vec (K × K) n

/-- Each call supplies the newest pair at the head of the observed prefix. -/
def coins : (n : Nat) → Oracle K → Tape K n → Vec K n
  | 0, _, _ => PUnit.unit
  | n+1, f, (p,ps) => (f [p], coins n (fun xs => f (xs ++ [p])) ps)

def play : (n : Nat) → Oracle K → Table K n → Table K n → Table K n →
    Table K n → Tape K n
  | 0, _, _, _, _, _ => PUnit.unit
  | n+1, f, w, v, x, y =>
    let p := (first n w x + first n v y, second n w x + second n v y)
    let r := f [p]
    (p, play n (fun xs => f (xs ++ [p])) (fold n r w) (fold n r v)
      (fold n r x) (fold n r y))

/-- Replaying a claimed tape is equivalent to producing it adaptively. -/
theorem replay (n : Nat) (f : Oracle K) (w v x y : Table K n) (t : Tape K n) :
    play n f w v x y = t ↔ tape n w v x y (coins n f t) = t := by
  induction n generalizing f with
  | zero => cases t; exact Iff.rfl
  | succ n ih =>
    obtain ⟨p,ps⟩ := t
    rw [play,coins,tape]
    let a := (first n w x + first n v y, second n w x + second n v y)
    change (Prod.mk a (play n (fun xs => f (xs ++ [a])) (fold n (f [a]) w)
      (fold n (f [a]) v) (fold n (f [a]) x) (fold n (f [a]) y)) = (p,ps)) ↔
      (Prod.mk a (tape n (fold n (f [p]) w) (fold n (f [p]) v) (fold n (f [p]) x)
         (fold n (f [p]) y) (coins n (fun xs => f (xs ++ [p])) ps)) = (p,ps))
    constructor
    · intro e
      obtain ⟨h,hs⟩ := Prod.mk.inj e
      subst p
      exact congrArg (Prod.mk a) ((ih _ _ _ _ _ _).mp hs)
    · intro e
      obtain ⟨h,hs⟩ := Prod.mk.inj e
      subst p
      exact congrArg (Prod.mk a) ((ih _ _ _ _ _ _).mpr hs)

abbrev Matrix (K : Type u) := Source K 7 15

structure Packet (K : Type u) where
  d : K
  pairs : Tape K 7
  high : Fin 15 → K

variable (tau : K → K) (hash : K → Oracle K)
  (w v : Table K 7) (z b : K)

def output (A M : Matrix K) : Packet K :=
  let d := joint 7 w v (cols 7 15 M z) (cols 7 15 M b)
  let t := tau d
  let pairs := play 7 (hash d) w v
    (mix t (cols 7 15 A z) (cols 7 15 M z))
    (mix t (cols 7 15 A b) (cols 7 15 M b))
  let rs := coins 7 (hash d) pairs
  ⟨d,pairs,fun i => c 15 (i.val+1) z b (project 7 15 A M rs t)⟩

theorem characterize (A M : Matrix K) (p : Packet K) :
    output tau hash w v z b A M = p ↔
    let t := tau p.d
    let rs := coins 7 (hash p.d) p.pairs
    visible A M w v rs z b t = (p.d,p.pairs) ∧
    (fun i : Fin 15 => c 15 (i.val+1) z b (project 7 15 A M rs t)) = p.high := by
  obtain ⟨d,ps,high⟩ := p
  simp only [output, Packet.mk.injEq, visible, view, Prod.mk.injEq]
  constructor
  · rintro ⟨hd,hp,hq⟩
    rw [hd] at hp hq
    rw [hp] at hq
    exact ⟨⟨hd,(replay _ _ _ _ _ _ _).mp hp⟩,hq⟩
  · rintro ⟨⟨hd,hp⟩,hq⟩
    have hp' := (replay _ _ _ _ _ _ _).mpr hp
    rw [hd,hp']
    exact ⟨rfl,rfl,hq⟩

def fibre (s : Conj K) (A : Matrix K) (p : Packet K) :=
  { M : Matrix K // base s M ∧ output tau hash w v z b A M = p }

/-- The translation depends on the packet and need not be the same for
    different packets. Each direction recomputes every challenge. -/
theorem coupled (s : Conj K) (A B : Matrix K) (p : Packet K)
    (nz : tau p.d ≠ 0)
    (nr : (coins 7 (hash p.d) p.pairs).1 -
        s.app (coins 7 (hash p.d) p.pairs).1 ≠ 0)
    (az : factor z b (s.app z) ≠ 0) (ab : factor z b (s.app b) ≠ 0)
    (ne : fourth (s.app b) - fourth (s.app z) ≠ 0)
    (same : joint 7 w v (cols 7 15 A z) (cols 7 15 A b) =
            joint 7 w v (cols 7 15 B z) (cols 7 15 B b)) :
    ∃ f : fibre tau hash w v z b s A p → fibre tau hash w v z b s B p,
    ∃ g : fibre tau hash w v z b s B p → fibre tau hash w v z b s A p,
       (∀ m, g (f m) = m) ∧ (∀ m, f (g m) = m) := by
  let rs := coins 7 (hash p.d) p.pairs
  obtain ⟨D,hd,h⟩ :=
    Coupled.wallet s A B w v rs.1 rs.2 z b (tau p.d) nz nr az ab ne same
  have iff (m : Matrix K) :
      output tau hash w v z b B (plusMask D m) = p ↔ output tau hash w v z b A m = p := by
    rw [characterize,characterize]
    have e := (h m).1
    have a := (h m).2
    have eta : (rs.1, rs.2) = coins 7 (hash p.d) p.pairs := rfl
    rw [eta] at e a
    simp only [e,a]
  let f : fibre tau hash w v z b s A p → fibre tau hash w v z b s B p :=
    fun m => ⟨plusMask D m.val,(reversible s D m.val hd m.property.1).1,(iff m.val).mpr m.property.2⟩
  let g : fibre tau hash w v z b s B p → fibre tau hash w v z b s A p :=
    fun m => ⟨minusMask m.val D, (reversible s D m.val hd m.property.1).2.1,
      (iff _).mp (by rw [(reversible s D m.val hd m.property.1).2.2.2]; exact m.property.2)⟩
  refine ⟨f,g,?_,?_⟩
  · intro m; exact Subtype.ext (reversible s D m.val hd m.property.1).2.2.1
  · intro m; exact Subtype.ext (reversible s D m.val hd m.property.1).2.2.2

#print axioms replay
#print axioms characterize
#print axioms coupled
end RankTwo.AdaptiveLine
