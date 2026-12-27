import Fastpq.Security.CoherentBorn

/-! Appendix C.5. The real experiment measures a coherent state. The
simulator measures a second state built from the public response alone.
Both use the same observer matrices. Integrating the Born measurement
over the auxiliary tape supplies the scalar score used in the mask law. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(

namespace Fastpq.Security.Coherent
open Std Lean.Grind Hybrid RawOperations RawExecution RawExperiment QuerySampler
open MaskLawEndpoint (Request Witness)
open MaskLawSchedule (Observation)
noncomputable section
variable {R X I J B K H : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {xs : List X} {q : Nat}

def honest (p : Request B K R I) (w : Witness p) (i : I) :=
  EntropyProgram.run p.generator
    (MaskLawSchedule.honest p.m p.sizes p.root (p.statement i) (w i))

def simulation (p : Request B K R I) (i : I) :=
  EntropyProgram.run p.generator (MaskLawSchedule.simulator p.m (p.statement i))

variable (e : HybridExample.Embedding R) (p : Request B K R I) (w : Witness p)
  (m : Machine R I J K H xs)

/-- The public response determines the switched computation even if
the failure branch retains unused public tape words. -/
def request (q : Nat) (test : H → Bool) : Request B K R I :=
  { p with
    observe := fun i t a => m.score q test i (t,some a)
    valid := fun _ _ _ => m.bounds _ _ _ _
    abort := fun z _ => m.score q test z.1 ((simulation p z.1 z.2).1,none)
    bounded := fun _ _ => m.bounds _ _ _ _ }

def actual (q : Nat) :=
  let g := m.compile (honest p w)
  born (population e p m.extra) xs (g.final q) (g.normalized q)

def simulated (q : Nat) :=
  born (population e p m.extra) xs
    (fun u => m.publicCircuit.final q (expose (simulation p) u))
    (fun u => m.publicCircuit.normalized q (expose (simulation p) u))

def result (reply : I → Raw → Observation K) (z : Sample I J × X) : H :=
  m.label (expose reply z.1) z.2

theorem actual_score (q : Nat) (test : H → Bool) :
    (actual e p w m q).avg (fun z => mark R (test (result m (honest p w) z))) =
      (population e p m.extra).avg (fun u =>
        (m.compile (honest p w)).measure test u ((m.compile (honest p w)).final q u)) :=
  born_event _ _ ((m.compile (honest p w)).normalized q) (fun u x => test (m.label (expose (honest p w) u) x))

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem visible {g : K}
    (r s : MaskLawSchedule.Challenges g → FixedView.Coins B K → MaskLawSchedule.Answer K)
    (xs : Raw) : (EntropyProgram.run g r xs).1 = (EntropyProgram.run g s xs).1 := by
  rcases xs with _|⟨_,_|⟨_,_⟩⟩ <;> rfl

omit [IsCharP K modulus] [DecidableEq B] in
private theorem payoff (q : Nat) (test : H → Bool) (z : I × Raw)
    (reply : I → Raw → Observation K)
    (ok : failed z = !(reply z.1 z.2).2.isSome)
    (pub : (reply z.1 z.2).1 = (simulation p z.1 z.2).1) (b : Bool) :
    MaskLawEndpoint.payoff (request p m q test) reply b z =
      m.score q test z.1 (reply z.1 z.2) := by
  unfold MaskLawEndpoint.payoff MaskLawEndpoint.success MaskLawEndpoint.rejection
  rw [ok]
  generalize reply z.1 z.2 = o at pub ⊢
  rcases o with ⟨t,_|a⟩
  · change t = _ at pub
    subst t
    simp only [Option.elim_none,Option.isSome_none,Bool.not_false,if_true,
      AddCommMonoid.zero_add]
    rfl
  · simp only [Option.elim_some,Option.isSome_some,Bool.not_true,Bool.false_eq_true,if_false,
      Semiring.add_zero]
    rfl

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] in
private theorem checked (z : I × Raw) (g : K)
    (r : MaskLawSchedule.Challenges g → FixedView.Coins B K → MaskLawSchedule.Answer K) :
    failed z = !(EntropyProgram.run g r z.2).2.isSome := by
  rw [EntropyProgram.run_eq,MaskLawSchedule.run_success]
  rfl

omit [IsCharP K modulus] [DecidableEq B] in
theorem simulated_score (q : Nat) (test : H → Bool) :
    (simulated e p m q).avg (fun z => mark R (test (result m (simulation p) z))) =
      MaskLawEndpoint.simulated e (request p m q test) := by
  unfold simulated result
  rw [born_event _ _ _ (fun u x => test (m.label (expose (simulation p) u) x)),
    population,RawExperiment.average,MaskLawEndpoint.simulated]
  apply congrArg (product p.prior (draws e)).avg
  funext z
  have eq : MaskLawEndpoint.simulation (request p m q test) = simulation p := by
    funext i
    exact (EntropyProgram.run_eq _ _).symm
  rw [eq,payoff p m q test z _ (checked z p.generator
    (MaskLawSchedule.simulator p.m (p.statement z.1))) rfl]
  rfl

theorem switched_score (q : Nat) (test : H → Bool) :
    let g := m.compile (honest p w)
    (population e p m.extra).avg (fun u => g.measure test u
      (advance (program g.reads) (advance (program g.swaps) g.init batchCount) q u)) =
      MaskLawEndpoint.real e (request p m q test) w := by
  have same (u : Sample I J) :
      advance (program (m.compile (honest p w)).reads)
        (advance (program (m.compile (honest p w)).swaps)
          (m.compile (honest p w)).init batchCount) q u =
      m.publicCircuit.final q (expose (honest p w) u) := m.switched _ _ _
  simp only [same,population,MaskLawEndpoint.real]
  rw [RawExperiment.average]
  apply congrArg (product p.prior (draws e)).avg
  funext z
  have eq : MaskLawEndpoint.source (request p m q test) w = honest p w := by
    funext i
    exact (EntropyProgram.source (request p m q test) w i).symm
  rw [eq,payoff p m q test z _ (checked z p.generator
    (MaskLawSchedule.honest p.m p.sizes p.root (p.statement z.1) (w z.1))) (visible _ _ _)]
  rfl

end
end Fastpq.Security.Coherent
