import Weighted

/-!
Constructive reduction of an individually bounded polynomial to one
terminal evaluation. The row table is fixed before the β coordinates.
Each plain coefficient vector is chosen before its own r coordinate.
-/
namespace Weighted
open Setup Lean.Grind RankTwo.Rows
variable {K : Type} [Field K]

def vertex : (n : Nat) → Bits n → Vec K n
  | 0, _ => PUnit.unit
  | n+1, (b,i) => (if b then 1 else 0, vertex n i)

def gridVals (n : Nat) (f : Vec K n → K) : Table K n := fun i => f (vertex n i)
def avg (n : Nat) (f : Vec K n → K) (β : Vec K n) := mle n (gridVals n f) β

theorem weighted (n : Nat) (f : Vec K n → K) (β : Vec K n) :
    avg n f β = total n (fun i => f (vertex n i) * chi n β i) := rfl

theorem start (n : Nat) (f : Vec K n → K) (β : Vec K n)
    (h : ∀ i, f (vertex n i) = 0) : avg n f β = 0 := by
  induction n with
  | zero => simp only [avg,mle,dot,total,gridVals,h]; grind
  | succ n ih =>
    obtain ⟨b,t⟩ := β
    rw [avg,mle_next]
    have h₀ := ih (fun u => f (0,u)) t (fun i => h (false,i))
    have h₁ := ih (fun u => f (1,u)) t (fun i => h (true,i))
    change (1-b)*avg n (fun u => f (0,u)) t + b*avg n (fun u => f (1,u)) t = _
    rw [h₀,h₁]
    grind

/-- A degree bound at every required slice, with arbitrary prior
    challenges and every Boolean choice for later coordinates. -/
def Individual (d : Nat) : (n : Nat) → (Vec K n → K) → Prop
  | 0, _ => True
  | n+1, f =>
      (∀ i : Bits n, ∃ p : Vec K d, ∀ x : K,
        f (x,vertex n i) = f (0,vertex n i) + x * horner x (entries d p)) ∧
      (∀ r : K, Individual d n (fun u => f (r,u)))

def averageP (n : Nat) (β : Vec K n) :
    (d : Nat) → (Bits n → Vec K d) → Vec K d
  | 0, _ => PUnit.unit
  | d+1, p => (mle n (fun i => (p i).1) β, averageP n β d (fun i => (p i).2))

theorem linear (n : Nat) (β : Vec K n) (d : Nat) (p : Bits n → Vec K d) (x : K) :
    horner x (entries d (averageP n β d p)) =
    mle n (fun i => horner x (entries d (p i))) β := by
  induction d with
  | zero =>
    simp only [entries,horner]
    exact (start n (fun _ => 0) β (fun _ => rfl)).symm
  | succ d ih =>
    simp only [averageP,entries,horner]
    rw [ih,← mle_scale,← mle_add]; rfl

theorem plain (d n : Nat) (b : K) (β : Vec K n) (f : Vec K (n+1) → K)
    (h : Individual d (n+1) f) :
    ∃ p : Vec K d, ∀ x, step d b (avg (n+1) f (b,β)) p x =
      avg n (fun u => f (x,u)) β := by
  rw [Individual] at h
  let p := fun i => Classical.choose (h.1 i)
  have line (x : K) : avg n (fun u => f (x,u)) β =
      avg n (fun u => f (0,u)) β + x * horner x (entries d (averageP n β d p)) := by
    rw [linear,← mle_scale]
    unfold avg gridVals
    rw [← mle_add]
    congr 1
    funext i
    exact Classical.choose_spec (h.1 i) x
  refine ⟨averageP n β d p, fun x => ?_⟩
  rw [avg,mle_next]
  change step d b ((1-b)*avg n (fun u => f (0,u)) β +
    b*avg n (fun u => f (1,u)) β) _ x = _
  rw [line 1,line x]
  unfold step jump
  grind

/-- Prior r coordinates may select future packets. -/
inductive Strategy (K : Type) (d : Nat) : Nat → Type
  | stop : Strategy K d 0
  | play {n : Nat} (p : Vec K d) (next : K → Strategy K d n) : Strategy K d (n+1)

abbrev Tape (K : Type) (d n : Nat) := Vec (Vec K d) n

def emit (d : Nat) : (n : Nat) → Strategy K d n → Vec K n → Tape K d n → Tape K d n
  | 0, .stop, _, _ => PUnit.unit
  | n+1, .play p next, (x,r), (a,t) => (plusP d p a, emit d n (next x) r t)

def run (d : Nat) : (n : Nat) → Vec K n → Vec K n → Tape K d n → K → K
  | 0, _, _, _, y => y
  | n+1, (b,β), (x,r), (p,t), y => run d n β r t (step d b y p x)

def pads (d : Nat) : (n : Nat) → Vec K n → Vec K n → Tape K d n → K
  | 0, _, _, _ => 0
  | n+1, (b,β), (x,r), (a,t) => jump d b a x + pads d n β r t

/-- Every initial carry z contributes once to the final evaluation. -/
theorem reduction (d n : Nat) (β : Vec K n) (f : Vec K n → K)
    (h : Individual d n f) :
    ∃ s : Strategy K d n, ∀ (r : Vec K n) (a : Tape K d n) (z : K),
      run d n β r (emit d n s r a) (avg n f β + z) = f r + z + pads d n β r a := by
  induction n with
  | zero =>
    refine ⟨.stop, fun r a z => ?_⟩
    cases r
    simp only [run,pads,avg,mle,dot,total,gridVals,chi,vertex]
    grind
  | succ n ih =>
    obtain ⟨b,β⟩ := β
    obtain ⟨p,hp⟩ := plain d n b β f h
    rw [Individual] at h
    have rest (x : K) := ih β (fun u => f (x,u)) (h.2 x)
    refine ⟨.play p (fun x => Classical.choose (rest x)), ?_⟩
    rintro ⟨x,r⟩ ⟨a,t⟩ z
    rw [emit,run,carry,hp,Classical.choose_spec (rest x),pads]
    grind

theorem honest15 (β : Vec K 15) (f : Vec K 15 → K)
    (h : Individual 8 15 f) (hz : ∀ i, f (vertex 15 i) = 0) :
    ∃ s : Strategy K 8 15, ∀ (r : Vec K 15) (a : Tape K 8 15),
      run 8 15 β r (emit 8 15 s r a) 0 = f r + pads 8 15 β r a := by
  obtain ⟨s,hs⟩ := reduction 8 15 β f h
  refine ⟨s,fun r a => ?_⟩
  have e := hs r a 0
  rw [start _ _ _ hz,Semiring.add_zero,Semiring.add_zero] at e
  exact e

#print axioms weighted
#print axioms start
#print axioms linear
#print axioms plain
#print axioms reduction
#print axioms honest15
end Weighted
