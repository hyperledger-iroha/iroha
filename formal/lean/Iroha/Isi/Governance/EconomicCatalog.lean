import Iroha.Isi.Governance.EconomicExec

/-! Each catalog entry fixes one constructor, including its payload type. The shared proofs
apply at that exact request. The Rust enum is independently enumerated by `isi_catalog.py`. -/

namespace Iroha.Isi.Governance.Economic

structure Header where
  signer : AccountId
  facility : Nat
  business : Nat
  operation : Nat
  mandate : Nat
  prior : Nat

def Header.request (h : Header) (action : Action) : Request :=
  ⟨h.signer, h.facility, h.business, h.operation, h.mandate, h.prior, action⟩

open Lean in
macro "economic_case " nm:ident label:str "(" arg:term "," make:term ")" "[" extra:str,* "]" :
    command => do
  let model := mkIdent (nm.getId ++ `exec)
  let ok := mkIdent (nm.getId ++ `ok_iff)
  let scope := mkIdent (nm.getId ++ `within)
  let auth := mkIdent (nm.getId ++ `authority)
  let inv := mkIdent (nm.getId ++ `recorded)
  let closed := mkIdent (nm.getId ++ `unqualified)
  let characterizationKind := mkIdent `characterization
  let effectsKind := mkIdent `effects
  let authorityKind := mkIdent `authority
  let invariantKind := mkIdent `invariant
  `(section
    def $model (e : Env) (h : Header) (x : $arg) : Prog State Unit :=
      execute e (h.request (($make : $arg → Action) x))
    theorem $ok (e : Env) (h : Header) (x : $arg) (w w' : World State) :
        ($model e h x).run w = .ok ((), w') ↔
          Accepted e (h.request (($make : $arg → Action) x)) w w' := ok_iff ..
    theorem $scope (e : Env) (h : Header) (x : $arg) : ($model e h x).Within allowed :=
      within e (h.request (($make : $arg → Action) x))
    theorem $auth {e h x w w'} (hs : ($model e h x).run w = .ok ((), w')) :
        Authorized e (h.request (($make : $arg → Action) x)) w.fam := authority hs
    theorem $inv {e h x w w'} (hs : ($model e h x).run w = .ok ((), w')) :
        Recorded (h.request (($make : $arg → Action) x)) w w' := recorded hs
    theorem $closed {e h x w w'} (hs : ($model e h x).run w = .ok ((), w'))
        (absent : e.qualification = none) :
        w.fam.receipts h.operation = some (h.request (($make : $arg → Action) x)) ∧ w' = w :=
      unqualified hs absent
    isi "iroha.governance.economics.execute.v1" / $label where
      rust := [
        "crates/iroha_data_model/src/isi/producer_finance.rs::pub fn operation(",
        "crates/iroha_data_model/src/governance/economics.rs::pub const MAX_OPERATION_BYTES:",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance/records.rs::pub(super) fn input<",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn attempt_error(",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::impl Execute for ExecuteEconomicOperationV1",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(crate) fn installed(",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance/records.rs::pub(super) fn request_id(",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance/records.rs::pub(super) fn replay(",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance/records.rs::pub(super) fn load<",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance/records.rs::pub(super) fn current(",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance/records.rs::pub(super) fn retained(",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance/records.rs::pub(super) fn publish(",
        "crates/iroha_core/src/governance/parliament_anonymous/qualification.rs::pub(crate) fn qualified_record(",
        "crates/iroha_core/src/governance/parliament_anonymous/qualification.rs::const OWNER:",
        "crates/iroha_core/src/governance/parliament_anonymous/qualification.rs::const RELEASE:",
        "crates/iroha_data_model/src/governance/anonymous_ballot/qualification.rs::pub const PARLIAMENT_BALLOT_QUALIFICATION_V1:",
        "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn registered(",
        "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_not_producer_custody(",
        $extra,*]
      model := $model
      $characterizationKind := [$ok]
      $effectsKind := [$scope]
      $authorityKind := [$auth, $closed]
      $invariantKind := [$inv]
    end)

economic_case CreateEconomicAttempt "CreateEconomicAttempt" (Motion, .createEconomicAttempt) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn proposal_receipt(",
  "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::pub(crate) fn create_economic_attempt(",
  "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::fn create_attempt(",
  "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::pub(crate) fn anonymous_pipeline_v1(",
  "crates/iroha_core/src/governance/parliament.rs::pub(crate) fn parliament_attempt_policy_v1(",
  "crates/iroha_core/src/governance/parliament.rs::const MONETARY_REQUIRED_BODIES_V1:",
  "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn qualified(",
  "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn admit(",
  "crates/iroha_core/src/governance/economic_authority.rs::fn head_matches(",
  "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn enact(",
  "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) struct ApprovedMandate",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(crate) fn enact(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::pub(crate) fn head(",
  "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn parliament_expected_head_v1(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/records.rs::pub(super) fn advance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn successor(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn register("]

economic_case FundAdministration "FundAdministration" (Unit, fun _ => .fundAdministration) [
  "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_producer_transfer(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn fund(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn admits("]

economic_case Apply "Apply" (Commitment, .apply) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn open(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn validate(",
  "crates/iroha_data_model/src/governance/economics/order.rs::pub fn validate("]

economic_case Quote "Quote" (Offer, .quote) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn accept_quote("]

economic_case Refuse "Refuse" (Nat, .refuse) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn accept_quote("]

economic_case Choose "Choose" (AccountId, .choose) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn reserve_until(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case Decline "Decline" (Unit, fun _ => .decline) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case Approve "Approve" (Nat × Nat, fun x => .approve x.1 x.2) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn selection(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn approvers"]

economic_case Subscribe "Subscribe" (Unit, fun _ => .subscribe) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn reserve_until(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn approvers"]

economic_case Reserve "Reserve" (Unit, fun _ => .reserve) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn reserve_until(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn reserve(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::fn schedule(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn encumbered("]

economic_case Deposit "Deposit" (Unit, fun _ => .deposit) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn withdrawn(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case Start "Start" (Unit, fun _ => .start) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn withdrawn(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case Inspect "Inspect" (Inspection, .inspect) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case Dispute "Dispute" (Nat × Nat, fun x => .dispute x.1 x.2) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case Resolve "Resolve" (Inspection, .resolve) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case Reconcile "Reconcile" (Nat × Finality × Nat, fun x => .reconcile x.1 x.2.1 x.2.2) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case Release "Release" (Nat, .release) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn withdrawn(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn draw(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case Expire "Expire" (Unit, fun _ => .expire) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn withdrawn(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn reserve_until(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn expire(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn forget_slot(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn discharge("]

economic_case Repay "Repay" (Nat, .repay) [
  "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_producer_burn(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn collect(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn discharge("]

economic_case PayFee "PayFee" (Unit, fun _ => .payFee) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case Workout "Workout" (Nat, .workout) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step("]

economic_case WriteOff "WriteOff" (Nat × Nat × Nat, fun x => .writeOff x.1 x.2.1 x.2.2) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn collect(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn discharge("]

economic_case Recover "Recover" (Nat × Nat, fun x => .recover x.1 x.2) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn order(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn check_entitlements(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn collect("]

economic_case Observe "Observe" (Observation, .observe) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn observe("]

economic_case Civic "Civic" (Nat, .civic) [
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::pub(super) fn prepare(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn account(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn validate(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::fn opening_balance(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/cash.rs::pub(super) fn execute(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/operations.rs::fn civic_leg(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/civic.rs::pub(super) fn apply(",
  "crates/iroha_core/src/governance/economic_participation.rs::pub fn apply(",
  "crates/iroha_core/src/governance/economic_participation/backing.rs::pub(super) fn sync_pulse(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/civic.rs::fn requires_admission(",
  "crates/iroha_core/src/smartcontracts/isi/producer_finance/civic.rs::pub(super) fn check("]

end Iroha.Isi.Governance.Economic
