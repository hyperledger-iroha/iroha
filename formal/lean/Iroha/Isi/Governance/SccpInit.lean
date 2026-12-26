import Iroha.Isi.Governance.SccpVoidCatalog

/-! `InitializeSccpV1` and `ProveSccpForgedMintV1`. -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

/-- The authenticated selection installed before genesis instruction execution, classified by
`is_sccp_foundation`. The baseline and every other signed recipe belong to `other`. -/
inductive FoundingSelection where
  | other
  | sccp
  | sccpCitizen

/-- Genesis facts next to the route state. Policy validation, the epoch bound and the genesis
generation preparation are checks of other families' committed parameters. -/
structure GState (P : Type) where
  base : State P
  genesis : Bool
  /-- `sumeragi_npos_parameters().max_validators()`. -/
  maxValidators : Option Nat
  paramsOk : Params → Bool
  epochOk : Bool
  generationOk : Params → Bool
  resetNonce : Option Nat
  generation : Option Params
  /-- A failed catalog lookup cannot initialize a network. -/
  founding : Option FoundingSelection
  /-- `escrow_account` for the root's network ID and the given SCCP domain. -/
  escrow : Nat → AccountId

namespace Initialize

/-- `BASELINE_ROUTES` and `FOUNDATION_ROUTES` in registration order. The domain IDs denote
Ethereum, BSC, TON mainnet, TON testnet, and the separate TON testnet KUSD route. -/
def domains : FoundingSelection → List Nat
  | .other => [1, 2, 4, 6]
  | .sccp | .sccpCitizen => [1, 2, 4, 6, 7]

/-- The instruction supplies neither the route list nor any of the accounts. -/
def inventory (s : GState P) : List (Nat × AccountId) :=
  ((s.founding.map domains).getD []).map fun n => (n, s.escrow n)

def checks (nets : List (Nat × AccountId)) (p : Params) (nonce : Nat) (w : World (GState P)) : List (Bool × Err) :=
  let s := w.fam
  [(s.genesis, .policy), (s.base.params.isNone, .alreadyExists), (s.maxValidators.isSome, .notFound),
   (s.maxValidators.all (fun m => decide (4 ≤ m ∧ m ≤ 31)), .policy), (s.paramsOk p, .policy),
   (nonce != 0, .malformed), (s.epochOk, .policy), (s.generationOk p, .policy),
   (s.founding.isSome, .policy),
   (nets.all (fun n => (s.base.routes.get n.1).isNone && !w.ledger.account n.2), .alreadyExists),
   (decide ((nets.map (·.1)).Nodup ∧ (nets.map (·.2)).Nodup), .malformed)]

def routes (nets : List (Nat × AccountId)) (t : Table Nat Route) : Table Nat Route :=
  nets.foldl (fun t n => t.set n.1 ⟨n.2, 0, []⟩) t

def after (nets : List (Nat × AccountId)) (p : Params) (nonce : Nat) (s : GState P) : GState P :=
  { s with base := { s.base with params := some p, routes := routes nets s.base.routes }
           resetNonce := some nonce, generation := some p }

def createAll : List AccountId → Prog (GState P) Unit
  | [] => pure ()
  | a :: as => do
    ledger (.account a true)
    createAll as

def exec (p : Params) (nonce : Nat) : Prog (GState P) Unit := do
  let w ← view
  checkAll (checks (inventory w.fam) p nonce w)
  createAll ((inventory w.fam).map (·.2))
  modifyFam (after (inventory w.fam) p nonce)

theorem createAll_ok (as : List AccountId) (w w' : World (GState P)) (u : Unit) :
    (createAll as).run w = .ok (u, w') ↔ w' = { w with ledger := withAccounts w.ledger as } := by
  induction as generalizing w with
  | nil => cases u; simp only [createAll, pure_ok_iff, true_and, withAccounts]
  | cons a as ih =>
    simp only [createAll, bind_ok_iff, ledger_ok_iff, LedgerEvent.apply, Except.ok.injEq,
      exists_eq_left', withAccounts]
    constructor
    · rintro ⟨_, m, rfl, h⟩; exact (ih _).1 h
    · intro h; exact ⟨(), _, rfl, (ih _).2 h⟩

theorem createAll_within (as : List AccountId) :
    (createAll as : Prog (GState P) Unit).Within { fam := true, registers := true } := by
  induction as with
  | nil => exact Prog.Within.pure _
  | cons a as ih => exact Prog.Within.bind (Prog.Within.ledger _ rfl) (fun _ => ih)

theorem ok_iff (p : Params) (nonce : Nat) (w w' : World (GState P)) :
    (exec p nonce).run w = .ok ((), w') ↔ (∀ g ∈ checks (inventory w.fam) p nonce w, g.1 = true) ∧
      w' = ⟨withAccounts w.ledger ((inventory w.fam).map (·.2)), w.authz,
        after (inventory w.fam) p nonce w.fam⟩ := by
  unfold exec
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, createAll_ok, modifyFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, _, _, rfl, rfl⟩; exact ⟨hc, rfl⟩
  · rintro ⟨hc, rfl⟩; exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, (), _, rfl, rfl⟩

theorem within (p : Params) (nonce : Nat) :
    (exec p nonce : Prog (GState P) Unit).Within { fam := true, registers := true } := by
  unfold exec; effects [checkAll_within, createAll_within]

/-- The signed genesis block is the only authority, and SCCP is initialized once. -/
theorem genesis_once {p nonce} {w w' : World (GState P)} (h : (exec p nonce).run w = .ok ((), w')) :
    w.fam.genesis = true ∧ w.fam.base.params = none ∧ w'.fam.base.params = some p ∧
      ∀ p' nonce' v, (exec p' nonce').run w' ≠ .ok ((), v) := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc (w.fam.genesis, .policy) (by simp [checks])
  have h₂ := hc (w.fam.base.params.isNone, .alreadyExists) (by simp [checks])
  refine ⟨h₁, by simpa using h₂, rfl, fun p' nonce' v hv => ?_⟩
  have := ((ok_iff ..).1 hv).1 ((after (inventory w.fam) p nonce w.fam).base.params.isNone, .alreadyExists) (by simp [checks])
  simp [after] at this

/-- Successful initialization uses exactly the authenticated inventory in both the account
registrations and the empty route table. A copied custom parameter cannot select KUSD. -/
theorem selected_inventory {p nonce} {w w' : World (GState P)} (h : (exec p nonce).run w = .ok ((), w')) :
    ∃ f, w.fam.founding = some f ∧
      w'.ledger = withAccounts w.ledger ((domains f).map w.fam.escrow) ∧
      w'.fam.base.routes = routes ((domains f).map fun n => (n, w.fam.escrow n)) w.fam.base.routes := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have hs := hc (w.fam.founding.isSome, .policy) (by simp [checks])
  obtain ⟨f, hf⟩ := Option.isSome_iff_exists.1 hs
  refine ⟨f, hf, ?_⟩
  cases f <;> simp [inventory, domains, after, hf]

/-- No value moves: balances and totals are untouched. -/
theorem no_value {p nonce} {w w' : World (GState P)} (h : (exec p nonce).run w = .ok ((), w')) :
    w'.ledger.bal = w.ledger.bal ∧ w'.ledger.supply = w.ledger.supply :=
  (within p nonce).ledger_eq rfl rfl rfl rfl h

isi "iroha.instruction.v1::sccp::InitializeSccpV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    InitializeSccpV1 => init::execute_initialize,",
    "crates/iroha_core/src/smartcontracts/isi/sccp/init.rs::pub fn execute_initialize(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/init.rs::pub fn check_parameters(",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::pub(crate) fn is_sccp_foundation(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) const BASELINE_ROUTES:",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) const FOUNDATION_ROUTES:",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const SCCP_ROUTE_NETWORKS_V1:",
    "crates/iroha_data_model/src/bridge/sccp.rs::pub const fn domain_id(self) -> u32 {",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub fn create_route_escrows(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) fn create_escrows_for(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub fn escrow_account("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [genesis_once]
  conservation := [no_value]
  invariant := [genesis_once, selected_inventory]

end Initialize

namespace ProveForgedMint

/-- A decoded outbound payload of this lane. -/
structure Mint where
  id : Nat
  nonce : Nat
  amount : Nat
  /-- `is_outbound`, target and revision match. -/
  bound : Bool

def finalizes (deployment : Nat) (m : Mint) : Option Event → Bool
  | some (.finalized d i k q) => d == deployment && i == m.id && k == m.nonce && q.all (· == m.amount)
  | _ => false

def checks (m : Option Mint) (n r proof : Nat) (w : World (State P)) : List (Bool × Err) :=
  let s := w.fam
  let c := s.recon (n, r)
  let x := rev s n r
  let d := m.getD ⟨0, 0, 0, false⟩
  [(c.isSome, .notFound), (c.all (fun c => c.rate.isNone), .policy), (admitsProof s n r proof, .policy),
   (x.any Rev.quarantine, .policy), (m.isSome, .malformed), (d.bound, .malformed),
   ((s.outbound d.id).all (fun o => !(o.network == n && o.revision == r)), .policy),
   (!s.forgedMints (n, r, d.id), .alreadyExists),
   (c.all (fun c => decide (c.forged + d.amount ≤ u128Max ∧
      ((x.map Rev.liability).getD 0) + (c.forged + d.amount) ≤ u128Max)), .arithmetic),
   (finalizes ((x.map Rev.deployment).getD 0) d (s.event n proof), .verification)]

def after (m : Option Mint) (n r proof : Nat) (s : State P) : State P :=
  let d := m.getD ⟨0, 0, 0, false⟩
  { learn n proof s with
    forgedMints := put s.forgedMints (n, r, d.id) true
    recon := put s.recon (n, r) ((s.recon (n, r)).map (fun c => { c with forged := c.forged + d.amount })) }

def exec (m : Option Mint) (n r proof : Nat) : Prog (State P) Unit :=
  writes (checks m n r proof) (fun w => after m n r proof w.fam)

theorem ok_iff (m : Option Mint) (n r proof : Nat) (w w' : World (State P)) :
    (exec m n r proof).run w = .ok ((), w') ↔
      (∀ g ∈ checks m n r proof w, g.1 = true) ∧ w' = { w with fam := after m n r proof w.fam } := writes_ok ..

theorem within (m : Option Mint) (n r proof : Nat) :
    (exec m n r proof : Prog (State P) Unit).Within Effects.tables := writes_within _ _

/-- A verified finalization of the quarantined deployment, inside the open window, of a message
Taira never recorded on this revision. -/
theorem proof_required {m n r proof} {w w' : World (State P)} (h : (exec m n r proof).run w = .ok ((), w')) :
    ∃ d x c, m = some d ∧ rev w.fam n r = some x ∧ x.quarantine = true ∧ w.fam.recon (n, r) = some c ∧
      c.rate = none ∧ admitsProof w.fam n r proof = true ∧ finalizes x.deployment d (w.fam.event n proof) = true ∧
      ∀ o, w.fam.outbound d.id = some o → ¬ (o.network = n ∧ o.revision = r) := by
  have hc := ((ok_iff ..).1 h).1
  have h₁ := hc ((w.fam.recon (n, r)).isSome, .notFound) (by simp [checks])
  have h₂ := hc ((w.fam.recon (n, r)).all (fun c => c.rate.isNone), .policy) (by simp [checks])
  have ha := hc (admitsProof w.fam n r proof, .policy) (by simp [checks])
  have h₃ := hc ((rev w.fam n r).any Rev.quarantine, .policy) (by simp [checks])
  have h₄ := hc (m.isSome, .malformed) (by simp [checks])
  obtain ⟨c, hcc⟩ := Option.isSome_iff_exists.1 h₁
  obtain ⟨x, hx, hq⟩ := (Option.any_eq_true ..).1 h₃
  obtain ⟨d, rfl⟩ := Option.isSome_iff_exists.1 h₄
  have h₅ := hc (finalizes (((rev w.fam n r).map Rev.deployment).getD 0) d (w.fam.event n proof), .verification)
    (by simp [checks])
  have h₆ := hc ((w.fam.outbound d.id).all (fun o => !(o.network == n && o.revision == r)), .policy)
    (by simp [checks])
  simp only [hcc, Option.all_some, Option.isNone_iff_eq_none] at h₂
  refine ⟨d, x, c, rfl, hx, hq, hcc, h₂, ha, by simpa [hx] using h₅, fun o ho hb => ?_⟩
  simp [ho, hb.1, hb.2] at h₆

/-- A forged mint counts once. -/
theorem once {m n r proof} {w w' : World (State P)} (h : (exec m n r proof).run w = .ok ((), w')) :
    ∀ p v, (exec m n r p).run w' ≠ .ok ((), v) := by
  intro p v hv
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  have := ((ok_iff ..).1 hv).1 (!(after m n r proof w.fam).forgedMints (n, r, (m.getD ⟨0, 0, 0, false⟩).id), .alreadyExists)
    (by simp [checks])
  simp [after, learn] at this

isi "iroha.instruction.v1::sccp::ProveSccpForgedMintV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    ProveSccpForgedMintV1 => |instruction, authority, state| reconciliation::execute_prove(&instruction, authority, state),", "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub fn execute_prove(", "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::fn bind_finalization(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn claims_closed(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn check_open(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn check_cutoff(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn accept_proof("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [proof_required]
  invariant := [once]

end ProveForgedMint
end Iroha.Isi.Governance.Sccp
