import Iroha.Isi.Governance.SignedBallot
import Iroha.Isi.Governance.Closed

/-!
# `CastZkBallot`

`ensure_qualified_standalone_zk_relation_v1` refuses every standalone ZK ballot before the
election is cloned, the proof verified or anything written. The model keeps every guard in front of
that gate; the code behind it (proof verification, nullifier check, lock placement) is unreachable
and is not modelled. `BallotRejected` events and the consumed entrypoint vanish with the rejected
overlay.
-/

namespace Iroha.Isi.Governance.Public.CastZkBallot
variable {P : Type}

structure Election where
  finalized : Bool
  accepted : Nat
  vk : Option Nat
  vkCommitment : Option Nat

structure VerifyingKey where
  /-- `is_active_at(height)` as a window around the status flag. -/
  active : Bool
  activation : Option Nat
  withdraw : Option Nat
  commitment : Nat
  /-- Inline key bytes: their hash and whether their backend is the identifier's. -/
  key : Option (Nat × Bool)
  /-- `voting_circuit_matches(.., VOTING_BALLOT_CIRCUIT_ID)`. -/
  ballotCircuit : Bool

structure Zk where
  maxProofSize : Nat
  preverifyMax : Nat
  historyCap : Nat
  maxCallsTx : Nat
  maxCallsBlock : Nat
  maxOpsBlock : Nat
  maxBytesBlock : Nat
  opsTx : Nat
  callsTx : Nat
  bytesTx : Nat
  opsBlock : Nat
  callsBlock : Nat
  bytesBlock : Nat

structure Full (P : Type) where
  base : State P
  elections : RefId → Option Election
  keys : Nat → Option VerifyingKey
  zk : Zk
  minBond : Nat

/-- Parsed public inputs; `none` is a malformed JSON object (pure parsing). -/
structure Hints where
  owner : Option AccountId
  amount : Option Nat
  duration : Option Nat

structure Input where
  rid : RefId
  tag : Nat
  hints : Option Hints
  /-- Length of the base64 text. -/
  encoded : Nat
  /-- Decoded length; `none` when the base64 text is invalid or empty. -/
  decoded : Option Nat

/-- `exceeds_encoded_proof_limit`, negated. -/
def encodedFits (len max : Nat) : Bool := max == 0 || decide (len ≤ (max + 2) / 3 * 4)

/-- `x > 0 ⇒ v ≤ x`. -/
def bound (x v : Nat) : Bool := x == 0 || decide (v ≤ x)

/-- `confidential_usage_after(len, 1)`. -/
def usageOk (z : Zk) (len : Nat) : Bool :=
  bound z.maxProofSize len && decide (z.opsTx + 1 ≤ u32Max ∧ z.callsTx + 1 ≤ u32Max) &&
  bound z.maxCallsTx (z.callsTx + 1) && decide (z.callsBlock + z.callsTx + 1 ≤ u32Max) &&
  bound z.maxCallsBlock (z.callsBlock + z.callsTx + 1) &&
  decide (z.opsBlock + z.opsTx + 1 ≤ u32Max) && bound z.maxOpsBlock (z.opsBlock + z.opsTx + 1) &&
  decide (z.bytesTx + len ≤ u64Max ∧ z.bytesBlock + z.bytesTx + len ≤ u64Max) &&
  bound z.maxBytesBlock (z.bytesBlock + z.bytesTx + len)

def VerifyingKey.activeAt (v : VerifyingKey) (h : Nat) : Bool :=
  v.active && v.activation.all (fun x => decide (x ≤ h)) && v.withdraw.all (fun x => decide (h < x))

def keyChecks (h : Nat) (e : Election) (v : Option VerifyingKey) : List (Bool × Err) :=
  [(v.isSome, .notFound), (v.all (·.activeAt h), .policy),
   (e.vkCommitment.all (fun c => v.all (fun k => k.commitment == c)), .verification),
   (v.all (fun k => k.key.isSome), .notFound),
   (v.all (fun k => k.key.all (fun b => b.1 == k.commitment)), .verification),
   (v.all (fun k => k.key.all (·.2)), .verification), (v.all (·.ballotCircuit), .verification)]

def electionChecks (f : Full P) (i : Input) (e : Election) : List (Bool × Err) :=
  let s := f.base
  let r := s.referenda i.rid
  let hint := (i.hints.map (fun x => x.owner.isSome || x.amount.isSome || x.duration.isSome)).getD false
  [(!e.finalized, .policy),
   (decide (e.accepted < min (max f.zk.historyCap 1) maxBallots), .policy),
   (r.isSome, .notFound), (r.all (fun x => !x.plain), .policy),
   (r.all (fun x => decide (x.hStart ≤ s.height ∧ s.height ≤ x.hEnd)), .policy),
   (r.all (fun x => x.status == .open), .policy),
   (hint || f.minBond == 0, .policy),
   (i.hints.all (fun x => x.duration.all (fun d => decide (s.height + d ≤ u64Max))), .arithmetic),
   (i.hints.all (fun x => x.duration.all (fun d => r.all (fun y => decide (y.hEnd ≤ s.height + d)))),
     .policy),
   (e.vk.isSome, .notFound)] ++ keyChecks s.height e (e.vk.bind f.keys)

def checks (n : Names) (a : AccountId) (i : Input) (w : World (Full P)) : List (Bool × Err) :=
  let f := w.fam
  [(entryOk f.base i.tag, .unauthorized), (n.selectorValid i.rid, .malformed),
   (w.authz.holds a (canSubmitBallot i.rid), .unauthorized),
   (typed n f.base i.rid == some false, .policy), (citizenOk f.base a, .unauthorized),
   (i.hints.isSome, .malformed), (encodedFits i.encoded f.zk.maxProofSize, .malformed),
   (encodedFits i.encoded f.zk.preverifyMax, .malformed), (i.decoded.isSome, .malformed),
   (i.decoded.all (usageOk f.zk), .policy), (i.decoded.all (bound f.zk.preverifyMax), .malformed),
   ((f.elections i.rid).isSome, .notFound)] ++
  (match f.elections i.rid with
   | some e => electionChecks f i e
   | none => [])

def exec (n : Names) (a : AccountId) (i : Input) : Prog (Full P) Unit := closedAfter (checks n a i)

/-- Every standalone ZK ballot is refused: by the first failing guard, else by the closed gate. -/
theorem refused (n : Names) (a : AccountId) (i : Input) (w : World (Full P)) :
    (exec n a i).run w = .error ((verdict (checks n a i w)).getD .closed) :=
  closedAfter_refuses _ _

theorem within (n : Names) (a : AccountId) (i : Input) :
    (exec n a i : Prog (Full P) Unit).Within Effects.none := closedAfter_within _

/-- No state, input or authority makes a ZK ballot count. -/
theorem never (n : Names) (a : AccountId) (i : Input) (w w' : World (Full P)) :
    (exec n a i).run w ≠ .ok ((), w') := by rw [refused]; simp

/-- A transaction that signs this ballot is refused, and does not stop its block. -/
theorem signed (n : Names) (a : AccountId) (i : Input) {w : World (Full P)} (ho : Owned w.fam.base) :
    (exec n a i).run w = .error ((verdict (checks n a i w)).getD .closed) ∧
      tail w.fam.base a (some (.zk i.rid)) ≠ .fault :=
  ⟨refused n a i w, tail_known ho a rfl⟩

isi "iroha.instruction.v1::governance::CastZkBallot" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::CastZkBallot", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_qualified_standalone_zk_relation_v1(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn consume_signed_standalone_governance_ballot_v1(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_exact_governance_ballot_permission(",
    "crates/iroha_core/src/state.rs::pub(crate) fn governance_ballot_selector(", "crates/iroha_core/src/state.rs::pub(crate) fn standalone_governance_ballot_instruction_v1(", "crates/iroha_core/src/executor_fastpq_rejection_tail.rs::fn check(", "crates/iroha_core/src/state/fastpq_governance_source.rs::pub(super) fn validate_retained<'a>("]
  model := exec
  refusal := [refused]
  effects := [within]
  invariant := [never, signed]

end Iroha.Isi.Governance.Public.CastZkBallot
