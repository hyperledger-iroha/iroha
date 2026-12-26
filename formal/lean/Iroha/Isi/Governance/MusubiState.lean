import Iroha.Isi.Governance.Closed

/-!
# Musubi registry under Parliament

`verify_parliament_decision` and `consume_parliament_decision`
(`crates/iroha_core/src/smartcontracts/isi/musubi.rs`): a decision names one enacted typed proposal,
binds the exact action, waits out the enactment delay, and is consumed once.
-/

namespace Iroha.Isi.Governance.Musubi

/-- `MusubiParliamentActionV1`; contents as opaque numbers where only identity matters. -/
inductive Action where
  | recover (package : Nat) (owners : List AccountId) (revision : Nat)
  | retarget (alias target revision : Nat)
  | takedown (release reason revision : Nat)
  | policy (content revision : Nat)
  deriving DecidableEq

/-- `MusubiGovernanceDecisionV1`. -/
structure Decision where
  id : Nat
  digest : Nat
  enactedAt : Nat
  executeAfter : Nat
  deriving DecidableEq

/-- A retained governance proposal, as far as a decision reads it. -/
structure Proposal where
  bound : Bool
  enacted : Bool
  /-- `some` exactly for `ProposalKind::MusubiRegistryGovernance`. -/
  action : Option Action

/-- One retained attempt of the proposal. -/
structure HAttempt where
  enacted : Bool
  terminal : Option Nat
  /-- Certificate enactment height, when it certifies this content. -/
  certified : Option Nat

structure Consumption where
  decision : Decision
  minDelay : Nat
  at_ : Nat
  deriving DecidableEq

structure Package where
  owners : List AccountId
  members : List AccountId
  governance : Nat
  rest : Nat
  deriving DecidableEq

structure Member where
  owner : Bool
  acceptedAt : Nat
  revision : Nat
  deriving DecidableEq

inductive IState where | pending | accepted | revoked | expired
  deriving DecidableEq

structure Invite where
  package : Nat
  account : AccountId
  state : IState
  revision : Nat
  expires : Nat
  deriving DecidableEq

structure Alias where
  target : Nat
  revision : Nat
  rest : Nat
  deriving DecidableEq

/-- A release and its resolver-index row. -/
structure Release where
  package : Nat
  version : Nat
  available : Bool
  revision : Nat
  deriving DecidableEq

structure Row where
  package : Nat
  version : Nat
  /-- `selection.governance` is `Available`. -/
  available : Bool
  /-- The other conditions of `fresh_selectable`. -/
  otherwise : Bool
  index : Nat
  deriving DecidableEq

structure Policy where
  revision : Nat
  content : Nat
  deriving DecidableEq

structure State where
  height : Nat
  minDelay : Nat
  consumed : Nat → Option Consumption
  proposals : Nat → Option Proposal
  /-- Dense, valid attempt history of a content identifier; `none` when it is malformed. -/
  history : Nat → Option (List HAttempt)
  packages : Nat → Option Package
  members : Nat × AccountId → Option Member
  /-- Accepted rows of the maintainer directory, and pending invitations per package. -/
  accepted : Nat × AccountId → Option Member
  pending : Nat → List Nat
  invites : Nat → Option Invite
  aliases : Nat → Option Alias
  aliasHistory : Nat × Nat → Option (Nat × Nat × Nat)
  releases : Nat → Option Release
  rows : Table Nat Row
  /-- `musubi_public_directory`: latest selectable version and index revision of a package. -/
  directory : Nat → Option (Option Nat × Nat)
  index : Nat
  policy : Policy

/-- Pure checks and digests. -/
structure Codec where
  digest : Action → Nat
  validAction : Action → Bool
  validPackage : Package → Bool
  validInvite : Invite → Bool
  validSuccessor : Policy → Policy → Bool
  validDirectory : Nat → Option Nat → Nat → Bool
  maxPending : Nat

/-- `verify_parliament_decision`. -/
def decisionChecks (c : Codec) (d : Decision) (x : Action) (s : State) : List (Bool × Err) :=
  let p := s.proposals d.id
  [(d.id != 0 && d.digest != 0 && decide (d.enactedAt ≠ 0 ∧ d.enactedAt < d.executeAfter), .malformed),
   (c.validAction x, .malformed), (d.digest == c.digest x, .verification),
   ((s.consumed d.id).isNone, .alreadyExists), (p.isSome, .notFound), (p.all Proposal.bound, .malformed),
   (p.all Proposal.enacted, .policy), ((s.history d.id).isSome, .malformed),
   ((s.history d.id).all (fun hs => (hs.filter (fun a => a.enacted && a.terminal == some d.enactedAt &&
      a.certified == some d.enactedAt)).length == 1), .policy),
   (p.all (fun p => p.action == some x), .verification),
   (decide (d.enactedAt + s.minDelay ≤ u64Max), .arithmetic),
   (decide (d.enactedAt + s.minDelay ≤ d.executeAfter ∧ d.executeAfter ≤ s.height), .policy)]

/-- `consume_parliament_decision`. -/
def consume (d : Decision) (s : State) : State :=
  { s with consumed := put s.consumed d.id (some ⟨d, s.minDelay, s.height⟩) }

/-- What a verified decision established. -/
structure Decided (c : Codec) (d : Decision) (x : Action) (s : State) : Prop where
  unused : s.consumed d.id = none
  proposal : ∃ p, s.proposals d.id = some p ∧ p.enacted = true ∧ p.action = some x
  delay : d.enactedAt + s.minDelay ≤ d.executeAfter ∧ d.executeAfter ≤ s.height
  unique : ∃ hs, s.history d.id = some hs ∧ (hs.filter (fun a => a.enacted &&
    a.terminal == some d.enactedAt && a.certified == some d.enactedAt)).length = 1

theorem decided_of {c d x s} {gs : List (Bool × Err)}
    (h : ∀ g ∈ decisionChecks c d x s ++ gs, g.1 = true) : Decided c d x s := by
  have hm : ∀ g ∈ decisionChecks c d x s, g.1 = true := fun g hg => h g (List.mem_append_left _ hg)
  have h₁ := hm ((s.consumed d.id).isNone, .alreadyExists) (by simp [decisionChecks])
  have h₂ := hm ((s.proposals d.id).isSome, .notFound) (by simp [decisionChecks])
  have h₃ := hm ((s.proposals d.id).all Proposal.enacted, .policy) (by simp [decisionChecks])
  have h₄ := hm ((s.proposals d.id).all (fun p => p.action == some x), .verification)
    (by simp [decisionChecks])
  have h₅ := of_decide_eq_true (hm (decide (d.enactedAt + s.minDelay ≤ d.executeAfter ∧
    d.executeAfter ≤ s.height), .policy) (by simp [decisionChecks]))
  have h₆ := hm ((s.history d.id).isSome, .malformed) (by simp [decisionChecks])
  have h₇ := hm ((s.history d.id).all (fun hs => (hs.filter (fun a => a.enacted &&
    a.terminal == some d.enactedAt && a.certified == some d.enactedAt)).length == 1), .policy)
    (by simp [decisionChecks])
  obtain ⟨p, hp⟩ := Option.isSome_iff_exists.1 h₂
  obtain ⟨hs, hh⟩ := Option.isSome_iff_exists.1 h₆
  exact ⟨by simpa using h₁, ⟨p, hp, by simpa [hp] using h₃, by simpa [hp] using h₄⟩, h₅,
    ⟨hs, hh, by simpa [hh] using h₇⟩⟩

/-- A handler: verify the decision, its own checks, its own writes, then consume the decision. -/
def governed (c : Codec) (d : Decision) (x : Action) (checks : State → List (Bool × Err))
    (after : State → State) : Prog State Unit :=
  writes (fun w => decisionChecks c d x w.fam ++ checks w.fam) (fun w => consume d (after w.fam))

theorem governed_ok (c : Codec) (d : Decision) (x : Action) (checks : State → List (Bool × Err))
    (after : State → State) (w w' : World State) :
    (governed c d x checks after).run w = .ok ((), w') ↔
      (∀ g ∈ decisionChecks c d x w.fam ++ checks w.fam, g.1 = true) ∧
      w' = { w with fam := consume d (after w.fam) } := writes_ok ..

theorem governed_within (c : Codec) (d : Decision) (x : Action) (checks : State → List (Bool × Err))
    (after : State → State) : (governed c d x checks after).Within Effects.tables :=
  writes_within _ _

/-- The decision authorized exactly this action, once; whoever submits it is irrelevant. -/
theorem governed_decided {c d x checks after w w'}
    (h : (governed c d x checks after).run w = .ok ((), w')) : Decided c d x w.fam :=
  decided_of ((governed_ok ..).1 h).1

/-- A consumed decision can never be used again, for this action or any other. -/
theorem governed_once {c d x checks after w w'} (h : (governed c d x checks after).run w = .ok ((), w'))
    {d' : Decision} (hd : d'.id = d.id) {c' x' checks' after' v} :
    (governed c' d' x' checks' after').run w' ≠ .ok ((), v) := by
  intro hv
  have := (governed_decided hv).unused
  obtain ⟨_, rfl⟩ := (governed_ok ..).1 h
  simp [consume, hd] at this

/-- Without a retained Musubi proposal no decision can be executed. -/
theorem governed_needs_proposal {c d x checks after w}
    (hn : ∀ p, w.fam.proposals d.id = some p → p.action = none) :
    ∀ w', (governed c d x checks after).run w ≠ .ok ((), w') := by
  intro w' h
  obtain ⟨p, hp, _, ha⟩ := (governed_decided h).proposal
  rw [hn p hp] at ha; cases ha

end Iroha.Isi.Governance.Musubi
