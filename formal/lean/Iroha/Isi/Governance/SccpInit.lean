import Iroha.Isi.Governance.SccpVoidCatalog

/-! `InitializeSccpV1` and `ProveSccpForgedMintV1`. -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

/-- The installed genesis selection and compiled recipe lookups. Each selection symbol denotes
the complete selection, supplied by the authenticated genesis owner. A missing catalog or failed
lookup gives `none` in its field. The protocol account derivation is a host function of the
network, route id and asset text. It takes neither the operator nor a custom parameter. -/
structure EscrowContext where
  network : Nat
  selection : Nat
  sccp : Option Nat
  /-- The SCCP recipe with citizen referenda. -/
  combined : Option Nat
  /-- The SCCP recipe with Solana testnet and Ethereum Sepolia. -/
  testnets : Option Nat
  /-- The SCCP recipe with Solana testnet, Ethereum Sepolia and citizen referenda. -/
  testnetsCombined : Option Nat
  /-- The SCCP recipe with Solana testnet, Ethereum Sepolia, private payments, account signing keys
  and signed vault deposits. -/
  testnetsPayments : Option Nat
  /-- The recipe of `testnetsPayments` with application polls. -/
  testnetsPolls : Option Nat
  /-- The recipe of `testnetsPolls` with paid token registrations. -/
  testnetsTokens : Option Nat
  /-- The recipe of `testnetsTokens` whose poll owner requires validators that vote with ML-DSA-65.
  It also names later verifiers. -/
  testnetsMldsa : Option Nat
  /-- `founding_version`: the fixed profile version above 1 under which a source chain starts. Every
  other version that the selection names waits for `ActivateLightClientProfile`. -/
  starts : Nat → Option Nat
  deriveAccount : Nat → String → String → AccountId

/-- Genesis facts next to the route state. Policy validation, the epoch bound and the genesis
generation preparation are checks of other families' committed parameters. -/
structure GState (P : Type) where
  base : State P
  genesis : Bool
  /-- `sumeragi_npos_parameters().max_validators()`. -/
  maxValidators : Option Nat
  paramsOk : Params → Bool
  /-- `max_exempt_transactions_per_block`. -/
  exemptCap : Params → Nat
  epochOk : Bool
  generationOk : Params → Bool
  resetNonce : Option Nat
  generation : Option Params
  /-- Recorded light-client profile versions above 1, by source chain, each active from the block
  after the one that recorded it. -/
  profiles : List (Nat × Nat)
  escrows : EscrowContext

namespace Initialize

/-- `SccpRouteInventory`. -/
inductive Inventory where
  | baseline
  | kusd
  | testnets
  deriving DecidableEq

/-- The first compiled recipe with the installed selection decides. A lookup is reached only when
every earlier one succeeded and its selection differs. -/
def firstMatch (s : Nat) : List (Option Nat × Inventory) → Option Inventory
  | [] => some .baseline
  | (none, _) :: _ => none
  | (some t, i) :: rest => if s = t then some i else firstMatch s rest

/-- `sccp_route_inventory` compares the installed selection with the eight compiled recipes. -/
def founded (c : EscrowContext) : Option Inventory :=
  firstMatch c.selection
    [(c.sccp, .kusd), (c.combined, .kusd), (c.testnets, .testnets),
     (c.testnetsCombined, .testnets), (c.testnetsPayments, .testnets),
     (c.testnetsPolls, .testnets), (c.testnetsTokens, .testnets),
     (c.testnetsMldsa, .testnets)]

/-- External domain IDs in registration order. The two TON testnet routes have distinct
derivation inputs even though the chain supplying their light client is the same. The lists of
the baseline and of the smaller recipes are frozen: every replay registers them again. -/
def profiles (i : Inventory) : List (Nat × String × String) :=
  [(1, "taira_eth_xor", "xor"), (2, "taira_bsc_xor", "xor"),
   (4, "taira_ton_xor", "xor"), (6, "taira_ton_testnet_xor", "xor")] ++
    match i with
    | .baseline => []
    | .kusd => [(7, "taira_ton_testnet_kusd", "kusd")]
    | .testnets =>
      [(7, "taira_ton_testnet_kusd", "kusd"), (8, "taira_solana_testnet_xor", "xor"),
       (9, "taira_eth_sepolia_xor", "xor")]

def registrations (c : EscrowContext) (i : Inventory) : List (Nat × AccountId) :=
  (profiles i).map fun r => (r.1, c.deriveAccount c.network r.2.1 r.2.2)

/-- `SCCP_LC_PROFILE_NETWORKS_V1`. KUSD on TON testnet shares the light client of XOR there. -/
def sourceChains : List Nat := [1, 2, 4, 6, 8, 9]

/-- The profile versions that the founding records. A baseline or a smaller recipe records none:
running networks signed them, and every replay repeats their genesis. -/
def activations (c : EscrowContext) : Inventory → List (Nat × Nat)
  | .testnets => sourceChains.filterMap fun n => (c.starts n).map (n, ·)
  | _ => []

def checks (p : Params) (nonce : Nat) (w : World (GState P)) : List (Bool × Err) :=
  let s := w.fam
  [(s.genesis, .policy), (s.base.params.isNone, .alreadyExists), (s.maxValidators.isSome, .notFound),
   (s.maxValidators.all (fun m => decide (4 ≤ m ∧ m ≤ 31)), .policy), (s.paramsOk p, .policy),
   (nonce != 0, .malformed), (s.epochOk, .policy), (s.generationOk p, .policy)]

/-- The chains of later releases among the registered routes. Each may send one exempt transaction
per block. KUSD on TON testnet shares the chain, and so the transaction, of XOR there. -/
def laterChains (nets : List (Nat × AccountId)) : Nat :=
  nets.countP fun n => n.1 == 8 || n.1 == 9

/-- Each route and account must be new both in the initial state and within the loop. The cap of
exempt transactions must leave a self-claim beside one keepalive, one evidence and one advance per
chain, of which the baseline serves four. Rust reads the routes for it after the loop. -/
def registrationChecks (p : Params) (nets : List (Nat × AccountId)) (w : World (GState P)) :
    List (Bool × Err) :=
  [(nets.all (fun n => (w.fam.base.routes.get n.1).isNone && !w.ledger.account n.2), .alreadyExists),
   (decide ((nets.map (·.1)).Nodup ∧ (nets.map (·.2)).Nodup), .malformed),
   (decide (6 + laterChains nets < w.fam.exemptCap p), .policy)]

def routes (nets : List (Nat × AccountId)) (t : Table Nat Route) : Table Nat Route :=
  nets.foldl (fun t n => t.set n.1 ⟨n.2, 0, []⟩) t

def after (nets : List (Nat × AccountId)) (versions : List (Nat × Nat)) (p : Params) (nonce : Nat)
    (s : GState P) : GState P :=
  { s with base := { s.base with params := some p, routes := routes nets s.base.routes }
           resetNonce := some nonce, generation := some p, profiles := s.profiles ++ versions }

def createAll : List AccountId → Prog (GState P) Unit
  | [] => pure ()
  | a :: as => do
    ledger (.account a true)
    createAll as

/-- The instruction supplies neither the route list nor any of the accounts. -/
def exec (p : Params) (nonce : Nat) : Prog (GState P) Unit := do
  let w ← view
  checkAll (checks p nonce w)
  let extended ← expect (founded w.fam.escrows) .policy
  let nets := registrations w.fam.escrows extended
  checkAll (registrationChecks p nets w)
  createAll (nets.map (·.2))
  modifyFam (after nets (activations w.fam.escrows extended) p nonce)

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
    (exec p nonce).run w = .ok ((), w') ↔ (∀ g ∈ checks p nonce w, g.1 = true) ∧
      ∃ extended, founded w.fam.escrows = some extended ∧
        let nets := registrations w.fam.escrows extended
        (∀ g ∈ registrationChecks p nets w, g.1 = true) ∧
        w' = ⟨withAccounts w.ledger (nets.map (·.2)), w.authz,
          after nets (activations w.fam.escrows extended) p nonce w.fam⟩ := by
  unfold exec
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, expect_ok_iff, createAll_ok, modifyFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, e, _, ⟨he, rfl⟩, _, _, ⟨hr, rfl⟩, _, _, rfl, rfl⟩
    exact ⟨hc, e, he, hr, rfl⟩
  · rintro ⟨hc, e, he, hr, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, e, _, ⟨he, rfl⟩, (), _, ⟨hr, rfl⟩, (), _, rfl, rfl⟩

theorem within (p : Params) (nonce : Nat) :
    (exec p nonce : Prog (GState P) Unit).Within { fam := true, registers := true } := by
  unfold exec; effects [checkAll_within, createAll_within]

/-- A successful initialization uses the exact ordered inventory for both the account
registrations and the empty routes. A failed lookup cannot select a default inventory. -/
theorem selected_inventory {p nonce} {w w' : World (GState P)}
    (h : (exec p nonce).run w = .ok ((), w')) :
    ∃ extended, founded w.fam.escrows = some extended ∧
      let nets := registrations w.fam.escrows extended
      w'.ledger = withAccounts w.ledger (nets.map (·.2)) ∧
      w'.fam.base.routes = routes nets w.fam.base.routes := by
  obtain ⟨_, e, he, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨e, he, rfl, rfl⟩

/-- The founding records exactly the fixed versions of its own inventory, so a chain of a recipe
with the later testnets needs no governance action to run them. It records no later version that the
selection names. -/
theorem founding_profiles {p nonce} {w w' : World (GState P)}
    (h : (exec p nonce).run w = .ok ((), w')) :
    ∃ extended, founded w.fam.escrows = some extended ∧
      w'.fam.profiles = w.fam.profiles ++ activations w.fam.escrows extended := by
  obtain ⟨_, e, he, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨e, he, rfl⟩

/-- With all eight recipes compiled, only the SCCP founding selections add KUSD, and only the six
with the later testnets add their routes. -/
theorem exact_profiles {p nonce s t u v d q k m} {w w' : World (GState P)}
    (h : (exec p nonce).run w = .ok ((), w'))
    (hs : w.fam.escrows.sccp = some s) (ht : w.fam.escrows.combined = some t)
    (hu : w.fam.escrows.testnets = some u) (hv : w.fam.escrows.testnetsCombined = some v)
    (hd : w.fam.escrows.testnetsPayments = some d)
    (hq : w.fam.escrows.testnetsPolls = some q)
    (hk : w.fam.escrows.testnetsTokens = some k)
    (hm : w.fam.escrows.testnetsMldsa = some m) :
    let nets := registrations w.fam.escrows
      (if w.fam.escrows.selection = s ∨ w.fam.escrows.selection = t then .kusd
       else if w.fam.escrows.selection = u ∨ w.fam.escrows.selection = v ∨
         w.fam.escrows.selection = d ∨ w.fam.escrows.selection = q ∨
         w.fam.escrows.selection = k ∨ w.fam.escrows.selection = m then .testnets
       else .baseline)
    w'.ledger = withAccounts w.ledger (nets.map (·.2)) ∧
    w'.fam.base.routes = routes nets w.fam.base.routes := by
  obtain ⟨inventory, he, hn⟩ := selected_inventory h
  have hsel : founded w.fam.escrows = some
      (if w.fam.escrows.selection = s ∨ w.fam.escrows.selection = t then .kusd
       else if w.fam.escrows.selection = u ∨ w.fam.escrows.selection = v ∨
         w.fam.escrows.selection = d ∨ w.fam.escrows.selection = q ∨
         w.fam.escrows.selection = k ∨ w.fam.escrows.selection = m then .testnets
       else .baseline) := by
    simp only [founded, firstMatch, hs, ht, hu, hv, hd, hq, hk, hm]
    generalize w.fam.escrows.selection = x
    by_cases ha : x = s
    · simp only [ha, true_or, if_true]
    by_cases hb : x = t
    · simp only [hb, or_true, if_true]
      split <;> rfl
    simp only [if_neg ha, if_neg hb, if_neg (not_or.2 ⟨ha, hb⟩)]
    by_cases later : x = u ∨ x = v ∨ x = d ∨ x = q ∨ x = k ∨ x = m
    · rw [if_pos later]
      repeat' split
      all_goals first | rfl | simp_all
    · simp only [not_or] at later
      obtain ⟨hc, hw, hx, hy, hz, hn⟩ := later
      simp only [hc, hw, hx, hy, hz, hn, or_self, if_false]
  rw [hsel] at he
  rw [Option.some.inj he]
  exact hn

/-- Every founded network keeps room for a self-claim beside the exempt transactions that the
chains of its own routes may send. -/
theorem self_claim_share {p nonce} {w w' : World (GState P)}
    (h : (exec p nonce).run w = .ok ((), w')) :
    ∃ extended, founded w.fam.escrows = some extended ∧
      6 + laterChains (registrations w.fam.escrows extended) < w.fam.exemptCap p := by
  obtain ⟨_, e, he, hr, _⟩ := (ok_iff ..).1 h
  have := hr (decide (6 + laterChains (registrations w.fam.escrows e) < w.fam.exemptCap p), .policy)
    (by simp [registrationChecks])
  exact ⟨e, he, of_decide_eq_true this⟩

/-- The signed genesis block is the only authority, and SCCP is initialized once. -/
theorem genesis_once {p nonce} {w w' : World (GState P)} (h : (exec p nonce).run w = .ok ((), w')) :
    w.fam.genesis = true ∧ w.fam.base.params = none ∧ w'.fam.base.params = some p ∧
      ∀ p' nonce' v, (exec p' nonce').run w' ≠ .ok ((), v) := by
  obtain ⟨hc, e, _, _, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc (w.fam.genesis, .policy) (by simp [checks])
  have h₂ := hc (w.fam.base.params.isNone, .alreadyExists) (by simp [checks])
  refine ⟨h₁, by simpa using h₂, rfl, fun p' nonce' v hv => ?_⟩
  have := ((ok_iff ..).1 hv).1
    ((after (registrations w.fam.escrows e) (activations w.fam.escrows e) p nonce
      w.fam).base.params.isNone, .alreadyExists)
    (by simp [checks])
  simp [after] at this

/-- No value moves: balances and totals are untouched. -/
theorem no_value {p nonce} {w w' : World (GState P)} (h : (exec p nonce).run w = .ok ((), w')) :
    w'.ledger.bal = w.ledger.bal ∧ w'.ledger.supply = w.ledger.supply :=
  (within p nonce).ledger_eq rfl rfl rfl rfl h

isi "iroha.instruction.v1::sccp::InitializeSccpV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    InitializeSccpV1 => init::execute_initialize,",
    "crates/iroha_core/src/smartcontracts/isi/sccp/init.rs::pub fn execute_initialize(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/init.rs::pub fn check_parameters(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) fn founding_inventory(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub fn create_route_escrows(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) const BASELINE_ROUTES:",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) const FOUNDATION_ROUTES:",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) const TESTNETS_FOUNDATION_ROUTES:",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) fn create_escrows_for(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub fn escrow_account(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::pub(super) fn activate_founding_profiles(",
    "crates/iroha_core/src/runtime/catalog/sccp.rs::pub(crate) fn selected(",
    "crates/iroha_sccp/src/light_client/profile.rs::pub const SCCP_LC_PROFILE_NETWORKS_V1:",
    "crates/iroha_core/src/smartcontracts/isi/sccp/admission.rs::pub(super) fn check_exempt_cap(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/admission.rs::fn fixed_exempt_quotas(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/admission.rs::fn later_networks(",
    "crates/iroha_data_model/src/sccp/params.rs::pub const SCCP_FIXED_EXEMPT_QUOTAS_PER_BLOCK_V1:",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const SCCP_SOURCE_CHAINS_V1:",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::pub(crate) fn sccp_route_inventory(",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::fn compiled_recipe(",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::pub(crate) fn global_foundation(",
    "crates/iroha_data_model/src/bridge/sccp.rs::pub const fn domain_id(self) -> u32 {",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const SCCP_ROUTE_NETWORKS_V1:",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const SCCP_ROUTE_ID_TAIRA_ETH_XOR_V1:",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const SCCP_ROUTE_ID_TAIRA_BSC_XOR_V1:",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const SCCP_ROUTE_ID_TAIRA_TON_XOR_V1:",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const SCCP_ROUTE_ID_TAIRA_TON_TESTNET_XOR_V1:",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const SCCP_ROUTE_ID_TAIRA_TON_TESTNET_KUSD_V1:",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const SCCP_ROUTE_ID_TAIRA_SOLANA_TESTNET_XOR_V1:",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const SCCP_ROUTE_ID_TAIRA_ETH_SEPOLIA_XOR_V1:",
    "crates/iroha_data_model/src/sccp/registry.rs::pub const fn route_id_for(",
    "crates/iroha_data_model/src/sccp/registry.rs::pub fn empty(",
    "crates/iroha_data_model/src/sccp/escrow.rs::pub const SCCP_XOR_ASSET_ID_TEXT:",
    "crates/iroha_data_model/src/sccp/escrow.rs::pub const SCCP_KUSD_ASSET_ID_TEXT:",
    "crates/iroha_data_model/src/sccp/escrow.rs::pub fn sccp_network_escrow_account_id_v1(",
    "crates/iroha_data_model/src/sccp/escrow.rs::pub fn sccp_route_escrow_account_id_v1(",
    "crates/iroha_data_model/src/sccp/escrow.rs::pub const fn sccp_route_asset_id_text("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [genesis_once]
  conservation := [no_value]
  invariant := [genesis_once, selected_inventory, founding_profiles, exact_profiles, self_claim_share]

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
