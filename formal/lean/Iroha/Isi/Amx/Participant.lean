import Iroha.Isi.Amx.CoordinatorSteps

/-! State of a private participant root, its protected custody movement, and
`RegisterAmxParticipantV1`. Allocation pools and retained graphs are local resources, not state. -/

namespace Iroha.Isi.Amx

/-- The reviewed fee and the treasury selected by its original policy. The assessment
identity abstracts its signed month, counter, policy, expiry, state and intent commitments. -/
structure Assessment where
  payer : AccountId
  payments : Nat
  fee : Nat
  treasury : AccountId
  identity : Nat
  deriving DecidableEq, Repr

/-- `AmxTransferLegV1`. A reviewed zero fee is distinct from an ordinary transfer. -/
structure TransferLeg where
  source : AssetKey
  destination : AccountId
  assessment : Option Assessment
  amount : Nat
  deriving DecidableEq, Repr

def TransferLeg.fee (l : TransferLeg) : Nat := l.assessment.elim 0 (·.fee)
def TransferLeg.funded (l : TransferLeg) : Nat := l.amount + l.fee

def TransferLeg.assessmentMatches (l : TransferLeg) : Bool :=
  l.assessment.all fun a => a.payer == l.source.account && a.payments == 1

structure Escrow where
  tx : Nat
  effects : Nat
  leg : TransferLeg
  custody : AccountId
  settled : Option Outcome
  deriving DecidableEq, Repr

structure PEntry where
  tx : Nat
  begunAt : Nat
  begunTime : Nat
  deadline : Nat
  expires : Nat
  vote : Option Nat
  settled : Option Outcome
  deriving DecidableEq, Repr

structure Held where
  tx : Nat
  outcome : Outcome
  height : Nat
  deriving DecidableEq, Repr

structure Participant where
  dataspace : Nat
  parent : Nat
  tracker : Tracker
  globalHeight : Nat
  prepared : List PEntry
  held : List Held
  contexts : List Epoch
  custody : AccountId
  /-- Logical history of funded obligations. Closed rows outlive their native storage
  here so the trace can state agreement across time. `Amx.Resident.rows` models publication. -/
  escrows : List Escrow
  deriving DecidableEq, Repr

/-- `unresolved_yes`. -/
def PEntry.open (e : PEntry) : Bool := e.settled.isNone && e.vote.isSome

def Participant.entry (p : Participant) (tx : Nat) : Option PEntry := p.prepared.find? fun e => e.tx == tx
def Participant.heldFor (p : Participant) (tx : Nat) : Option Held := p.held.find? fun h => h.tx == tx
def Participant.escrow (p : Participant) (tx : Nat) : Option Escrow := p.escrows.find? fun e => e.tx == tx

/-- `needs_decision_context`. -/
def Participant.needs (p : Participant) (e : Epoch) : Bool :=
  p.prepared.any fun x => x.open && decide (x.begunAt ≤ e.last) && decide (e.first ≤ x.deadline + 1)

/-- `observe`: advance the verified global height and prune what it makes unreachable. -/
def Participant.observe (p : Participant) (h : Nat) : Participant :=
  let g := max p.globalHeight h
  let q := { p with
    globalHeight := g
    prepared := p.prepared.filter fun e => decide (g ≤ e.deadline) || e.open
    held := p.held.filter fun x => decide (g ≤ x.height + maxWindow) }
  { q with contexts := q.contexts.filter q.needs }

/-- Protected custody balance of a leg's definition and scope. -/
def custodyOf (custody : AccountId) (l : TransferLeg) : AssetKey :=
  ⟨custody, l.source.definition, l.source.scope⟩

/-- The asset family's policy below the sealed AMX capability. -/
structure PKernel (A : Type) where
  /-- Check the entire signed payment, the exact current assessment for a governed asset,
  and the absence of an assessment on other assets. In the private sponsorship
  selection this also excludes a payer, payee, AMX custody or assessed treasury
  sharing the restricted fee currency's sponsor balance. A failed read produces no vote. -/
  supported : A → Ledger → TransferLeg → Option Bool
  /-- Source funds after any maintenance due at this ledger cut. -/
  projected : A → Ledger → AssetKey → Option Nat
  /-- Check the original payer, payee, scoped asset and amount before custody funding.
  An incoming or holding-limit denial returns `some false`. A failed validation or a local
  resource refusal yields no vote. The model abstracts both failures as `none`. -/
  delivery : A → Ledger → TransferLeg → Option Bool
  charges : A → Ledger → Move → List Move × A
  /-- The separate policy of the debit from payer to protected custody. -/
  fundingAllowed : A → Ledger → Move → Bool
  apply : Bool → A → Move → A
  transcript : Bool → A → Move → Bool
  /-- Validate the frozen policy revision and post the collection transcript, receipt and
  reserved billing position, including zero-fee payments, in the same transaction.
  A private treasury must stay disjoint from custody at collection. -/
  collect : A → Escrow → Option A

structure PState (A : Type) where
  participant : Option Participant
  captured : Bool
  captures : Nat → Option Capture
  closureFor : Option Nat
  closureLive : Nat → Bool
  sameContext : Nat → Nat → Bool
  written : List Record
  asset : A

structure PCtx (A : Type) where
  crypto : Crypto
  kernel : PKernel A
  /-- Authenticated private root: parent network and data space. -/
  scope : Option (Nat × Nat)
  /-- The genuine signed genesis of this root is executing. -/
  signedGenesis : Bool
  /-- The participant graph is authenticated in this State's own pool. -/
  owned : Bool
  /-- Derived custody account: a protocol account, which has no controller, so registration
  checks no controller policy (`ensure_custody_account`). -/
  custody : AccountId
  decode : List Nat → Option TransferLeg
  effects : TransferLeg → Nat
  /-- Direct approval token of one transaction and debited balance on this root. -/
  approval : Nat → AssetKey → Perm
  /-- Global genesis and H2 successor authenticate this coordinator tracker for the parent. -/
  coordinator : Nat → Nat → Option Tracker
  opening : Participant → PEntry → Escrow → Nat
  /-- Remaining intrinsic checks of the canonical graph on its resident projection. -/
  graphOk : Participant → Bool

variable {A : Type}

/-! ## Registration -/

def newParticipant (ctx : PCtx A) (d parent : Nat) (t : Tracker) : Participant :=
  ⟨d, parent, t, 0, [], [], [], ctx.custody, []⟩

def scopeOk (ctx : PCtx A) (d : Nat) : Bool := ctx.scope.any fun s => s.2 == d

def registerParticipant (ctx : PCtx A) (d source : Nat) : Prog (PState A) Unit := do
  let s ← expect (ctx.scope.filter fun s => s.2 == d) .policy
  let w ← view
  require (ctx.signedGenesis && w.fam.participant.isNone) .policy
  let t ← expect (ctx.coordinator s.1 source) .verification
  require (t.valid ctx.crypto && t.global && ctx.graphOk (newParticipant ctx d s.1 t)) .malformed
  ledgers (if w.ledger.account ctx.custody then [] else [.account ctx.custody true])
  setFam { w.fam with participant := some (newParticipant ctx d s.1 t) }

def custodyCreated (l : Ledger) (c : AccountId) : Ledger :=
  if l.account c then l else { l with account := fun x => if x = c then true else l.account x }

theorem replay_custody (l : Ledger) (c : AccountId) :
    replay (if l.account c then [] else [.account c true]) l = .ok (custodyCreated l c) := by
  unfold custodyCreated
  split <;> simp [replay, LedgerEvent.apply]

theorem registerParticipant_ok {ctx : PCtx A} {d source : Nat} {w w' : World (PState A)} {u : Unit} :
    (registerParticipant ctx d source).run w = .ok (u, w') ↔
      ∃ s t, ctx.scope.filter (fun s => s.2 == d) = some s ∧ ctx.signedGenesis = true ∧
        w.fam.participant = none ∧ ctx.coordinator s.1 source = some t ∧
        t.valid ctx.crypto = true ∧ t.global = true ∧
        ctx.graphOk (newParticipant ctx d s.1 t) = true ∧
        w' = ⟨custodyCreated w.ledger ctx.custody, w.authz,
          { w.fam with participant := some (newParticipant ctx d s.1 t) }⟩ := by
  simp only [registerParticipant, bind_ok_iff, view_ok_iff, expect_ok_iff, require_ok_iff,
    ledgers_ok, setFam_ok_iff, Bool.and_eq_true, Option.isNone_iff_eq_none]
  constructor
  · rintro ⟨s, _, ⟨h1, rfl⟩, _, _, ⟨rfl, rfl⟩, _, _, ⟨⟨h2, h3⟩, rfl⟩, t, _, ⟨h4, rfl⟩,
      _, _, ⟨⟨⟨h5, h6⟩, h7⟩, rfl⟩, _, _, ⟨l, hl, rfl⟩, rfl⟩
    rw [replay_custody, Except.ok.injEq] at hl
    subst hl
    exact ⟨s, t, h1, h2, h3, h4, h5, h6, h7, rfl⟩
  · rintro ⟨s, t, h1, h2, h3, h4, h5, h6, h7, rfl⟩
    exact ⟨s, w, ⟨h1, rfl⟩, w, w, ⟨rfl, rfl⟩, (), w, ⟨⟨h2, h3⟩, rfl⟩, t, w, ⟨h4, rfl⟩,
      (), w, ⟨⟨⟨h5, h6⟩, h7⟩, rfl⟩, (), _, ⟨_, replay_custody _ _, rfl⟩, rfl⟩

theorem registerParticipant_within (ctx : PCtx A) (d source : Nat) :
    (registerParticipant ctx d source).Within { fam := true, registers := true } := by
  unfold registerParticipant
  refine .bind (.expect _ _) fun _ => .bind .view fun w => .bind (.require _ _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (.require _ _) fun _ =>
      .bind (ledgers_within ?_) fun _ => .setFam rfl _
  intro e he
  split at he <;> simp at he
  subst he; rfl

/-- Only the signed genesis of the named private root installs the participant, once. -/
theorem registerParticipant_authority {ctx : PCtx A} {d source : Nat} {w w' : World (PState A)}
    (h : (registerParticipant ctx d source).run w = .ok ((), w')) :
    ctx.signedGenesis = true ∧ w.fam.participant = none ∧ scopeOk ctx d = true ∧
      ∃ p, w'.fam.participant = some p ∧ p.dataspace = d ∧ p.custody = ctx.custody ∧
        p.prepared = [] ∧ p.escrows = [] ∧ p.tracker.global = true := by
  obtain ⟨s, t, h1, h2, h3, _, _, h6, _, rfl⟩ := registerParticipant_ok.1 h
  simp only [Option.filter_eq_some_iff] at h1
  refine ⟨h2, h3, by simp [scopeOk, h1.1, h1.2], _, rfl, rfl, rfl, rfl, rfl, h6⟩

theorem registerParticipant_value {ctx : PCtx A} {d source : Nat} {w w' : World (PState A)}
    (h : (registerParticipant ctx d source).run w = .ok ((), w')) :
    w'.ledger.bal = w.ledger.bal ∧ w'.ledger.supply = w.ledger.supply :=
  (registerParticipant_within ctx d source).ledger_eq rfl rfl rfl rfl h

isi "iroha.sumeragi.amx.register_participant.v1" where
  rust := ["crates/iroha_core/src/sumeragi/amx/native.rs::impl Execute for RegisterAmxParticipantV1",
    "crates/iroha_core/src/sumeragi/amx/native.rs::fn private_scope",
    "crates/iroha_core/src/sumeragi/amx/native.rs::fn authenticated_global_source",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn ensure_custody_account("]
  model := registerParticipant
  characterization := [registerParticipant_ok]
  effects := [registerParticipant_within]
  authority := [registerParticipant_authority]
  conservation := [registerParticipant_value]

/-! ## The sealed movement -/

/-- `execute_verified_amx_movement` below its capability checks. Only funding rechecks
debit policy. Both directions require a transcript and a checked ledger movement. -/
def transfer (ctx : PCtx A) (funding : Bool) (m : Move) : Prog (PState A) Unit := do
  let w ← view
  let fees := ctx.kernel.charges w.fam.asset w.ledger m
  ledgers (fees.1.map moveEvent)
  let v ← view
  require (m.2.2 != 0 && (!funding || ctx.kernel.fundingAllowed fees.2 v.ledger m)) .policy
  require (ctx.kernel.transcript funding fees.2 m) .policy
  ledgers [moveEvent m]
  setFam { w.fam with asset := ctx.kernel.apply funding fees.2 m }

def Transferred (ctx : PCtx A) (funding : Bool) (m : Move) (w w' : World (PState A)) : Prop :=
  let fees := ctx.kernel.charges w.fam.asset w.ledger m
  ∃ l₁ l₂, replay (fees.1.map moveEvent) w.ledger = .ok l₁ ∧ m.2.2 ≠ 0 ∧
    (!funding || ctx.kernel.fundingAllowed fees.2 l₁ m) = true ∧
    ctx.kernel.transcript funding fees.2 m = true ∧
    l₁.move m.1 m.2.1 m.2.2 = .ok l₂ ∧
    w' = ⟨l₂, w.authz, { w.fam with asset := ctx.kernel.apply funding fees.2 m }⟩

theorem transfer_ok {ctx : PCtx A} {funding : Bool} {m : Move} {w w' : World (PState A)} {u : Unit} :
    (transfer ctx funding m).run w = .ok (u, w') ↔ Transferred ctx funding m w w' := by
  simp only [transfer, Transferred, bind_ok_iff, view_ok_iff, require_ok_iff, ledgers_ok,
    setFam_ok_iff, Bool.and_eq_true, bne_iff_ne]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨l₁, h1, rfl⟩, _, _, ⟨rfl, rfl⟩, _, _, ⟨⟨h2, h3⟩, rfl⟩,
      _, _, ⟨h4, rfl⟩, _, _, ⟨l₂, h5, rfl⟩, rfl⟩
    refine ⟨l₁, l₂, h1, h2, h3, h4, ?_, rfl⟩
    simp only [replay, moveEvent, LedgerEvent.apply] at h5
    cases hm : l₁.move m.1 m.2.1 m.2.2 with
    | error e => rw [hm] at h5; cases h5
    | ok l => rw [hm] at h5; simpa using h5
  · rintro ⟨l₁, l₂, h1, h2, h3, h4, h5, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), _, ⟨l₁, h1, rfl⟩, _, _, ⟨rfl, rfl⟩, (), _, ⟨⟨h2, h3⟩, rfl⟩,
      (), _, ⟨h4, rfl⟩, (), _, ⟨l₂, by simp [replay, moveEvent, LedgerEvent.apply, h5], rfl⟩, rfl⟩

theorem transfer_within (ctx : PCtx A) (funding : Bool) (m : Move) :
    (transfer ctx funding m).Within Effects.transfers :=
  .bind .view fun _ => .bind (ledgers_within (moveEvents_allowed rfl _)) fun _ =>
    .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.require _ _) fun _ =>
      .bind (ledgers_within (by intro e he; simp at he; subst he; rfl)) fun _ => .setFam rfl _

attribute [irreducible] transfer

end Iroha.Isi.Amx
