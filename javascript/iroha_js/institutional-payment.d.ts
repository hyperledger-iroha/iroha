/** Exact frozen-definition execution expectation carried by separate institutional consent. */
export interface InstitutionalExecutionExpectationV1 {
  readonly bindings: readonly {readonly wire_id:string;readonly interface:string;readonly implementation:string}[];
  readonly services_profile:string;
  readonly kernel:string;
  readonly commitment_profile:string;
  readonly definitions:readonly string[];
  readonly exact_bindings:true;
}
/** Native exact financial terms. All u64 values are decimal strings; all hashes are 64 lowercase hex. */
export interface InstitutionalFeeTermsV1 {
  readonly schema_version:1;
  readonly network_id:string;
  readonly selector_definition_id:string;
  readonly selector_hash:string;
  readonly execution_expectation:InstitutionalExecutionExpectationV1;
  readonly account_id:string;
  readonly multisig_spec_hash:string;
  readonly source_asset_id:string;
  readonly destination_account_id:string;
  readonly principal_minor_units:string;
  readonly fee_source_asset_id:string;
  readonly fee_destination_asset_id:string;
  readonly pricing_policy_hash:string;
  readonly pricing_policy_revision:string;
  readonly billing_month_start_ms:string;
  readonly fee_minor_units:string;
  readonly expires_at_ms:string;
}
export interface ProposeInstitutionalPaymentV1 {readonly proposal_nonce:string;readonly terms:InstitutionalFeeTermsV1}
export interface ApproveInstitutionalPaymentV1 {readonly account_id:string;readonly proposal_id:string;readonly terms_hash:string}
export interface CancelInstitutionalPaymentV1 {readonly account_id:string;readonly proposal_id:string;readonly terms_hash:string}
export declare const INSTITUTIONAL_PAYMENT_INSTRUCTION_NAMES_V1: readonly ["ProposeInstitutionalPaymentV1","ApproveInstitutionalPaymentV1","CancelInstitutionalPaymentV1"];
export declare const INSTITUTIONAL_PAYMENT_INSTRUCTION_WIRE_IDS_V1: readonly ["iroha.institutional_fee.propose_payment.v1","iroha.institutional_fee.approve_payment.v1","iroha.institutional_fee.cancel_payment.v1"];
/** Low-level native wire construction; never verifies a quote or authorizes signing. */
export declare function buildProposeInstitutionalPaymentV1InstructionJson(payload:ProposeInstitutionalPaymentV1,networkPrefix:number):Readonly<{ProposeInstitutionalPaymentV1:ProposeInstitutionalPaymentV1}>;
/** Low-level native wire construction binding an independently retained original. */
export declare function buildApproveInstitutionalPaymentV1InstructionJson(payload:ApproveInstitutionalPaymentV1,networkPrefix:number):Readonly<{ApproveInstitutionalPaymentV1:ApproveInstitutionalPaymentV1}>;
/** Only executable under native multisig account quorum authority. */
export declare function buildCancelInstitutionalPaymentV1InstructionJson(payload:CancelInstitutionalPaymentV1,networkPrefix:number):Readonly<{CancelInstitutionalPaymentV1:CancelInstitutionalPaymentV1}>;
export declare function buildInstitutionalPaymentInstructionV1(name:"ProposeInstitutionalPaymentV1",payload:ProposeInstitutionalPaymentV1,networkPrefix:number):Readonly<{ProposeInstitutionalPaymentV1:ProposeInstitutionalPaymentV1}>;
export declare function buildInstitutionalPaymentInstructionV1(name:"ApproveInstitutionalPaymentV1",payload:ApproveInstitutionalPaymentV1,networkPrefix:number):Readonly<{ApproveInstitutionalPaymentV1:ApproveInstitutionalPaymentV1}>;
export declare function buildInstitutionalPaymentInstructionV1(name:"CancelInstitutionalPaymentV1",payload:CancelInstitutionalPaymentV1,networkPrefix:number):Readonly<{CancelInstitutionalPaymentV1:CancelInstitutionalPaymentV1}>;
