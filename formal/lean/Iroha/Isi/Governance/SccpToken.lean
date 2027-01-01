import Iroha.Core.Catalog

/-!
# Paid registration of an existing SCCP token

The signed authority, selected runtime, block height, root fee policy and protocol IDs
come from the host. The instruction supplies only the asset definition. The shared
transfer kernel's nonnumeric admission checks and protocol account admission are
abstract predicates. The model follows the principal in global XOR balances after
auxiliary charges. It assumes the fee sink already exists. Ordinary transaction fees,
maintenance costs and implicit account creation are outside the scope of the balance
and supply theorems.
The route projection retains only the TON testnet KUSD entry, the only one this
instruction may create. A refused overlay is discarded.
-/

namespace Iroha.Isi.Governance.Sccp.Token

structure Context where
  selected : Bool
  height : Nat
  xorAsset : AssetDefId
  kusd : AssetDefId
  escrow : AccountId
  sink : AccountId
  policyAvailable : Bool
  transferAllowed : AccountId → Bool
  escrowAllowed : Bool

structure Route where
  account : AccountId
  revisions : List Nat
  liability : Nat
  deriving DecidableEq

structure State where
  enabled : Bool
  isGlobal : AssetDefId → Bool
  receipts : AssetDefId → Option (AccountId × Nat)
  kusdRoute : Option Route

/-- Ten whole XOR, expressed in the shared numeric ledger's units. -/
def fee : Nat := 10 * 10 ^ maxScale

def key (c : Context) (a : AccountId) : AssetKey := ⟨a, c.xorAsset, .global⟩

def opens (c : Context) (d : AssetDefId) (s : State) : Bool :=
  d == c.kusd && s.kusdRoute.isNone

def eligible (c : Context) (a : AccountId) (d : AssetDefId) (w : World State) : Bool :=
  c.selected && w.fam.enabled && (w.fam.receipts d).isNone && w.fam.isGlobal d &&
    (w.ledger.spec d).any (fun spec => !opens c d w.fam ||
      (decide (9 ≤ spec.scale.getD 9) && !w.ledger.account c.escrow && c.escrowAllowed)) &&
    c.policyAvailable && c.transferAllowed a

def record (c : Context) (a : AccountId) (d : AssetDefId) (s : State) : State :=
  { s with
    receipts := fun x => if x = d then some (a, c.height) else s.receipts x
    kusdRoute := if opens c d s then some ⟨c.escrow, [], 0⟩ else s.kusdRoute }

def withEscrow (c : Context) (needed : Bool) (l : Ledger) : Ledger :=
  if needed then { l with account := fun x => if x = c.escrow then true else l.account x }
  else l

def install (c : Context) (needed : Bool) : Prog State Unit :=
  if needed then ledger (.account c.escrow true) else pure ()

def exec (c : Context) (a : AccountId) (d : AssetDefId) : Prog State Unit := do
  let w ← view
  require (eligible c a d w) .policy
  require (decide (a ≠ c.sink)) .policy
  move (key c a) (key c c.sink) fee
  install c (opens c d w.fam)
  modifyFam (record c a d)

theorem install_ok {c needed} {w w' : World State} {u : Unit} :
    (install c needed).run w = .ok (u, w') ↔
      w' = { w with ledger := withEscrow c needed w.ledger } := by
  cases u
  cases needed <;> simp [install, withEscrow, LedgerEvent.apply] <;> exact eq_comm

theorem ok_iff (c a d) (w w' : World State) :
    (exec c a d).run w = .ok ((), w') ↔
      eligible c a d w = true ∧ a ≠ c.sink ∧
      ∃ l, w.ledger.move (key c a) (key c c.sink) fee = .ok l ∧
        w' = ⟨withEscrow c (opens c d w.fam) l, w.authz, record c a d w.fam⟩ := by
  isi_ok [exec, install_ok]
  constructor
  · rintro ⟨yes, ne, _, ⟨l, hm, rfl⟩, rfl⟩
    exact ⟨yes, ne, l, hm, rfl⟩
  · rintro ⟨yes, ne, l, hm, rfl⟩
    exact ⟨yes, ne, _, ⟨l, hm, rfl⟩, rfl⟩

theorem within (c a d) :
    (exec c a d).Within { fam := true, moves := true, registers := true } := by
  unfold exec install
  effects

variable {c : Context} {a : AccountId} {d : AssetDefId} {w w' : World State}

/-- A receipt identifies the signer without conferring permissions. -/
theorem signer (h : (exec c a d).run w = .ok ((), w')) :
    w'.fam.receipts d = some (a, c.height) ∧ w'.authz = w.authz := by
  obtain ⟨_, _, _, _, rfl⟩ := (ok_iff ..).1 h
  simp [record]

/-- Even a different signer at a later height cannot buy a second receipt. -/
theorem once (h : (exec c a d).run w = .ok ((), w')) (later b z) :
    (exec later b d).run w' ≠ .ok ((), z) := by
  intro duplicate
  have accepted := ((ok_iff ..).1 duplicate).1
  simp [eligible, (signer h).1] at accepted

theorem paid (h : (exec c a d).run w = .ok ((), w')) :
    w'.ledger.amount (key c a) + fee = w.ledger.amount (key c a) ∧
    w'.ledger.amount (key c c.sink) = w.ledger.amount (key c c.sink) + fee := by
  obtain ⟨_, ne, l, hm, rfl⟩ := (ok_iff ..).1 h
  obtain ⟨_, le, _, _, _, _, _, _, amounts⟩ := Ledger.move_ok hm
  have different : key c a ≠ key c c.sink := by simp [key, ne]
  have unchanged (x) : (withEscrow c (opens c d w.fam) l).amount x = l.amount x := by
    unfold withEscrow
    split <;> rfl
  simp only [unchanged, amounts, if_neg different, if_neg (Ne.symm different), if_true,
    Nat.sub_add_cancel le, and_self]

theorem conserved (h : (exec c a d).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply :=
  (within ..).supply_eq rfl rfl rfl h

/-- Existing routes keep their revisions and liability. A new one is empty. -/
theorem custody (h : (exec c a d).run w = .ok ((), w')) :
    w'.fam.kusdRoute = if d = c.kusd ∧ w.fam.kusdRoute = none
      then some ⟨c.escrow, [], 0⟩ else w.fam.kusdRoute := by
  obtain ⟨_, _, _, _, rfl⟩ := (ok_iff ..).1 h
  simp [record, opens]

isi "iroha.sccp.register_token.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::RegisterSccpTokenV1 => token_registration::execute,",
    "crates/iroha_core/src/smartcontracts/isi/sccp/token_registration.rs::pub const REGISTRATION_FEE_XOR:",
    "crates/iroha_core/src/smartcontracts/isi/sccp/token_registration.rs::pub(super) fn execute(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) fn ensure_route_asset(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) fn open_empty_route(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_user_numeric_asset_transfer("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [signer]
  conservation := [paid, conserved]
  invariant := [once, custody]

end Iroha.Isi.Governance.Sccp.Token
