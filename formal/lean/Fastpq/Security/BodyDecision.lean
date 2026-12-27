import Fastpq.Security.BodyMachine

/-! Translation validation for the inner verifier. The two wrapper bodies
and the five-round decision use the same site answers as the MIR program.
The arm64 code additionally traps on overflow in the completed-work report. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {

namespace Fastpq.Security.BodyDecision
open BodyDecoder BodyImage BodyMachine MirTranslation MirTranslation.Extract
set_option maxRecDepth 8192
set_option maxHeartbeats 4000000

theorem closure_match (x : Inputs) :
    interpret closureBase closureWords x = start (extracted .body bodyText) x := by
  rw [interpret,closure_scan,BodyMachine.correct,body_run,execute]
  change (compileBody closureCode).eval x = _
  rw [closure_tree]
  rfl

theorem decoded_match (x : Inputs) :
    interpret decodedBase decodedWords x = start (extracted .decoded decodedText) x := by
  rw [interpret,decoded_scan,BodyMachine.correct,decoded_run,execute]
  change (compileBody decodedCode).eval x = _
  rw [decoded_tree]
  rfl

/-- The count site is unused in the MIR of verify_bound. In this body
alone it carries the five unsigned no-overflow flags. -/
def checked (x : Inputs) (c : Nat → Bool) : Inputs
  | .count => c
  | s => x s

def fits (c : Nat → Bool) := c 0 && c 1 && c 2 && c 3 && c 4

theorem counters (x : Inputs) (c : Nat → Bool) :
    (arithmetic 5 0).eval (checked x c) = if fits c then some true else none := by
  cases h0 : c 0 <;> cases h1 : c 1 <;> cases h2 : c 2 <;> cases h3 : c 3 <;>
    cases h4 : c 4 <;> simp [arithmetic,Tree.eval,Bit.eval,checked,accept,fits, *]

theorem bound_branch (x : Inputs) (c : Nat → Bool) :
    interpret boundBase boundWords (checked x c) =
      if passes x transcript && passes x finalChecks then
        (if fits c then some true else none) else some false := by
  rw [interpret,bound_scan,BodyMachine.correct]
  change (compileBody boundCode).eval _ = _
  rw [bound_tree_checked,tests_eval,tests_eval]
  have hi : passes (checked x c) initial = passes x initial := rfl
  have hf : passes (checked x c) folds = passes x folds := rfl
  have hl : passes (checked x c) finalChecks = passes x finalChecks := rfl
  have ht : passes x transcript = (passes x initial && passes x folds && x .queries 6) := by
    simp [transcript,passes,Bool.and_assoc]
  simp only [Tree.eval,finalPath,tests_eval,hi,hf,hl,ht,ite_self,reject,Bit.eval,counters,
    show checked x c .queries 6 = x .queries 6 from rfl]
  cases passes x initial <;> cases passes x folds <;> cases x .queries 6 <;>
    cases passes x finalChecks <;> rfl

theorem bound_match (x : Inputs) {c : Nat → Bool} (ok : fits c = true) :
    interpret boundBase boundWords (checked x c) = start (extracted .bound boundText) x := by
  rw [bound_branch,bound_run,bound_return,ok]
  cases (passes x transcript && passes x finalChecks) <;> rfl

theorem bound_success (x : Inputs) (c : Nat → Bool) :
    (interpret boundBase boundWords (checked x c) == some true) =
      ((start (extracted .bound boundText) x == some true) && fits c) := by
  rw [bound_branch,bound_run,bound_return]
  cases (passes x transcript && passes x finalChecks) <;> cases fits c <;> rfl

/-- ADD followed by SUBS and B.LO compares the wrapped sum to the first
operand. The branch is taken exactly when the sum exceeds a machine word. -/
theorem carry {a b : Nat} (ha : a < 2^64) (hb : b < 2^64) :
    (a+b) % 2^64 < a ↔ 2^64 ≤ a+b := by
  by_cases h : a+b < 2^64
  · rw [Nat.mod_eq_of_lt h]
    omega
  · rw [Nat.mod_eq_sub_mod (by omega : 2^64 ≤ a+b), Nat.mod_eq_of_lt (by omega)]
    omega

def checks (w : VerifierReport.Work) : Nat → Bool
  | 0 => decide (w.leaves < 2^64)
  | 1 => decide (w.parents < 2^64)
  | 2 => decide (w.leaves + w.parents < 2^64)
  | 3 => decide (w.leaves + w.parents + 9 < 2^64)
  | 4 => decide (w.leaves + w.parents + 9 + 1 < 2^64)
  | _ => false

theorem fits_iff (w : VerifierReport.Work) :
    fits (checks w) = true ↔ w.leaves + w.parents + 9 + 1 < 2^64 := by
  simp only [fits,checks,Bool.and_eq_true_iff,decide_eq_true_eq]
  omega

open FieldRealization VerifierSchedule FixedAirInputs
theorem measured (v : Verifier.Profile Base Extension) (pub : Nat → PublicData Extension)
    (r : ByteVerifier.Request) (log : Oracle.Table) (typed : Typed log) {root : Nat} {q : Receipt}
    (ok : ByteVerifier.decideFrame v pub r log = some (root,q)) :
    fits (checks (VerifierReport.report r.bytes.length (ByteVerifier.attempt v pub r log) q)) = true := by
  rw [fits_iff]
  exact Nat.lt_of_le_of_lt (VerifierReport.measured v pub r log typed ok).2.1 (by decide)

end Fastpq.Security.BodyDecision
