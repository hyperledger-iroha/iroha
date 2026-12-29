import WeightedCube

/-!
The pad domain maps bijectively to the masked packet domain, even if
challenges depend on prior packets and on the packet just sent. The
prefix, including β and the challenge function, is held fixed. This
statement requires fresh uniform pads conditional on that prefix. It
does not model a prior commitment, a separate opening or the random oracle.
-/
namespace Weighted
open Setup Lean.Grind
open scoped Classical
variable {K : Type} [Field K]

theorem cancelLeft (d : Nat) (p a : Vec K d) :
    minusP d (plusP d p a) p = a := by
  unfold plusP minusP
  induction d with
  | zero => cases a; rfl
  | succ d ih =>
    cases p; cases a
    simp only [blend,ih]
    exact Prod.ext (by dsimp; grind) rfl

theorem cancelRight (d : Nat) (p m : Vec K d) :
    plusP d p (minusP d m p) = m := by
  unfold plusP minusP
  induction d with
  | zero => cases m; rfl
  | succ d ih =>
    cases p; cases m
    simp only [blend,ih]
    exact Prod.ext (by dsimp; grind) rfl

/-- A fixed verifier coin tape specifies a challenge and continuation
    for every possible current packet. -/
inductive Coins (K : Type) (d : Nat) : Nat → Type
  | endOf : Coins K d 0
  | draw {n : Nat} (x : Vec K d → K) (more : Vec K d → Coins K d n) : Coins K d (n+1)

def points (d : Nat) : (n : Nat) → Coins K d n → Tape K d n → Vec K n
  | 0, .endOf, _ => PUnit.unit
  | n+1, .draw x more, (m,t) => (x m, points d n (more m) t)

def send (d : Nat) : (n : Nat) → Strategy K d n → Coins K d n → Tape K d n → Tape K d n
  | 0, .stop, .endOf, _ => PUnit.unit
  | n+1, .play p next, .draw x more, (a,t) =>
    let m := plusP d p a
    (m, send d n (next (x m)) (more m) t)

def recover (d : Nat) : (n : Nat) → Strategy K d n → Coins K d n → Tape K d n → Tape K d n
  | 0, .stop, .endOf, _ => PUnit.unit
  | n+1, .play p next, .draw x more, (m,t) =>
    (minusP d m p, recover d n (next (x m)) (more m) t)

theorem emitted (d n : Nat) (s : Strategy K d n) (c : Coins K d n) (a : Tape K d n) :
    emit d n s (points d n c (send d n s c a)) a = send d n s c a := by
  induction n with
  | zero => cases s; cases c; rfl
  | succ n ih =>
    cases s; cases c; cases a
    simp only [send,points,emit,ih]

theorem unsend (d n : Nat) (s : Strategy K d n) (c : Coins K d n) (a : Tape K d n) :
    recover d n s c (send d n s c a) = a := by
  induction n with
  | zero => cases s; cases c; cases a; rfl
  | succ n ih =>
    cases s; cases c; cases a
    simp only [send,recover,cancelLeft,ih]

theorem resend (d n : Nat) (s : Strategy K d n) (c : Coins K d n) (m : Tape K d n) :
    send d n s c (recover d n s c m) = m := by
  induction n with
  | zero => cases s; cases c; cases m; rfl
  | succ n ih =>
    cases s; cases c; cases m
    simp only [send,recover,cancelRight,ih]

/-- Any deterministic public observation of the packets, including
    their recomputed challenges and terminal claim, has the same counts
    under two strategies when each complete pad tape is used once. -/
theorem uniform (d n : Nat) (s : Strategy K d n) (c : Coins K d n)
    (all : List (Tape K d n)) (once : all.Nodup) (full : ∀ a, a ∈ all) :
    (all.map (send d n s c)).Perm all := by
  apply List.perm_iff_count.mpr
  intro m
  have eq (a : Tape K d n) :
      (send d n s c a == m) = (a == recover d n s c m) := by
    apply Bool.eq_iff_iff.mpr
    simp only [beq_iff_eq]
    constructor
    · rintro rfl; rw [unsend]
    · rintro rfl; rw [resend]
  rw [List.count_eq_countP,List.countP_map]
  change all.countP (fun a => send d n s c a == m) = _
  simp only [eq,← List.count_eq_countP]
  rw [once.count,once.count,if_pos (full _),if_pos (full _)]

def view (d n : Nat) (β : Vec K n) (c : Coins K d n) (m : Tape K d n) :=
  (m,points d n c m,run d n β (points d n c m) m 0)

theorem sameView (d n : Nat) (β : Vec K n) (s t : Strategy K d n) (c : Coins K d n)
    (all : List (Tape K d n)) (once : all.Nodup) (full : ∀ a, a ∈ all) :
    (all.map (fun a => view d n β c (send d n s c a))).Perm
      (all.map (fun a => view d n β c (send d n t c a))) := by
  have e := (uniform d n s c all once full).trans (uniform d n t c all once full).symm
  simpa only [List.map_map,Function.comp_def] using e.map (view d n β c)

theorem exactView (β : Vec K 15) (f : Vec K 15 → K)
    (h : Individual 8 15 f) (hz : ∀ i, f (vertex 15 i) = 0) :
    ∃ s : Strategy K 8 15, ∀ (c : Coins K 8 15) (a : Tape K 8 15),
      let m := send 8 15 s c a
      let r := points 8 15 c m
      view 8 15 β c m = (m,r,f r + pads 8 15 β r a) := by
  obtain ⟨s,hs⟩ := honest15 β f h hz
  refine ⟨s,fun c a => ?_⟩
  have e := hs (points 8 15 c (send 8 15 s c a)) a
  rw [emitted] at e
  simp only [view,e]

#print axioms cancelLeft
#print axioms cancelRight
#print axioms emitted
#print axioms unsend
#print axioms resend
#print axioms uniform
#print axioms sameView
#print axioms exactView
end Weighted
