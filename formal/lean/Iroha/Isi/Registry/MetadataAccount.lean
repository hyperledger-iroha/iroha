import Iroha.Isi.Registry.MetadataCommon

/-! Initial account metadata admission and the ordinary key path. The reserved multisig TTL
exception in the raw handler is unreachable from this boxed Initial entry point. An ordinary
metadata change emits a consensus-visible account event, omitted from these state projections. -/
namespace Iroha.Isi.Registry.Metadata.Account

structure State where
  ctx : Context
  metadata : AccountId → Fields

def multisig (k : String) : Bool :=
  k == "multisig/spec" || k == "iroha:multisig_home_domain" || k.startsWith "multisig/proposals/"

def enrollment := "retail_fee_enrollment"

def permission (w : World State) (a d : AccountId) : Guards :=
  if w.fam.ctx.genesis || a == d then [] else
    [(w.ledger.account a, .notFound), (w.authz.holds a ⟨"CanModifyAccountMetadata", [d.id]⟩, .unauthorized)]

/-- Setting the enrollment key is left to the native issuer checks. Every other key, and the
removal of the enrollment key, needs ordinary metadata authority. -/
def admission (w : World State) (a d : AccountId) (k : String) (setting : Bool) : Guards :=
  [(!multisig k, .unauthorized)] ++ (if setting && k == enrollment then [] else permission w a d)

def ordinaryGuards (w : World State) (a d : AccountId) (k : String) (v : Option String) : Guards :=
  admission w a d k v.isSome ++
    (if v.isNone then [(k != enrollment, .policy)] else []) ++
    [(k != "contract_deploy_nonce", .policy), (k != "asset_transfer_controls", .policy),
     (!multisig k, .policy)] ++
    (match v with | some val => [(w.fam.ctx.fits val, .policy)] | none => []) ++
    [(w.ledger.account d, .notFound)] ++
    (match v with | none => [((w.fam.metadata d k).isSome, .notFound)] | some _ => [])

def after (s : State) (d : AccountId) (k : String) (v : Option String) : State :=
  {s with metadata := put s.metadata d (put (s.metadata d) k v)}

def remove (a d : AccountId) (k : String) : Prog State Unit :=
  update (fun w => ordinaryGuards w a d k none) (fun w => after w.fam d k none)

theorem remove_ok (a d k) (w w' : World State) :
    (remove a d k).run w = .ok ((), w') ↔
    (∀ g ∈ ordinaryGuards w a d k none, g.1 = true) ∧ w' = {w with fam := after w.fam d k none} :=
  update_ok _ _ _ _

theorem remove_within (a d k) : (remove a d k).Within Effects.tables := update_within _ _

theorem admission_authority (w : World State) (a d k set) (ordinary : (set && k == enrollment) = false)
    (h : ∀ g ∈ admission w a d k set, g.1 = true) :
    w.fam.ctx.genesis = true ∨ a = d ∨
      w.ledger.account a = true ∧ w.authz.holds a ⟨"CanModifyAccountMetadata", [d.id]⟩ = true := by
  by_cases hg : w.fam.ctx.genesis = true
  · exact Or.inl hg
  by_cases ha : a = d
  · exact Or.inr (Or.inl ha)
  have h' : ∀ g ∈ permission w a d, g.1 = true := fun g hmem =>
    h g (List.mem_append_right _ (by simpa [ordinary] using hmem))
  exact Or.inr (Or.inr ⟨h' (w.ledger.account a, .notFound) (by simp [permission, hg, ha]),
    h' (w.authz.holds a ⟨"CanModifyAccountMetadata", [d.id]⟩, .unauthorized)
        (by simp [permission, hg, ha])⟩)

theorem remove_authority (a d k) {w w' : World State}
    (h : (remove a d k).run w = .ok ((), w')) :
    w.fam.ctx.genesis = true ∨ a = d ∨
      w.ledger.account a = true ∧ w.authz.holds a ⟨"CanModifyAccountMetadata", [d.id]⟩ = true := by
  apply admission_authority w a d k false rfl
  intro g hg
  exact ((remove_ok _ _ _ _ _).1 h).1 g (by simp only [ordinaryGuards, List.mem_append]; grind)

theorem remove_once (a d k) {w w' : World State} (h : (remove a d k).run w = .ok ((), w')) :
    ¬ ∃ w'', (remove a d k).run w' = .ok ((), w'') := by
  obtain ⟨_, rfl⟩ := (remove_ok _ _ _ _ _).1 h
  rintro ⟨w'', h'⟩
  have absent := ((remove_ok _ _ _ _ _).1 h').1 (false, Err.notFound)
  simp [ordinaryGuards, after, put] at absent

isi "iroha.remove_key_value" / "Account" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for RemoveKeyValue<Account>",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn extract_account_metadata_target(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_account_metadata(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn is_reserved_multisig_metadata_key("]
  model := remove
  characterization := [remove_ok]
  effects := [remove_within]
  authority := [remove_authority]
  invariant := [remove_once]

/-- Set of every ordinary key, including protected keys that always refuse. Enrollment dispatches
to a separate native handler. -/
def setOrdinary (a d : AccountId) (k : {k : String // k ≠ enrollment}) (val : String) :
    Prog State Unit :=
  update (fun w => ordinaryGuards w a d k val) (fun w => after w.fam d k val)

theorem ordinary_ok (a d k val) (w w' : World State) :
    (setOrdinary a d k val).run w = .ok ((), w') ↔
    (∀ g ∈ ordinaryGuards w a d k (some val), g.1 = true) ∧
    w' = {w with fam := after w.fam d k (some val)} := update_ok _ _ _ _

/-- Ordinary metadata admission leaves every enrollment to the native issuer checks. -/
theorem issuer_enrollment_admitted (w : World State) (a d : AccountId) :
    ∀ g ∈ admission w a d enrollment true, g.1 = true := by
  simp [admission, enrollment, multisig]

/-- The issuer capability alone never authorizes removing the enrollment key. -/
theorem issuer_removal_refused (w : World State) (a d : AccountId) (domain : Nat)
    (live : w.fam.ctx.genesis = false) (separate : a ≠ d) (existsA : w.ledger.account a = true)
    (onlyIssuer : w.authz.direct a = [⟨"CanRegisterAccount", [domain]⟩]) (noRoles : w.authz.roles a = []) :
    (checks (admission w a d enrollment false)).run w = .error .unauthorized := by
  simp [admission, checks, permission, enrollment, multisig, live, separate, existsA,
    Authz.holds, onlyIssuer, noRoles]

inductive Step : World State → World State → Prop
  | erase (a d k) (h : (remove a d k).run w = .ok ((), w')) : Step w w'
  | write (a d k v) (h : (setOrdinary a d k v).run w = .ok ((), w')) : Step w w'

/-- Neither ordinary overwrite nor removal can change the protected enrollment metadata key. -/
theorem step_enrollment {w w' : World State} (h : Step w w') (b : AccountId) :
    w'.fam.metadata b enrollment = w.fam.metadata b enrollment := by
  cases h with
  | erase a d k ex =>
    obtain ⟨g, rfl⟩ := (remove_ok _ _ _ _ _).1 ex
    have hn := g (k != enrollment, .policy) (by simp [ordinaryGuards])
    have hk : enrollment ≠ k := by intro e; subst k; simp at hn
    by_cases hb : b = d <;> simp [after, put, hb, hk]
  | write a d k v ex =>
    have hk := Ne.symm k.property
    obtain ⟨_, rfl⟩ := (ordinary_ok _ _ _ _ _ _).1 ex
    by_cases hb : b = d <;> simp [after, put, hb, hk]

theorem reachable_enrollment {w w' : World State} (h : Reach Step w w') (b) :
    w'.fam.metadata b enrollment = w.fam.metadata b enrollment := by
  induction h with
  | refl => rfl
  | next _ s ih => exact (step_enrollment s b).trans ih

end Iroha.Isi.Registry.Metadata.Account
