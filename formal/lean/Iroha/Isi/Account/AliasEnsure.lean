import Iroha.Isi.Account.AliasRepairFacts

/-! Declarative ensure. Exact replay exits before authority and quote checks. Repair never
charges rent. Acquisition quotes and charges before writing the SNS record and repairing
the resource. Rust's nested native transfer can charge an account-creation fee. -/
namespace Iroha.Isi.Account.Alias.Ensure

def canEnsure (w : World State) (a : AccountId) (i : Intent) : Bool :=
  i.owner == a || i.target.management w.authz a

def purchase (a : AccountId) (i : Intent) (acq : Acquisition) (guard : Rent.Guard) : Prog State Unit := do
  let w ← view
  let rw := World.mk w.ledger w.authz w.fam.rent
  readResult (Rent.pinned rw i.target.selector.suffix)
  let (_,q) ← readResult (Acquire.quote w.fam.rent i.target i.owner acq)
  readResult (Rent.guardQuote w.fam.rent.leases q guard)
  let controller ← expect (w.fam.controller i.owner) .malformed
  (Rent.charge a q).lift rentLens
  let m ← view
  let s ← readResult (Acquire.persist m.fam.rent i.target i.owner controller acq q)
  setFam {m.fam with rent := s}

def exec (a : AccountId) (i : Intent) (acq : Acquisition) (guard : Rent.Guard) : Prog State Unit := do
  let w ← view
  let plan ← readResult (classify w i)
  match plan with
  | .exact => pure ()
  | .repair => require (canEnsure w a i) .unauthorized; repair i
  | .create => require (canEnsure w a i) .unauthorized; purchase a i acq guard; repair i

def Paid (a : AccountId) (q : Rent.Quote) (w m : World State) : Prop :=
  ∃ v, Rent.Charged a q ⟨w.ledger,w.authz,w.fam.rent⟩ v ∧
    m = ⟨v.ledger,v.authz,{w.fam with rent := v.fam}⟩

theorem paid_iff (a q) (w m : World State) (u : Unit) :
    ((Rent.charge a q).lift rentLens).run w = .ok (u,m) ↔ Paid a q w m := by
  cases u
  rw [Prog.run_lift]
  unfold Paid
  generalize he : (Rent.charge a q).run _ = value
  cases value with
  | error e =>
    constructor
    · intro h; cases h
    · rintro ⟨v,h,_⟩
      have eq := (Rent.charge_ok _ _ _ _ ()).mpr h
      rw [show (Rent.charge a q).run ⟨w.ledger,w.authz,w.fam.rent⟩ = _ from he] at eq
      cases eq
  | ok r =>
    obtain ⟨u,v⟩ := r; cases u
    have eq : (Rent.charge a q).run ⟨w.ledger,w.authz,w.fam.rent⟩ = .ok ((),v) := he
    constructor
    · intro h; cases h; exact ⟨v,(Rent.charge_ok ..).mp eq,rfl⟩
    · rintro ⟨v',h,rfl⟩
      have h' := (Rent.charge_ok _ _ _ _ ()).mpr h
      rw [eq] at h'; cases h'; rfl

def Purchased (a : AccountId) (i : Intent) (acq : Acquisition) (g : Rent.Guard)
    (w v : World State) : Prop :=
  Rent.pinned ⟨w.ledger,w.authz,w.fam.rent⟩ i.target.selector.suffix = .ok () ∧
  ∃ tier q, Acquire.quote w.fam.rent i.target i.owner acq = .ok (tier,q) ∧
    Rent.guardQuote w.fam.rent.leases q g = .ok () ∧
    ∃ controller, w.fam.controller i.owner = some controller ∧
    ∃ m, Paid a q w m ∧
    ∃ updated, Acquire.persist m.fam.rent i.target i.owner controller acq q = .ok updated ∧
    v = {m with fam := {m.fam with rent := updated}}

theorem purchase_ok (a i acq g) (w v : World State) (u : Unit) :
    (purchase a i acq g).run w = .ok (u,v) ↔ Purchased a i acq g w v := by
  cases u
  isi_ok [purchase,Purchased,paid_iff,readResult_ok,Prod.exists]
  have hu (x : Check Unit) : (∃ u, x = .ok u) ↔ x = .ok () := by grind
  simp only [hu]

theorem purchase_within (a i acq g) : (purchase a i acq g).Within Rent.moveEffects := by
  unfold purchase
  effects [readResult_within,fun a q => Prog.Within.lift rentLens (Rent.charge_within a q)]

def Outcome (a : AccountId) (i : Intent) (acq : Acquisition) (g : Rent.Guard)
    (w v : World State) : Prop :=
  (classify w i = .ok .exact ∧ v = w) ∨
  (classify w i = .ok .repair ∧ canEnsure w a i = true ∧ Repaired i w v) ∨
  (classify w i = .ok .create ∧ canEnsure w a i = true ∧
    ∃ m, Purchased a i acq g w m ∧ Repaired i m v)

theorem exec_ok (a i acq g) (w v : World State) :
    (exec a i acq g).run w = .ok ((),v) ↔ Outcome a i acq g w v := by
  have phase (x : Disposition) :
      ((match x with
        | .exact => pure ()
        | .repair => do require (canEnsure w a i) .unauthorized; repair i
        | .create => do require (canEnsure w a i) .unauthorized; purchase a i acq g; repair i) :
          Prog State Unit).run w = .ok ((),v) ↔
        (x = .exact ∧ v = w) ∨
        (x = .repair ∧ canEnsure w a i = true ∧ Repaired i w v) ∨
        (x = .create ∧ canEnsure w a i = true ∧
          ∃ m, Purchased a i acq g w m ∧ Repaired i m v) := by
    cases x <;> simp only [reduceCtorEq, true_and, false_and, or_false, false_or]
    · simp only [run_pure, Except.ok.injEq, Prod.mk.injEq, true_and, eq_comm]
    · simp only [bind_ok_iff,require_ok_iff]; simp [and_assoc,repair_ok]
    · isi_ok [purchase_ok,repair_ok]
  unfold exec Outcome
  simp only [bind_ok_iff,run_view,Except.ok.injEq,Prod.mk.injEq,exists_and_left,
    exists_eq_left',readResult_ok, and_assoc]
  constructor
  · rintro ⟨x,hx,_,rfl,hr⟩
    rcases (phase x).mp hr with ⟨rfl,h⟩ | ⟨rfl,h⟩ | ⟨rfl,h⟩
    · exact .inl ⟨hx,h⟩
    · exact .inr (.inl ⟨hx,h⟩)
    · exact .inr (.inr ⟨hx,h⟩)
  · rintro (⟨h,hv⟩ | ⟨h,ha,hr⟩ | ⟨h,ha,hr⟩)
    · exact ⟨_,h,_,rfl,(phase _).mpr (.inl ⟨rfl,hv⟩)⟩
    · exact ⟨_,h,_,rfl,(phase _).mpr (.inr (.inl ⟨rfl,ha,hr⟩))⟩
    · exact ⟨_,h,_,rfl,(phase _).mpr (.inr (.inr ⟨rfl,ha,hr⟩))⟩

theorem within (a i acq g) : (exec a i acq g).Within Rent.moveEffects := by
  unfold exec
  effects [readResult_within,purchase_within,repairWithin]

theorem authority (a i acq g) (w v : World State) (h : (exec a i acq g).run w = .ok ((),v)) :
    (classify w i = .ok .exact ∧ v = w) ∨ i.owner = a ∨ i.target.management w.authz a = true := by
  rcases (exec_ok ..).mp h with exactRun | ⟨_,ha,_⟩ | ⟨_,ha,_⟩
  · exact Or.inl exactRun
  all_goals right; simpa [canEnsure] using ha

theorem exact_permissionless (a i acq g) (w : World State) (h : classify w i = .ok .exact) :
    (exec a i acq g).run w = .ok ((),w) := (exec_ok ..).mpr (.inl ⟨h,rfl⟩)

theorem conservation (a i acq g) (w v : World State) (h : (exec a i acq g).run w = .ok ((),v))
    (d : AssetDefId) :
    v.ledger.supply d + burnedBy d ((exec a i acq g).trace w) = w.ledger.supply d :=
  Rent.accountSupply (within ..) h d


def Dataspace.apply (a : AccountId) (name : String) (space : DataSpaceId) (owner : AccountId) (acq : Acquisition) (g : Rent.Guard) : Prog State Unit :=
  exec a (Intent.dataspace name space owner) acq g

theorem Dataspace.ok (a name space owner acq g w v) :
    (Dataspace.apply a name space owner acq g).run w = .ok ((),v) ↔
    Outcome a (Intent.dataspace name space owner) acq g w v := exec_ok .. 

theorem Dataspace.effects (a name space owner acq g) : (Dataspace.apply a name space owner acq g).Within Rent.moveEffects :=
  within a (Intent.dataspace name space owner) acq g

theorem Dataspace.authority (a name space owner acq g w v)
    (h : (Dataspace.apply a name space owner acq g).run w = .ok ((),v)) :
    (classify w (Intent.dataspace name space owner) = .ok .exact ∧ v = w) ∨ owner = a ∨
    (Intent.dataspace name space owner).target.management w.authz a = true := Ensure.authority _ _ _ _ _ _ h

theorem Dataspace.supply (a name space owner acq g w v)
    (h : (Dataspace.apply a name space owner acq g).run w = .ok ((),v)) (d : AssetDefId) :
    v.ledger.supply d + burnedBy d ((Dataspace.apply a name space owner acq g).trace w) = w.ledger.supply d :=
  conservation _ _ _ _ _ _ h d

theorem Dataspace.exact_permissionless (a name space owner acq g w)
    (h : classify w (Intent.dataspace name space owner) = .ok .exact) : (Dataspace.apply a name space owner acq g).run w = .ok ((),w) :=
  Ensure.exact_permissionless _ _ _ _ _ h

isi "iroha.alias.ensure" / "Dataspace" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sns.rs::impl Execute for EnsureAlias",
    "crates/iroha_core/src/alias_setup.rs::pub fn classify_alias_intent_with_planned_parents_and_endorsement_policy(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_text_id_pair(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_parent_resource(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_existing_record(",
    "crates/iroha_core/src/sns.rs::pub fn quote_resolved_name_registration(",
    "crates/iroha_core/src/alias_setup.rs::pub fn validate_alias_quote_guard(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn charge_sns_quote(",
    "crates/iroha_core/src/sns.rs::fn register_name_with_selector(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn repair_alias_intent_resource(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn grant_exact_alias_permissions(", "crates/iroha_core/src/alias_setup.rs::fn dataspace_bootstrap_grant("]
  model := Dataspace.apply
  characterization := [Dataspace.ok]
  effects := [Dataspace.effects]
  authority := [Dataspace.authority, Dataspace.exact_permissionless]
  conservation := [Dataspace.supply]

def DomainIntent.apply (a : AccountId) (domainName name : String) (space : DataSpaceId) (owner : AccountId) (acq : Acquisition) (g : Rent.Guard) : Prog State Unit :=
  exec a (Intent.domain domainName name space owner) acq g

theorem DomainIntent.ok (a domainName name space owner acq g w v) :
    (DomainIntent.apply a domainName name space owner acq g).run w = .ok ((),v) ↔
    Outcome a (Intent.domain domainName name space owner) acq g w v := exec_ok .. 

theorem DomainIntent.effects (a domainName name space owner acq g) : (DomainIntent.apply a domainName name space owner acq g).Within Rent.moveEffects :=
  within a (Intent.domain domainName name space owner) acq g

theorem DomainIntent.authority (a domainName name space owner acq g w v)
    (h : (DomainIntent.apply a domainName name space owner acq g).run w = .ok ((),v)) :
    (classify w (Intent.domain domainName name space owner) = .ok .exact ∧ v = w) ∨ owner = a ∨
    (Intent.domain domainName name space owner).target.management w.authz a = true := Ensure.authority _ _ _ _ _ _ h

theorem DomainIntent.supply (a domainName name space owner acq g w v)
    (h : (DomainIntent.apply a domainName name space owner acq g).run w = .ok ((),v)) (d : AssetDefId) :
    v.ledger.supply d + burnedBy d ((DomainIntent.apply a domainName name space owner acq g).trace w) = w.ledger.supply d :=
  conservation _ _ _ _ _ _ h d

theorem DomainIntent.exact_permissionless (a domainName name space owner acq g w)
    (h : classify w (Intent.domain domainName name space owner) = .ok .exact) : (DomainIntent.apply a domainName name space owner acq g).run w = .ok ((),w) :=
  Ensure.exact_permissionless _ _ _ _ _ h

isi "iroha.alias.ensure" / "Domain" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sns.rs::impl Execute for EnsureAlias",
    "crates/iroha_core/src/alias_setup.rs::pub fn classify_alias_intent_with_planned_parents_and_endorsement_policy(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_text_id_pair(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_parent_resource(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_existing_record(",
    "crates/iroha_core/src/sns.rs::pub fn quote_resolved_name_registration(",
    "crates/iroha_core/src/alias_setup.rs::pub fn validate_alias_quote_guard(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn charge_sns_quote(",
    "crates/iroha_core/src/sns.rs::fn register_name_with_selector(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn repair_alias_intent_resource(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn grant_exact_alias_permissions(", "crates/iroha_core/src/alias_setup.rs::fn classify_domain_state(", "crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Register<Domain>"]
  model := DomainIntent.apply
  characterization := [DomainIntent.ok]
  effects := [DomainIntent.effects]
  authority := [DomainIntent.authority, DomainIntent.exact_permissionless]
  conservation := [DomainIntent.supply]

def AccountAlias.apply (a : AccountId) (alias : Resolved) (owner : AccountId) (create primary : Bool) (acq : Acquisition) (g : Rent.Guard) : Prog State Unit :=
  exec a (Intent.account alias owner create primary) acq g

theorem AccountAlias.ok (a alias owner create primary acq g w v) :
    (AccountAlias.apply a alias owner create primary acq g).run w = .ok ((),v) ↔
    Outcome a (Intent.account alias owner create primary) acq g w v := exec_ok .. 

theorem AccountAlias.effects (a alias owner create primary acq g) : (AccountAlias.apply a alias owner create primary acq g).Within Rent.moveEffects :=
  within a (Intent.account alias owner create primary) acq g

theorem AccountAlias.authority (a alias owner create primary acq g w v)
    (h : (AccountAlias.apply a alias owner create primary acq g).run w = .ok ((),v)) :
    (classify w (Intent.account alias owner create primary) = .ok .exact ∧ v = w) ∨ owner = a ∨
    (Intent.account alias owner create primary).target.management w.authz a = true := Ensure.authority _ _ _ _ _ _ h

theorem AccountAlias.supply (a alias owner create primary acq g w v)
    (h : (AccountAlias.apply a alias owner create primary acq g).run w = .ok ((),v)) (d : AssetDefId) :
    v.ledger.supply d + burnedBy d ((AccountAlias.apply a alias owner create primary acq g).trace w) = w.ledger.supply d :=
  conservation _ _ _ _ _ _ h d

theorem AccountAlias.exact_permissionless (a alias owner create primary acq g w)
    (h : classify w (Intent.account alias owner create primary) = .ok .exact) : (AccountAlias.apply a alias owner create primary acq g).run w = .ok ((),w) :=
  Ensure.exact_permissionless _ _ _ _ _ h

isi "iroha.alias.ensure" / "AccountAlias" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sns.rs::impl Execute for EnsureAlias",
    "crates/iroha_core/src/alias_setup.rs::pub fn classify_alias_intent_with_planned_parents_and_endorsement_policy(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_text_id_pair(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_parent_resource(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_existing_record(",
    "crates/iroha_core/src/sns.rs::pub fn quote_resolved_name_registration(",
    "crates/iroha_core/src/alias_setup.rs::pub fn validate_alias_quote_guard(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn charge_sns_quote(",
    "crates/iroha_core/src/sns.rs::fn register_name_with_selector(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn repair_alias_intent_resource(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn grant_exact_alias_permissions(",
    "crates/iroha_core/src/alias_setup.rs::fn classify_account_state(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn repair_account_alias_setup_state(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_account_alias_binding(",
    "crates/iroha_core/src/state.rs::pub(crate) fn set_account_primary_label(",
    "crates/iroha_core/src/state.rs::fn refresh_account_scope_directory_entry(",
    "crates/iroha_core/src/state.rs::fn derive_account_scope_directory_entry(",
    "crates/iroha_core/src/state.rs::fn replace_account_scope_accounts_index_entry(",
    "crates/iroha_core/src/state/account_scope_restore.rs::pub(super) fn entry<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for Register<Account>"]
  model := AccountAlias.apply
  characterization := [AccountAlias.ok]
  effects := [AccountAlias.effects]
  authority := [AccountAlias.authority, AccountAlias.exact_permissionless]
  conservation := [AccountAlias.supply]

end Iroha.Isi.Account.Alias.Ensure
