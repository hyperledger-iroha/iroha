import Fastpq.Security.VerifierReport

/-! Normal-return projection of the q77 verifier. The MIR comparison
checks the order of the calls, the result branches, the returned root
and the process observer. The model interprets callees using the
canonical codec and the ideal-oracle verifier. Error values are erased.
The sealed relation supplies the statement context and the decode scope supplies
the actual allocation charge. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits<

namespace Fastpq.Security.CompiledVerifier
open FieldRealization FixedAirInputs VerifierSchedule
open ByteVerifier (Request)
open ProofArrays (DeepProof)
open VerifierDecision (Checks)
noncomputable section

variable (v : Verifier.Profile Base Extension) (pub : Nat → PublicData Extension)
  (r : Request) (log : Oracle.Table)

/-- A normal MIR step. The result write ends the projection. Jumps include
the success edge of a checked arithmetic operation. Panic and unwinding
do not constitute a normal return. -/
inductive Edge where
  | jump (dest : Nat)
  | test (ok : Bool) (success failure : Nat)
  | done (accepted : Bool)
  | invalid

/-- Running out of fuel or reaching an unknown block has no decision.
The two control proofs rule out both cases for every possible branch input. -/
def execute (code : Nat → Edge) : Nat → Nat → Option Bool
  | 0, _ => none
  | n+1, pc =>
    match code pc with
    | .jump dest => execute code n dest
    | .test ok yes no => execute code n (if ok then yes else no)
    | .done b => some b
    | .invalid => none

-- Begin projected MIR.
def byteBlocks (size decoded count plans : Bool) : Nat → Edge
  | 0 => .jump 1
  | 1 => .jump 2
  | 2 => .jump 3
  | 3 => .test size 5 6
  | 5 => .jump 7
  | 6 => .done false
  | 7 => .jump 8
  | 8 => .jump 9
  | 9 => .test decoded 10 11
  | 10 => .jump 12
  | 11 => .done false
  | 12 => .test count 15 13
  | 13 => .jump 14
  | 14 => .done false
  | 15 => .jump 16
  | 16 => .jump 17
  | 17 => .jump 18
  | 18 => .jump 19
  | 19 => .jump 20
  | 20 => .jump 21
  | 21 => .jump 22
  | 22 => .test plans 23 24
  | 23 => .done true
  | 24 => .done false
  | _ => .invalid

def queryBlocks (c : Checks) : Nat → Edge
  | 89 => .jump 90
  | 90 => .jump 91
  | 91 => .test c.plans 92 93
  | 92 => .jump 94
  | 93 => .done false
  | 94 => .jump 95
  | 95 => .test c.geometry 96 97
  | 96 => .jump 98
  | 97 => .done false
  | 98 => .jump 99
  | 99 => .jump 100
  | 100 => .jump 101
  | 101 => .jump 102
  | 102 => .jump 103
  | 103 => .jump 104
  | 104 => .test c.ood 105 106
  | 105 => .jump 107
  | 106 => .done false
  | 107 => .jump 108
  | 108 => .test c.authenticate 109 110
  | 109 => .jump 111
  | 110 => .done false
  | 111 => .jump 112
  | 112 => .jump 113
  | 113 => .test c.chains 114 115
  | 114 => .jump 116
  | 115 => .done false
  | 116 => .jump 117
  | 117 => .jump 118
  | 118 => .jump 119
  | 119 => .jump 120
  | 120 => .jump 121
  | 121 => .done true
  | _ => .invalid

def afterQueries (c : Checks) : Bool :=
  execute (queryBlocks c) 40 89 == some true

def verifyBound (d : DeepProof) : Option (Nat × Receipt) := do
  let x := ByteVerifier.load r d
  let q ← VerifierTrace.transcript x log
  let c ← VerifierDecision.post v pub x log q
  if afterQueries c then some (d.rowRoot,q) else none

def verifyDecoded (d : DeepProof) : Option (Nat × Receipt) :=
  if VerifierPolicy.envelope r.relation then verifyBound v pub r log d else none

def candidate : Option DeepProof := do
  if r.charge ≤ min r.remaining (min r.policy.allocation 8388608) then
    let bs := r.bytes.drop 40
    if r.bytes = NoritoProof.frame bs then
      let d ← NoritoProof.payload.finish bs
      if NoritoProof.limits r.policy.proof d && decide (r.bytes = NoritoProof.encode d)
        then some d else none
    else none
  else none

def decode : Option DeepProof :=
  let d := candidate r
  let blocks := byteBlocks (decide (r.bytes.length ≤ min r.policy.proof 500084))
    d.isSome (d.any fun p => p.rows.length == 77) (d.any ProofArrays.preflight)
  if execute blocks 32 0 = some true then d else none

def body : Option (Nat × Receipt) := do
  if VerifierPolicy.preflight 64 r.relation r.policy r.bytes.length then
    let d ← decode r
    verifyDecoded v pub r log d
  else none

def verifyCommitted {σ : Type} (callback : VerifierReport.Event → σ) :=
  let result := body v pub r log
  VerifierReport.notify v pub r log callback result
-- End projected MIR.

set_option maxRecDepth 4096 in
set_option maxHeartbeats 2000000 in
theorem byte_control (a b c d : Bool) :
    execute (byteBlocks a b c d) 32 0 = some (a && b && c && d) := by
  cases a <;> cases b <;> cases c <;> cases d <;> rfl

set_option maxRecDepth 4096 in
set_option maxHeartbeats 2000000 in
theorem query_control (c : Checks) :
    execute (queryBlocks c) 40 89 = some c.pass := by
  obtain ⟨a,b,c,d,e⟩ := c
  cases a <;> cases b <;> cases c <;> cases d <;> cases e <;> rfl

theorem branches (c : Checks) : afterQueries c = c.pass := by
  rw [afterQueries,query_control]
  cases c.pass <;> rfl

theorem decoded :
    decode r = if r.charge ≤ min r.remaining (min r.policy.allocation 8388608)
      then NoritoProof.decode r.policy.proof r.bytes else none := by
  simp only [decode,byte_control,candidate,NoritoProof.decode]
  by_cases budget : r.charge ≤ min r.remaining (min r.policy.allocation 8388608)
  · by_cases size : r.bytes.length ≤ min r.policy.proof 500084
    · simp only [budget,size,if_true,decide_true,Bool.true_and]
      split
      · cases h : NoritoProof.payload.finish (r.bytes.drop 40) with
        | none => rfl
        | some d =>
          simp only [bind,Option.bind_some]
          have count (valid : ProofArrays.preflight d = true) : d.rows.length = 77 := by
            simp only [ProofArrays.preflight,Bool.and_eq_true,decide_eq_true_eq] at valid
            have n := valid.1.1.2.2.1
            rw [ProofArrays.positions,List.length_map] at n
            exact n
          cases hd : ProofArrays.preflight d <;>
            cases NoritoProof.limits r.policy.proof d <;>
            cases decide (r.bytes = NoritoProof.encode d) <;>
            simp [hd,Option.any] <;> exact count hd
      · rfl
    · simp [size,budget]
  · simp [budget]

theorem bound (d : DeepProof) :
    verifyBound v pub r log d =
      (VerifierDecision.run v pub (ByteVerifier.load r d) log).map (fun q => (d.rowRoot,q)) := by
  let x := ByteVerifier.load r d
  unfold verifyBound VerifierDecision.run
  simp only [bind,branches]
  cases VerifierTrace.transcript (ByteVerifier.load r d) log with
  | none => rfl
  | some q =>
    simp only [Option.bind_some]
    cases VerifierDecision.post v pub (ByteVerifier.load r d) log q with
    | none => rfl
    | some c =>
      simp only [Option.bind_some]
      split <;> rfl

theorem decision :
    body v pub r log = ByteVerifier.decideFrame v pub r log := by
  unfold body ByteVerifier.decideFrame ByteVerifier.read ByteVerifier.admitted
  rw [decoded]
  cases hg : VerifierPolicy.preflight 64 r.relation r.policy r.bytes.length with
  | false => rfl
  | true =>
    have envelope := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hg).1).2
    simp only [Bool.true_and,decide_eq_true_eq,if_true,verifyDecoded,envelope]
    split
    · cases NoritoProof.decode r.policy.proof r.bytes with
      | none => rfl
      | some d =>
        simp only [bind,Option.bind_some,bound]
        cases VerifierDecision.run v pub (ByteVerifier.load r d) log <;> rfl
    · rfl

/-- The returned root and the success or failure bit survive the
registered observer. This quantifies over arbitrary observer outputs. -/
theorem returned {σ : Type} (callback : VerifierReport.Event → σ) :
    (verifyCommitted v pub r log callback).1 = ByteVerifier.decideFrame v pub r log :=
  decision v pub r log

theorem toGame {σ : Type} (callback : VerifierReport.Event → σ) :
    ((verifyCommitted v pub r log callback).1.map Prod.snd) =
      DeepEndToEnd.verifyAttempt (ByteVerifier.attempt v pub r log) log := by
  rw [returned,ByteVerifier.equivalent]

theorem accepted {σ : Type} (callback : VerifierReport.Event → σ) (typed : Typed log)
    {root : Nat} {q : Receipt} (ok : (verifyCommitted v pub r log callback).1 = some (root,q)) :
    ∃ d : DeepProof, ByteVerifier.read r = some d ∧ r.bytes = NoritoProof.encode d ∧
      d.rowRoot = root ∧ ProofArrays.Exact d (ByteVerifier.load r d) ∧
      q.queries = ProofArrays.positions d ∧ log.length ≤ 5993 ∧
      DeepEndToEnd.Logged v (DeepWire.keys FrameBinding.labels) DeepPayload.decoders pub
        (ByteVerifier.attempt v pub r log) q log := by
  rw [returned] at ok
  obtain ⟨d,h,b,e,arr,qs,n,_⟩ := ByteVerifier.accepted v pub r log typed ok
  apply Exists.intro d
  refine ⟨h,b,e,arr,qs,n,ByteVerifier.logged v pub r log typed ?_⟩
  rw [ByteVerifier.equivalent,ok]
  rfl

/-- The context of every submission is the statement's context, even
when the decoder rejects before there is a transcript. -/
theorem context : (ByteVerifier.attempt v pub r log).context = r.context := by
  unfold ByteVerifier.attempt
  split <;> rfl

/-- The classical player's win event, with the normal return of the
verifier in the predicate and the player's actual shared table. -/
theorem classical_win {σ : Type} (callback : VerifierReport.Event → σ)
    (submit : Nat → Oracle.Table → Request) (w : Nat) (table : Oracle.Table) :
    ReceiptGame.wins v (DeepWire.keys FrameBinding.labels) DeepPayload.decoders pub
      (ByteVerifier.host v pub submit) w table ↔
    let req := submit w table
    let calls := ByteVerifier.calls v pub req table
    ¬ Compiled.Satisfiable v.m (pub req.context) ∧
      (verifyCommitted v pub req calls callback).1.isSome := by
  simp only [ReceiptGame.wins,ByteVerifier.host,context,← toGame v pub _ _ callback,
    Option.isSome_map]

/-- Identical test on each work label of the quantum experiment. The
copied table can depend on that label. -/
theorem quantum_event {σ : Type} (callback : VerifierReport.Event → σ)
    (submit : Nat → Request) (logs : Nat → Purified.Log alphabet) (w : Nat) :
    Purified.event v (VerifierLog.candidates pub fun i =>
      ByteVerifier.attempt v pub (submit i) (logs i).calls) logs w = true ↔
    ¬ Compiled.Satisfiable v.m (pub (submit w).context) ∧
      (verifyCommitted v pub (submit w) (logs w).calls callback).1.isSome := by
  classical
  unfold Purified.event
  rw [decide_eq_true_eq]
  change (¬ Compiled.Satisfiable v.m (pub
    (ByteVerifier.attempt v pub (submit w) (logs w).calls).context) ∧
    ∃ q, DeepEndToEnd.verifyAttempt (ByteVerifier.attempt v pub (submit w) (logs w).calls)
      (logs w).calls = some q) ↔ _
  rw [context,← Option.isSome_iff_exists,← toGame v pub _ _ callback,Option.isSome_map]

/-- The observer sees exactly the work of this decoded submission, or a
rejection. A successful observation counts every callback, even repeats. -/
theorem observed {σ : Type} (callback : VerifierReport.Event → σ) (typed : Typed log) :
    let result := verifyCommitted v pub r log callback
    match result.1 with
    | none => result.2 = callback .rejected
    | some (_,q) =>
      let work := VerifierReport.report r.bytes.length (ByteVerifier.attempt v pub r log) q
      result.2 = callback (.completed work) ∧
        work.hashCalls + work.messages = log.length ∧ work.hashCalls ≤ 5983 ∧
        work.messages = 10 ∧ work.tapeBytes = 30920 ∧ work.terminal = 128 := by
  unfold verifyCommitted
  rw [decision]
  cases h : ByteVerifier.decideFrame v pub r log with
  | none => rfl
  | some pair =>
    obtain ⟨root,q⟩ := pair
    exact ⟨rfl,VerifierReport.measured v pub r log typed h⟩

end
end Fastpq.Security.CompiledVerifier
