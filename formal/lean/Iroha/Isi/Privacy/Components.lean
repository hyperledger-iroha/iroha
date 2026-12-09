import Iroha.Isi.Privacy.Submission

/-! VeRange and Jindo have no ledger effect. Both consume the signed intent and the exact
canonical envelope budget. Jindo's public commitment coefficients are signed little-endian
32-bit words; their count fixes the byte width and their allowed range is checked explicitly. -/
namespace Iroha.Isi.Privacy.Components
open Submission

structure RangeStatement where
  policy : Nat
  bits64 : Bool
  aggregation : Nat
  points : List Nat

structure JindoStatement where
  commitments : List (List Int)
  point : Nat
  evaluations : List Nat

inductive Statement where
  | veRange (data : RangeStatement)
  | jindo (data : JindoStatement)

def protocol : Statement → Protocol | .veRange _ => .veRange | .jindo _ => .jindo
def count : Statement → Nat | .veRange v => v.aggregation | .jindo j => j.commitments.length

def body : Statement → Limits → List (Bool × Err)
  | .veRange v,l =>
    [(v.policy != 0, .malformed), (decide (0 < v.aggregation ∧ v.aggregation ≤ min 64 l.maxCommitmentsPerAction), .policy),
     (!v.points.isEmpty && v.points.all (· != 0) && decide v.points.Nodup && v.points.length == v.aggregation, .malformed)]
  | .jindo j,l =>
    [(j.commitments.length == 4 && decide (4 ≤ l.maxCommitmentsPerAction), .policy),
     (j.commitments.all (fun terms => terms.length == 3*1024 && terms.any (· != 0) &&
        terms.all (fun t => decide (-4194303 ≤ t ∧ t ≤ 4194302))), .malformed),
     (decide j.commitments.Nodup && j.evaluations.length == 4, .malformed),
     (decide (j.point < 3611623616 ^ 8 + 1) && j.evaluations.all (fun x => decide (x < 3611623616 ^ 8 + 1)), .malformed)]

structure Native (α : Type) extends Crypto α where
  /-- Native proof verification on the complete public transcript, including the proof bounds. -/
  verify : Envelope α → Nat → Nat → Bool
  canonicalPoint : Nat → Bool

def checks (tag : α → Statement) (c : Native α) (a : AccountId) (e : Envelope α) (w : World State) :=
  let s := w.fam
  let data := tag e.statement
  let p := protocol data
  preflight p c.toCrypto a e s ++
    verifierChecks p c.toCrypto e s
      [(decide (count data ≤ (currentLimits s p).values.headD 0), .policy)] (body data s.consensus.current) ++
    (match data with | .veRange v => [(v.points.all c.canonicalPoint, .verification)] | .jindo _ => []) ++
    [(c.verify e (s.genesis.getD 0) s.consensus.current.maxProofBytesPerAction, .verification)]

def run (tag : α → Statement) (c : Native α) (a : AccountId) (e : Envelope α) : Prog State Unit := do
  let w ← view
  checkAll (checks tag c a e w)
  setFam (charge w.fam ((c.frame e).getD 0))

theorem success (tag : α → Statement) (c : Native α) (a : AccountId) (e : Envelope α) (w w' : World State) :
    (run tag c a e).run w = .ok ((),w') ↔ (∀ g ∈ checks tag c a e w, g.1 = true) ∧
    w' = {w with fam := charge w.fam ((c.frame e).getD 0)} := by isi_ok [run, checkAll_ok]

theorem effect (tag : α → Statement) (c : Native α) (a : AccountId) (e : Envelope α) :
    (run tag c a e).Within Effects.tables := by unfold run; effects [checkAll_within]

theorem authority (h : (run tag c a e).run w = .ok ((), w')) :
    ∃ b src, w.fam.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
      a = src.signer ∧ w.fam.directIndex = some src.instructionIndex :=
  bound_source (((success ..).1 h).1
    (bound w.fam a e.ctx.intent (c.signedHash e), .unauthorized) (by simp [checks, preflight]))

theorem cannot_consume_twice (h : (run tag c a e).run w = .ok ((),w'))
    (tag' : β → Statement) (c' : Native β) (a' : AccountId) (e' : Envelope β) :
    (run tag' c' a' e').run w' ≠ .ok ((),out) := by
  obtain ⟨_,rfl⟩ := (success ..).1 h
  intro hs
  have hb := ((success ..).1 hs).1
    (bound (charge w.fam ((c.frame e).getD 0)) a' e'.ctx.intent (c'.signedHash e'), .unauthorized)
    (by simp [checks, preflight])
  simp [charge_no_replay] at hb

def veRange (c : Native RangeStatement) (a : AccountId) (e : Envelope RangeStatement) := run .veRange c a e
theorem veRange_ok (c : Native RangeStatement) (a : AccountId) (e : Envelope RangeStatement) (w w' : World State) :
    (veRange c a e).run w = .ok ((),w') ↔ (∀ g ∈ checks .veRange c a e w, g.1 = true) ∧
    w' = {w with fam := charge w.fam ((c.frame e).getD 0)} := success .. 
theorem veRange_effect (c : Native RangeStatement) (a : AccountId) (e : Envelope RangeStatement) :
    (veRange c a e).Within Effects.tables := effect _ _ _ _
theorem veRange_authority (h : (veRange c a e).run w = .ok ((),w')) :
    ∃ b src, w.fam.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
      a = src.signer ∧ w.fam.directIndex = some src.instructionIndex := authority (tag := .veRange) h
theorem veRange_no_replay (h : (veRange c a e).run w = .ok ((),w')) : (veRange c a e).run w' ≠ .ok ((),w'') :=
  cannot_consume_twice (tag := .veRange) h _ _ _ _

isi "iroha.privacy.submit_proof.v1" / "VeRangeRange" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn execute_after_admission(", "crates/iroha_core/src/state/privacy_transaction_intent.rs::fn privacy_direct_source_matches(", "crates/iroha_data_model/src/privacy/statements.rs::fn validate_verange(", "crates/iroha_core_privacy/src/privacy_verifier.rs::fn verify_privacy_envelope_after_compiled_profile_v1("]
  model := veRange
  characterization := [veRange_ok]
  effects := [veRange_effect]
  authority := [veRange_authority]
  invariant := [veRange_no_replay]

def jindo (c : Native JindoStatement) (a : AccountId) (e : Envelope JindoStatement) := run .jindo c a e
theorem jindo_ok (c : Native JindoStatement) (a : AccountId) (e : Envelope JindoStatement) (w w' : World State) :
    (jindo c a e).run w = .ok ((),w') ↔ (∀ g ∈ checks .jindo c a e w, g.1 = true) ∧
    w' = {w with fam := charge w.fam ((c.frame e).getD 0)} := success .. 
theorem jindo_effect (c : Native JindoStatement) (a : AccountId) (e : Envelope JindoStatement) :
    (jindo c a e).Within Effects.tables := effect _ _ _ _
theorem jindo_authority (h : (jindo c a e).run w = .ok ((),w')) :
    ∃ b src, w.fam.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
      a = src.signer ∧ w.fam.directIndex = some src.instructionIndex := authority (tag := .jindo) h
theorem jindo_no_replay (h : (jindo c a e).run w = .ok ((),w')) : (jindo c a e).run w' ≠ .ok ((),w'') :=
  cannot_consume_twice (tag := .jindo) h _ _ _ _

isi "iroha.privacy.submit_proof.v1" / "JindoBatchedEvaluation" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn execute_after_admission(", "crates/iroha_core/src/state/privacy_transaction_intent.rs::fn privacy_direct_source_matches(", "crates/iroha_data_model/src/privacy/statements.rs::fn validate_jindo(", "crates/iroha_core_privacy/src/privacy_verifier.rs::fn verify_privacy_envelope_after_compiled_profile_v1("]
  model := jindo
  characterization := [jindo_ok]
  effects := [jindo_effect]
  authority := [jindo_authority]
  invariant := [jindo_no_replay]

end Iroha.Isi.Privacy.Components
