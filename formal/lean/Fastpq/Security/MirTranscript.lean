import Fastpq.Security.MirDecision
import Fastpq.Security.CompiledVerifier

/-! Bind the Rust verifier's projected call sites to the ordered transcript.
Each commitment sees the cursor after its own challenge and root check.
The test for a successful tape decode is separate from the subsequent
message variant or field-count check. Missing cursors and messages cannot advance. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn fields(transcript:
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn decode_tape(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_root(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn plans_for(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(

namespace Fastpq.Security.MirTranslation
open FieldRealization FixedAirInputs VerifierSchedule
open VerifierDecision (Checks)
open DecoderRefinement (Result)
noncomputable section

variable (v : Verifier.Profile Base Extension) (pub : Nat → PublicData Extension)
  (x : VerifierTrace.Input) (log : Oracle.Table)

/-- State immediately after the first n commitment calls, before the
following challenge. Missing draws or chain hashes have no successor. -/
def cursorAt (n : Nat) : Option Cursor :=
  (program.take n).foldlM (advance x.ctx log x.proof) ⟨[],[]⟩

/-- The tape before commitment n+1, including all decode errors. -/
def messageAt (n : Nat) : Option Result := do
  let s ← cursorAt x log n
  let y ← lookup log (OracleStep.draw x.ctx s.links)
  let i := s.links.length + 1
  return DecoderRefinement.run i (materialize i y)

/-- The query draw does not extend the chain. It uses the last cursor
and the dedicated tenth-round decoder. -/
def queryAt : Option Result := do
  let s ← cursorAt x log 9
  let y ← lookup log (OracleStep.draw x.ctx s.links)
  return DecoderRefinement.run 10 (materialize 10 y)

private def decoded : Option Result → Bool
  | some .dummy | some (.fields _) | some (.queries _) => true
  | _ => false

private def isQueries : Option Result → Bool
  | some (.queries _) => true
  | _ => false

private def fits (msg : Option Result) (width : Nat) :=
  (msg.bind (unpack width)).isSome

private theorem fits_decoded {msg : Option Result} {width : Nat} (ok : fits msg width = true) :
    decoded msg = true := by
  cases msg with
  | none => contradiction
  | some r => cases r <;> first | rfl | contradiction

private theorem preceding {n width : Nat} {t : Target}
    (next : program.take (n+1) = program.take n ++ [(width,t)])
    (ok : (cursorAt x log (n+1)).isSome = true) :
    (cursorAt x log n).isSome = true ∧ fits (messageAt x log n) width = true := by
  rw [cursorAt,next,List.foldlM_append] at ok
  change ((cursorAt x log n).bind _).isSome = true at ok
  cases hc : cursorAt x log n with
  | none => rw [hc] at ok; contradiction
  | some c =>
    rw [hc,Option.bind_some,List.foldlM_cons] at ok
    obtain ⟨_,endEq⟩ := Option.isSome_iff_exists.mp ok
    obtain ⟨_,step,_⟩ := Option.bind_eq_some_iff.mp endEq
    unfold advance at step
    obtain ⟨y,hy,rest⟩ := Option.bind_eq_some_iff.mp step
    obtain ⟨values,matched,_⟩ := Option.bind_eq_some_iff.mp rest
    refine ⟨rfl,?_⟩
    simp only [fits,messageAt,bind,hc,Option.bind_some,hy,pure,matched]
    rfl

private theorem terminal :
    isQueries (queryAt x log) = (VerifierTrace.transcript x log).isSome ∧
    (isQueries (queryAt x log) = true →
      (cursorAt x log 9).isSome = true ∧ decoded (queryAt x log) = true) := by
  have nine : program.take 9 = program := by decide
  unfold queryAt VerifierTrace.transcript
  rw [cursorAt,nine]
  cases program.foldlM (advance x.ctx log x.proof) (Cursor.mk [] []) with
  | none => exact ⟨rfl,by intro h; contradiction⟩
  | some s =>
    simp only [bind,Option.bind_some]
    cases lookup log (OracleStep.draw x.ctx s.links) with
    | none => exact ⟨rfl,by intro h; contradiction⟩
    | some y =>
      simp only [Option.bind_some]
      cases DecoderRefinement.run 10 (materialize 10 y) <;>
        exact ⟨rfl,by intro h; first | contradiction | exact ⟨rfl,rfl⟩⟩

/-- The iterator's first call increments the MIR iteration register to
one. Fold root i is the commitment immediately before challenge beta i.
Only the terminal root is followed by a query challenge. -/
private def sites (committed : Nat → Bool) (msg : Nat → Option Result)
    (last : Option Result) (checks : Option Checks) : Inputs
  | .first, _ => decoded (msg 0)
  | .dummy, _ => fits (msg 0) 0
  | .row, _ => committed 1
  | .alpha, _ => fits (msg 1) 923
  | .quotient, _ => committed 2
  | .z, _ => fits (msg 2) 1
  | .answers, _ => committed 3
  | .lambda, _ => fits (msg 3) 1
  | .root, i => committed (3+i)
  | .beta, i => fits (msg (3+i)) 1
  | .last, _ => committed 9
  | .challenge, _ => decoded last
  | .queries, _ => isQueries last
  | .plans, _ => checks.elim false Checks.plans
  | .geometry, _ => checks.elim false Checks.geometry
  | .ood, _ => checks.elim false Checks.ood
  | .authenticate, _ => checks.elim false Checks.authenticate
  | .chains, _ => checks.elim false Checks.chains
  | _, _ => false

def boundInputs : Inputs :=
  sites (fun n => (cursorAt x log n).isSome) (messageAt x log) (queryAt x log)
    ((VerifierTrace.transcript x log).bind (VerifierDecision.post v pub x log))

/-- A successful last variant test witnesses all preceding controls,
including each of the five root and beta pairs. -/
theorem transcript_inputs :
    passes (boundInputs v pub x log) transcript = (VerifierTrace.transcript x log).isSome := by
  obtain ⟨last,ready⟩ := terminal x log
  rw [← last]
  apply Bool.eq_iff_iff.mpr
  constructor
  · intro ok
    have h := (Bool.and_eq_true_iff.mp
      (show (passes (boundInputs v pub x log) (initial ++ folds) &&
        passes (boundInputs v pub x log) [(.queries,6)]) = true by
          simpa only [passes,transcript,List.all_append] using ok)).2
    exact (Bool.and_eq_true_iff.mp h).1
  · intro ok
    obtain ⟨c9,final⟩ := ready ok
    obtain ⟨c8,b5⟩ := preceding x log (n := 8) (width := 1) (t := .terminal) (by decide) c9
    obtain ⟨c7,b4⟩ := preceding x log (n := 7) (width := 1) (t := .fri 4) (by decide) c8
    obtain ⟨c6,b3⟩ := preceding x log (n := 6) (width := 1) (t := .fri 3) (by decide) c7
    obtain ⟨c5,b2⟩ := preceding x log (n := 5) (width := 1) (t := .fri 2) (by decide) c6
    obtain ⟨c4,b1⟩ := preceding x log (n := 4) (width := 1) (t := .fri 1) (by decide) c5
    obtain ⟨c3,l⟩ := preceding x log (n := 3) (width := 1) (t := .fri 0) (by decide) c4
    obtain ⟨c2,z⟩ := preceding x log (n := 2) (width := 1) (t := .ood) (by decide) c3
    obtain ⟨c1,a⟩ := preceding x log (n := 1) (width := 923) (t := .quotient) (by decide) c2
    obtain ⟨_,d⟩ := preceding x log (n := 0) (width := 0) (t := .row) (by decide) c1
    simp only [passes,transcript,initial,folds,List.all_append,List.all_cons,List.all_nil,
      Bool.and_eq_true]
    exact ⟨⟨⟨fits_decoded d,d,c1,a,c2,z,c3,l,trivial⟩,
      c4,b1,c5,b2,c6,b3,c7,b4,c8,b5,c9,final,trivial⟩,ok,trivial⟩

private theorem last_sites (c : Nat → Bool) (m : Nat → Option Result) (q : Option Result)
    (o : Option Checks) :
    passes (sites c m q o) finalChecks = o.elim false Checks.pass := by
  cases o with
  | none => rfl
  | some checks =>
    simp only [passes,finalChecks,List.all_cons,List.all_nil,sites,Option.elim,
      Checks.pass,Bool.and_assoc,Bool.and_true]

theorem final_inputs :
    passes (boundInputs v pub x log) finalChecks =
      ((VerifierTrace.transcript x log).bind
        (VerifierDecision.post v pub x log)).elim false VerifierDecision.Checks.pass :=
  last_sites _ _ _ _

theorem bound_inputs :
    start Blocks.boundCode (boundInputs v pub x log) =
      some (VerifierDecision.run v pub x log).isSome := by
  rw [bound_return,transcript_inputs,final_inputs]
  unfold VerifierDecision.run
  cases VerifierTrace.transcript x log with
  | none => rfl
  | some q =>
    simp only [bind,Option.bind_some]
    cases VerifierDecision.post v pub x log q with
    | none => rfl
    | some c =>
      simp only [Option.bind_some,Option.elim]
      cases c.pass <;> rfl

end
end Fastpq.Security.MirTranslation
