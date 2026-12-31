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
    reads::FacilityReadV1,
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
        let actor = |id: u8| {
            AccountId::new(
                KeyPair::try_from_seed(vec![id; 32], Algorithm::Ed25519)
                    .unwrap()
                    .public_key()
                    .clone(),
            )
        };
        let mut providers = vec![actor(11), actor(12)];
        providers.sort();
        let mut c = CommitmentV1 {
            mandate: m.id().unwrap(),
            order: order_id(m.facility, digest(account.authority()).unwrap(), [21; 16]),
            title: [22; 32],
            cluster: [23; 32],
            producer: account.authority().clone(),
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
        };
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
