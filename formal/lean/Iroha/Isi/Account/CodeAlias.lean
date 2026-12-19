import Iroha.Isi.Account.AliasDirectory

/-! Contract aliases. The forward directory and canonical per-contract records are separate
tables. The account-alias SNS record blocks the same namespace through its grace interval. -/
namespace Iroha.Isi.Account.ContractAlias

open Alias (Check check need readResult put)

structure Name where
  label : String
  domain : Option String
  space : String
  deriving DecidableEq, Inhabited

structure Binding where
  name : Name
  expiry : Option Nat
  grace : Option Nat
  bound : Nat
  deriving DecidableEq

inductive TokenEncoding where
  | ok | invalid | localRefusal

structure State where
  dir : Alias.Directory
  addressSpace : Nat → Option DataSpaceId
  instances : Nat → Option Nat
  aliases : Name → Option Nat
  bindings : Nat → Option Binding
  /-- Name/AccountAliasDomain and DomainId canonical decoders. -/
  validName : String → Bool
  validDomain : String → Bool
  domainId : String → String → Bool
  /-- The exact typed permission is canonically encoded before lookup. -/
  encodeToken : Perm → TokenEncoding
  /-- A local refusal retained by the current transaction suppresses stale fallback. -/
  deferred : Bool

def Name.target (n : Name) (id : DataSpaceId) : Alias.Target := ⟨n.space,id,.account n.label n.domain⟩

def components (s : State) (n : Name) : Check DataSpaceId := do
  check (s.validName n.label) .malformed
  check (n.domain.all s.validDomain) .malformed
  need (← s.dir.forward n.space) .malformed

def held (s : State) (z : Authz) (a : AccountId) (scope : List Nat) : Check Bool := do
  let p : Perm := ⟨"CanManageAccountAlias", scope⟩
  match s.encodeToken p with
  | .ok => return z.holds a p
  | .invalid => throw .malformed
  | .localRefusal => throw .closed

def manage (w : World State) (a : AccountId) (n : Name) : Check Unit := do
  let s := w.fam
  let id ← components s n
  let catalogName := s.dir.byId id
  if let some space := catalogName then
    let t := ({n with space} : Name).target id
    if s.dir.canonicalAccount t then
      if ← held s w.authz a t.exactScope then return ()
  if let some domain := n.domain then
    let space ← need catalogName .unauthorized
    check (s.validName space && s.domainId domain space) .unauthorized
    check (← held s w.authz a (({n with space} : Name).target id).scope) .unauthorized
  else
    check (← held s w.authz a (n.target id).scope) .unauthorized

def stale (w : World State) (a : AccountId) (addr : Nat) (n : Name) : Check Unit := do
  let id ← need (w.fam.addressSpace addr) .malformed
  check (n.domain.all (w.fam.domainId · n.space)) .malformed
  check (← held w.fam w.authz a (n.target id).scope) .unauthorized

def available (s : State) (n : Name) : Check Unit := do
  let id ← components s n
  let record ← s.dir.record (n.target id).selector
  if let some r := record then
    let status := r.effective s.dir.now
    check (status != .active && status != .grace)

def grace (expiry : Option Nat) := expiry.map fun e => min (2^64-1) (e + 369*60*60*1000)

def preBind (s : State) (addr : Nat) (n : Name) : Check Unit := do
  let id ← need (s.addressSpace addr) .malformed
  let deployed := (s.instances addr).isSome
  check (deployed || (s.dir.byId id).isSome)
  check deployed
  let aliasId ← components s n
  check (aliasId == id) .malformed

def leaseChecks (s : State) (addr : Nat) (n : Name) (expiry : Option Nat) : Check Unit := do
  check (expiry.all (s.dir.now < ·)) .malformed
  -- bind_contract_alias validates the persisted window as well as the outer handler.
  if let some e := expiry then
    check (s.dir.now < e && (grace expiry).all (e ≤ ·))
  check ((s.aliases n).all (· == addr)) .alreadyExists

def clearChecks (w : World State) (a : AccountId) (addr : Nat) : Check Unit := do
  if let some row := w.fam.bindings addr then
    match manage w a row.name with
    | .ok _ => return ()
    | .error e =>
      -- A local typed-token construction failure retains execution deferral.
      if w.fam.deferred || e == .closed then throw e
      stale w a addr row.name

def afterState (s : State) (addr : Nat) (name : Option Name) (expiry : Option Nat) : State :=
  let aliases := match s.bindings addr with
    | some old => if some old.name != name then put s.aliases old.name none else s.aliases
    | none => s.aliases
  match name with
  | none => {s with aliases, bindings := put s.bindings addr none}
  | some n => {s with aliases := put aliases n (some addr),
                      bindings := put s.bindings addr (some ⟨n, expiry, grace expiry, s.dir.now⟩)}

def exec (a : AccountId) (addr : Nat) (name : Option Name) (expiry : Option Nat) : Prog State Unit := do
  let w ← view
  require (name.isSome || expiry.isNone) .malformed
  match name with
  | none => readResult (clearChecks w a addr)
  | some n =>
    readResult (preBind w.fam addr n)
    readResult (manage w a n)
    readResult (available w.fam n)
    readResult (leaseChecks w.fam addr n expiry)
  setFam (afterState w.fam addr name expiry)

def Guards (w : World State) (a : AccountId) (addr : Nat) (name : Option Name) (expiry : Option Nat) : Prop :=
  match name with
  | none => expiry = none ∧ clearChecks w a addr = .ok ()
  | some n => preBind w.fam addr n = .ok () ∧ manage w a n = .ok () ∧
      available w.fam n = .ok () ∧ leaseChecks w.fam addr n expiry = .ok ()

private theorem existsUnit (x : Check Unit) : (∃ u, x = .ok u) ↔ x = .ok () := by
  cases x <;> simp

theorem ok_iff (a addr name expiry w t) : (exec a addr name expiry).run w = .ok ((),t) ↔
    Guards w a addr name expiry ∧ t = {w with fam := afterState w.fam addr name expiry} := by
  cases name <;> simp only [Guards,exec, Option.isSome, Bool.false_or, Bool.true_or,
    bind_ok_iff, view_ok_iff, require_ok_iff, Alias.readResult_ok, setFam_ok_iff,
    exists_and_left, exists_and_right, exists_eq_left, and_assoc,
    true_and, Option.isNone_iff_eq_none] <;> simp [existsUnit]

theorem within (a addr name expiry) : (exec a addr name expiry).Within Effects.tables := by
  unfold exec
  effects [Alias.readResult_within]

theorem bind_authority (a addr n expiry w t) (h : (exec a addr (some n) expiry).run w = .ok ((),t)) :
    manage w a n = .ok () := ((ok_iff ..).mp h).1.2.1

theorem clear_authority (a addr expiry w t) (h : (exec a addr none expiry).run w = .ok ((),t))
    (row : Binding) (hb : w.fam.bindings addr = some row) :
    manage w a row.name = .ok () ∨ stale w a addr row.name = .ok () := by
  have hc := ((ok_iff ..).mp h).1.2
  cases hm : manage w a row.name with
  | ok u => exact Or.inl rfl
  | error e =>
    right
    simp [clearChecks, hb, hm] at hc
    split at hc
    · change Except.error e = Except.ok () at hc; cases hc
    · exact hc

theorem bind_installs_both (a addr n expiry w t)
    (h : (exec a addr (some n) expiry).run w = .ok ((),t)) :
    t.fam.aliases n = some addr ∧
    t.fam.bindings addr = some ⟨n,expiry,grace expiry,w.fam.dir.now⟩ := by
  obtain ⟨_,rfl⟩ := (ok_iff ..).mp h
  simp [afterState,put]

isi "iroha.contract.alias.set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for SetContractAlias",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn alias_grace_until_ms(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn dataspace_id_for_alias_segment(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn resolve_contract_alias_components(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn ensure_authority_can_manage_contract_alias(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_authority_can_manage_stale_contract_alias(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn ensure_account_alias_namespace_available_for_contract_alias(",
    "crates/iroha_core/src/alias/mod.rs::fn permission_target<T:",
    "crates/iroha_core/src/alias/mod.rs::pub fn authority_can_manage_account_alias(",
    "crates/iroha_core/src/alias/mod.rs::pub fn authority_can_manage_account_alias_scope(",
    "crates/iroha_core/src/state/alias_lease.rs::pub(super) fn validate_alias_lease_window(",
    "crates/iroha_core/src/state.rs::pub fn clear_contract_alias(&mut self, contract_address: &ContractAddress)"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [bind_authority, clear_authority]
  invariant := [bind_installs_both]

end Iroha.Isi.Account.ContractAlias
