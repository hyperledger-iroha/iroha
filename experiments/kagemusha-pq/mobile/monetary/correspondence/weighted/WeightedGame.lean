import WeightedView
import TraceGame

/-!
Refinement to the adaptive game. Any sequence of eight sent coefficients,
even if selected using every previous challenge, determines the valid
degree-eight discrepancy plan used in TraceGame. The final decision uses
the same authenticated wire vector and the same fixed pads.
-/
namespace Weighted
open Setup Lean.Grind RankTwo.Rows RankTwo.Transpose.DegreeCount
open WireGame (Last Plan)
variable {K : Type} [Field K] {w : Nat}

def packet (d : Nat) (b y : K) (p : Vec K d) : List K :=
  (y - b * horner 1 (entries d p)) :: entries d p

theorem evalPacket (d : Nat) (b y : K) (p : Vec K d) (x : K) :
    horner x (packet d b y p) = step d b y p x := by
  rw [packet,horner,step,jump]
  grind

def gap (d : Nat) (b y z : K) (p m : Vec K d) :=
  packet d b (y-z) (minusP d p m)

theorem evalGap (d : Nat) (b y z : K) (p m : Vec K d) (x : K) :
    horner x (gap d b y z p m) = step d b y p x - step d b z m x := by
  have e (u : K) := evalPlus d m (minusP d p m) u
  rw [gap,evalPacket]
  have h := e x
  have k := e 1
  rw [cancelRight] at h k
  unfold step jump
  grind

def stream (d : Nat) : (n : Nat) → Strategy K d n → Vec K n → Tape K d n
  | 0, .stop, _ => PUnit.unit
  | n+1, .play m next, (x,r) => (m,stream d n (next x) r)

/-- Compile the true masked strategy and any sent strategy into the
    difference game. The terminal data can depend on all r coordinates. -/
def compile (d : Nat) : (n : Nat) → Vec K n → Strategy K d n → Tape K d n →
    Strategy K d n → (Vec K n → Last K w) → K → K → Plan K w n
  | 0, _, .stop, _, .stop, l, _, _ => .finish (l PUnit.unit)
  | n+1, (b,β), .play p hp, (a,t), .play m hm, l, y, z =>
    .ask (gap d b y z (plusP d p a) m) (fun x =>
      compile d n β (hp x) t (hm x) (fun r => l (x,r))
        (step d b y (plusP d p a) x) (step d b z m x))

theorem compiled (d n : Nat) (β : Vec K n) (s : Strategy K d n) (a : Tape K d n)
    (m : Strategy K d n) (l : Vec K n → Last K w) (y z : K) :
    WireGame.Valid d n β (compile d n β s a m l y z) (y-z) := by
  induction n generalizing y z with
  | zero => cases s; cases m; exact True.intro
  | succ n ih =>
    obtain ⟨b,β⟩ := β
    obtain ⟨a,t⟩ := a
    cases s with
    | play p hp =>
      cases m with
      | play m hm =>
        rw [compile,WireGame.Valid]
        refine ⟨?_,?_,fun x => ?_⟩
        · rw [gap,packet,List.length_cons,size]
          exact Nat.le_refl _
        · simp only [gap,evalPacket]
          exact (endpoint d b (y-z) _).symm
        · rw [evalGap]
          exact ih _ _ _ _ _ _ _

/-- The leaf and discrepancy at a chosen r in the compiled game. -/
def follow : (n : Nat) → Plan K w n → K → Vec K n → Last K w × K
  | 0, .finish l, z, _ => (l,z)
  | n+1, .ask p rest, _, (x,r) => follow n (rest x) (horner x p) r

theorem terminal (d n : Nat) (β : Vec K n) (s : Strategy K d n) (a : Tape K d n)
    (m : Strategy K d n) (l : Vec K n → Last K w) (y z : K) (r : Vec K n) :
    follow n (compile d n β s a m l y z) (y-z) r =
      (l r,run d n β r (emit d n s r a) y - run d n β r (stream d n m r) z) := by
  induction n generalizing y z with
  | zero => cases s; cases m; cases r; rfl
  | succ n ih =>
    cases β; cases s; cases a; cases m; cases r
    rw [compile,follow,evalGap,ih,emit,run,stream,run]

def passes (n : Nat) (p : Plan K w n) (z : K) (r : Vec K n) (γ : Vec K w) : Prop :=
  let e := follow n p z r
  JointQuery.equation w (WireGame.shifted e.1 e.2) e.1.actual e.1.claimed γ

/-- The empirical packet recurrence and the abstract game use exactly
    the same affine terminal equality, also for an invalid gate table. -/
theorem sameDecision (d n : Nat) (β : Vec K n) (f : Vec K n → K)
    (h : Individual d n f) :
    ∃ s : Strategy K d n, ∀ (a : Tape K d n) (m : Strategy K d n)
      (l : Vec K n → Last K w) (r : Vec K n) (γ : Vec K w),
      (l r).gate (l r).actual = f r →
      (passes n (compile d n β s a m l (avg n f β) 0) (avg n f β) r γ ↔
      pads d n β r a + JointQuery.linear w (l r).actual γ =
        run d n β r (stream d n m r) 0 - (l r).gate (l r).claimed +
        JointQuery.linear w (l r).claimed γ) := by
  obtain ⟨s,hs⟩ := reduction d n β f h
  refine ⟨s,fun a m l r γ hl => ?_⟩
  have e := terminal d n β s a m l (avg n f β) 0 r
  have q := hs r a 0
  rw [Semiring.add_zero,Semiring.add_zero] at q
  rw [show avg n f β - 0 = avg n f β from by grind,q,← hl] at e
  simp only [passes,e]
  exact WireGame.finalEquation _ _ _ _

/-- t and β may choose arbitrary adaptive strategies. The rows are
    independent of t, and their aggregate is the Boolean table of f. -/
def session (d n : Nat) (f : K → Vec K n → K)
    (s m : K → Vec K n → Strategy K d n) (a : Tape K d n)
    (l : K → Vec K n → Vec K n → Last K w) : TraceGame.Session K n w :=
  fun t β => compile d n β (s t β) a (m t β) (l t β) (avg n (f t) β) 0

theorem consistent (d n : Nat) (f : K → Vec K n → K) (rows : GateRows.Rows K n)
    (vertices : ∀ t i, f t (vertex n i) = horner t (rows i))
    (s m : K → Vec K n → Strategy K d n) (a : Tape K d n)
    (l : K → Vec K n → Vec K n → Last K w) :
    TraceGame.Consistent rows (session d n f s m a l) d := by
  intro t β
  have eq : avg n (f t) β - 0 = TraceGame.residual rows t β := by
    have q : gridVals n (f t) = GateRows.table n rows t := funext (vertices t)
    rw [avg,q,TraceGame.residual]
    grind
  rw [← eq]
  exact compiled d n β (s t β) a (m t β) (l t β) _ _

#print axioms evalPacket
#print axioms evalGap
#print axioms compiled
#print axioms terminal
#print axioms sameDecision
#print axioms consistent
end Weighted
