import Fastpq.Security.ReturnBytes

/-! Widths at the success edge of verify_bound. The chain counter
increments once per incoming equality, including shared groups. The
query sampler fixes the initial length and grouping cannot increase it.
Together with the log bound and policy check this bounds every operand
of the report and all nine resulting words. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerifiedDeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn preflight(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_FRAME_BYTES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:

namespace Fastpq.Security.ReturnWidth
open FieldRealization VerifierSchedule FixedAirInputs VerifierReport
open QueryPaths (Frame Samples)
noncomputable section
set_option maxHeartbeats 1700000
set_option maxRecDepth 4096

/-- Count the equalities reached by the outer group and inner edge
loops on the successful path. -/
def scan (width : Nat) (groups : List Nat) (known : Samples Extension) : Nat :=
  (groups.map fun g => (known.filter fun e => e.1 % width == g).length).sum

theorem scan_cons (width : Nat) (groups : List Nat) (known : Samples Extension)
    (e : Nat × Extension) :
    scan width groups (e::known) = groups.count (e.1 % width) + scan width groups known := by
  induction groups with
  | nil => rfl
  | cons g gs ih =>
    by_cases h : e.1 % width = g
    · subst g
      simp [scan] at ih ⊢
      omega
    · simp [scan,h,Ne.symm h] at ih ⊢
      omega

theorem scan_count (width : Nat) (groups : List Nat) (known : Samples Extension)
    (distinct : groups.Nodup) (present : ∀ e ∈ known, e.1 % width ∈ groups) :
    scan width groups known = known.length := by
  induction known with
  | nil =>
    clear present distinct
    induction groups <;> simp [scan] at * <;> assumption
  | cons e es ih =>
    rw [scan_cons,distinct.count,ih (fun a ha => present a (.tail _ ha))]
    simp [present e (.head _),Nat.add_comm]

def checks : List (Frame Extension) → Samples Extension → Nat
  | [], _ => 0
  | r::rs, known =>
    scan r.width r.indices known +
      checks rs (QueryPaths.advance r.toRound r.indices (QueryPaths.expand r known))

theorem tally_bound {rs : List (Frame Extension)} {known : Samples Extension}
    {terminal : List Extension} (ok : QueryPaths.verify terminal rs known = true)
    (count : known.length ≤ 77) :
    checks rs known = (VerifierReport.tally known.length rs).1 ∧
      (VerifierReport.tally known.length rs).1 ≤ rs.length * 77 ∧
      (VerifierReport.tally known.length rs).2.1 ≤ rs.length * 77 := by
  induction rs generalizing known with
  | nil => exact ⟨rfl,Nat.zero_le _,Nat.zero_le _⟩
  | cons r rs ih =>
    simp only [QueryPaths.verify,Bool.and_eq_true] at ok
    obtain ⟨valid,tail⟩ := ok
    simp only [QueryPaths.roundOK,Bool.and_eq_true,decide_eq_true_eq] at valid
    obtain ⟨⟨⟨⟨pos,_,plan⟩,_⟩,_⟩,_⟩ := valid
    have sizes := FrontierCount.group_geometry known r.width pos
    rw [← plan] at sizes
    have len := Nat.le_trans sizes.1 count
    have scanEq := scan_count r.width r.indices known
      (sizes.2.1.imp (fun lt => Nat.ne_of_lt lt)) (fun e he => by
        rw [plan]
        exact QueryPaths.mem_groups.mpr ⟨e,he,rfl⟩)
    have next := ih tail (by simpa [QueryPaths.advance] using len)
    simp only [QueryPaths.advance,List.length_map] at next
    simp only [checks,scanEq,VerifierReport.tally,QueryPaths.advance,List.length_cons,next.1]
    refine ⟨True.intro,?_,?_⟩ <;> omega

theorem folds_bound {s : VerifierLog.Attempt Extension} {q : Receipt} {log : Oracle.Table}
    (typed : Typed log) (ok : DeepEndToEnd.verifyAttempt s log = some q) :
    let t := VerifierReport.tally q.queries.length s.chain.frames
    checks s.chain.frames (q.queries.map fun i => (i,s.chain.valueAt i)) = t.1 ∧
      t.1 ≤ 385 ∧ t.2.1 ≤ 385 := by
  have query := (VerifierSchedule.accepted typed ok).query
  have count := (QuerySampler.accepted_geometry query).1
  have walk := (WalkRefinement.accepted typed ok).2.1
  simp only [QueryPaths.verifyQ77,query,Bool.and_eq_true,decide_eq_true_eq] at walk
  have rounds := congrArg List.length walk.1.1
  rw [List.length_map] at rounds
  change s.chain.frames.length = 5 at rounds
  have h := tally_bound walk.2 (by simp [count])
  rw [rounds,List.length_map] at h
  exact h

/-- The seven scalar inputs before the reporting additions, in the
order of the continuation arguments. -/
def parameters (bytes : Nat) (s : VerifierLog.Attempt Extension) (q : Receipt) :=
  let t := VerifierReport.tally q.queries.length s.chain.frames
  [bytes,s.chain.terminal.length,2*q.queries.length+1,2*FrontierCount.hashes 23 q.queries+1,
    t.1,t.2.1,t.2.2]

structure Fits (root bytes : Nat) (s : VerifierLog.Attempt Extension) (q : Receipt) : Prop where
  rootWidth : root < 256^32
  counters : ∀ x ∈ Codegen.counters (VerifierReport.report bytes s q), x < 2^64
  inputs : ∀ x ∈ parameters bytes s q, x < 2^64
  folds : (VerifierReport.tally q.queries.length s.chain.frames).1 ≤ 385

theorem bounded (root bytes : Nat) (s : VerifierLog.Attempt Extension) (q : Receipt)
    (width : root < 256^32) (size : bytes ≤ 500084)
    (hashes : (VerifierReport.report bytes s q).hashCalls ≤ 5983)
    (terminal : (VerifierReport.report bytes s q).terminal = 128)
    (folds : (VerifierReport.tally q.queries.length s.chain.frames).1 ≤ 385) :
    Fits root bytes s q := by
  simp only [VerifierReport.report] at hashes terminal
  refine ⟨width,?_,?_,folds⟩
  · intro x hx
    simp only [Codegen.counters,VerifierReport.report,List.mem_cons,List.not_mem_nil] at hx
    rcases hx with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|contra <;> first | contradiction | omega
  · intro x hx
    simp only [parameters,List.mem_cons,List.not_mem_nil] at hx
    rcases hx with rfl|rfl|rfl|rfl|rfl|rfl|rfl|contra <;> first | contradiction | omega

variable (v : Verifier.Profile Base Extension)

theorem wire (pub : Nat → PublicData Extension) (r : ByteVerifier.Request) (log : Oracle.Table)
    {root : Nat} {q : Receipt} (ok : ByteVerifier.decideFrame v pub r log = some (root,q)) :
    root < 256^32 ∧ r.bytes.length ≤ 500084 := by
  obtain ⟨d,⟨admit,_,_,limits⟩,same,_⟩ := (ByteVerifier.characterization _ _ _ _ _ _).mp ok
  have valid : NoritoProof.payload.valid d = true := (Bool.and_eq_true_iff.mp limits).2
  have rootField : NoritoProof.digest.field.valid d.rowRoot = true :=
    (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp valid).1).1
  change (decide ((NoritoProof.digest.put d.rowRoot).length < 128^3) &&
    decide (d.rowRoot < 256^32)) = true at rootField
  have policy := (Bool.and_eq_true_iff.mp admit).1
  have geometry := ((VerifierPolicy.admission (by decide : 32 ≤ 64) _ _ _).mp policy).1
  have size : r.bytes.length ≤ min r.policy.proof 500084 := geometry _ (List.Mem.head _)
  rw [← same]
  exact ⟨of_decide_eq_true (Bool.and_eq_true_iff.mp rootField).2,Nat.le_trans size (Nat.min_le_right _ _)⟩

theorem frame (pub : Nat → PublicData Extension) (r : ByteVerifier.Request) (log : Oracle.Table)
    (typed : Typed log) {root : Nat} {q : Receipt}
    (ok : ByteVerifier.decideFrame v pub r log = some (root,q)) :
    Fits root r.bytes.length (ByteVerifier.attempt v pub r log) q := by
  obtain ⟨width,size⟩ := wire v pub r log ok
  have measured := VerifierReport.measured v pub r log typed ok
  have accepted : DeepEndToEnd.verifyAttempt (ByteVerifier.attempt v pub r log) log = some q := by
    rw [ByteVerifier.equivalent,ok]
    rfl
  exact bounded _ _ _ _ width size measured.2.1 measured.2.2.2.2 (folds_bound typed accepted).2.1

variable (p : NoritoProof.Bytes) (h : StatementVerifier.Program) (a : Implementation.Submission)
  (log : Oracle.Table)

theorem decision (typed : Typed log) {root : Nat} {q : Receipt}
    (ok : Implementation.decision v p h a log = some (root,q)) :
    Fits root a.bytes.length
      (ByteVerifier.attempt v (StatementVerifier.pub p h) (Implementation.request p a) log) q := by
  rw [Implementation.decision_eq,NoritoScope.decision,CompiledVerifier.decision] at ok
  exact frame v _ _ _ typed ok

/-- The checked memory operations succeed and bytewise decoding
recovers precisely the work and root that the machine wrapper reports.
The hypotheses at the two stack objects specify the initialized source
bytes before the first memcpy. No numerical width assumptions remain. -/
theorem returned (typed : Typed log) {root : Nat} {q : Receipt}
    (ok : Implementation.decision v p h a log = some (root,q))
    (r : ReturnBytes.Rights) (m : ReturnBytes.Memory) (work payload out : Nat)
    (sep : ReturnBytes.Separated work payload out) (access : ReturnBytes.Access r work payload out)
    (roots : ReturnBytes.Has m payload (DecoderRefinement.bytesOf (Codegen.limbs root)))
    (counts : ReturnBytes.Has m work (DecoderRefinement.bytesOf
      (Codegen.counters (Codegen.result v p h a log (root,q)).2))) :
    (ReturnBytes.checked r m work payload out).bind (fun after => ReturnBytes.readResult after out) =
      some (Codegen.result v p h a log (root,q)) := by
  have fit := decision v p h a log typed ok
  rw [ReturnBytes.checked_run r m work payload out root _ sep access roots counts,Option.bind_some]
  exact ReturnBytes.recover m work payload out root _ sep roots counts fit.rootWidth fit.counters

end
end Fastpq.Security.ReturnWidth
