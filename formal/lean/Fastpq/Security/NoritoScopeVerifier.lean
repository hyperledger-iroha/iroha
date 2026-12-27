import Fastpq.Security.NoritoScopeTrace
import Fastpq.Security.NoritoScopeFrame
import Fastpq.Security.CompiledVerifier

/-! A synchronous, normally returning decode and verifier. The input has
no allocation counters for this proof. The current archive limit, outer
scope balances and target layout determine resource admission together
with the actual byte string. Failed decodes project to rejection without
observing the partially debited counters. -/

-- Rust: crates/norito/src/lib.rs::fn checked_canonical_header(
-- Rust: crates/norito/src/lib.rs::fn checked_uncompressed_payload<
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits_into_slot<
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_scopes_into_slot<
-- Rust: crates/norito/src/core.rs::fn max_archive_len(
-- Rust: crates/norito/src/core.rs::fn plain_payload<
-- Rust: crates/norito/src/core.rs::fn exact_payload<
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(

namespace Fastpq.Security.NoritoScope
open FieldRealization FixedAirInputs VerifierSchedule
open ProofArrays (DeepProof Registers)
open NoritoProof (Bytes payload)
noncomputable section

structure Environment where
  layout : Layout
  layers : List Usage
  archive : Nat
  metered : Bool

structure Submission where
  bytes : Bytes
  relation : VerifierPolicy.Relation
  policy : VerifierPolicy.Limits
  context : Nat
  registers : Registers
  scheduler : TraceCalls.Scheduler

variable (e : Environment) (s : Submission)

def resources (d : DeepProof) :=
  decide (s.bytes.length - 40 ≤ e.archive) &&
    nested e.layers s.bytes.length s.policy.allocation (trace e.layout d)

/-- Only the success path needs to reconstruct the complete resource
trace. This projection erases the order of errors on malformed inputs.
No allocation is charged for writing a second output frame. -/
def decode : Option DeepProof :=
  if s.bytes.length ≤ min s.policy.proof 500084 then
    let body := s.bytes.drop 40
    if s.bytes = NoritoProof.frame body then
      (payload.finish body).bind fun d =>
        if resources e s d && compareFrame e.metered s.bytes [payload.put d] &&
            ProofArrays.preflight d && NoritoProof.limits s.policy.proof d
        then some d else none
    else none
  else none

theorem decode_eq :
    decode e s = (NoritoProof.decode s.policy.proof s.bytes).bind fun d =>
      if resources e s d then some d else none := by
  unfold decode NoritoProof.decode
  split
  · dsimp only
    split
    · cases h : payload.finish (s.bytes.drop 40) with
      | none => rfl
      | some d =>
        have cmp : compareFrame e.metered s.bytes [payload.put d] =
            decide (s.bytes = NoritoProof.encode d) := by
          apply Bool.eq_iff_iff.mpr
          rw [decide_eq_true_eq]
          exact canonical _ _ _ _ (by simp)
        rw [Option.bind_some,Option.bind_some,cmp]
        cases ProofArrays.preflight d <;>
          cases NoritoProof.limits s.policy.proof d <;>
          cases decide (s.bytes = NoritoProof.encode d) <;>
          simp [Option.bind_some]
    · rfl
  · rfl

theorem decode_exact (d : DeepProof) :
    decode e s = some d ↔
      (s.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
        NoritoProof.limits s.policy.proof d = true) ∧ resources e s d = true := by
  rw [decode_eq,Option.bind_eq_some_iff]
  constructor
  · rintro ⟨p,h,ok⟩
    split at ok
    · next pass =>
      cases ok
      exact ⟨NoritoProof.accepted h,pass⟩
    · contradiction
  · rintro ⟨h,ok⟩
    exact ⟨d,(NoritoProof.exact _ _ _).mpr h,if_pos ok⟩

theorem positive (l : Layout) (d : DeepProof) :
    0 < (total (trace l d)).bytes := by
  rw [trace,total,flatten,plan,List.map_append,List.map_append,total_append,total_append]
  simp only [join,List.map_cons,List.map_nil,total,uniform_usage,zero]
  omega

/-- An exhausted structural or archive limit leaves no admissible
allocation for this decode. Every q77 DTO includes nonempty OOD vectors. -/
def funds (u : Usage) :=
  let ds := defaults 64 s.bytes.length :: e.layers
  if s.bytes.length - 40 ≤ e.archive ∧
     structural u (schema s.bytes.length s.policy.allocation) = true ∧
     ds.all (structural u) = true
  then available ds (2^64-1) else 0

theorem budget (d : DeepProof) :
    resources e s d = true ↔
      let u := total (trace e.layout d)
      u.bytes ≤ min (funds e s u) (min s.policy.allocation 8388608) := by
  simp only [resources,Bool.and_eq_true,decide_eq_true_eq,nested_exact,funds]
  split
  · next h => simp only [h.1,h.2.1,h.2.2,true_and]
  · next h =>
    have hp := positive e.layout d
    simp only [Nat.zero_min]
    constructor
    · rintro ⟨a,b,c,_⟩
      exact (h ⟨a,b,c⟩).elim
    · intro impossible
      exact (Nat.not_le_of_gt hp impossible).elim

/-- Supply both counters to the existing byte-verifier interface.
There is no resource witness to choose when the input has no canonical
parse. Its outcome is rejection regardless of either counter. -/
def request : ByteVerifier.Request :=
  let u := match NoritoProof.decode s.policy.proof s.bytes with
    | some d => total (trace e.layout d)
    | none => zero
  ⟨s.bytes,s.relation,s.policy,s.context,s.registers,s.scheduler,u.bytes,funds e s u⟩

def read : Option DeepProof :=
  if VerifierPolicy.preflight 64 s.relation s.policy s.bytes.length then decode e s else none

theorem read_eq : read e s = ByteVerifier.read (request e s) := by
  simp only [read,decode_eq,ByteVerifier.read,ByteVerifier.admitted,request]
  by_cases ok : VerifierPolicy.preflight 64 s.relation s.policy s.bytes.length = true
  · simp only [ok,Bool.true_and,if_true]
    rcases Option.eq_none_or_eq_some (NoritoProof.decode s.policy.proof s.bytes) with h | ⟨d,h⟩
    · simp [h]
    · simp only [h,Option.bind_some,budget]
      split
      · next paid => exact (if_pos (decide_eq_true paid)).symm
      · next refused => exact (if_neg (fun hp => refused (of_decide_eq_true hp))).symm
  · simp [ok]

variable (v : Verifier.Profile Base Extension) (pub : Nat → PublicData Extension)
  (log : Oracle.Table)

def verify : Option (Nat × Receipt) := do
  let d ← read e s
  let q ← VerifierDecision.run v pub
    (ProofArrays.input d s.context s.registers s.scheduler) log
  return (d.rowRoot,q)

theorem decision :
    verify e s v pub log = CompiledVerifier.body v pub (request e s) log := by
  rw [CompiledVerifier.decision,verify,read_eq]
  rfl

theorem toGame :
    (verify e s v pub log).map Prod.snd =
      DeepEndToEnd.verifyAttempt (ByteVerifier.attempt v pub (request e s) log) log := by
  rw [decision,CompiledVerifier.decision,ByteVerifier.equivalent]

theorem maximum_threshold (cap : Nat) :
    nested [] 500084 cap (maximumTrace native64) = true ↔ 1360572 ≤ cap := by
  have d : fits ⟨1283,500044,6182,1360572,6⟩ (defaults 64 500084) = true := by decide
  rw [nested,walk_exact,maximum_usage,List.all_cons,List.all_cons,List.all_nil,d,
    Bool.and_true,Bool.and_true]
  have ok : fits ⟨1283,500044,6182,1360572,6⟩ (schema 500084 cap) = true ↔
      1360572 ≤ cap := by
    simp only [fits_exact,schema]
    omega
  simp only [ok,Option.isSome_ite]

end
end Fastpq.Security.NoritoScope
