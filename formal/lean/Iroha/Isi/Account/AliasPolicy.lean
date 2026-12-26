import Iroha.Isi.Account.AliasDirectory

/-! The read projection of a suffix policy includes its complete pricing tier list. Each
retained regex is represented by the deterministic automaton of its UTF-8 search language,
or absence for malformed syntax. Matching runs that automaton on the actual label. -/
namespace Iroha.Isi.Account.Alias

structure Automaton where
  start : Nat
  transition : Nat → UInt8 → Nat
  accepts : Nat → Bool

def Automaton.matches (r : Automaton) (name : String) : Bool :=
  r.accepts (name.toUTF8.data.foldl r.transition r.start)

structure Tier where
  id : Nat
  regex : Option Automaton
  minYears : Nat
  maxYears : Nat
  price : Nat
  paymentAsset : String
  dutch : Bool
  floor : Option (String × Nat)

structure Reservation where
  label : String
  assigned : Option AccountId
  ends : Option Nat

structure Policy where
  suffix : Nat
  suffixText : String
  version : Nat
  pricing : List Tier
  active : Bool
  minYears : Nat
  maxYears : Nat
  asset : String
  collector : AccountId
  graceDays : Nat
  redemptionDays : Nat
  reservations : List Reservation

structure Config where
  years : Nat
  policyVersion : Nat
  asset : AssetDefId
  cap : Nat
  window : Nat
  retry : Nat
  limit : Nat
  deriving DecidableEq

structure Auto where
  version : Nat
  target : Target
  owner : AccountId
  revision : Nat
  config : Option Config
  failures : Nat
  nextRetry : Option Nat
  suspended : Option String
  deriving DecidableEq

structure Leases where
  directory : Directory
  /-- Absence of the inner value means the stored bytes fail exact decoding. -/
  policies : Nat → Option (Option Policy)
  autos : Key → Option (Option Auto)
  decodeAsset : String → Option AssetDefId
  canonicalAsset : AssetDefId → String
  originalFee : Option AssetDefId
  genesisFee : Option AssetDefId
  initialGenesis : Bool

def Policy.read (s : Leases) (suffix : Nat) : Check Policy := do
  let p ← need (← need (s.policies suffix)) .malformed
  let (name,probe) ←
    if suffix = acct then pure ("account-alias","current_owner@current.universal")
    else if suffix = dom then pure ("domain","current.universal")
    else if suffix = ds then pure ("dataspace","current")
    else throw .malformed
  check (p.suffix == suffix && p.suffixText == name) .malformed
  check (p.version != 0)
  check (!p.pricing.isEmpty)
  let mut covers := false
  for t in p.pricing do
    let re ← need t.regex .malformed
    covers := covers || re.matches probe
  check covers
  return p

def maxTime := 2^64 - 1
def year := 31536000000
def satTime (a b : Nat) := min maxTime (a+b)

def validateConfig (s : Leases) (sel : Selector) (c : Option Config) : Check Unit := do
  if let some conf := c then
    let p ← Policy.read s sel.suffix
    check (conf.years != 0 && conf.window != 0 && conf.retry != 0 && conf.limit != 0) .malformed
    check (conf.window < min maxTime (conf.years * year)) .malformed
    check (p.minYears ≤ conf.years && conf.years ≤ p.maxYears) .malformed
    check (conf.policyVersion == p.version)
    check (conf.asset == (← need (s.decodeAsset p.asset) .malformed))

def currentRevision (s : Leases) (t : Target) (sel : Selector) : Check Nat := do
  let some bytes := s.autos (s.directory.key sel) | return 0
  let auto ← need bytes .malformed
  check (auto.version == 1)
  check (auto.target == t)
  return auto.revision

def configured (s : Leases) (sel : Selector) (t : Target) (a : AccountId)
    (revision : Nat) (c : Option Config) : Leases :=
  let row : Auto := ⟨1,t,a,revision+1,c,0,none,none⟩
  { s with autos := put s.autos (s.directory.key sel) (some (some row)) }

namespace Configure

def exec (a : AccountId) (t : Target) (rev : Nat) (c : Option Config) : Prog Leases Unit := do
  let w ← view
  let row ← readResult (w.fam.directory.active t)
  require (row.owner == a) .unauthorized
  let sel ← readResult (w.fam.directory.selector t)
  let actual ← readResult (currentRevision w.fam t sel)
  require (actual == rev) .policy
  readResult (validateConfig w.fam sel c)
  require (actual < maxTime) .arithmetic
  setFam (configured w.fam sel t row.owner actual c)

def Accepted (a : AccountId) (t : Target) (rev : Nat) (c : Option Config)
    (w w' : World Leases) : Prop :=
  ∃ row sel, w.fam.directory.active t = .ok row ∧ row.owner = a ∧
    w.fam.directory.selector t = .ok sel ∧ currentRevision w.fam t sel = .ok rev ∧
    validateConfig w.fam sel c = .ok () ∧ rev < maxTime ∧
    w' = {w with fam := configured w.fam sel t a rev c}

theorem exec_ok (a t rev c) (w w' : World Leases) :
    (exec a t rev c).run w = .ok ((),w') ↔ Accepted a t rev c w w' := by
  isi_ok [exec, readResult_ok, Accepted]
  constructor
  · rintro ⟨r,hr,rfl,sel,hs,actual,ha,rfl,⟨u,hu⟩,hb,hw⟩
    exact ⟨r,hr,rfl,sel,hs,ha,hu,hb,hw⟩
  · rintro ⟨r,hr,rfl,sel,hs,ha,hu,hb,hw⟩
    exact ⟨r,hr,rfl,sel,hs,rev,ha,rfl,⟨(),hu⟩,hb,hw⟩

theorem within (a t rev c) : (exec a t rev c).Within Effects.tables := by
  unfold exec; effects [readResult_within]

theorem authority (a t rev c) (w w' : World Leases)
    (h : (exec a t rev c).run w = .ok ((),w')) :
    ∃ row, w.fam.directory.active t = .ok row ∧ row.owner = a := by
  obtain ⟨r,_,hr,ha,_⟩ := (exec_ok ..).mp h
  exact ⟨r,hr,ha⟩

theorem advances (a t rev c) (w w' : World Leases)
    (h : (exec a t rev c).run w = .ok ((),w')) :
    ∃ sel, w'.fam.directory.selector t = .ok sel ∧
      currentRevision w'.fam t sel = .ok (rev+1) := by
  obtain ⟨r,sel,_,_,hs,_,_,_,rfl⟩ := (exec_ok ..).mp h
  exact ⟨sel,hs,by simp [configured, currentRevision, put, need, check, Bind.bind, Except.bind,
    Pure.pure, Except.pure]⟩

theorem noReplay (a t rev c) (w w' : World Leases)
    (h : (exec a t rev c).run w = .ok ((),w')) (a' c' w'') :
    (exec a' t rev c').run w' ≠ .ok ((),w'') := by
  intro h'
  obtain ⟨sel,hs,hr⟩ := advances _ _ _ _ _ _ h
  obtain ⟨_,sel',_,_,hs',hr',_⟩ := (exec_ok ..).mp h'
  rw [hs] at hs'; cases hs'
  rw [hr] at hr'; simp at hr'

isi "iroha.alias.auto_renew.configure" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sns.rs::impl Execute for ConfigureAliasAutoRenew",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn ensure_active_alias_record(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_text_id_pair(",
    "crates/iroha_core/src/sns.rs::pub fn resolve_active_dataspace_id_by_alias(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(",
    "crates/iroha_core/src/sns.rs::pub fn effective_status(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn validate_auto_renew_config(",
    "crates/iroha_core/src/alias_setup.rs::pub(crate) fn validate_alias_auto_renew_ranges(",
    "crates/iroha_core/src/sns.rs::fn decode_policy_for_suffix(",
    "crates/iroha_core/src/sns.rs::fn ensure_namespace_policy_is_current(",
    "crates/iroha_core/src/sns.rs::pub fn alias_auto_renew_state(",
    "crates/iroha_core/src/sns.rs::pub(crate) fn persist_alias_auto_renew_state("]
  model := exec
  characterization := [exec_ok]
  authority := [authority]
  effects := [within]
  invariant := [advances, noReplay]

end Configure
end Iroha.Isi.Account.Alias
