import LeafKernel

/-!
A row-first streaming implementation never needs to materialize
the 72 × 2²³ coefficient table. The high-block projection stays in
the row factor, even though the last blind group also carries pads.
-/
namespace LeafStream
open Setup Lean.Grind RankTwo.Rows LeafPads LeafQuery LeafKernel
variable {F K : Type} [Field F] [Field K]

private theorem add (n : Nat) (f g : Nat → K) :
    partialSum (fun i => f i + g i) n = partialSum f n + partialSum g n := by
  induction n with
  | zero => simp only [partialSum]; grind
  | succ n ih => simp only [partialSum,ih];grind

private theorem zero (n : Nat) :
    partialSum (fun _ => (0:K)) n = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => rw [partialSum,ih,Semiring.add_zero]

theorem swap (a b : Nat) (f : Nat → Nat → K) :
    partialSum (fun i => partialSum (f i) b) a =
    partialSum (fun j => partialSum (fun i => f i j) a) b := by
  induction a with
  | zero => exact (zero b).symm
  | succ a ih =>
    rw [partialSum,ih]
    simp only [partialSum]
    rw [add]

theorem chunks (blocks len : Nat) (f : Nat → K) :
    partialSum f (blocks * len) =
    partialSum (fun b => partialSum (fun j => f (b*len+j)) len) blocks := by
  induction blocks with
  | zero => rw [Nat.zero_mul];rfl
  | succ blocks ih =>
    rw [Nat.succ_mul,LeafPads.append,ih]
    rfl

def row (e : Extension F K) (s : Vec K 2) (w d : Weights K)
    (x : Columns F) (base count j : Nat) :=
  mle 2 (d j) s *
    partialSum (fun k => mle 2 (w (base+k)) s * e.inject (x (base+k) j)) count

variable (e : Extension F K) (s : Vec K 2) (inv : F)
  (w d : Weights K) (x : Columns F)

theorem rowFirst (n base count : Nat) :
    phase e n (dense s w d) x base count =
    partialSum (row e s w d x base count) n := by
  unfold phase column
  rw [swap count n (fun k j => dense s w d (base+k) j * e.inject (x (base+k) j))]
  apply congr_sum
  intro j _
  unfold row
  rw [←scaled]
  apply congr_sum
  intro k _
  unfold dense
  grind

def third (e : Extension F K) (s : Vec K 2) (inv : F)
    (w d : Weights K) (x : Columns F) (j : Nat) :=
  row e s w d x 43 29 j + sparse e s inv j * e.inject (x 71 j)

def part (f : Nat → K) (b : Nat) :=
  partialSum (fun j => f (b * 2^17 + j)) (2^17)

/-- Aligned chunks in phase order 1, 2, 3. Each row is a dot product of
    the base leaf words with 36, 7 or 29 fixed group weights, multiplied
    by the same row factor. Phase 3 also adds the sparse term. -/
def stream (e : Extension F K) (s : Vec K 2) (inv : F)
    (w d : Weights K) (x : Columns F) :=
  partialSum (fun b =>
      part (row e s w d x 0 36) b + part (row e s w d x 36 7) b +
      part (third e s inv w d x) b) 64

private theorem blocks (f : Nat → K) :
    partialSum (part f) 64 = partialSum f (2^23) :=
  (chunks 64 (2^17) f).symm

theorem readout :
    read e (2^23) (coefficient e s inv w d) x = stream e s inv w d x := by
  rw [merge e (2^23) s inv w d x (by decide), mask e s inv (x 71) (2^23) (by decide),
      LeafQuery.split]
  unfold stream
  rw [add,add,blocks,blocks,blocks,rowFirst,rowFirst,rowFirst]
  unfold third
  rw [add _ (row e s w d x 43 29)]
  exact Semiring.add_assoc _ _ _

theorem wallet (p : LeafKernel.Parameters K) (odd : (2:K) ≠ 0) :
    let v := padded (probes e (2^23) (kernels p) x)
    let t := pack e (mean inv (x 71))
    replay 2 (partialSum (fun g => input p (words e x g) (w g)) 72)
      (FourFold.packet 2 (padded w) v s t 0) s = stream e s inv w (kernels p) x := by
  dsimp only
  rw [←readout,LeafQuery.split]
  exact LeafKernel.wallet e p w x s inv odd

#print axioms chunks
#print axioms rowFirst
#print axioms readout
#print axioms wallet
end LeafStream
