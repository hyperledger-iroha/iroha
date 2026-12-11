import Iroha.Isi.SorafsPin.Common

/-!
# SoraFS operating authority governance: proposals

`ProposeSorafsAuthorityGovernanceV1`. Content, plan, family and subject fingerprints are fields of the
decoded proposal; term windows, revisions, eligibility, citizenship, projections and collisions are
concrete. The single-use NPoS read deferral is not modelled (it aborts the block attempt).
-/

namespace Iroha.Isi.SorafsPin.Authority

inductive Operating where
  | complete (provider : Nat)
  | reservePolicy
  | providerCredit
  | compliance
  deriving DecidableEq

inductive Change where
  | grant | authorizeRevoke | revoke
  deriving DecidableEq

structure CompletionPolicy where
  owner : AccountId
  signer : AccountId
  revision : Nat
  valid : Bool
  rest : Nat
  deriving DecidableEq

structure Proposal where
  id : Nat
  plan : Nat
  family : Nat
  subject : Nat
  network : Nat
  universalRoot : Bool
  account : AccountId
  authority : Operating
  change : Change
  grid : Nat
  term : Nat
  expectedRev : Nat
  policy : Option CompletionPolicy
  deriving DecidableEq

inductive PStatus where
  | proposed | rejected | enacted | superseded | executionFailed
  deriving DecidableEq

structure Record where
  proposer : AccountId
  proposal : Proposal
  created : Nat
  status : PStatus
  closure : Option Nat
  deriving DecidableEq

structure Lease where
  family : Nat
  activated : Bool
  completed : Bool
  terminalApproved : Bool
  deriving DecidableEq

structure Head where
  plan : Nat
  term : Nat
  expires : Nat
  rev : Nat
  granted : Bool
  deriving DecidableEq

structure State where
  active : Bool
  network : Nat
  height : Nat
  /-- Committed NPoS epoch length, if any. -/
  epochLength : Option Nat
  bond : AccountId → Option Nat
  requiredBond : Nat
  /-- Baseline Parliament proposals and standalone governance state by content identity. -/
  baseline : Nat → Bool
  standalone : Nat → Bool
  proposals : Table Nat Record
  leases : Table Nat Lease
  heads : Nat → Option Head
  owners : Nat → Option AccountId
  completion : Nat → Option CompletionPolicy
  compliance : RoleId
  /-- The reserved role carries permission epochs. -/
  complianceEpochs : Bool

structure Window where
  start : Nat
  end_ : Nat
  cutoff : Nat
  admission : Nat

/-- `SorafsAuthorityTermGridV1::window` with 64-epoch terms. -/
def window (grid term : Nat) : Option Window :=
  if term = 0 ∨ grid < 3 then none else
  let len := grid * 64
  let start := term * len + 1
  if len ≤ u64Max ∧ start + len ≤ u64Max ∧ grid ≤ start ∧ len ≤ start then
    some ⟨start, start + len, start - grid, start - len⟩
  else none

/-- `invariant_error` is absent. -/
def Proposal.canonical (p : Proposal) : Bool :=
  p.universalRoot && (window p.grid p.term).isSome && decide (p.expectedRev + 3 ≤ u64Max) &&
  (match p.authority, p.policy with
    | .complete pr, some c => decide (pr ≠ 0) && decide (c.revision ≤ 9007199254740991) && c.valid &&
        decide (c.signer = p.account)
    | .complete _, none => false
    | _, none => true
    | _, some _ => false)

/-- The native permission an authority projects to; compliance is role membership. -/
def permission : Operating → Option Perm
  | .complete p => some ⟨"CanCompleteSorafsReplicationOrder", [p]⟩
  | .reservePolicy => some ⟨"CanSetSorafsReservePolicy", []⟩
  | .providerCredit => some ⟨"CanUpsertSorafsProviderCredit", []⟩
  | .compliance => none

/-- `projected`: the direct permission, or membership of the reserved role. -/
def projected (z : Authz) (s : State) (o : Operating) (a : AccountId) : Bool :=
  match permission o with
  | some p => (z.direct a).contains p
  | none => (z.roles a).contains s.compliance

/-- `effective_predecessor`: revision and whether the authority is currently granted. -/
def predecessor (s : State) (p : Proposal) : Nat × Bool :=
  match s.heads p.subject with
  | none => (0, false)
  | some h =>
    if decide (p.change ≠ .revoke) && h.granted && decide (h.term < p.term) &&
        (window p.grid p.term).any (fun w => decide (h.expires ≤ w.start)) &&
        (s.leases.get h.plan).any (fun l => l.terminalApproved && l.activated && !l.completed) then
      (satAdd u64Max h.rev 1, false)
    else (h.rev, h.granted)

/-- `validate_eligibility` at admission. -/
def eligible (w : World State) (p : Proposal) : Bool :=
  let s := w.fam
  let h := s.heads p.subject
  let rv := decide (p.change = .revoke)
  let pre := predecessor s p
  w.ledger.account p.account && (h.any Head.granted == projected w.authz s p.authority p.account) &&
  decide (pre.1 = p.expectedRev + (if rv then 1 else 0)) && (pre.2 == rv) &&
  (!rv || h.any (fun x => x.plan == p.plan)) &&
  (rv || !s.leases.any (fun e => e.2.family == p.family && e.2.activated)) &&
  (rv || (match p.policy, p.authority with
    | none, _ => true
    | some c, .complete pr => decide (s.owners pr = some c.owner) && decide (s.completion pr = some c)
    | some _, _ => false))

/-- The admission window of the decision. -/
def inWindow (s : State) (p : Proposal) : Bool :=
  match window p.grid p.term with
  | none => false
  | some w =>
    if p.change = .revoke then
      (s.leases.get p.plan).any (fun l => l.activated && !l.completed) &&
        decide (w.start ≤ s.height) && decide (s.height < w.end_)
    else decide (w.admission ≤ s.height) && decide (s.height < w.cutoff)

/-- `validate_proposal`. -/
def admissible (w : World State) (p : Proposal) : Bool :=
  w.fam.active && p.canonical && p.network == w.fam.network && w.fam.epochLength == some p.grid &&
  inWindow w.fam p && eligible w p &&
  (decide (p.authority ≠ .compliance) || (match w.authz.rolePerms w.fam.compliance with
    | some ps => ps.isEmpty && !w.fam.complianceEpochs
    | none => true))

def bonded (s : State) (a : AccountId) : Bool := (s.bond a).any (fun b => decide (s.requiredBond ≤ b))

def proposed (s : State) (a : AccountId) (p : Proposal) : State :=
  { s with proposals := s.proposals.put p.id ⟨a, p, s.height, .proposed, none⟩ }

/-- `ProposeSorafsAuthorityGovernanceV1`. -/
def Propose.exec (a : AccountId) (p : Proposal) : Prog State Unit := do
  let w ← view
  require (bonded w.fam a) .unauthorized
  require (admissible w p) .policy
  require (!w.fam.standalone p.id) .alreadyExists
  require (!w.fam.baseline p.id) .alreadyExists
  match w.fam.proposals.get p.id with
  | some r => require (decide (r.proposal = p)) .alreadyExists
  | none => setFam (proposed w.fam a p)

theorem Propose.exec_ok_iff (a : AccountId) (p : Proposal) (w w' : World State) :
    (Propose.exec a p).run w = .ok ((), w') ↔
      bonded w.fam a = true ∧ admissible w p = true ∧ w.fam.standalone p.id = false ∧
      w.fam.baseline p.id = false ∧
      ((∃ r, w.fam.proposals.get p.id = some r ∧ r.proposal = p ∧ w' = w) ∨
       (w.fam.proposals.get p.id = none ∧ w' = { w with fam := proposed w.fam a p })) := by
  cases hp : w.fam.proposals.get p.id with
  | some r => isi_ok [Propose.exec, hp]; simp
  | none => isi_ok [Propose.exec, hp]; simp

theorem Propose.exec_within (a : AccountId) (p : Proposal) :
    (Propose.exec a p).Within Effects.tables := by
  unfold Propose.exec; effects

variable {a : AccountId} {p : Proposal} {w w' : World State}

/-- Only a bonded citizen proposes. -/
theorem Propose.authority (h : (Propose.exec a p).run w = .ok ((), w')) :
    ∃ b, w.fam.bond a = some b ∧ w.fam.requiredBond ≤ b := by
  have hb := ((Propose.exec_ok_iff ..).1 h).1
  unfold bonded at hb
  rw [Option.any_eq_true] at hb
  obtain ⟨b, h1, h2⟩ := hb
  exact ⟨b, h1, by simpa using h2⟩

/-- A proposal names the current effective predecessor, inside its canonical window, and only for an
existing account whose native projection agrees with the retained head. -/
theorem Propose.predecessor (h : (Propose.exec a p).run w = .ok ((), w')) :
    w.fam.active = true ∧ p.network = w.fam.network ∧ w.fam.epochLength = some p.grid ∧
    w.ledger.account p.account = true ∧ inWindow w.fam p = true ∧
    (Authority.predecessor w.fam p).1 = p.expectedRev + (if p.change = .revoke then 1 else 0) ∧
    ((Authority.predecessor w.fam p).2 = true ↔ p.change = .revoke) := by
  have ha := ((Propose.exec_ok_iff ..).1 h).2.1
  simp only [admissible, eligible, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at ha
  obtain ⟨⟨⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, h5⟩, h6⟩, h7⟩ := ha
  obtain ⟨⟨⟨⟨⟨⟨g1, g2⟩, g3⟩, g4⟩, g5⟩, g6⟩, g7⟩ := h6
  exact ⟨h1, h3, h4, g1, h5, g3, by rw [g4]; simp⟩

/-- Content is immutable and identities are disjoint from every other governance table. -/
theorem Propose.immutable (h : (Propose.exec a p).run w = .ok ((), w')) {id : Nat} {r : Record}
    (hr : w.fam.proposals.get id = some r) : w'.fam.proposals.get id = some r := by
  obtain ⟨_, _, _, _, ⟨_, _, _, rfl⟩ | ⟨hn, rfl⟩⟩ := (Propose.exec_ok_iff ..).1 h
  · exact hr
  · have : ¬ p.id = id := fun he => by rw [← he, hn] at hr; cases hr
    simp [proposed, this, hr]

/-- Proposing the same content again changes nothing. -/
theorem Propose.idempotent {b : AccountId} (h : (Propose.exec a p).run w = .ok ((), w')) :
    ∀ v, (Propose.exec b p).run w' = .ok ((), v) → v = w' := by
  intro v hv
  have hs : w'.fam.proposals.get p.id ≠ none := by
    obtain ⟨_, _, _, _, ⟨r, hr, _, rfl⟩ | ⟨_, rfl⟩⟩ := (Propose.exec_ok_iff ..).1 h
    · rw [hr]; simp
    · simp [proposed]
  obtain ⟨_, _, _, _, ⟨_, _, _, hw⟩ | ⟨hn, _⟩⟩ := (Propose.exec_ok_iff ..).1 hv
  · exact hw
  · exact absurd hn hs

/-- A proposal grants nothing: no account's rights change. -/
theorem Propose.no_escalation (h : (Propose.exec a p).run w = .ok ((), w')) : w'.authz = w.authz :=
  (Propose.exec_within a p).authz_eq rfl h

end Iroha.Isi.SorafsPin.Authority
