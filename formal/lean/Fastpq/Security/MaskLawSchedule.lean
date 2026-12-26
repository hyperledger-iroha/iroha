import Fastpq.Security.MaskLaw
import Fastpq.Security.PrivacyFold
import Fastpq.Security.InteractiveLines

/-! Appendix C.4–C.6. Run both algebraic experiments on the whole
finite tape space. The observer can retain all ten public tapes, including
unused suffixes, and even the whole FRI coefficient sequence. Only the
private RNG tape is discarded. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_fri_layers<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_fri_rounds(

namespace Fastpq.Security.MaskLawSchedule
open Lean.Grind OpeningPrivacy QuerySampler FixedView Sampling ProverCoins HybridAbort SimulatorLaw
attribute [local instance] Semiring.natCast
noncomputable section
variable {B K X Y R : Type}

private def both (x : Option X) (y : Option Y) : Option (X × Y) :=
  x.bind fun a => y.map (fun b => (a,b))

private theorem both_ok (x : Option X) (y : Option Y) :
    (both x y).isSome = (x.isSome && y.isSome) := by
  cases x <;> cases y <;> rfl

private theorem read_ok (n : Nat) (raw : List Nat)
    (f : List Nat → Option X) (g : List Nat → Option Y)
    (same : ∀ xs, (f xs).isSome = (g xs).isSome) :
    (Tapes.read Game.p n raw f).isSome = (Tapes.read Game.p n raw g).isSome := by
  induction raw generalizing n f g with
  | nil => cases n with
    | zero => exact same []
    | succ => rfl
  | cons a raw ih =>
    cases n with
    | zero => exact same []
    | succ n =>
      rw [Tapes.read,Tapes.read]
      split
      · exact ih _ _ _ (fun xs => same (a::xs))
      · exact ih _ _ _ same

variable [Field K]

/-- Transmit the commitments' public challenges together with evidence
that the OOD and ordered query decoders produced the stated values. -/
structure Challenges (g : K) where
  alphas : Fin 923 → K
  third : List Nat
  z : K
  ood : (Tapes.ood (Tapes.fp4 g)).decode third = some z
  lambda : K
  beta : Fin 5 → K
  tenth : List Nat
  indices : List Nat
  decoded : decode tenth = some indices

private def scalar (g : K) (xs : List Nat) := (Tapes.scalar (Tapes.fp4 g)).decode xs

private theorem scalar_ok (g : K) (xs : List Nat) :
    (scalar g xs).isSome = ((Tapes.scalar id).decode xs).isSome :=
  read_ok 4 xs (fun ys => some (Tapes.fp4 g ys)) some (fun _ => rfl)

private theorem alpha_ok (g : K) (xs : List Nat) :
    ((Tapes.coefficientDraw (Tapes.fp4 g)).decode xs).isSome =
      ((Tapes.alpha id).decode xs).isSome :=
  read_ok 3692 xs (fun ys => some (Tapes.groupLimbs (Tapes.fp4 g) 923 ys)) some (fun _ => rfl)

private theorem ood_ok (g : K) (xs : List Nat) :
    ((Tapes.ood (Tapes.fp4 g)).decode xs).isSome = ((Tapes.ood id).decode xs).isSome :=
  read_ok 4 xs (Tapes.nonbase (Tapes.fp4 g)) (Tapes.nonbase id)
    (by intro ys; unfold Tapes.nonbase; split <;> rfl)

/-- Nine verifier blocks remain after the dummy and the private RNG.
The fourth round is λ and the following five are the ordered FRI challenges. -/
def challenges (g : K) : List (List Nat) → Option (Challenges g)
  | [a,t,l,b,c,d,e,f,q] =>
    let folds := both (scalar g b) (both (scalar g c) (both (scalar g d)
      (both (scalar g e) (scalar g f))))
    let rounds := both ((Tapes.coefficientDraw (Tapes.fp4 g)).decode a)
      (both ((Tapes.ood (Tapes.fp4 g)).decode t).attach
        (both (scalar g l) (both folds (decode q).attach)))
    rounds.map fun ⟨alpha,z,lam,⟨u,v,w,x,y⟩,queries⟩ =>
      ⟨alpha,t,z.val,z.property,lam,
        (fun i => match i.val with
          | 0 => u
          | 1 => v
          | 2 => w
          | 3 => x
          | _ => y),q,queries.val,queries.property⟩
  | _ => none

def verifier : List DrawBlock :=
  [⟨3698,(Tapes.alpha id).decode⟩, ⟨10,(Tapes.ood id).decode⟩] ++
    List.replicate 6 ⟨10,(Tapes.scalar id).decode⟩ ++ [⟨93,decode⟩]

theorem schedule :
    streamSchedule maskCount 6 =
      ⟨4,fun _ => some []⟩ :: ⟨5*maskCount,stream maskCount⟩ :: verifier := rfl

theorem challenges_ok (g : K) (xs : List (List Nat)) :
    (challenges g xs).isSome = check verifier xs := by
  rcases xs with _|⟨a,_|⟨t,_|⟨l,_|⟨b,_|⟨c,_|⟨d,_|⟨e,_|⟨f,_|⟨q,_|⟨p,rest⟩⟩⟩⟩⟩⟩⟩⟩⟩⟩ <;>
    simp only [challenges,verifier,List.replicate_succ,List.replicate_zero,
      List.cons_append,List.nil_append,check,Option.isSome_none,Option.isSome_map,
      both_ok,Option.isSome_attach,ood_ok,alpha_ok,scalar_ok,Bool.and_false,
      Bool.and_true,Bool.and_assoc]

/-- Disclosing every FRI coefficient suffices for every subsequent
deterministic choice of fibers, terminal values and authentication data
computed from these layers. -/
def layers {g : K} (ch : Challenges g) (p : CompositionPad K) : List (List K) :=
  (friLayers (List.ofFn p) ch.beta).getD []

theorem layers_complete {g : K} (ch : Challenges g) (p : CompositionPad K) :
    friLayers (List.ofFn p) ch.beta = some (layers ch p) ∧ (layers ch p).length = 6 := by
  obtain ⟨qs,ok,len,_⟩ := shiftedLayers (List.ofFn p) List.length_ofFn ch.beta
  simp only [layers,ok,Option.getD_some,len,and_self]

variable [Field B] [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]

/-- The unmasked relation consists of all 923 individual equations. Its
validity and the original trace are unchanged when new α's arrive. -/
def reweight {m : Map B K} {d : FixedAirInputs.PublicData K}
    (w : FixedAirInputs.Witness m d) (a : Fin 923 → K) :
    FixedAirInputs.Witness m { d with alphas := a } := ⟨w.trace,w.extent,w.valid⟩

abbrev Answer (K : Type) := Answers K (List (List K))
abbrev Observation (K : Type) := List (List Nat) × Option (Answer K)

/-- A real transcript uses the checked witness and the newly decoded
coefficients. The FRI continuation is the five concrete coefficient folds. -/
def honest (m : Map B K) (s : FieldSizes B K) {g : K} (root : g^4 = 7)
    (d : FixedAirInputs.PublicData K) (w : FixedAirInputs.Witness m d) (ch : Challenges g) :
    Coins B K → Answer K :=
  MaskLaw.real m { d with alphas := ch.alphas } (reweight w ch.alphas)
    ch.indices ch.z ch.lambda (Goldilocks.decoded_ood m s root ch.ood) (layers ch)

/-- The simulator receives just the public data and the decoded tapes. -/
def simulator (m : Map B K) {g : K} (d : FixedAirInputs.PublicData K) (ch : Challenges g) :
    Coins B K → Answer K :=
  MaskLaw.simulated m { d with alphas := ch.alphas } ch.indices ch.z ch.lambda (layers ch)

/-- Run one scheduled experiment. All the verifier tapes are observable,
including the dummy. Rejection at any stage yields no algebraic answer. -/
def run (g : K) (reply : Challenges g → Coins B K → Answer K) :
    List (List Nat) → Observation K
  | dummy::raw::tapes => (dummy::tapes,
      (challenges g tapes).bind fun ch => (draw g raw).map (reply ch))
  | _ => ([],none)

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] in
theorem run_success (g : K) (reply : Challenges g → Coins B K → Answer K)
    (xs : List (List Nat)) :
    (run g reply xs).2.isSome = check (streamSchedule maskCount 6) xs := by
  rw [schedule]
  rcases xs with _|⟨dummy,_|⟨raw,tapes⟩⟩
  · rfl
  · rfl
  · simp only [run,check,Option.isSome_some,Bool.true_and,← challenges_ok g]
    cases challenges g tapes <;> simp only [Option.bind_none,Option.bind_some,draw,
      Option.isSome_none,Option.isSome_some,Option.isSome_map,Bool.and_false,Bool.and_true]

/-- Sum over the private stream last. This is valid even for a joint
event depending on the entire sequence of public draws and the answers. -/
private theorem reorder (event : List (List Nat) → Bool) :
    (space (streamSchedule maskCount 6)).countP event =
    tally (rawTapes 4) (fun dummy => tally (space verifier) (fun tapes =>
      (rawTapes (5*maskCount)).countP (fun raw => event (dummy::raw::tapes)))) := by
  rw [count_tally,schedule,space,space,Tapes.tally_flatMap]
  apply tally_congr
  intro dummy _
  rw [tally_map,Tapes.tally_flatMap]
  simp only [tally_map,count_tally]
  exact tally_swap _ _ (fun raw tapes => if event (dummy::raw::tapes) then 1 else 0)

/-- All ten public draws, the contiguous raw private RNG, the newly
mixed prover and the witnessless simulator. Both success and rejection
are included, with no conditional sampler or endpoint equations. -/
theorem counts (m : Map B K) (s : FieldSizes B K) (nd : s.extension.Nodup)
    {g : K} (root : g^4 = 7) (d : FixedAirInputs.PublicData K) (w : FixedAirInputs.Witness m d)
    (event : Observation K → Bool) :
    let raw := space (streamSchedule maskCount 6)
    raw.countP (fun x => event (run g (honest m s root d w) x)) =
      raw.countP (fun x => event (run g (simulator m d) x)) := by
  intro raw
  unfold raw
  rw [reorder,reorder]
  apply tally_congr
  intro dummy _
  apply tally_congr
  intro tapes _
  simp only [run]
  cases h : challenges g tapes with
  | none => rfl
  | some ch =>
    simp only [Option.bind_some]
    exact MaskLaw.counts m s nd root ch.decoded ch.ood ch.lambda { d with alphas := ch.alphas }
      (reweight w ch.alphas) (layers ch) 0 (fun ans => event (dummy::tapes,ans))

/-- Arbitrary common continuation scores are preserved. This includes
subsequent sampling, by taking each score to be its conditional average. -/
theorem scores [CommRing R] (m : Map B K) (s : FieldSizes B K) (nd : s.extension.Nodup)
    {g : K} (root : g^4 = 7) (d : FixedAirInputs.PublicData K) (w : FixedAirInputs.Witness m d)
    (score : Observation K → R) :
    let raw := space (streamSchedule maskCount 6)
    Hybrid.total (raw.map (run g (honest m s root d w))) score =
      Hybrid.total (raw.map (run g (simulator m d))) score :=
  MaskLaw.scores _ _ _ score (counts m s nd root d w)

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] in
/-- The finite rejection probability is the very same one counted in
Appendix C.6, for each run separately, independent of its answer function. -/
theorem failure_probability (g : K) (reply : Challenges g → Coins B K → Answer K) :
    let raw := space (streamSchedule maskCount 6)
    1 - ((raw.countP (fun xs => (run g reply xs).2.isSome) : Rat) / (raw.length:Rat)) =
      HybridAbort.failure := by
  intro raw
  have h : (fun xs => (run g reply xs).2.isSome) = check (streamSchedule maskCount 6) :=
    funext (run_success g reply)
  rw [h]
  exact stream_failure

end
end Fastpq.Security.MaskLawSchedule
