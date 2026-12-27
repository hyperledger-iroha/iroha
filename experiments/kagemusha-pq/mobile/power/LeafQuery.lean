import LeafPads
import FullDomain

/-!
The two-round terminal query on base-field leaf columns. Multipliers
are fixed by the public arithmetic. No hash opening or comparison
to a privately supplied result is assumed to verify a public proof.
-/
namespace LeafQuery
open Setup Lean.Grind RankTwo.Rows RankTwo.Transpose LeafPads

abbrev Weights (K : Type) := Nat → Table K 2
abbrev Columns (F : Type) := Nat → Nat → F

variable {F K : Type} [Field F] [Field K]

private theorem sum_add (n : Nat) (f g : Nat → K) :
    partialSum (fun i => f i + g i) n = partialSum f n + partialSum g n := by
  induction n with
  | zero => simp only [partialSum];grind
  | succ n ih => simp only [partialSum,ih];grind

private theorem mle_zero (s : Vec K 2) : mle 2 (fun _ => 0) s = 0 := by
  rw [mle,dot,total_scale]
  grind

private theorem mle_sum (n : Nat) (s : Vec K 2) (v : Weights K) :
    mle 2 (fun j => partialSum (fun i => v i j) n) s =
    partialSum (fun i => mle 2 (v i) s) n := by
  induction n with
  | zero => exact mle_zero s
  | succ n ih =>
    simp only [partialSum]
    rw [mle_add,ih]

def padded (w : Weights K) : FourFold.Probes K 2 := fun b =>
  if number 7 b < 72 then w (number 7 b) else fun _ => 0

/-- A column has four probes. Every group uses the same table of kernels. -/
def probes (e : Extension F K) (n : Nat) (d : Weights K) (x : Columns F) : Weights K :=
  fun g l => partialSum (fun j => e.inject (x g j) * d j l) n

def dense (s : Vec K 2) (w d : Weights K) (g j : Nat) :=
  mle 2 (w g) s * mle 2 (d j) s

/-- The last group is the last column of phase three. Its only
    correction is supported on the first 112 leaf positions. -/
def coefficient (e : Extension F K) (s : Vec K 2) (inv : F) (w d : Weights K) (g j : Nat) :=
  dense s w d g j + if g = 71 then sparse e s inv j else 0

def column (e : Extension F K) (n : Nat) (c : Nat → Nat → K) (x : Columns F) (g : Nat) :=
  partialSum (fun j => c g j * e.inject (x g j)) n

def read (e : Extension F K) (n : Nat) (c : Nat → Nat → K) (x : Columns F) :=
  partialSum (column e n c x) 72

def phase (e : Extension F K) (n : Nat) (c : Nat → Nat → K) (x : Columns F)
    (base count : Nat) :=
  partialSum (fun g => column e n c x (base+g)) count

variable (e : Extension F K) (n : Nat) (s : Vec K 2) (inv : F) (w d : Weights K)
    (x : Columns F)

theorem project (g : Nat) :
    mle 2 (w g) s * mle 2 (probes e n d x g) s =
    column e n (dense s w d) x g := by
  let v := fun j l => e.inject (x g j) * d j l
  change _ * mle 2 (fun l => partialSum (fun j => v j l) n) s = _
  rw [mle_sum,←scaled]
  apply congr_sum
  intro j _
  unfold v dense
  rw [mle_scale]
  grind

theorem contracted :
    FourFold.terminal 2 (padded w) (padded (probes e n d x)) s =
      read e n (dense s w d) x := by
  have eq (b : Bits 7) :
      mle 2 (padded w b) s * mle 2 (padded (probes e n d x) b) s =
      if number 7 b < 72 then column e n (dense s w d) x (number 7 b) else 0 := by
    unfold padded
    split
    · exact project e n s w d x _
    · rw [mle_zero];grind
  unfold FourFold.terminal read
  rw [funext eq,enumerate 7 (fun g => if g < 72 then column e n (dense s w d) x g else 0)]
  exact truncate _ _ _ (by decide)

theorem merge (le : 112 ≤ n) :
    read e n (coefficient e s inv w d) x =
      read e n (dense s w d) x +
      FourFold.carry 2 s (pack e (mean inv (x 71))) 0 := by
  rw [mask e s inv (x 71) n le]
  have before : partialSum (column e n (coefficient e s inv w d) x) 71 =
      partialSum (column e n (dense s w d) x) 71 := by
    apply congr_sum
    intro g hg
    unfold column
    simp only [coefficient,if_neg (show g ≠ 71 by omega),Semiring.add_zero]
  have last : column e n (coefficient e s inv w d) x 71 =
      column e n (dense s w d) x 71 +
      partialSum (fun j => sparse e s inv j * e.inject (x 71 j)) n := by
    unfold column
    rw [← sum_add]
    apply congr_sum
    intro j _
    simp only [coefficient,if_true,Semiring.right_distrib]
  unfold read
  have step (f : Nat → K) : partialSum f 72 = partialSum f 71 + f 71 := rfl
  rw [step,step,before,last]
  grind

theorem split (c : Nat → Nat → K) :
    read e n c x = phase e n c x 0 36 + phase e n c x 36 7 + phase e n c x 43 29 := by
  unfold read phase
  rw [LeafPads.append _ 43 29,LeafPads.append _ 36 7]
  simp only [Nat.zero_add]

/-- A fixed readout is linear over the base field. Both inputs use
    identical public weights and the same basis representation. -/
theorem linear (c : Nat → Nat → K) (a : F) (y : Columns F) :
    read e n c (fun g j => a * x g j + y g j) =
      e.inject a * read e n c x + read e n c y := by
  unfold read
  rw [←scaled,←sum_add]
  apply congr_sum
  intro g _
  unfold column
  rw [←scaled,←sum_add]
  apply congr_sum
  intro j _
  rw [e.add,e.mul]
  grind

def result (e : Extension F K) (n : Nat) (s : Vec K 2)
    (inv : F) (w d : Weights K) (x : Columns F) :=
  let v := padded (probes e n d x)
  let p := pack e (mean inv (x 71))
  replay 2 (FourFold.value 2 (padded w) v)
    (FourFold.packet 2 (padded w) v s p 0) s

/-- Evaluation after replay equals the dot product on the original
    leaf words including the sparse mask correction. -/
theorem replayed (odd : (2:K) ≠ 0) (le : 112 ≤ n) :
    result e n s inv w d x = read e n (coefficient e s inv w d) x := by
  unfold result
  rw [merge e n s inv w d x le,←contracted,FourFold.two odd]
  rfl

theorem wallet (odd : (2:K) ≠ 0) :
    result e (2^23) s inv w d x =
      let f := phase e (2^23) (coefficient e s inv w d) x
      f 0 36 + f 36 7 + f 43 29 := by
  rw [replayed e _ s inv w d x odd (by decide)]
  exact split _ _ _ _

#print axioms project
#print axioms contracted
#print axioms merge
#print axioms linear
#print axioms replayed
#print axioms wallet
end LeafQuery
