//! The translated form confirms immutable Norito terms. Labels and localized
//! numerals are never copied into the signed application.

use std::{
    fs::File,
    path::{Path, PathBuf},
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::client::AccountClient;
use iroha_data_model::governance::economics::{
    CommitmentV1, Id, MAX_OPERATION_BYTES, MandateV1, digest,
    guidance::{SettlementKindV1, SettlementRiskV1, SettlementTermsV1},
    read_frame,
    reads::{FacilityReadV1, OrderReadV1, ReceiptReadV1},
};
use norito::{json, json::Value};

use super::{decode_hex32, parse_governance_proposal_id_v1};

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum Language {
    En,
    Ja,
}

impl Language {
    fn text(self, en: &'static str, ja: &'static str) -> &'static str {
        match self {
            Self::En => en,
            Self::Ja => ja,
        }
    }

    // Match a complete printed field. No rounding, grouping, mixed scripts,
    // leading zeroes, truncation or conversion through floating point.
    fn confirms(self, entered: &str, expected: u64) -> bool {
        const FULLWIDTH: [char; 10] = ['０', '１', '２', '３', '４', '５', '６', '７', '８', '９'];
        let text = expected.to_string();
        entered == text
            || (matches!(self, Self::Ja)
                && entered
                    .chars()
                    .eq(text.bytes().map(|b| FULLWIDTH[usize::from(b - b'0')])))
    }
}

/// Review a local application against the authenticated current facility.
/// Omit the three confirmations to preview. No transaction is signed or submitted.
#[derive(clap::Args, Debug)]
pub struct Application {
    /// Exact governed MandateV1 Norito frame.
    #[arg(long, value_name = "FILE")]
    mandate: PathBuf,
    /// Exact reviewed CommitmentV1 Norito frame.
    #[arg(long, value_name = "FILE")]
    order: PathBuf,
    /// Unique 32-byte operation identifier in lowercase hexadecimal.
    #[arg(long, value_parser=parse_governance_proposal_id_v1)]
    operation: String,
    /// Language for review and confirmation.
    #[arg(long, value_enum, default_value = "en")]
    language: Language,
    /// Confirm the complete commitment digest shown by the preview.
    #[arg(long, requires_all = ["days", "principal"])]
    reviewed: Option<String>,
    /// Confirm the credit term in days.
    // Keep invalid signed numbers intact so the selected language can
    // explain the mismatch. Only exact unsigned digits can confirm a field.
    #[arg(long, requires = "reviewed", allow_negative_numbers = true)]
    days: Option<String>,
    /// Confirm principal in minor units without separators.
    #[arg(long, requires = "reviewed", allow_negative_numbers = true)]
    principal: Option<String>,
}

pub(super) fn load<T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a>>(
    path: &Path,
    field: &str,
) -> Result<T> {
    let mut file = File::open(path).wrap_err_with(|| field.to_owned())?;
    ensure!(file.metadata()?.is_file(), "{field}");
    let bytes = crate::read_cli_input_bounded(&mut file, MAX_OPERATION_BYTES, field)?;
    read_frame(&bytes).map_err(|e| eyre!("{field} ({e:?})"))
}

/// Bind a new inspection to the exact filed application and reviewed order revision.
/// The certificate grants no authority until signed and accepted by Core.
#[derive(clap::Args, Debug)]
pub struct Commissioning {
    /// Original CommitmentV1 Norito frame from the producer.
    #[arg(long, value_name = "FILE")]
    order: PathBuf,
    /// Original MandateV1 Norito frame. Required for the appeal reviewer.
    #[arg(long, value_name = "FILE")]
    mandate: Option<PathBuf>,
    /// Operation ID of the producer's committed application.
    #[arg(long, value_parser = parse_governance_proposal_id_v1)]
    application: String,
    /// Order revision reviewed by the certifying account.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    prior: u64,
    /// New independent commissioning evidence digest.
    #[arg(long, value_parser = parse_governance_proposal_id_v1)]
    evidence: String,
    /// Fresh operation ID for this certificate.
    #[arg(long, value_parser = parse_governance_proposal_id_v1)]
    operation: String,
}

impl Commissioning {
    pub(super) fn prepare(
        &self,
        account: &AccountClient,
        receipt: impl FnOnce(Id) -> Result<ReceiptReadV1>,
        status: impl FnOnce(Id) -> Result<OrderReadV1>,
    ) -> Result<Value> {
        let order: CommitmentV1 = load(&self.order, "original plant order")?;
        let mandate = self
            .mandate
            .as_deref()
            .map(|path| load::<MandateV1>(path, "original plant mandate"))
            .transpose()?;
        let application = decode_hex32(&self.application)?;
        let proof = receipt(application)?;
        ensure!(
            proof.operation == application,
            "application receipt changed"
        );
        let view = status(order.order)?;
        let draft = account.prepare_economic_commissioning(
            &order,
            mandate.as_ref(),
            &proof,
            &view,
            self.prior,
            decode_hex32(&self.evidence)?,
            decode_hex32(&self.operation)?,
        )?;
        let position = view.status.ok_or_else(|| eyre!("missing plant order"))?;
        let review_at = order
            .review_at()
            .map_err(|e| eyre!("invalid commissioning calendar: {e:?}"))?;
        let certifier_role = if account.authority() == &order.inspector {
            "Inspector"
        } else {
            "AppealReviewer"
        };
        Ok(json!({
            "network":(view.network),
            "height":(view.height.to_string()),
            "facility":(hex::encode(position.facility)),
            "mandate":(hex::encode(position.mandate)),
            "order":(hex::encode(order.order)),
            "certifier_role":(certifier_role),
            "reviewer":(mandate.as_ref().map(|m| m.appeal.to_string())),
            "review_at":(review_at.to_string()),
            "due":(order.due.to_string()),
            "outstanding":(position.outstanding.to_string()),
            "prior":(self.prior.to_string()),
            "application":(self.application.as_str()),
            "evidence":(self.evidence.as_str()),
            "operation":(self.operation.as_str()),
            "operation_hex":(hex::encode(draft.payload))
        }))
    }
}

/// These are local review fields. The public order status omits role digests.
fn commercial_terms(terms: SettlementTermsV1, lang: Language) -> Result<Value> {
    let bill = match terms.kind {
        SettlementKindV1::Design {
            target,
            public_cap,
            files,
            rights,
        } => json!({
            "kind":"Design","target":(target.to_string()),"public_cap":(public_cap.to_string()),
            "files":(hex::encode(files)), "rights":(hex::encode(rights))
        }),
        SettlementKindV1::Import {
            invoice,
            substitution,
            local_due,
            local_currency,
        } => json!({
            "kind":"Import","invoice":(invoice.to_string()),"substitution":(substitution.to_string()),
            "local_due":(local_due.to_string()), "local_currency":(hex::encode(local_currency))
        }),
        SettlementKindV1::Offset {
            invoice,
            allowance_cap,
        } => json!({
            "kind":"Offset", "invoice":(invoice.to_string()), "allowance_cap":(allowance_cap.to_string())
        }),
    };
    let risk = match terms.residual_risk {
        SettlementRiskV1::Local => lang.text("Local buyer", "現地の買い手"),
        SettlementRiskV1::Foreign => lang.text("Foreign counterparty", "海外の取引相手"),
    };
    let id = digest(&terms).map_err(|e| eyre!("invalid settlement terms ({e:?})"))?;
    Ok(json!({
        "terms":(hex::encode(id)), "currency":(hex::encode(terms.currency)), "bill":(bill),
        "local":(hex::encode(terms.local)), "common":(hex::encode(terms.common)),
        "custodian":(hex::encode(terms.custodian)), "inspector":(hex::encode(terms.inspector)),
        "reviewer":(hex::encode(terms.reviewer)), "review_at":(terms.review_at.to_string()),
        "foreign":(terms.foreign.map(hex::encode)),
        "residual_risk":(format!("{:?}", terms.residual_risk)),
        "risk_bearer":{"label":(lang.text("Residual risk bearer","残余リスクの負担者")),"value":(risk)}
    }))
}

impl Application {
    pub(super) fn review(
        &self,
        account: &AccountClient,
        lookup: impl FnOnce(Id) -> Result<FacilityReadV1>,
    ) -> Result<Value> {
        let lang = self.language;
        let t = |en, ja| lang.text(en, ja);
        let m: MandateV1 = load(
            &self.mandate,
            t("Invalid mandate file", "委任条件ファイルが無効です"),
        )?;
        let c: CommitmentV1 = load(
            &self.order,
            t("Invalid order file", "発注書ファイルが無効です"),
        )?;
        let maximum = m.limits.term_days;
        ensure!(
            (1..=maximum).contains(&c.days),
            "{} {maximum}",
            t(
                "The term must be positive. Maximum days",
                "融資期間は1日以上です。上限日数"
            )
        );
        let blocks = c
            .due
            .checked_sub(c.quote_until)
            .filter(|n| (1..=m.limits.term_blocks).contains(n))
            .ok_or_else(|| {
                eyre!(
                    "{} {}",
                    t(
                        "Repayment must follow the quote deadline. Maximum blocks",
                        "返済期限は見積締切より後に設定してください。上限ブロック数"
                    ),
                    m.limits.term_blocks
                )
            })?;
        let commitment = digest(&c).map_err(|e| eyre!("invalid commitment ({e:?})"))?;
        let displayed = hex::encode(commitment);
        if let Some(reviewed) = &self.reviewed {
            ensure!(
                reviewed == &displayed,
                "{}",
                t("The reviewed order changed", "確認した発注書と一致しません")
            );
            ensure!(
                self.days
                    .as_deref()
                    .is_some_and(|s| lang.confirms(s, u64::from(c.days))),
                "{}",
                t(
                    "Confirm the exact number of days",
                    "発注書と同じ融資日数を入力してください"
                )
            );
            ensure!(
                self.principal
                    .as_deref()
                    .is_some_and(|s| lang.confirms(s, c.principal)),
                "{}",
                t(
                    "Confirm the principal in minor units",
                    "元本を最小単位で正確に入力してください"
                )
            );
        }
        let view = lookup(m.facility)?;
        let draft = account
            .prepare_economic_application(&view, &m, &c, commitment, decode_hex32(&self.operation)?)
            .wrap_err(t("Application unavailable", "申請できません"))?;
        let review_at = c.review_at().map_err(|_| {
            eyre!(
                "{}",
                t(
                    "Invalid order review height",
                    "発注書の審査基準のブロック高が無効です"
                )
            )
        })?;
        let payload = self.reviewed.as_ref().map(|_| hex::encode(draft.payload));
        let schedule = c
            .schedule
            .iter()
            .map(|row| {
                let settlement = row
                    .settlement
                    .map(|s| commercial_terms(s, lang))
                    .transpose()?;
                Ok(json!({
                    "claim":(hex::encode(row.id)), "condition":(hex::encode(row.condition)),
                    "amount":(row.amount.to_string()), "junior":(row.junior.to_string()),
                    "earliest":(row.earliest.to_string()), "deadline":(row.deadline.to_string()),
                    "settlement":(settlement)
                }))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({
            "heading":(t("Review financing application", "融資申請の確認")),
            "notice":(t("The transaction stays unsigned. Confirm all three fields to prepare the operation.",
                "取引への署名や送信は行いません。下記の3項目を確認すると申請データを作成します。")),
            "network":(view.network), "height":(view.height.to_string()),
            "facility":(hex::encode(view.facility)), "mandate":(hex::encode(c.mandate)),
            "order":(hex::encode(c.order)), "operation":(self.operation.clone()),
            "title":(hex::encode(c.title)), "title_until":(c.title_until.to_string()),
            "purpose":(format!("{:?}",c.purpose)), "cluster":(hex::encode(c.cluster)),
            "control_groups":(c.groups.iter().map(hex::encode).collect::<Vec<_>>()),
            "asset":(c.currency.asset.to_string()), "scale":(c.currency.scale),
            "producer":(c.producer.to_string()), "buyer":(c.buyer.to_string()),
            "supplier":(c.supplier.to_string()), "inspector":(c.inspector.to_string()),
            "reviewer":(m.appeal.to_string()), "review_at":(review_at.to_string()),
            "review_notice":(t(
                "The appeal reviewer may certify plant service or attest external cancellation only after the review height.",
                "不服申立ての審査担当者が設備の稼働を認定したり、外部決済の取消しを確認したりできるのは、審査基準のブロック高を過ぎてからです。"
            )),
            "terms":(hex::encode(c.terms)), "rights":(hex::encode(c.rights)),
            "comparison":(hex::encode(c.comparison)), "schedule":(schedule),
            "quote_until":(c.quote_until.to_string()), "due":(c.due.to_string()),
            "repayment_window":{
                "label":(t("Blocks from quote deadline to repayment", "見積締切から返済期限までのブロック数")),
                "blocks":(blocks.to_string()), "maximum":(m.limits.term_blocks.to_string())
            },
            "own":(c.own.to_string()), "dealer":(c.dealer.to_string()),
            "service_provider":(c.service_provider.to_string()),
            "providers":(c.providers.iter().map(ToString::to_string).collect::<Vec<_>>()),
            "deposits":(c.deposits.iter().map(|(a,n)| json!({"account":(a.to_string()),"amount":(n.to_string())})).collect::<Vec<_>>()),
            "fields":{
                "days":{"label":(t("Credit term in days", "融資期間（日）")), "value":(c.days.to_string()), "maximum":(maximum.to_string())},
                "principal":{"label":(t("Principal in minor units", "元本（最小単位）")), "value":(c.principal.to_string())},
                "reviewed":{"label":(t("Complete order digest", "発注書全体のダイジェスト")), "value":(displayed)}
            },
            "operation_hex":(payload)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gov::economics::Command;
    use clap::Parser as _;
    use iroha::client::Client;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        account::AccountId,
        governance::economics::{
            ActionV1, ClaimV1, OperationV1, TotalsV1, authority::EconomicActionV1, frame, order_id,
            reads::ExposureV1,
        },
    };

    #[derive(clap::Parser)]
    struct Fixture {
        #[command(subcommand)]
        command: Command,
    }

    fn actor(id: u8) -> AccountId {
        AccountId::new(
            KeyPair::try_from_seed(vec![id; 32], Algorithm::Ed25519)
                .unwrap()
                .public_key()
                .clone(),
        )
    }

    fn sample_order(m: &MandateV1, producer: &AccountId) -> CommitmentV1 {
        let mut providers = vec![actor(11), actor(12)];
        providers.sort();
        CommitmentV1 {
            mandate: m.id().unwrap(),
            order: order_id(m.facility, digest(producer).unwrap(), [21; 16]),
            title: [22; 32],
            cluster: [23; 32],
            producer: producer.clone(),
            buyer: actor(7),
            supplier: actor(8),
            inspector: actor(9),
            groups: [[23; 32], [24; 32], [25; 32], [26; 32]],
            currency: m.currency.clone(),
            purpose: m.purpose,
            terms: [27; 32],
            rights: [28; 32],
            comparison: [29; 32],
            quote_until: 15,
            title_until: 80,
            days: 105,
            due: 150,
            own: 200,
            deposits: vec![(actor(7), 200)],
            dealer: 600,
            principal: 800,
            service_provider: actor(11),
            providers,
            schedule: vec![ClaimV1 {
                id: [30; 32],
                condition: [31; 32],
                amount: 800,
                junior: 0,
                earliest: 20,
                deadline: 30,
                settlement: None,
            }],
        }
    }

    fn plant_reads(
        account: &AccountClient,
        m: &MandateV1,
        c: &CommitmentV1,
        application: Id,
    ) -> (OperationV1, ReceiptReadV1, OrderReadV1) {
        use iroha_data_model::governance::economics::{
            FacilityReceiptV1, StageV1, reads::OrderStatusV1,
        };
        let network = *account.network_id();
        let apply = OperationV1 {
            facility: m.facility,
            mandate: c.mandate,
            business: c.order,
            operation: application,
            prior: 0,
            action: ActionV1::Apply(c.clone()),
        };
        let receipt = ReceiptReadV1::project(
            network,
            51,
            application,
            Some(FacilityReceiptV1 {
                request: digest(&apply).unwrap(),
                facility: m.facility,
                mandate: c.mandate,
                business: c.order,
                operation: application,
                height: 11,
                revision: 1,
                stage: StageV1::Quoting,
                totals: TotalsV1::default(),
                civic: None,
            }),
        )
        .unwrap();
        let status = OrderReadV1::project(
            network,
            52,
            c.order,
            Some(OrderStatusV1 {
                facility: m.facility,
                mandate: c.mandate,
                order: c.order,
                revision: 16,
                stage: StageV1::Commissioning,
                due: c.due,
                arrears: 0,
                outstanding: c.principal,
                undrawn: 0,
                lost: 0,
                recovered: 0,
                fees_paid: 0,
                fee_waived: 0,
                protection: 80,
                junior_open: 0,
                junior_undrawn: 0,
                junior_lost: 0,
                junior_recovered: 0,
                unresolved_external_claims: 0,
                pending_settlements: 0,
                covered_settlements: 1,
                expired_settlements: 0,
                compensated_settlements: 0,
                contested_claims: 0,
                external: [None; 16],
            }),
        )
        .unwrap();
        (apply, receipt, status)
    }

    #[test]
    fn g03_inspector_prepares_a_certificate_for_the_filed_order() -> Result<()> {
        let account = Client::builder(crate::fallback_config())
            .build()?
            .account_client()?;
        let mut m: MandateV1 = read_frame(include_bytes!(
            "../../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        let network = *account.network_id();
        m.root = *network.as_bytes();
        m.rules.priority = [56; 32];
        let mut c = sample_order(&m, &actor(6));
        c.inspector = account.authority().clone();
        c.own = 0;
        c.deposits.clear();
        let application = [51; 32];
        let (apply, receipt, status) = plant_reads(&account, &m, &c, application);
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("plant.nrt");
        std::fs::write(&path, frame(&c).unwrap())?;
        let evidence = [52; 32];
        let operation = [53; 32];
        let run = |prior: &str| -> Result<Value> {
            let Command::PrepareCommissioning(cmd) = Fixture::try_parse_from([
                "economics",
                "prepare-commissioning",
                "--order",
                path.to_str().unwrap(),
                "--application",
                &hex::encode(application),
                "--prior",
                prior,
                "--evidence",
                &hex::encode(evidence),
                "--operation",
                &hex::encode(operation),
            ])?
            .command
            else {
                panic!("commissioning subcommand")
            };
            cmd.prepare(
                &account,
                |id| {
                    assert_eq!(id, application);
                    Ok(receipt.clone())
                },
                |id| {
                    assert_eq!(id, status.order);
                    Ok(status.clone())
                },
            )
        };
        let review = run("16")?;
        assert_eq!(review["certifier_role"].as_str(), Some("Inspector"));
        assert!(review["reviewer"].is_null());
        assert_eq!(review["review_at"].as_str(), Some("90"));
        let bytes = hex::decode(review["operation_hex"].as_str().unwrap())?;
        let draft: OperationV1 = read_frame(&bytes).unwrap();
        assert_eq!(
            draft,
            OperationV1 {
                operation,
                prior: 16,
                action: ActionV1::Commission(evidence),
                ..apply
            }
        );
        assert!(run("15").is_err());
        c.rights = [54; 32];
        std::fs::write(&path, frame(&c).unwrap())?;
        assert!(run("16").is_err());
        Ok(())
    }

    #[test]
    fn g03_reviewer_needs_the_original_mandate_and_an_open_inclusion_window() -> Result<()> {
        let account = Client::builder(crate::fallback_config())
            .build()?
            .account_client()?;
        let mut m: MandateV1 = read_frame(include_bytes!(
            "../../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        m.root = *account.network_id().as_bytes();
        m.rules.priority = [56; 32];
        m.appeal = account.authority().clone();
        let mut c = sample_order(&m, &actor(6));
        c.own = 0;
        c.deposits.clear();
        c.validate(&m).unwrap();
        let application = [51; 32];
        let (apply, receipt, status) = plant_reads(&account, &m, &c, application);
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("plant.nrt");
        let mandate = directory.path().join("original.nrt");
        std::fs::write(&path, frame(&c).unwrap())?;
        std::fs::write(&mandate, frame(&m).unwrap())?;
        let evidence = [52; 32];
        let operation = [53; 32];
        let run = |height, include_mandate| -> Result<Value> {
            let id = hex::encode(application);
            let proof = hex::encode(evidence);
            let op = hex::encode(operation);
            let mut args = vec![
                "economics",
                "prepare-commissioning",
                "--order",
                path.to_str().unwrap(),
                "--application",
                &id,
                "--prior",
                "16",
                "--evidence",
                &proof,
                "--operation",
                &op,
            ];
            if include_mandate {
                args.extend(["--mandate", mandate.to_str().unwrap()]);
            }
            let Command::PrepareCommissioning(cmd) = Fixture::try_parse_from(args)?.command else {
                panic!("commissioning subcommand")
            };
            cmd.prepare(
                &account,
                |_| Ok(receipt.clone()),
                |_| Ok(OrderReadV1 { height, ..status }),
            )
        };
        assert!(run(89, true).is_err());
        assert!(run(90, false).is_err());
        let expected = frame(&OperationV1 {
            operation,
            prior: 16,
            action: ActionV1::Commission(evidence),
            ..apply
        })
        .unwrap();
        for height in [90, 149] {
            let draft = run(height, true)?;
            assert_eq!(draft["certifier_role"].as_str(), Some("AppealReviewer"));
            assert_eq!(
                draft["reviewer"].as_str(),
                Some(m.appeal.to_string().as_str())
            );
            assert_eq!(draft["review_at"].as_str(), Some("90"));
            assert_eq!(
                hex::decode(draft["operation_hex"].as_str().unwrap())?,
                expected
            );
        }
        assert!(run(150, true).is_err());
        m.predecessor = Some(m.id().unwrap());
        m.sequence += 1;
        std::fs::write(&mandate, frame(&m).unwrap())?;
        assert!(run(90, true).is_err());
        Ok(())
    }

    #[test]
    fn i10_translated_form_renders_and_confirms_the_same_order_as_the_sdk_and_direct_request()
    -> Result<()> {
        let account = Client::builder(crate::fallback_config())
            .build()?
            .account_client()?;
        let mut m: MandateV1 = read_frame(include_bytes!(
            "../../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        m.root = *account.network_id().as_bytes();
        let mut view = FacilityReadV1::project(
            *account.network_id(),
            10,
            m.facility,
            account.authority().clone(),
            Some((
                m.clone(),
                EconomicActionV1::Grant,
                TotalsV1 {
                    administration: 180,
                    custody: 180,
                    ..Default::default()
                },
                7,
                ExposureV1 {
                    administration_ready: true,
                    ..Default::default()
                },
            )),
        )
        .unwrap();
        let mut c = sample_order(&m, account.authority());
        let operation = [44; 32];
        let directory = tempfile::tempdir()?;
        let order = directory.path().join("order.nrt");
        let mandate = directory.path().join("mandate.nrt");
        std::fs::write(&mandate, frame(&m).unwrap())?;
        let op_hex = hex::encode(operation);
        let render = |head: &FacilityReadV1, language: &str, fields: &[&str]| -> Result<Value> {
            let args = [
                "economics",
                "application",
                "--language",
                language,
                "--operation",
                &op_hex,
                "--order",
                order.to_str().unwrap(),
                "--mandate",
                mandate.to_str().unwrap(),
            ];
            let Command::Application(app) =
                Fixture::try_parse_from(args.into_iter().chain(fields.iter().copied()))?.command
            else {
                panic!("application subcommand")
            };
            app.review(&account, |facility| {
                assert_eq!(facility, m.facility);
                Ok(head.clone())
            })
        };
        for days in [90, 91, 105, 180, 181] {
            c.days = days;
            std::fs::write(&order, frame(&c).unwrap())?;
            let id = digest(&c).unwrap();
            let sdk = account.prepare_economic_application(&view, &m, &c, id, operation);
            let direct = frame(&OperationV1 {
                facility: m.facility,
                mandate: c.mandate,
                business: c.order,
                prior: 0,
                operation,
                action: ActionV1::Apply(c.clone()),
            })
            .unwrap();
            for (language, label) in [("en", "Credit term in days"), ("ja", "融資期間（日）")]
            {
                let preview = render(&view, language, &[]);
                if days == 181 {
                    assert!(sdk.is_err());
                    assert!(preview.unwrap_err().to_string().contains("180"));
                    continue;
                }
                let preview = preview?;
                assert!(preview["operation_hex"].is_null());
                assert_eq!(preview["repayment_window"]["blocks"].as_str(), Some("135"));
                assert_eq!(preview["repayment_window"]["maximum"].as_str(), Some("240"));
                assert_eq!(
                    preview["reviewer"].as_str(),
                    Some(m.appeal.to_string().as_str())
                );
                assert_eq!(preview["review_at"].as_str(), Some("90"));
                let timing = if language == "ja" {
                    "ブロック高を過ぎてから"
                } else {
                    "after the review height"
                };
                assert!(preview["review_notice"].as_str().unwrap().contains(timing));
                let fields = &preview["fields"];
                assert_eq!(fields["days"]["label"].as_str(), Some(label));
                assert_eq!(fields["days"]["maximum"].as_str(), Some("180"));
                assert_eq!(
                    fields["days"]["value"].as_str(),
                    Some(days.to_string().as_str())
                );
                let confirmed = render(
                    &view,
                    language,
                    &[
                        "--reviewed",
                        fields["reviewed"]["value"].as_str().unwrap(),
                        "--principal",
                        if language == "ja" { "８００" } else { "800" },
                        "--days",
                        fields["days"]["value"].as_str().unwrap(),
                    ],
                )?;
                let bytes = hex::decode(confirmed["operation_hex"].as_str().unwrap())?;
                assert_eq!(bytes, sdk.as_ref().unwrap().payload);
                assert_eq!(bytes, direct);
            }
        }
        c.days = 105;
        std::fs::write(&order, frame(&c).unwrap())?;
        let pin = hex::encode(digest(&c).unwrap());
        let confirm = |head: &FacilityReadV1, days: &str, principal: &str| {
            render(
                head,
                "ja",
                &["--days", days, "--principal", principal, "--reviewed", &pin],
            )
        };
        assert!(confirm(&view, "１０５", "８００").is_ok());
        let mut terms = SettlementTermsV1 {
            mandate: c.mandate,
            order: c.order,
            claim: c.schedule[0].id,
            deadline: c.schedule[0].deadline,
            currency: [60; 32],
            custodian: digest(&m.custodian).unwrap(),
            inspector: digest(&c.inspector).unwrap(),
            local: digest(&c.buyer).unwrap(),
            common: digest(&m.auditor).unwrap(),
            reviewer: digest(&m.appeal).unwrap(),
            review_at: c.review_at().unwrap(),
            foreign: Some(digest(&actor(26)).unwrap()),
            residual_risk: SettlementRiskV1::Foreign,
            kind: SettlementKindV1::Import {
                invoice: 7_000,
                substitution: 600,
                local_due: 12_000,
                local_currency: [61; 32],
            },
        };
        c.schedule[0].settlement = Some(terms);
        std::fs::write(&order, frame(&c).unwrap())?;
        assert!(confirm(&view, "105", "800").is_err());
        for (lang, expected) in [("ja", "海外の取引相手"), ("en", "Foreign counterparty")] {
            let preview = render(&view, lang, &[])?;
            let bill = &preview["schedule"].as_array().unwrap()[0]["settlement"];
            assert_eq!(preview["title_until"].as_str(), Some("80"));
            assert_eq!(preview["control_groups"].as_array().unwrap().len(), 4);
            assert_eq!(
                bill["custodian"].as_str(),
                Some(hex::encode(terms.custodian).as_str())
            );
            assert_eq!(
                bill["inspector"].as_str(),
                Some(hex::encode(terms.inspector).as_str())
            );
            assert_eq!(
                bill["reviewer"].as_str(),
                Some(hex::encode(terms.reviewer).as_str())
            );
            assert_eq!(bill["review_at"].as_str(), Some("90"));
            assert_eq!(bill["risk_bearer"]["value"].as_str(), Some(expected));
            assert_eq!(bill["bill"]["local_due"].as_str(), Some("12000"));
            assert_eq!(
                bill["terms"].as_str(),
                Some(hex::encode(digest(&terms).unwrap()).as_str())
            );
        }
        terms.foreign = None;
        terms.residual_risk = SettlementRiskV1::Local;
        for kind in [
            SettlementKindV1::Design {
                target: 500,
                public_cap: 20,
                files: [53; 32],
                rights: [54; 32],
            },
            SettlementKindV1::Offset {
                invoice: 70,
                allowance_cap: 5,
            },
        ] {
            terms.kind = kind;
            let preview = commercial_terms(terms, Language::En)?;
            assert!(preview["foreign"].is_null());
            assert_eq!(
                preview["risk_bearer"]["value"].as_str(),
                Some("Local buyer")
            );
        }
        c.schedule[0].settlement = None;
        std::fs::write(&order, frame(&c).unwrap())?;
        for bad in ["90", "00105", "10５", "105.0", "-105"] {
            let error = confirm(&view, bad, "800").unwrap_err();
            assert!(error.to_string().contains("融資日数"), "{bad}: {error}");
        }
        for bad in ["801", "8００", "800.0", "-800"] {
            let error = confirm(&view, "105", bad).unwrap_err();
            assert!(error.to_string().contains("元本"), "{bad}: {error}");
        }
        view.head.as_mut().unwrap().limits.term_days = 90;
        assert!(confirm(&view, "105", "800").is_err());
        view.head.as_mut().unwrap().limits.term_days = 180;
        let original_due = c.due;
        for due in [
            c.quote_until - 1,
            c.quote_until,
            c.quote_until + m.limits.term_blocks + 1,
        ] {
            c.due = due;
            std::fs::write(&order, frame(&c).unwrap())?;
            for (lang, message) in [("en", "Maximum blocks 240"), ("ja", "上限ブロック数 240")]
            {
                assert!(
                    render(&view, lang, &[])
                        .unwrap_err()
                        .to_string()
                        .contains(message)
                );
            }
        }
        c.due = original_due;
        c.schedule[0].condition = [99; 32];
        std::fs::write(&order, frame(&c).unwrap())?;
        assert!(
            confirm(&view, "105", "800")
                .unwrap_err()
                .to_string()
                .contains("発注書")
        );
        Ok(())
    }
}
