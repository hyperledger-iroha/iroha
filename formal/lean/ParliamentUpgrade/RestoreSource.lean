import ParliamentUpgrade.CertificateHeader

/-! Generated from the restored-attempt validator and certificate builder. -/
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn build_certificate(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn sealed_body(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn validate_result(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn validate_restored_bodies(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn validate(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::const fn expected_head_subject(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn expected_head_is_valid(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::pub fn admits(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::pub const fn is_production(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::pub const fn is_terminal(

namespace ParliamentUpgrade.RestoreRust
abbrev Row := CertificateRust.SealInput × CertificateRust.Payload

/-- P, H, D and R retain the entire concrete purpose, policy, expected head and row.
Equality on each denotes structural Rust equality. Tables are enumerated in BTreeMap order. -/
structure Metadata (P H D : Type) where
  purpose : P
  content : Nat
  attempt : Nat
  sequence : UInt32
  risk : Fin 4
  policy : H
  effect : Nat
  expectedHead : D
  deriving DecidableEq

def Metadata.origin (m : Metadata P H D) (o : BallotBinding.Origin) : BallotBinding.Origin :=
  { o with content := m.content, sequence := m.sequence.toNat, effect := m.effect }

structure Packet (P H D R : Type) extends Metadata P H D where
  rows : List R
  deriving DecidableEq

/-- Pure getters project a single native binding and its seal. The policy in body
and closure calls is the frozen policy of the attempt being validated. -/
structure Calls (S R : Type) where
  role : S → Nat
  checkSeal : S → Bool
  sealOf : R → S
  view : R → Row
  body : CertificateRust.BodyCalls
  closure : BindingRust.ClosureCalls

inductive Status | active | rejected | certified | enacted | superseded | executionFailed
  deriving DecidableEq, BEq

structure Remaining where
  passed : Option (List Nat)
  hasRejection : Bool
  rejectionValid : Bool
  executionValid : Bool
  lifecycleValid : Bool

def build (fields : Metadata P H D) (results : List (Nat × R)) : Packet P H D R :=
  {
    purpose := fields.purpose
    content := fields.content
    attempt := fields.attempt
    sequence := fields.sequence
    risk := fields.risk
    policy := fields.policy
    rows := results.map Prod.snd
    effect := fields.effect
    expectedHead := fields.expectedHead
  }

def sealedBody (bodies : List (Nat × S)) (role : Nat) : Option S :=
  bodies.lookup role

def validateResult (c : Calls S R) (o : BallotBinding.Origin) (id : Nat) (risk : Fin 4) (r : R) : Bool :=
  let row := c.view r
  (CertificateRust.validateBody c.body o.content id risk row.1 row.2).isSome

def checkTables [DecidableEq S] (c : Calls S R) (o : BallotBinding.Origin) (id network : Nat) (risk : Fin 4)
    (bodies : List (Nat × S)) (results : List (Nat × R)) : Bool :=
  bodies.all (fun (role, s) => decide (role = c.role s) && c.checkSeal s) &&
  results.all (fun (role, r) =>
    decide (sealedBody bodies role = some (c.sealOf r)) &&
    validateResult c o id risk r &&
    match c.view r with
    | (s, .ballot b) => (BindingRust.closure c.closure s.seal o id network b.closure).isSome
    | (_, .finding ..) => true)

def validate [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    (c : Calls S R) (d : BindingRust.Digests) (i : BindingRust.Inputs) (o : BallotBinding.Origin)
    (action : Enactment.Action) (network : Nat) (fields : Metadata P H D) (bodies : List (Nat × S))
    (results : List (Nat × R)) (stored : Option (Packet P H D R)) (status : Status)
    (aux : Remaining) (check : Packet P H D R → Bool) : Option Unit := do
  let original := fields.origin o
  BindingRust.bindings d i original action fields.attempt
  guard (checkTables c original fields.attempt network fields.risk bodies results)
  let passed ← aux.passed
  guard (results.map Prod.fst = passed)
  guard (aux.hasRejection = decide (status = .rejected))
  guard (!aux.hasRejection || aux.rejectionValid)
  let certified := status != .active && status != .rejected
  guard (certified = stored.isSome)
  guard (stored.all fun cert => decide (cert = build fields results))
  guard (stored.all check)
  guard aux.executionValid
  guard aux.lifecycleValid

def headSubject : CertificateHeaderRust.ExpectedHead → Nat
  | .absent subject | .present subject .. => subject

def headValid : CertificateHeaderRust.ExpectedHead → Bool
  | .absent subject => decide (subject ≠ 0)
  | .present subject version root => decide (subject ≠ 0 ∧ version ≠ 0 ∧ root ≠ 0)

def purposeAdmitsRuntime (_ : CertificateHeaderRust.Purpose) : Bool :=
  true

def production : CertificateHeaderRust.Purpose → Bool
  | .qualified _ | .bootstrap .. => true
  | .candidate .. => false

def terminal (purpose : CertificateHeaderRust.Purpose) : Status → Bool
  | .active => false
  | .certified => !production purpose
  | .rejected | .enacted | .superseded | .executionFailed => true

end ParliamentUpgrade.RestoreRust
