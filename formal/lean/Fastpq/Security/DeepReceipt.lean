import Fastpq.Security.DeepExecution
import Fastpq.Security.DeepDraws
import Fastpq.Security.DeepFrames
import Fastpq.Security.VerifierLog

/-! Convert a successful verifier receipt into a successful replay from
local comparisons. The typed callbacks are checked only on the actual
challenge sequence and on positions that occur in the accepted plan. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepReceipt
open Lean.Grind OpeningPrivacy FixedView FixedAirInputs FixedColumnGeometry
open DeepExecution DeepGeometry DeepPaths Oracle OracleStep
open LeafReader (Message fixed)
open VerifierSchedule (unpackWords Receipt)
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  {g : K} {ctx : Nat} {ls : List Link} {rs : List VerifierSchedule.Vector}

variable (m : Map B K) (read : DeepScript.Reader Message B K)
  (d : Table) (a : DeepDraws.Decoded g ctx ls rs)

def joined : Joined K :=
  DeepScript.join read (DeepScript.row m read (fixed ctx d a.l1)) (fixed ctx d a.l2)

def source (i : Nat) : K :=
  DeepColumns.value (joined m read d a) a.z (m.apply (rotation : B)*a.z)
    (read.opened (fixed ctx d a.l3)) a.lam ((DeepVerifier.start m).position i)

def frames : Frames K :=
  let first := DeepPaths.append (fun _ => []) s₀ (read.word s₀ (fixed ctx d a.l4)) a.β0
  let second := DeepPaths.append first s₁ (read.word s₁ (fixed ctx d a.l5)) a.β1
  let third := DeepPaths.append second s₂ (read.word s₂ (fixed ctx d a.l6)) a.β2
  let fourth := DeepPaths.append third s₃ (read.word s₃ (fixed ctx d a.l7)) a.β3
  DeepPaths.append fourth s₄ (read.word s₄ (fixed ctx d a.l8)) a.β4

variable [DecidableEq K] (pub : Nat → PublicData K)

/-- An accepting OOD comparison, under the decoded challenges from the
receipt, identifies the state immediately before the first FRI root. -/
theorem initial (ood : HonestVerifier.oodAccepts
    (AirNumerator.compiledAir (pub ctx).ledger (pub ctx).statement a.alpha ((pub ctx).checker m))
    a.z (read.opened (fixed ctx d a.l3)) = true) :
    At (fun x => DeepScript.protocol m g read (pub x)) ctx d [a.l3,a.l2,a.l1] a.l4.raw
      (DeepScript.fri g read.toLayers (source m read d a) DeepFolds.stages (fun _ => [])) := by
  have first := start (fun x => DeepScript.protocol m g read (pub x)) ctx d a.l1.raw
  have h1 := field_step (l := a.l1) (n := 3698) (e := fun _ => True)
    (next := fun msg => DeepScript.pair m g read (pub ctx) (DeepScript.row m read msg))
    (draw := Tapes.coefficientDraw (Tapes.fp4 g)) first rfl trivial a.alphaEq
  have h2 := field_step (l := a.l2) (n := 10) (e := fun _ => True)
    (next := fun msg => DeepScript.reveal m g read (pub ctx)
      (DeepScript.join read (DeepScript.row m read (fixed ctx d a.l1)) msg) a.alpha)
    (draw := Tapes.ood (Tapes.fp4 g)) h1 rfl trivial a.zEq
  exact field_step (l := a.l3) (n := 10)
    (e := fun msg => HonestVerifier.oodAccepts
      (AirNumerator.compiledAir (pub ctx).ledger (pub ctx).statement a.alpha ((pub ctx).checker m))
      a.z (read.opened msg) = true)
    (next := fun msg => DeepScript.startFri m g read (joined m read d a) a.z (read.opened msg))
    (draw := Tapes.scalar (Tapes.fp4 g)) h2 rfl ood a.lamEq

/-- Each transition fixes the entire next word before its own beta. -/
theorem layers (first : At (fun x => DeepScript.protocol m g read (pub x)) ctx d
    [a.l3,a.l2,a.l1] a.l4.raw
    (DeepScript.fri g read.toLayers (source m read d a) DeepFolds.stages (fun _ => []))) :
    At (fun x => DeepScript.protocol m g read (pub x)) ctx d
      [a.l8,a.l7,a.l6,a.l5,a.l4,a.l3,a.l2,a.l1] a.l9.raw
      (DeepScript.fri g read.toLayers (source m read d a) [] (frames read d a)) := by
  unfold DeepFolds.stages at first
  have h0 := DeepExecution.fold_step (l := a.l4) first rfl a.β0Eq
  have h1 := DeepExecution.fold_step (l := a.l5) h0 rfl a.β1Eq
  have h2 := DeepExecution.fold_step (l := a.l6) h1 rfl a.β2Eq
  have h3 := DeepExecution.fold_step (l := a.l7) h2 rfl a.β3Eq
  exact DeepExecution.fold_step (l := a.l8) h3 rfl a.β4Eq

/-- Concrete owner equations for a single receipt. Off-plan rows and
unsupported challenge continuations need no correctness premises. -/
structure Bound (m : Map B K) (read : DeepScript.Reader Message B K) (d : Table)
    (pub : Nat → PublicData K) (a : DeepDraws.Decoded g ctx ls rs)
    (chain : WalkRefinement.Chain K) (qs : List Nat) : Prop where
  ood : HonestVerifier.oodAccepts
    (AirNumerator.compiledAir (pub ctx).ledger (pub ctx).statement a.alpha ((pub ctx).checker m))
    a.z (read.opened (fixed ctx d a.l3)) = true
  degree : chain.degree = true →
    Algebra.Terminal.accepts (Geometry.terminalDomain K) (read.terminal (fixed ctx d a.l9))
  terminal : chain.terminal = vector (read.terminal (fixed ctx d a.l9))
  initialValues : ∀ i ∈ qs, chain.valueAt i = source m read d a i
  opened : ∃ op, DeepFrames.Backed (qs.map fun i => (i,chain.valueAt i))
    chain.frames (frames read d a op)

/-- Receipt correspondence, including invalid tapes. An exhausted
tape could not have produced the accepted prefix in the first place. -/
theorem replay {q : Receipt} {log : Table} {proof : VerifierSchedule.Proof}
    {base : VerifierSchedule.Owners} {chain : WalkRefinement.Chain K}
    (typed : VerifierSchedule.Typed log)
    (ok : VerifierSchedule.verify ctx log proof (WalkRefinement.owners base chain) = some q)
    (decoded : DeepDraws.Decoded g ctx q.prior.links q.prior.responses)
    (bound : Bound m read d pub decoded chain q.queries) :
    DeepReplay.Accepts (fun x => DeepScript.protocol m g read (pub x))
      ctx d q.prior.links q.final := by
  obtain ⟨line,passed,_⟩ := WalkRefinement.accepted typed ok
  have path := VerifierSchedule.accepted typed ok
  obtain ⟨op,backed⟩ := bound.opened
  have matched := DeepFrames.transfer path.query passed bound.initialValues backed
  rw [bound.terminal] at matched
  have raw : VerifierSchedule.raw (draw ctx q.prior.links) q.final =
      unpackWords 93 q.final := by
    rw [VerifierSchedule.raw,draw,path.nine]
    rfl
  rw [raw] at matched
  have first := initial m read d decoded pub bound.ood
  have last := layers m read d decoded pub first
  rw [decoded.linkEq]
  exact finish (l := decoded.l9) last rfl q.final (bound.degree line) ⟨op,matched⟩

end
end Fastpq.Security.DeepReceipt
