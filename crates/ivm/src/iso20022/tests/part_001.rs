use ed25519_dalek::SigningKey;
use norito::codec::{Decode, Encode};

use super::{
    norito_schemas::{Colr012, Linkage, Sese023, Sese025},
    *,
};

// Helper to reset the thread-local between tests.
fn reset() {
    MESSAGE_STACK.with(|m| m.borrow_mut().clear());
}

fn populate_pacs008_minimal() {
    msg_set("MsgId", b"1");
    msg_set("IntrBkSttlmCcy", b"USD");
    msg_set("IntrBkSttlmAmt", b"100");
    msg_set("IntrBkSttlmDt", b"2024-01-01");
    msg_set("DbtrAcct", b"GB82WEST12345698765432");
    msg_set("CdtrAcct", b"GB33BUKB20201555555555");
    msg_set("DbtrAgt", b"DEUTDEFF");
    msg_set("CdtrAgt", b"DEUTDEFF");
}

fn populate_camt053_minimal() {
    msg_set("Stmt/Id", b"1");
    msg_set("Stmt/Acct/Id", b"GB82WEST12345698765432");
    msg_set("Stmt/Acct/Ccy", b"USD");
    msg_set("Stmt/Bal[0]/Amt", b"100");
    msg_set("Stmt/Bal[0]/Ccy", b"USD");
    msg_set("Stmt/Bal[0]/Cd", b"CRDT");
}

fn populate_camt052_minimal() {
    msg_set("Rpt/Id", b"RPT1");
    msg_set("Rpt/CreDtTm", b"2024-01-01T00:00:00Z");
    msg_set("Rpt/Acct/Id", b"GB82WEST12345698765432");
    msg_set("Rpt/Acct/Ccy", b"USD");
    msg_add("Rpt/Ntry");
    msg_set("Rpt/Ntry[0]/Amt", b"100.00");
    msg_set("Rpt/Ntry[0]/CdtDbtInd", b"CRDT");
    msg_set("Rpt/Ntry[0]/BookgDt", b"2024-01-01");
}

fn populate_pain001_minimal() {
    msg_set("GrpHdr/MsgId", b"MSG-1");
    msg_set("GrpHdr/CreDtTm", b"2024-01-01T10:00:00Z");
    msg_set("GrpHdr/NbOfTxs", b"1");
    msg_set("GrpHdr/InitgPty/Nm", b"Initiator");
    msg_add("PmtInf");
    msg_set("PmtInf[0]/PmtInfId", b"PMT1");
    msg_set("PmtInf[0]/ReqdExctnDt", b"2024-01-02");
    msg_set("PmtInf[0]/DbtrAcct/Id", b"GB82WEST12345698765432");
    msg_add("PmtInf[0]/CdtTrfTxInf");
    msg_set("PmtInf[0]/CdtTrfTxInf[0]/Amt", b"100");
    msg_set("PmtInf[0]/CdtTrfTxInf[0]/Ccy", b"USD");
    msg_set(
        "PmtInf[0]/CdtTrfTxInf[0]/CdtrAcct/Id",
        b"GB33BUKB20201555555555",
    );
    msg_set("PmtInf[0]/CdtTrfTxInf[0]/CdtrAgt", b"DEUTDEFF");
    msg_set("PmtInf[0]/CdtTrfTxInf[0]/EndToEndId", b"E2E1");
}

fn populate_pacs009_minimal() {
    msg_set("BizMsgIdr", b"BMSG1");
    msg_set("MsgDefIdr", b"pacs.009.001.10");
    msg_set("CreDtTm", b"2024-01-01T12:00:00Z");
    msg_set("IntrBkSttlmAmt", b"5000");
    msg_set("IntrBkSttlmCcy", b"USD");
    msg_set("IntrBkSttlmDt", b"2024-01-03");
    msg_set("InstgAgt", b"DEUTDEFF");
    msg_set("InstdAgt", b"MARKDEFF");
    msg_set("DbtrAcct", b"GB82WEST12345698765432");
    msg_set("CdtrAcct", b"GB33BUKB20201555555555");
}

fn populate_head001_minimal() {
    msg_set("AppHdr/BizMsgIdr", b"HDR-123");
    msg_set("AppHdr/MsgDefIdr", b"pacs.008.001.08");
    msg_set("AppHdr/CreDt", b"2025-01-01T12:00:00Z");
    msg_set("AppHdr/Fr/FIId/FinInstnId/BICFI", b"DEUTDEFF");
    msg_set("AppHdr/To/FIId/FinInstnId/ClrSysMmbId/MmbId", b"123456");
}

fn populate_pacs004_minimal() {
    msg_set("MsgId", b"RTRN1");
    msg_set("CreDtTm", b"2024-01-05T10:00:00Z");
    msg_set("OrgnlGrpInf/OrgnlMsgId", b"ORIG1");
    msg_add("TxInf");
    msg_set("TxInf[0]/OrgnlInstrId", b"INST1");
    msg_set("TxInf[0]/RtrdInstdAmt", b"100.00");
    msg_set("TxInf[0]/RtrdInstdAmtCcy", b"USD");
}

fn populate_pacs028_minimal() {
    msg_set("MsgId", b"REQ1");
    msg_set("CreDtTm", b"2024-01-06T09:30:00Z");
    msg_set("OrgnlGrpInf/OrgnlMsgId", b"ORIG1");
}

fn populate_pacs029_minimal() {
    msg_set("MsgId", b"STAT1");
    msg_set("CreDtTm", b"2024-01-06T09:45:00Z");
    msg_set("OrgnlGrpInf/OrgnlMsgId", b"ORIG1");
    msg_add("TxInfAndSts");
    msg_set("TxInfAndSts[0]/TxSts", b"ACSP");
}

fn populate_pain002_minimal() {
    msg_set("GrpHdr/MsgId", b"PAINSTAT1");
    msg_set("GrpHdr/CreDtTm", b"2024-01-07T08:00:00Z");
    msg_set("OrgnlGrpInfAndSts/OrgnlMsgId", b"PAIN1");
    msg_set("OrgnlGrpInfAndSts/GrpSts", b"ACSP");
}

fn populate_pacs007_minimal() {
    msg_set("MsgId", b"CXL1");
    msg_set("CreDtTm", b"2024-01-02T09:30:00Z");
    msg_set("OrgnlGrpInf/OrgnlMsgId", b"ORIG1");
    msg_add("TxInf");
    msg_set("TxInf[0]/OrgnlInstrId", b"INST1");
    msg_set("TxInf[0]/OrgnlEndToEndId", b"E2E1");
    msg_set("TxInf[0]/OrgnlTxId", b"TX1");
    msg_set("TxInf[0]/CxlRsnInf/Rsn/Cd", b"RR01");
}

fn populate_camt056_minimal() {
    msg_set("Assgnmt/Id", b"CXL2");
    msg_set("Assgnmt/CreDtTm", b"2024-01-03T11:15:00Z");
    msg_set("Undrlyg/TxInf/OrgnlGrpInf/OrgnlMsgId", b"ORIG2");
    msg_set("Undrlyg/TxInf/OrgnlInstrId", b"INST2");
    msg_set("Undrlyg/TxInf/OrgnlEndToEndId", b"E2E2");
    msg_set("Undrlyg/TxInf/OrgnlTxId", b"TX2");
    msg_set("Undrlyg/TxInf/CxlRsnInf/Rsn/Cd", b"RC01");
}

fn populate_sese023_minimal() {
    msg_set("TxId", b"DVP-SETTLEMENT-1");
    msg_set("SttlmDt", b"2024-01-02");
    msg_set("SttlmTpAndAddtlParams/SctiesMvmntTp", b"DELI");
    msg_set("SttlmTpAndAddtlParams/Pmt", b"APMT");
    msg_set("SctiesLeg/FinInstrmId", b"US0378331005");
    msg_set("SctiesLeg/Qty", b"1000");
    msg_set("CashLeg/Amt", b"1050000");
    msg_set("CashLeg/Ccy", b"USD");
    msg_set("DlvrgSttlmPties/Pty/Bic", b"DEUTDEFF");
    msg_set("DlvrgSttlmPties/Acct", b"DLVRY-ACC");
    msg_set("RcvgSttlmPties/Pty/Bic", b"MARKDEFF");
    msg_set("RcvgSttlmPties/Acct", b"RCVG-ACC");
    msg_set("Plan/ExecutionOrder", b"DELIVERY_THEN_PAYMENT");
    msg_set("Plan/Atomicity", b"ALL_OR_NOTHING");
}

fn populate_sese025_minimal() {
    msg_set("TxId", b"DVP-SETTLEMENT-1");
    msg_set("SttlmDt", b"2024-01-02");
    msg_set("SttlmTpAndAddtlParams/SctiesMvmntTp", b"DELI");
    msg_set("SttlmTpAndAddtlParams/Pmt", b"APMT");
    msg_set("ConfSts", b"ACCP");
    msg_set("SttlmQty", b"1000");
    msg_set("SttlmAmt", b"1050000");
    msg_set("SttlmCcy", b"USD");
    msg_set("Plan/ExecutionOrder", b"DELIVERY_THEN_PAYMENT");
    msg_set("Plan/Atomicity", b"ALL_OR_NOTHING");
    msg_set("RsnCd", b"SETTLED");
}

fn populate_colr012_minimal() {
    msg_set("TxId", b"COLLATERAL-EXCHANGE-1");
    msg_set("OblgtnId", b"REPO-DAILY-1");
    msg_set("Substitution/OriginalAmt", b"1000000");
    msg_set("Substitution/OriginalCcy", b"USD");
    msg_set("Substitution/SubstituteAmt", b"1005000");
    msg_set("Substitution/SubstituteCcy", b"USD");
    msg_set("Substitution/EffectiveDt", b"2024-01-05");
    msg_set("Substitution/Type", b"FULL");
    msg_set("Substitution/ReasonCd", b"HAIRCUT");
}

const PACS002_FIXTURE: &str = include_str!(r"../../../../../fixtures/iso20022/pacs002_fixture.xml");
const PACS004_FIXTURE: &str = include_str!(r"../../../../../fixtures/iso20022/pacs004_fixture.xml");
const CAMT056_FIXTURE: &str = include_str!(r"../../../../../fixtures/iso20022/camt056_fixture.xml");
const CAMT056_001_09_FIXTURE: &str =
    include_str!(r"../../../../../fixtures/iso20022/camt056_001_09_fixture.xml");
const SESE023_FIXTURE: &str = include_str!(r"../../../../../fixtures/iso20022/sese023_fixture.xml");
const SESE024_FIXTURE: &str = include_str!(r"../../../../../fixtures/iso20022/sese024_fixture.xml");
const SESE025_FIXTURE: &str = include_str!(r"../../../../../fixtures/iso20022/sese025_fixture.xml");
const COLR007_FIXTURE: &str = include_str!(r"../../../../../fixtures/iso20022/colr007_fixture.xml");
const COLR012_FIXTURE: &str = include_str!(r"../../../../../fixtures/iso20022/colr012_fixture.xml");

fn expected_sese023_schema() -> Sese023 {
    Sese023 {
        tx_id: "DVP-FIXTURE-1".to_owned(),
        settlement_date: "2024-02-02".to_owned(),
        movement_type: "DELI".to_owned(),
        payment_type: "APMT".to_owned(),
        fin_instr_id: "US0378331005".to_owned(),
        quantity: "500".to_owned(),
        cash_amount: "1050000".to_owned(),
        cash_currency: "USD".to_owned(),
        delivering_party_bic: "DEUTDEFF".to_owned(),
        delivering_account: "DLVRY-ACC".to_owned(),
        receiving_party_bic: "MARKDEFF".to_owned(),
        receiving_account: "RCVG-ACC".to_owned(),
        execution_order: "DELIVERY_THEN_PAYMENT".to_owned(),
        atomicity: "ALL_OR_NOTHING".to_owned(),
        settlement_condition: Some("NOMC".to_owned()),
        partial_settlement_indicator: Some("NPAR".to_owned()),
        hold_indicator: Some(true),
        venue_mic: Some("XNAS".to_owned()),
        linkages: vec![
            Linkage {
                relation: "WITH".to_owned(),
                reference: "SUBST-PAIR-B".to_owned(),
            },
            Linkage {
                relation: "BEFO".to_owned(),
                reference: "PACS009-CLS".to_owned(),
            },
        ],
        securities_metadata: Some(r#"{"note":"delivery"}"#.to_owned()),
        cash_metadata: Some(r#"{"note":"cash"}"#.to_owned()),
    }
}

fn expected_sese025_schema() -> Sese025 {
    Sese025 {
        tx_id: "PVP-FIXTURE-1".to_owned(),
        settlement_date: "2024-03-01".to_owned(),
        movement_type: "RECE".to_owned(),
        payment_type: "APMT".to_owned(),
        confirmation_status: "ACCP".to_owned(),
        settlement_quantity: "250000".to_owned(),
        settlement_amount: "100000".to_owned(),
        settlement_currency: "USD".to_owned(),
        security_id: Some("US0378331005".to_owned()),
        security_quantity: Some("500".to_owned()),
        delivering_party_bic: Some("DEUTDEFF".to_owned()),
        delivering_account: Some("DLVRY-ACC".to_owned()),
        receiving_party_bic: Some("MARKDEFF".to_owned()),
        receiving_account: Some("RCVG-ACC".to_owned()),
        execution_order: "PAYMENT_THEN_DELIVERY".to_owned(),
        atomicity: "COMMIT_SECOND_LEG".to_owned(),
        hold_indicator: Some(false),
        partial_settlement_indicator: Some("NPAR".to_owned()),
        settlement_condition: Some("NOMC".to_owned()),
        venue_mic: None,
        reason_code: Some("MATCHED".to_owned()),
        additional_info: Some(r#"{"counter_ccy":"EUR"}"#.to_owned()),
    }
}

fn expected_colr012_schema() -> Colr012 {
    Colr012 {
        tx_id: "COLR-FIXTURE-1".to_owned(),
        obligation_id: "REPO-123".to_owned(),
        original_amount: "1000000".to_owned(),
        original_currency: "USD".to_owned(),
        substitute_amount: "1002000".to_owned(),
        substitute_currency: "USD".to_owned(),
        haircut: Some("50".to_owned()),
        effective_date: "2024-04-05".to_owned(),
        substitution_type: "PARTIAL".to_owned(),
        original_fin_instr_id: Some("US0378331005".to_owned()),
        substitute_fin_instr_id: Some("US5949181045".to_owned()),
        reason_code: Some("MARGIN".to_owned()),
    }
}

const GENERATED_MD: &str = include_str!(r"../../../../../generatediso20022.md");

const SAMPLE_PACS008_XML: &str =
    include_str!(r"../../../../../fixtures/iso20022/ivm_samples/pacs008.xml");

const SAMPLE_PACS004_XML: &str =
    include_str!(r"../../../../../fixtures/iso20022/ivm_samples/pacs004.xml");

const SAMPLE_PACS009_XML: &str =
    include_str!(r"../../../../../fixtures/iso20022/ivm_samples/pacs009.xml");

const SAMPLE_PACS009_ENVELOPE_XML: &str =
    include_str!(r"../../../../../fixtures/iso20022/ivm_samples/pacs009_envelope.xml");

const SAMPLE_PACS002_STATUS_XML: &str =
    include_str!(r"../../../../../fixtures/iso20022/ivm_samples/pacs002_status.xml");

const SAMPLE_PACS002_AUTH_XML: &str =
    include_str!(r"../../../../../fixtures/iso20022/ivm_samples/pacs002_auth.xml");

const SAMPLE_CAMT052_XML: &str =
    include_str!(r"../../../../../fixtures/iso20022/ivm_samples/camt052.xml");

const SAMPLE_CAMT056_XML: &str =
    include_str!(r"../../../../../fixtures/iso20022/ivm_samples/camt056.xml");

fn assert_validated(message_type: &str, xml: &str) {
    reset();
    msg_parse(message_type, xml.as_bytes())
        .unwrap_or_else(|err| panic!("parse {message_type} sample: {err:?}"));
    let valid = msg_validate();
    let failure = take_validation_failure();
    assert!(valid, "validation failed: {failure:?}");
}

fn generated_sample(message_marker: &str) -> String {
    let needle = format!("<!-- {message_marker} -->");
    let all = GENERATED_MD;
    let marker_pos = all
        .find(&needle)
        .unwrap_or_else(|| panic!("marker not found: {message_marker}"));
    let before = &all[..marker_pos];
    let start_fence = before
        .rfind("```xml")
        .unwrap_or_else(|| panic!("xml fence missing for {message_marker}"));
    let after_fence = &all[start_fence + "```xml".len()..];
    let end = after_fence
        .find("```")
        .unwrap_or_else(|| panic!("closing fence missing for {message_marker}"));
    after_fence[..end].trim().to_owned()
}

#[test]
fn msg_create_and_validate() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    assert!(msg_validate());
}

#[test]
fn pacs008_requires_creditor_agent() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    msg_remove("CdtrAgt");
    assert!(!msg_validate());
}

#[test]
fn pacs008_requires_debtor_account() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    msg_remove("DbtrAcct");
    assert!(!msg_validate());
}

#[test]
fn msg_validate_rejects_non_numeric_amount() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    msg_set("IntrBkSttlmAmt", b"not-a-number");
    assert!(!msg_validate());
}

#[test]
fn msg_validate_rejects_invalid_iban() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    msg_set("DbtrAcct", b"GB82WEST12345698765433");
    assert!(!msg_validate());
}

#[test]
fn take_validation_error_reports_identifier_failure() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    msg_set("IntrBkSttlmCcy", b"ZZZ");
    assert!(!msg_validate());
    let err = take_validation_error().expect("validation error captured");
    match err {
        MsgError::InvalidIdentifier { field, kind } => {
            assert_eq!(field, "IntrBkSttlmCcy");
            assert_eq!(kind, IdentifierKind::Currency);
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(take_validation_error().is_none(), "error should be drained");
}

#[test]
fn msg_validate_accepts_valid_iban() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    assert!(msg_validate());
}

#[test]
fn pacs008_validates_proxy_identifiers() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    msg_set("DbtrAcct/Prxy/Id", b"1233214568521");
    msg_set("DbtrAcct/Prxy/Tp/Cd", b"2100");
    msg_set("CdtrAcct/Prxy/Id", b"4210118604441");
    assert!(
        msg_validate(),
        "proxy identifiers should validate when populated alongside IBANs"
    );
    assert_eq!(
        msg_get("DbtrAcct/Prxy/Id").as_deref(),
        Some(&b"1233214568521"[..])
    );
}

#[test]
fn pacs008_rejects_empty_proxy_identifier() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    msg_set("DbtrAcct/Prxy/Id", b"");
    assert!(!msg_validate(), "empty proxy ids must fail validation");
    let failure = take_validation_failure().expect("validation failure captured");
    match failure {
        ValidationFailure::InvalidField { field, reason } => {
            assert_eq!(field, "DbtrAcct/Prxy/Id");
            assert!(matches!(reason, InvalidReason::Empty));
        }
        other => panic!("unexpected validation failure: {other:?}"),
    }
}

#[test]
fn head001_requires_core_fields() {
    reset();
    msg_create("head.001.001.03");
    populate_head001_minimal();
    assert!(msg_validate(), "baseline header should validate");

    msg_remove("AppHdr/CreDt");
    assert!(!msg_validate(), "missing CreDt must fail validation");
    let err = take_validation_error().expect("validation error captured");
    match err {
        MsgError::MissingField(field) => assert_eq!(field, "AppHdr/CreDt"),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn msg_validate_rejects_invalid_bic() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    msg_set("DbtrAgt", b"deutdeff");
    assert!(!msg_validate());
}

#[test]
fn msg_validate_accepts_valid_bic() {
    reset();
    msg_create("pacs.008");
    populate_pacs008_minimal();
    assert!(msg_validate());
}

#[test]
fn msg_validate_rejects_invalid_isin() {
    reset();
    msg_create("sese.023");
    populate_sese023_minimal();
    msg_set("SctiesLeg/FinInstrmId", b"INVALID123456");
    assert!(!msg_validate());
}

#[test]
fn msg_validate_accepts_cusip_instrument() {
    reset();
    msg_create("sese.023");
    populate_sese023_minimal();
    msg_set("SctiesLeg/FinInstrmId", b"037833100");
    assert!(msg_validate());
}

#[test]
fn parse_message_reports_invalid_instrument() {
    reset();
    msg_create("sese.023");
    populate_sese023_minimal();
    msg_set("SctiesLeg/FinInstrmId", b"BADSIGN");
    let xml = msg_serialize("XML").expect("serialize");
    let err = parse_message("sese.023", &xml).expect_err("validation should fail");
    assert!(matches!(
        err,
        MsgError::InvalidInstrument { field } if field == "SctiesLeg/FinInstrmId"
    ));
}

#[test]
fn validate_identifier_helpers() {
    assert!(validate_identifier(IdentifierKind::Isin, "US0378331005"));
    assert!(!validate_identifier(IdentifierKind::Isin, "US0378331004"));

    assert!(validate_identifier(IdentifierKind::Cusip, "037833100"));
    assert!(!validate_identifier(IdentifierKind::Cusip, "03783310X"));

    assert!(validate_identifier(
        IdentifierKind::Lei,
        "5493001KJTIIGC8Y1R12"
    ));
    assert!(!validate_identifier(
        IdentifierKind::Lei,
        "5493001KJTIIGC8Y1R13"
    ));

    assert!(validate_identifier(IdentifierKind::Bic, "DEUTDEFF"));
    assert!(!validate_identifier(IdentifierKind::Bic, "deutDEFF"));

    assert!(validate_identifier(IdentifierKind::Mic, "XNAS"));
    assert!(!validate_identifier(IdentifierKind::Mic, "1NAS"));

    assert!(validate_identifier(
        IdentifierKind::Iban,
        "GB82WEST12345698765432"
    ));
    assert!(!validate_identifier(
        IdentifierKind::Iban,
        "GB82WEST12345698765433"
    ));
    assert!(validate_identifier(
        IdentifierKind::Iban,
        "de89370400440532013000"
    ));
    assert!(validate_identifier(IdentifierKind::Iban, "NO9386011117947"));
    assert!(!validate_identifier(
        IdentifierKind::Iban,
        "GB82WEST1234569876543"
    ));
    assert!(!validate_identifier(
        IdentifierKind::Iban,
        "ZZ82WEST12345698765432"
    ));

    assert!(validate_identifier(IdentifierKind::Currency, "USD"));
    assert!(!validate_identifier(IdentifierKind::Currency, "ZZZ"));
}

#[test]
fn validate_instrument_identifier_helper() {
    assert!(validate_instrument_identifier("US0378331005"));
    assert!(validate_instrument_identifier("037833100"));
    assert!(!validate_instrument_identifier("INVALID"));
}

#[test]
fn camt053_requires_account_id() {
    reset();
    msg_create("camt.053");
    populate_camt053_minimal();
    msg_remove("Stmt/Acct/Id");
    assert!(!msg_validate());
}

#[test]
fn camt053_rejects_invalid_iban() {
    reset();
    msg_create("camt.053");
    populate_camt053_minimal();
    msg_set("Stmt/Acct/Id", b"GB82WEST12345698765433");
    assert!(!msg_validate());
}

#[test]
fn camt053_rejects_non_numeric_balance() {
    reset();
    msg_create("camt.053");
    populate_camt053_minimal();
    msg_set("Stmt/Bal[0]/Amt", b"not-number");
    assert!(!msg_validate());
}

#[test]
fn camt053_accepts_valid_message() {
    reset();
    msg_create("camt.053");
    populate_camt053_minimal();
    assert!(msg_validate());
}

#[test]
fn camt052_accepts_valid_message() {
    reset();
    msg_create("camt.052");
    populate_camt052_minimal();
    assert!(msg_validate());
}

#[test]
fn pain001_accepts_valid_message() {
    reset();
    msg_create("pain.001");
    populate_pain001_minimal();
    assert!(msg_validate());
}

#[test]
fn pain001_rejects_missing_credit_transfer() {
    reset();
    msg_create("pain.001");
    populate_pain001_minimal();
    msg_remove("PmtInf[0]/CdtTrfTxInf[0]/Amt");
    assert!(!msg_validate());
}

#[test]
fn pacs009_accepts_valid_message() {
    reset();
    msg_create("pacs.009");
    populate_pacs009_minimal();
    assert!(msg_validate());
}

#[test]
fn pacs009_rejects_missing_agents() {
    reset();
    msg_create("pacs.009");
    populate_pacs009_minimal();
    msg_remove("InstgAgt");
    assert!(!msg_validate());
}

#[test]
fn pacs004_accepts_valid_message() {
    reset();
    msg_create("pacs.004");
    populate_pacs004_minimal();
    assert!(msg_validate());
}

#[test]
fn pacs028_accepts_valid_message() {
    reset();
    msg_create("pacs.028");
    populate_pacs028_minimal();
    assert!(msg_validate());
}

#[test]
fn pacs029_accepts_valid_message() {
    reset();
    msg_create("pacs.029");
    populate_pacs029_minimal();
    assert!(msg_validate());
}

#[test]
fn pain002_accepts_valid_message() {
    reset();
    msg_create("pain.002");
    populate_pain002_minimal();
    assert!(msg_validate());
}

#[test]
fn pacs007_accepts_valid_message() {
    reset();
    msg_create("pacs.007");
    populate_pacs007_minimal();
    assert!(msg_validate());
}

#[test]
fn camt056_accepts_valid_message() {
    reset();
    msg_create("camt.056");
    populate_camt056_minimal();
    assert!(msg_validate());
}

#[test]
fn pacs002_accepts_valid_message() {
    reset();
    msg_create("pacs.002");
    msg_set("OrgnlMsgId", b"1");
    msg_set("TxSts", b"ACTC");
    assert!(msg_validate());
}

#[test]
fn pacs002_accepts_missing_tx_status() {
    reset();
    msg_create("pacs.002");
    msg_set("OrgnlMsgId", b"1");
    assert!(msg_validate());
}

#[test]
fn pacs002_rejects_unknown_status() {
    reset();
    msg_create("pacs.002");
    msg_set("OrgnlMsgId", b"1");
    msg_set("TxSts", b"XXXX");
    assert!(!msg_validate());
}

#[test]
fn msg_clone_copies_fields() {
    reset();
    msg_create("pacs.008");
    msg_set("field", b"value");
    msg_clone();
    assert_eq!(msg_get("field").as_deref(), Some(&b"value"[..]));
}

#[test]
fn msg_set_and_get() {
    reset();
    msg_create("pacs.008");
    msg_set("field", b"value");
    assert_eq!(msg_get("field").as_deref(), Some(&b"value"[..]));
}

#[test]
fn msg_clear_removes_all() {
    reset();
    msg_create("pacs.008");
    msg_set("field", b"value");
    msg_clear();
    assert!(msg_get("field").is_none());
}

#[test]
fn msg_add_creates_incrementing_keys() {
    reset();
    msg_create("pacs.008");
    msg_add("Entry");
    msg_add("Entry");
    assert!(msg_get("Entry[0]").is_some());
    assert!(msg_get("Entry[1]").is_some());
    assert!(msg_get("Entry[2]").is_none());
}

#[test]
fn msg_remove_deletes_field() {
    reset();
    msg_create("pacs.008");
    msg_set("field", b"value");
    msg_remove("field");
    assert!(msg_get("field").is_none());
}

#[test]
fn msg_clone_pushes_copy_on_stack() {
    reset();
    msg_create("pacs.008");
    msg_set("MsgId", b"1");
    msg_clone();
    msg_set("MsgId", b"2");
    super::MESSAGE_STACK.with(|s| {
        let stack = s.borrow();
        assert_eq!(stack.len(), 2);
        assert_eq!(stack[0].fields.get("MsgId").unwrap(), b"1");
        assert_eq!(stack[1].fields.get("MsgId").unwrap(), b"2");
    });
}

#[test]
fn msg_parse_and_serialize_roundtrip() {
    reset();
    msg_parse("pacs.008", b"field=value\nfoo=bar").unwrap();
    assert_eq!(msg_get("foo").as_deref(), Some(&b"bar"[..]));
    assert_eq!(
        msg_serialize("KV").unwrap(),
        b"field=value\nfoo=bar".to_vec()
    );
}

#[test]
fn parse_message_materialises_fields() {
    reset();
    let parsed = parse_message(
        "pacs.008",
        b"MsgId=abc\nIntrBkSttlmCcy=USD\nIntrBkSttlmAmt=10\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB33BUKB20201555555555\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF",
    )
    .expect("message parses");
    assert_eq!(parsed.message_type(), "pacs.008");
    assert_eq!(parsed.field_text("MsgId"), Some("abc"));
    assert_eq!(parsed.field_text("IntrBkSttlmCcy"), Some("USD"));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_message_validation_failure() {
    reset();
    let err = parse_message("pacs.008", b"MsgId=abc").unwrap_err();
    assert!(matches!(err, MsgError::MissingField("IntrBkSttlmCcy")));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_head001_envelope_preserves_apphdr_fields() {
    reset();
    let xml = r#"
<DataPDU>
  <AppHdr xmlns="urn:iso:std:iso:20022:tech:xsd:head.001.001.03">
<Fr>
  <FIId>
    <FinInstnId>
      <BICFI>DEUTDEFF</BICFI>
    </FinInstnId>
  </FIId>
</Fr>
<To>
  <FIId>
    <FinInstnId>
      <ClrSysMmbId>
        <MmbId>654321</MmbId>
      </ClrSysMmbId>
    </FinInstnId>
  </FIId>
</To>
<BizMsgIdr>HDR-123</BizMsgIdr>
<MsgDefIdr>pacs.008.001.08</MsgDefIdr>
<BizSvc>swift.cbprplus.02</BizSvc>
<CreDt>2025-01-01T12:00:00Z</CreDt>
  </AppHdr>
  <Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">
<FIToFICstmrCdtTrf>
  <CdtTrfTxInf>
    <IntrBkSttlmAmt Ccy="USD">100</IntrBkSttlmAmt>
  </CdtTrfTxInf>
</FIToFICstmrCdtTrf>
  </Document>
</DataPDU>
    "#;
    let parsed = parse_message("head.001.001.03", xml.as_bytes()).expect("header envelope parses");
    assert_eq!(parsed.message_type(), "head.001.001.03");
    assert_eq!(parsed.field_text("AppHdr/BizMsgIdr"), Some("HDR-123"));
    assert_eq!(
        parsed.field_text("AppHdr/MsgDefIdr"),
        Some("pacs.008.001.08")
    );
    assert_eq!(
        parsed.field_text("AppHdr/Fr/FIId/FinInstnId/BICFI"),
        Some("DEUTDEFF")
    );
    assert_eq!(
        parsed.field_text("AppHdr/To/FIId/FinInstnId/ClrSysMmbId/MmbId"),
        Some("654321")
    );
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn pacs008_accepts_proxy_accounts_without_iban() {
    reset();
    let xml = r#"
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">
  <FIToFICstmrCdtTrf>
<GrpHdr>
  <MsgId>ISO-PROXY</MsgId>
</GrpHdr>
<CdtTrfTxInf>
  <IntrBkSttlmAmt Ccy="USD">42</IntrBkSttlmAmt>
  <IntrBkSttlmDt>2025-02-02</IntrBkSttlmDt>
  <DbtrAcct>
    <Prxy>
      <Id>proxy-debtor</Id>
    </Prxy>
  </DbtrAcct>
  <CdtrAcct>
    <Prxy>
      <Id>proxy-creditor</Id>
    </Prxy>
  </CdtrAcct>
  <DbtrAgt>
    <FinInstnId>
      <ClrSysMmbId>
        <MmbId>DBTRCODE</MmbId>
      </ClrSysMmbId>
    </FinInstnId>
  </DbtrAgt>
  <CdtrAgt>
    <FinInstnId>
      <ClrSysMmbId>
        <MmbId>CDTRCODE</MmbId>
      </ClrSysMmbId>
    </FinInstnId>
  </CdtrAgt>
</CdtTrfTxInf>
  </FIToFICstmrCdtTrf>
</Document>
"#;
    let parsed =
        parse_message("pacs.008.001.08", xml.as_bytes()).expect("proxy-only pacs.008 parses");
    assert_eq!(parsed.field_text("DbtrAcct/Prxy/Id"), Some("proxy-debtor"));
    assert_eq!(
        parsed.field_text("CdtrAcct/Prxy/Id"),
        Some("proxy-creditor")
    );
    assert!(parsed.field_text("DbtrAcct").is_none());
    assert!(parsed.field_text("CdtrAcct").is_none());
}
