import Fastpq.Security.DeepReplay

/-! Classical q77 in the typed ideal oracle. A player adaptively chooses
its context and transcript after at most t queries. A repeated query
returns the stored answer. The verifier replays the proposed log on the
partial table, so the player must include the verifier's reads in t.
The Boolean event below is false-statement acceptance. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(

namespace Fastpq.Security.DeepClassical
open Lean.Grind FixedAirInputs Oracle OracleStep
open VerifierSchedule (alphabet interpret Typed)
open QuerySampler (modulus)
noncomputable section
open scoped Classical

structure Submission where
  ctx : Nat
  links : List Link
  final : Nat

inductive Player : Nat → Type where
  | submit {t} (proof : Submission) : Player t
  | read {t} (a : Address) (next : Nat → Player t) : Player (t+1)

theorem positive (a : Address) : 0 < (alphabet.values a).length :=
  Nat.lt_of_lt_of_le (Nat.two_pow_pos _) (alphabet.size a)

variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K]
variable (v : Verifier.Profile B K) (read : DeepScript.Reader LeafReader.Message B K)
  (pub : Nat → PublicData K)

def scripts (ctx : Nat) : DeepReplay.Program := DeepScript.protocol v.m v.g read (pub ctx)

def wins (d : Table) (s : Submission) : Prop :=
  ¬ Compiled.Satisfiable v.m (pub s.ctx) ∧ s.links.length = 9 ∧
  transcript s.ctx s.links s.final ⊆ d ∧
  DeepReplay.Accepts (scripts v read pub) s.ctx d s.links s.final

def run : {t : Nat} → Player t → Table → Game.Tree Nat
  | _, .submit s, d => .stop (decide (wins v read pub d s))
  | _, .read a next, d =>
    if h : a ∈ d.map Prod.fst then
      let entry := Classical.choose (List.mem_map.mp h)
      run (next entry.2) d
    else .read (alphabet.values a) (positive a) (fun y => run (next y) ((a,y)::d))

omit [IsCharP K modulus] in
private theorem weaken {f : Interpreter alphabet} {t d tree}
    (h : Verifier.Classical v f t d tree) : Verifier.Classical v f (t+1) d tree := by
  induction h with
  | finish ok => exact .finish ok
  | read a pos fresh _ ih => exact .read a pos fresh ih

/-- No side condition on an accepting leaf. Stored answers account for
repeated reads and every fresh answer has the prescribed tape width. -/
theorem legal {t : Nat} (player : Player t) {d : Table} (typed : Typed d) :
    Verifier.Classical v (interpret (DeepReplay.policy (scripts v read pub))) t d
      (run v read pub player d) := by
  induction player generalizing d with
  | submit s =>
    rw [run]
    apply Verifier.Classical.finish
    intro event
    obtain ⟨bad,nine,recorded,ok⟩ := _root_.of_decide_eq_true event
    refine ⟨⟨s.ctx,pub s.ctx,bad,s.links,nine,s.final,recorded,fun z hz => typed z (recorded hz),?_⟩⟩
    intro _
    exact DeepReplay.semantic nine ok
      (fun _ h => DeepScript.continuation v.m v.g read (pub s.ctx) v.sizes v.root h)
  | read a next ih =>
    rw [run]
    split
    · exact weaken v (ih _ typed)
    · next fresh =>
      apply Verifier.Classical.read a (positive a) fresh
      intro y hy
      apply ih
      intro z hz
      rcases List.mem_cons.mp hz with rfl|h
      · exact hy
      · exact typed _ h

theorem soundness {t : Nat} (player : Player t) :
    Game.prob (run v read pub player []) ≤ min 1 ((t:Rat)*delta Game.costs.sum t) :=
  Verifier.classical v (legal v read pub player (by simp [Typed]))

theorem example_bound (player : Player (2^40)) :
    Game.prob (run v read pub player []) < 1/2^157 :=
  Verifier.classical_example v (legal v read pub player (by simp [Typed]))

/-- For the translated schedule, a check on the single receipt in the
collision-free case replaces the higher-order legality assumption. -/
theorem receipt {ctx : Nat} {d : Table} {s : VerifierSchedule.Proof}
    {owners : VerifierSchedule.Owners} {a : VerifierSchedule.Receipt}
    (typed : Typed d) (ok : VerifierSchedule.verify ctx d s owners = some a)
    (matchLog : (d.map output).Nodup →
      DeepReplay.Accepts (scripts v read pub) ctx d a.prior.links a.final) :
    (d.map output).Nodup → Semantics (interpret (DeepReplay.policy (scripts v read pub)))
      d ctx a.prior.links a.final (Compiled.Continuation v.m (pub ctx) v.g) :=
  fun unique => DeepReplay.semantic (VerifierSchedule.accepted typed ok).nine (matchLog unique)
    (fun _ h => DeepScript.continuation v.m v.g read (pub ctx) v.sizes v.root h)

end
end Fastpq.Security.DeepClassical

