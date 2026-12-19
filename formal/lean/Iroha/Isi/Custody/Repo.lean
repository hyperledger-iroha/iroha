import Iroha.Core.Catalog

/-!
# Repo agreements and margin calls

Quantities are exact Core units. The three reverse indexes are included even though margining
preserves the participants. Account notifications for each participant and telemetry are omitted.
-/

namespace Iroha.Isi.Custody.Repo

abbrev Id := Nat

structure Terms where
  id : Id
  initiator : AccountId
  counterparty : AccountId
  custodian : Option AccountId
  cashDef : AssetDefId
  principal : Nat
  collateralDef : AssetDefId
  collateral : Nat
  collateralMetadata : Nat
  rateBps : UInt16
  maturity : UInt64
  haircutBps : UInt16
  frequencySecs : UInt64
  earlyRepayment : Bool
  deriving DecidableEq

structure Agreement extends Terms where
  cashSource : AssetKey
  collateralSource : AssetKey
  initiated : UInt64
  lastMargin : UInt64
  settled : Option UInt64
  deriving DecidableEq

structure State where
  agreements : Id → Option Agreement
  byInitiator : AccountId → Id → Bool
  byCounterparty : AccountId → Id → Bool
  byCustodian : AccountId → Id → Bool

def maxTime : Nat := 2 ^ 64 - 1

/-- The `u128` creation time must fit in a `u64` before use by the handler. -/
def blockTime (now : Nat) : Option UInt64 :=
  if now ≤ maxTime then some now.toUInt64 else none

/-- Remove the previous membership, then insert the new membership. This also models repairing
a missing membership when the previous and new accounts are the same. -/
def reindex (index : AccountId → Id → Bool) (id : Id) (prior next : Option AccountId) :
    AccountId → Id → Bool := fun a i =>
  if i != id then index a i else
  if next == some a then true else if prior == some a then false else index a i

def store (s : State) (g : Agreement) : State :=
  let previous := s.agreements g.id
  { agreements := fun i => if i = g.id then some g else s.agreements i
    byInitiator := reindex s.byInitiator g.id (previous.map (·.initiator)) (some g.initiator)
    byCounterparty := reindex s.byCounterparty g.id (previous.map (·.counterparty)) (some g.counterparty)
    byCustodian := reindex s.byCustodian g.id (previous.bind (·.custodian)) g.custodian }

def participant (g : Agreement) (a : AccountId) : Bool :=
  a == g.initiator || a == g.counterparty || g.custodian == some a

def holder (t : Terms) : AccountId := t.custodian.getD t.counterparty

def Agreement.validLots (g : Agreement) : Bool :=
  g.principal != 0 && g.collateral != 0 &&
    g.cashSource.account == g.counterparty && g.cashSource.definition == g.cashDef &&
    g.collateralSource.account == holder g.toTerms && g.collateralSource.definition == g.collateralDef

/-- In `next_margin_check_after(last_margin_check)` the elapsed period is zero. Saturating
multiplication followed by checked addition accepts precisely this unbounded-integer inequality,
as the proposed check time is already a u64. -/
def Agreement.due (g : Agreement) (now : UInt64) : Bool :=
  decide (g.lastMargin.toNat + min maxTime (g.frequencySecs.toNat * 1000) ≤ now.toNat)

/-- The order here is shared by `ensure_agreement_quantities` in reverse repo and margin calls. -/
def checkLots (g : Agreement) : Prog State Unit := do
  require (g.principal != 0) .policy
  require (g.collateral != 0) .policy
  require (g.cashSource.account == g.counterparty && g.cashSource.definition == g.cashDef) .policy
  require (g.collateralSource.account == holder g.toTerms &&
    g.collateralSource.definition == g.collateralDef) .policy

theorem checkLots_ok {g : Agreement} {w w' : World State} {u : Unit} :
    (checkLots g).run w = .ok (u, w') ↔ g.validLots = true ∧ w' = w := by
  isi_ok [checkLots, Agreement.validLots]

def Margin.exec (a : AccountId) (id : Id) (atMs : Nat) : Prog State Unit := do
  let w ← view
  let g ← expect (w.fam.agreements id) .policy
  checkLots g
  require g.settled.isNone .policy
  require (participant g a) .unauthorized
  require (g.frequencySecs != 0) .policy
  let now ← expect (blockTime atMs) .arithmetic
  require (now < g.maturity) .policy
  require (g.due now) .policy
  modifyFam (fun s => store s { g with lastMargin := now })

theorem Margin.ok_iff (a : AccountId) (id atMs : Nat) (w w' : World State) :
    (Margin.exec a id atMs).run w = .ok ((), w') ↔
      ∃ g, w.fam.agreements id = some g ∧ g.validLots = true ∧ g.settled.isNone = true ∧
        participant g a = true ∧ g.frequencySecs != 0 ∧
        ∃ now, blockTime atMs = some now ∧ now < g.maturity ∧ g.due now = true ∧
          w' = { w with fam := store w.fam { g with lastMargin := now } } := by
  isi_ok [Margin.exec, checkLots_ok]

theorem Margin.within (a : AccountId) (id atMs : Nat) :
    (Margin.exec a id atMs).Within Effects.tables := by
  unfold Margin.exec checkLots
  effects

theorem Margin.authority (a : AccountId) (id atMs : Nat) (w w' : World State)
    (h : (Margin.exec a id atMs).run w = .ok ((), w')) :
    ∃ g, w.fam.agreements id = some g ∧
      (a = g.initiator ∨ a = g.counterparty ∨ g.custodian = some a) := by
  obtain ⟨g, hg, _, _, ha, _⟩ := (Margin.ok_iff ..).1 h
  exact ⟨g, hg, by simpa [participant, or_assoc] using ha⟩

theorem Margin.advances (a : AccountId) (id atMs : Nat) (w w' : World State)
    (h : (Margin.exec a id atMs).run w = .ok ((), w')) :
    ∃ g now, w.fam.agreements id = some g ∧
      w'.fam.agreements g.id = some { g with lastMargin := now } ∧
      g.lastMargin.toNat < now.toNat ∧ now < g.maturity := by
  obtain ⟨g, hg, _, _, _, hf, now, _, hm, hd, rfl⟩ := (Margin.ok_iff ..).1 h
  refine ⟨g, now, hg, by simp [store], ?_, hm⟩
  have hfreq : g.frequencySecs.toNat ≠ 0 := by
    simpa [bne_iff_ne, ← UInt64.toNat_inj] using hf
  simp only [Agreement.due, decide_eq_true_eq] at hd
  have hpos : 0 < min maxTime (g.frequencySecs.toNat * 1000) :=
    Nat.lt_min.mpr ⟨by decide, by omega⟩
  omega

isi "iroha.repo" / "MarginCall" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/repo.rs::impl Execute for RepoInstructionBox",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::impl Execute for RepoMarginCallIsi",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::fn ensure_positive_quantity(",
    "crates/iroha_core/src/smartcontracts/isi/repo.rs::fn ensure_agreement_quantities(",
    "crates/iroha_data_model/src/repo.rs::pub fn is_active(",
    "crates/iroha_data_model/src/repo.rs::pub fn margin_frequency_millis(",
    "crates/iroha_data_model/src/repo.rs::pub fn next_margin_check_after(",
    "crates/iroha_data_model/src/repo.rs::pub fn is_margin_check_due(",
    "crates/iroha_data_model/src/repo.rs::pub fn record_margin_check(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_repo_agreement_entry(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_repo_agreement_indexes(",
    "crates/iroha_core/src/state.rs::fn untrack_repo_agreement_indexes(",
    "crates/iroha_core/src/state.rs::fn track_repo_agreement_index(",
    "crates/iroha_core/src/state.rs::fn untrack_repo_agreement_index("]
  model := Margin.exec
  characterization := [Margin.ok_iff]
  effects := [Margin.within]
  authority := [Margin.authority]
  invariant := [Margin.advances]

end Iroha.Isi.Custody.Repo
