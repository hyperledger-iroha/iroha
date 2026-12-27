import LeafStream

/-!
The three outer phase passes can gather 64 blocks each in the order
used by tree.rs. Within a block there are 512 sections of 256 rows,
each section containing 16 tiles of 16 consecutive rows.
-/
namespace PhaseOrder
open Setup Lean.Grind RankTwo.Rows LeafPads LeafQuery LeafKernel LeafStream
variable {F K : Type} [Field F] [Field K]

def tile (f : Nat → K) (b h t : Nat) :=
  partialSum (fun i => f (b*2^17 + (256*h + 16*t + i))) 16

def sectionSum (f : Nat → K) (b h : Nat) := partialSum (tile f b h) 16

def layer (f : Nat → K) := partialSum (fun b => partialSum (sectionSum f b) 512) 64

theorem layerOrder (f : Nat → K) : layer f = partialSum (part f) 64 := by
  unfold layer part
  apply congr_sum
  intro b _
  change _ = partialSum (fun j => f (b*2^17+j)) (512*256)
  rw [chunks 512 256]
  apply congr_sum
  intro h _
  change _ = partialSum (fun j => f (b*2^17+(h*256+j))) (16*16)
  rw [chunks 16 16]
  apply congr_sum
  intro t _
  apply congr_sum
  intro i _
  congr 1
  omega

private theorem sum3 (n : Nat) (f g h : Nat → K) :
    partialSum f n + partialSum g n + partialSum h n =
    partialSum (fun i => f i + g i + h i) n := by
  induction n with
  | zero => simp only [partialSum]; grind
  | succ n ih => simp only [partialSum,←ih]; grind

def sweep (e : Extension F K) (s : Vec K 2) (inv : F) (w d : Weights K) (x : Columns F) :=
  layer (row e s w d x 0 36) + layer (row e s w d x 36 7) + layer (third e s inv w d x)

theorem phaseOrder (e : Extension F K) (s : Vec K 2) (inv : F) (w d : Weights K) (x : Columns F) :
    sweep e s inv w d x = stream e s inv w d x := by
  unfold sweep LeafStream.stream
  rw [layerOrder,layerOrder,layerOrder,sum3]

theorem wallet (e : Extension F K) (s : Vec K 2) (inv : F)
    (w : Weights K) (x : Columns F) (p : LeafKernel.Parameters K) (odd : (2:K) ≠ 0) :
    let v := padded (probes e (2^23) (kernels p) x)
    let t := pack e (mean inv (x 71))
    replay 2 (partialSum (fun g => input p (words e x g) (w g)) 72)
      (FourFold.packet 2 (padded w) v s t 0) s = sweep e s inv w (kernels p) x := by
  dsimp only
  rw [phaseOrder]
  exact LeafStream.wallet e s inv w x p odd

#print axioms layerOrder
#print axioms phaseOrder
#print axioms wallet
end PhaseOrder
