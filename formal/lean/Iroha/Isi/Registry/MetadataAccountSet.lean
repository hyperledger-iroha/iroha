import Iroha.Isi.Registry.MetadataEnrollment

/-! Boxed account metadata, retail enrollment and governed application poll registration.
The combined step relation uses one shared account table for ordinary writes and removals. -/
namespace Iroha.Isi.Registry.Metadata.Retail

/-- Even a delegate allowed to modify metadata cannot enroll another signer. The only
persistent change is to the named poll. The ML-DSA owner also consumes its authorization. -/
theorem application_enrollment (a d v) {w w' : World State}
    (active : w.fam.polls.selected = true)
    (h : (exec a d ApplicationPoll.enrollment v).run w = .ok ((),w')) :
    a = d ∧ w.fam.polls.installed = true ∧ ApplicationPoll.authorized w.fam.polls = true ∧
    ∃ id b, ApplicationPoll.prepare w.fam.polls w.fam.retail.time d v = some (id,b) ∧
      w' = {w with fam := {w.fam with polls := {w.fam.polls with
        directEnrollment :=
          if w.fam.polls.mldsaOwner = some true then false else w.fam.polls.directEnrollment
        boards := put w.fam.polls.boards id (.value b)}}} := by
  obtain ⟨g, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  have distinct : ApplicationPoll.enrollment ≠ Account.enrollment := by decide
  have self := g (a == d, .policy) (by simp [guards, distinct, active])
  have installed := g (w.fam.polls.installed, .policy) (by simp [guards, distinct, active])
  have permitted := g (ApplicationPoll.authorized w.fam.polls, .policy)
    (by simp [guards, distinct, active])
  have prepared := g ((ApplicationPoll.prepare w.fam.polls w.fam.retail.time d v).isSome, .policy)
    (by simp [guards, distinct, active])
  refine ⟨by simpa using self, installed, permitted, ?_⟩
  cases hp : ApplicationPoll.prepare w.fam.polls w.fam.retail.time d v with
  | none => simp [hp] at prepared
  | some p =>
    rcases p with ⟨id,b⟩
    exact ⟨id,b,rfl, by simp [successor, distinct, active, ApplicationPoll.install, hp]⟩

/-- An unresolved owner cannot register. The ML-DSA owner requires the original signed
instruction and an eligible epoch, and its authorization cannot be reused. -/
theorem application_owner (a d v) {w w' : World State}
    (active : w.fam.polls.selected = true)
    (h : (exec a d ApplicationPoll.enrollment v).run w = .ok ((),w')) :
    w.fam.polls.mldsaOwner = some false ∨
      (w.fam.polls.mldsaOwner = some true ∧ w.fam.polls.directEnrollment = true ∧
       w.fam.polls.eligibleSchedule = true ∧ w'.fam.polls.directEnrollment = false) := by
  obtain ⟨_, _, permitted, id, b, _, rfl⟩ := application_enrollment a d v active h
  cases owner : w.fam.polls.mldsaOwner with
  | none => simp [ApplicationPoll.authorized, owner] at permitted
  | some required =>
    cases required
    · exact Or.inl rfl
    · simp [ApplicationPoll.authorized, owner] at permitted
      exact Or.inr ⟨rfl, permitted.1, permitted.2, rfl⟩

/-- An inactive selection leaves the application key on the ordinary metadata path. -/
theorem inactive_application_key (a d v) (w w' : World State) (inactive : w.fam.polls.selected = false) :
    (exec a d ApplicationPoll.enrollment v).run w = .ok ((),w') ↔
    (∀ g ∈ Account.ordinaryGuards (project w) a d ApplicationPoll.enrollment (some v), g.1 = true) ∧
    w' = {w with fam := {w.fam with base := Account.after w.fam.base d ApplicationPoll.enrollment (some v)}} := by
  have distinct : ApplicationPoll.enrollment ≠ Account.enrollment := by decide
  rw [ok_iff]
  simp [guards, successor, distinct, inactive]

theorem preserves_record (a d k v) {w w' : World State}
    (h : (exec a d k v).run w = .ok ((),w')) (key : Nat) (r : Record)
    (old : w.fam.retail.records key = .value r) : w'.fam.retail.records key = .value r := by
  obtain ⟨_, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  by_cases ordinary : k ≠ Account.enrollment
  · rw [successor, if_neg ordinary]
    split <;> exact old
  have same : k = Account.enrollment := Classical.byContradiction ordinary
  subst k
  by_cases hit : key = w.fam.retail.codec.accountDigest d
  · have stored : saved w.fam.retail d = .value r := by simpa [saved, hit] using old
    simpa [successor, afterEnroll, stored, Cell.read] using old
  · simp only [successor, afterEnroll]
    split <;> try exact old
    split <;> try exact old
    split <;> try exact old
    by_cases held : (w.fam.retail.heads (walletKey w.fam.retail d)).present = true <;>
      simpa only [afterNew, held, Bool.false_eq_true, put, hit, ↓reduceIte] using old

theorem checks_passed {σ : Type} (e : Err) (g : Guards) (w : World σ) :
    (checks ((true, e) :: g)).run w = (checks g).run w := by
  simp [checks]

/-- Guards that share one error refuse with that error once any of them fails, whatever follows. -/
theorem checks_refuse {σ : Type} {e : Err} (g rest : Guards) (w : World σ)
    (same : ∀ p ∈ g, p.2 = e) (fails : ∃ p ∈ g, p.1 = false) :
    (checks (g ++ rest)).run w = .error e := by
  induction g with
  | nil => simp at fails
  | cons p ps ih =>
    obtain ⟨passed, reason⟩ := p
    have here : reason = e := same (passed, reason) (by simp)
    cases passed with
    | false => simp [checks, here]
    | true =>
      have later : ∃ p ∈ ps, p.1 = false := by
        obtain ⟨q, hq, hf⟩ := fails
        rcases List.mem_cons.1 hq with rfl | hq
        · simp at hf
        · exact ⟨q, hq, hf⟩
      rw [List.cons_append, checks_passed]
      exact ih (fun p hp => same p (List.mem_cons_of_mem _ hp)) later

/-- The native checks refuse every enrollment signed by an account that is not an issuer for the
wallet's primary alias domain, whatever ordinary metadata authority that account holds. -/
theorem wrong_issuer_refused (w : World State) (a d : AccountId) (v : String)
    (denied : (issuerDomain w.fam.retail d).any (isIssuer w.fam.retail w.authz a) = false) :
    (exec a d Account.enrollment v).run w = .error .policy := by
  let s := w.fam.retail
  let refusals : Guards :=
    [(s.codec.boolValue v == some true, .policy), (!s.retired (s.codec.accountDigest d), .policy),
     (a != d, .policy), (w.ledger.account d, .policy),
     ((s.labels d).bind Alias.domain |>.isSome, .policy), ((issuerDomain s d).isSome, .policy),
     (w.ledger.account a, .policy), ((issuerDomain s d).any (isIssuer s w.authz a), .policy)]
  let later : Guards :=
    (w.ledger.account d, .notFound) :: ((saved s d).decodable, .malformed) :: enrollChecks w d
  have parts : guards w a d Account.enrollment v =
      (true, .unauthorized) :: (refusals ++ later) := by
    simp [guards, Account.admission, Account.multisig, Account.enrollment, initGuards,
      issuerGuards, refusals, later, s]
  have refused : (checks (guards w a d Account.enrollment v)).run w = .error .policy := by
    rw [parts, checks_passed]
    exact checks_refuse refusals later w (by simp [refusals])
      ⟨((issuerDomain w.fam.retail d).any (isIssuer w.fam.retail w.authz a), .policy),
        by simp [refusals, s], denied⟩
  simp [exec, update, refused]

/-- The registration token for the wallet's primary alias domain is the only capability that the
admission and issuer guards of an enrollment ask for. -/
theorem issuer_token_authorized (w : World State) (a d : AccountId) (domain : Nat)
    (separate : a ≠ d) (existsA : w.ledger.account a = true) (existsD : w.ledger.account d = true)
    (primary : issuerDomain w.fam.retail d = some domain)
    (token : w.authz.direct a = [⟨"CanRegisterAccount", [domain]⟩]) :
    ∀ g ∈ Account.admission (project w) a d Account.enrollment true ++ issuerGuards w a d,
      g.1 = true := by
  have labelled : ((w.fam.retail.labels d).bind Alias.domain).isSome = true := by
    cases hl : w.fam.retail.labels d with
    | none => simp [issuerDomain, hl] at primary
    | some label =>
      cases hn : label.domain with
      | none => simp [issuerDomain, hl, hn] at primary
      | some name => simp [hn]
  have issuer : isIssuer w.fam.retail w.authz a domain = true := by simp [isIssuer, token]
  intro g hg
  rcases List.mem_append.1 hg with hg | hg
  · exact Account.issuer_enrollment_admitted (project w) a d g hg
  · simp only [issuerGuards, List.mem_cons, List.not_mem_nil, or_false] at hg
    rcases hg with rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
      first | exact labelled | simp [separate, existsA, existsD, primary, issuer]

/-- An issuer whose only capability is that token enrolls the wallet as soon as the remaining
native enrollment checks pass. No metadata permission is needed. -/
theorem issuer_token_enrolls (w : World State) (a d : AccountId) (domain : Nat) (v : String)
    (separate : a ≠ d) (existsA : w.ledger.account a = true) (existsD : w.ledger.account d = true)
    (primary : issuerDomain w.fam.retail d = some domain)
    (token : w.authz.direct a = [⟨"CanRegisterAccount", [domain]⟩])
    (enabled : (w.fam.retail.codec.boolValue v == some true) = true)
    (active : w.fam.retail.retired (w.fam.retail.codec.accountDigest d) = false)
    (readable : (saved w.fam.retail d).decodable = true)
    (remaining : ∀ g ∈ enrollChecks w d, g.1 = true) :
    (exec a d Account.enrollment v).run w = .ok ((), {w with fam := afterEnroll w d}) := by
  have allowed := issuer_token_authorized w a d domain separate existsA existsD primary token
  refine (ok_iff _ _ _ _ _ _).2 ⟨?_, by simp [successor]⟩
  intro g hg
  rw [guards, if_pos rfl] at hg
  rcases List.mem_append.1 hg with hg | hg
  · rcases List.mem_append.1 hg with hg | hg
    · exact allowed g (List.mem_append_left _ hg)
    · simp only [initGuards] at hg
      rcases List.mem_append.1 hg with hg | hg
      · rcases List.mem_append.1 hg with hg | hg
        · simp only [List.mem_cons, List.not_mem_nil, or_false] at hg
          rcases hg with rfl | rfl
          · exact enabled
          · simp [active]
        · exact allowed g (List.mem_append_right _ hg)
      · rw [List.mem_singleton] at hg
        subst hg
        exact readable
  · exact remaining g hg

def erase (a d : AccountId) (k : String) : Prog State Unit :=
  update (fun w => Account.ordinaryGuards (project w) a d k none)
    (fun w => {w.fam with base := Account.after w.fam.base d k none})

/-- The projected removal leaves both native enrollment tables untouched. -/
theorem erase_eq (a d k) (w w' : World State) : (erase a d k).run w = .ok ((),w') ↔
    (Account.remove a d k).run (project w) = .ok ((),project w') ∧
    w'.fam.retail = w.fam.retail ∧ w'.fam.polls = w.fam.polls := by
  rw [Account.remove_ok]
  unfold erase
  rw [update_ok]
  constructor
  · rintro ⟨g, rfl⟩
    exact ⟨⟨g,rfl⟩,rfl,rfl⟩
  · rintro ⟨⟨g,hp⟩,hr,hb⟩
    refine ⟨g,?_⟩
    cases w with | mk l z s =>
      cases w' with | mk l' z' s' =>
        cases s with | mk b t p =>
          cases s' with | mk b' t' p' =>
            simp only [project, World.mk.injEq] at hp
            obtain ⟨rfl,rfl,rfl⟩ := hp
            cases hr
            cases hb
            rfl

inductive Step : World State → World State → Prop
  | set (a d k v) (h : (exec a d k v).run w = .ok ((),w')) : Step w w'
  | remove (a d k) (h : (erase a d k).run w = .ok ((),w')) : Step w w'

/-- Every pre-existing decodable enrollment record is retained in every account metadata history,
including repeated enrollment, ordinary writes, and removals. -/
theorem reachable_records {w w' : World State} (h : Reach Step w w') (key : Nat) (r : Record)
    (old : w.fam.retail.records key = .value r) : w'.fam.retail.records key = .value r := by
  induction h with
  | refl => exact old
  | next _ hs ih =>
    cases hs with
    | set a d k v ex => exact preserves_record a d k v ex key r ih
    | remove a d k ex => simpa [((erase_eq _ _ _ _ _).1 ex).2.1] using ih

isi "iroha.set_key_value" / "Account" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for SetKeyValue<Account>",
    "crates/iroha_core/src/governance/application_poll.rs::pub(crate) const ENROLL:",
    "crates/iroha_core/src/governance/application_poll.rs::const PREFIX:",
    "crates/iroha_core/src/governance/application_poll.rs::const LIMIT:",
    "crates/iroha_core/src/governance/application_poll.rs::const MAX_STORED_POLL_BYTES:",
    "crates/iroha_core/src/governance/application_poll.rs::pub(crate) fn selected(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub fn application_polls_enabled(",
    "crates/iroha_core/src/governance/application_poll.rs::fn available(",
    "crates/iroha_core/src/tx.rs::pub(crate) fn anonymous_ballot_entrypoint_installed(",
    "crates/iroha_core/src/runtime.rs::pub(crate) fn parliament_anonymous_installed(",
    "crates/iroha_core/src/governance/application_poll.rs::fn key(",
    "crates/iroha_core/src/governance/application_poll.rs::fn decode(",
    "crates/iroha_core/src/governance/application_poll.rs::fn encode(",
    "crates/iroha_core/src/governance/application_poll.rs::fn register(",
    "crates/iroha_core/src/governance/application_poll.rs::fn registration(",
    "crates/iroha_core/src/governance/application_poll.rs::pub(crate) fn enroll(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn mldsa_poll_owner(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::pub(super) fn required(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::pub(crate) fn direct_enrollment(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::fn eligible_epoch(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::pub(super) fn eligible_schedule(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_account_metadata(",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn extract_account_metadata_target(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn is_reserved_multisig_metadata_key(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn enroll(",
    "crates/iroha_core/src/retail_fee.rs::fn world_read_error(",
    "crates/iroha_core/src/retail_fee.rs::fn invalid(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn ensure_not_rekeyed(",
    "crates/iroha_core/src/retail_fee.rs::pub fn is_account_issuer_for_primary_alias(",
    "crates/iroha_data_model/src/account/rekey.rs::pub fn domain_id(",
    "crates/iroha_core/src/retail_fee.rs::pub fn account_state(",
    "crates/iroha_data_model/src/parameter/custom/collection.rs::pub fn get_by_name(",
    "crates/iroha_core/src/retail_fee.rs::fn registry(",
    "crates/iroha_core/src/retail_fee.rs::pub fn policy_at(",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeePolicyRegistryV1 {",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeePolicyV1 {",
    "crates/iroha_data_model/src/validation_fee.rs::fn validate_registry_entry_authorization(",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeeParliamentAuthorizationV1 {",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeeTreasuryPayoutBindingV1 {",
    "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeePayoutPolicyRegistryV1 {",
    "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeePayoutPolicyEntryV1 {",
    "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeeRewardCustodyV1 {",
    "crates/iroha_data_model/src/validation_fee/retail.rs::impl RetailFeeScheduleV1 {",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn validate_retail_activation(",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn honiara_month_bounds(",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn enroll(account_id: AccountId,",
    "crates/iroha_core/src/retail_fee.rs::fn stored_balance(",
    "crates/iroha_core/src/retail_fee.rs::pub fn write_account(",
    "crates/iroha_core/src/retail_fee/reward_history.rs::pub(super) fn update(",
    "crates/iroha_core/src/retail_fee/reward_history.rs::pub fn ensure_reward_history_open(",
    "crates/iroha_core/src/retail_fee.rs::pub fn receipt_wallet_id(",
    "crates/iroha_core/src/retail_fee.rs::pub fn receipt_head(",
    "crates/iroha_core/src/retail_fee.rs::fn initialize_receipt_head(",
    "crates/iroha_core/src/retail_fee.rs::fn write_receipt_head(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::pub fn update_receipt_head_tree(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn update(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn store_branch(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn read_branch(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn expand("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [preserves_record, already_enrolled]
  property := [first_enrollment, wrong_issuer_refused, issuer_token_enrolls,
    application_enrollment, application_owner, inactive_application_key]

end Iroha.Isi.Registry.Metadata.Retail
