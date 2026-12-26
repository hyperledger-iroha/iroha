import Fastpq.Security.DeepFolds

/-! Soundness of the ten-tape q77 verifier in the ideal binding game.
Inputs are prover strategies, without proof fields. The game fixes each
committed function before drawing its challenge. The initial lookup uses
the committed row, quotient and composition mask. Each compressed FRI
opening is checked against the word fixed before that fold. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepProtocol
open Lean.Grind OpeningPrivacy FixedView FixedAirInputs FixedColumnGeometry
open QuerySampler (modulus)
open DeepFolds (stages Plan)
attribute [local instance] Semiring.natCast
noncomputable section
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]

structure Disclosure (K : Type) where
  opened : OodAnswers K
  plan : List Nat → K → Plan K

structure Commitment (K : Type) where
  quotient : K → K × K
  mask : K → K
  disclose : List Nat → K → Option (Disclosure K)

structure Strategy (B K : Type) where
  row : K → Fin 301 → B
  commit : List Nat → (Fin 923 → K) → Option (Commitment K)

def reply (m : Map B K) (g : K) (w : Joined K) (z : K) (o : OodAnswers K)
    (r : K) (p : Plan K) : DeepVerifier.FriReply K :=
  let pred := DeepColumns.value w z (m.apply (rotation : B)*z) o r
  let source i := pred ((DeepVerifier.start m).position i)
  ⟨p.word [],DeepFolds.run g p source stages [] (fun _ => [])⟩

theorem edge (m : Map B K) (g : K) (w : Joined K) (z : K) (o : OodAnswers K)
    (r : K) (p : Plan K) :
    DeepVerifier.Edge m g w z o r (reply m g w z o r p).first (reply m g w z o r p).history := by
  unfold DeepVerifier.Edge
  rw [DeepGeometry.initial m]
  exact DeepFolds.folds g p _ DeepFolds.schedule [] (DeepPaths.initial m _)

def answer (m : Map B K) (g : K) (w : Joined K) (z : K) (a : Disclosure K) :
    DeepVerifier.Answer K :=
  ⟨a.opened,fun raw r => reply m g w z a.opened r (a.plan raw r)⟩

def commit (m : Map B K) (g : K) (row : Row K) (c : Commitment K) :
    DeepVerifier.Commitment K :=
  let w := DeepVerifier.join row ⟨c.quotient,c.mask,fun _ _ => none⟩
  ⟨c.quotient,c.mask,fun raw z => (c.disclose raw z).map (answer m g w z)⟩

def prover (m : Map B K) (g : K) (p : Strategy B K) : DeepVerifier.Prover B K :=
  let row x i := m.apply (p.row x i)
  ⟨p.row,fun raw a => (p.commit raw a).map (commit m g row)⟩

variable [DecidableEq K]

theorem checked (m : Map B K) (g : K) (d : PublicData K) (p : Option (Strategy B K)) :
    DeepVerifier.Checked m d g (p.map (prover m g)) := by
  intro q eq raw _ alpha _ c ec rawZ _ z _ a ea _
  obtain ⟨s,rfl,rfl⟩ := Option.map_eq_some_iff.mp eq
  obtain ⟨co,_,rfl⟩ := Option.map_eq_some_iff.mp ec
  obtain ⟨ans,_,rfl⟩ := Option.map_eq_some_iff.mp ea
  intro rawR _ r _
  exact edge m g _ z ans.opened r (ans.plan rawR r)

/-- The dummy tape is available to the prover before it supplies any
row values. All later draws are decoded inside the history. -/
def experiment (m : Map B K) (d : PublicData K) (g : K)
    (s : List Nat → Option (Strategy B K)) : History :=
  .read (Sampling.rawTapes 4) Compiled.dummy_positive
    (fun raw => DeepVerifier.run m d g ((s raw).map (prover m g)))

theorem continuation (m : Map B K) (sizes : FieldSizes B K) (d : PublicData K)
    {g : K} (root : g^4 = 7) (p : Option (Strategy B K)) :
    Compiled.Continuation m d g (DeepVerifier.run m d g (p.map (prover m g))) :=
  DeepVerifier.continuation m sizes d root (checked m g d p)

/-- There are no hypotheses on the prover, any opening, the degree of a
committed word, or the terminal vector. The result concerns a false AIR
statement and assumes the given-set theorem on the four larger domains. -/
theorem soundness (m : Map B K) (sizes : FieldSizes B K) (d : PublicData K)
    (bad : ¬ Compiled.Satisfiable m d) {g : K} (root : g^4 = 7)
    (agreement : Agreement.Correlated (Tapes.canonical 4 (Tapes.fp4 g)))
    (s : List Nat → Option (Strategy B K)) :
    Game.prob (experiment m d g s) < 1/2^198 :=
  DeepVerifier.interactive m sizes d bad root agreement
    (fun raw => (s raw).map (prover m g)) (fun raw _ => checked m g d (s raw))

end
end Fastpq.Security.DeepProtocol
