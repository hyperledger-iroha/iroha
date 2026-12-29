use super::*;
use crate::filter::{FieldPath, FilterExpr};
use iroha_data_model::{
    account::{
        AccountAddress, AccountId,
        address::{AddressDomainKind, default_domain_name, set_default_domain_name},
    },
    domain::DomainId,
};
use norito::json::Value;
use std::sync::{LazyLock, Mutex, MutexGuard};
const TEST_CONTEXT: &str = "/tests/account-metrics";
const KAIGI_SSE_CONTEXT: &str = "/v1/kaigi/relays/events?relay";
static DEFAULT_DOMAIN_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
fn local8_literal() -> &'static str {
    "sn12zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz@kaigi.sora"
}
#[tokio::test(flavor = "current_thread")]
async fn parse_account_literal_counts_local8_attempts() {
    let telemetry = MaybeTelemetry::for_tests();
    let metrics = telemetry.metrics().await;
    let reason = iroha_data_model::account::AccountId::parse_encoded(local8_literal())
        .unwrap_err()
        .reason();
    let invalid_counter = metrics
        .torii_address_invalid_total
        .with_label_values(&[TEST_CONTEXT, reason]);
    let before_invalid = invalid_counter.get();
    assert!(parse_account_literal(local8_literal(), &telemetry, TEST_CONTEXT).is_err());
    assert_eq!(invalid_counter.get(), before_invalid + 1);
}
#[tokio::test(flavor = "current_thread")]
async fn parse_account_literal_records_local8_domain_labels() {
    let telemetry = MaybeTelemetry::for_tests();
    let metrics = telemetry.metrics().await;
    let domain_label = local8_domain_label(local8_literal()).unwrap();
    let local8_counter = metrics
        .torii_address_domain_total
        .with_label_values(&[TEST_CONTEXT, "local8"]);
    let domain_counter = metrics
        .torii_address_domain_total
        .with_label_values(&[TEST_CONTEXT, domain_label.as_str()]);
    let before_local8 = local8_counter.get();
    let before_domain = domain_counter.get();
    assert!(parse_account_literal(local8_literal(), &telemetry, TEST_CONTEXT).is_err());
    assert_eq!(local8_counter.get(), before_local8 + 1);
    assert_eq!(domain_counter.get(), before_domain + 1);
}
#[tokio::test(flavor = "current_thread")]
async fn filter_validation_records_address_metrics() {
    let telemetry = MaybeTelemetry::for_tests();
    let metrics = telemetry.metrics().await;
    let reason = iroha_data_model::account::AccountId::parse_encoded(local8_literal())
        .unwrap_err()
        .reason();
    let invalid_counter = metrics
        .torii_address_invalid_total
        .with_label_values(&[CONTEXT_ACCOUNTS_TRANSACTIONS_QUERY_FILTER, reason]);
    let before_invalid = invalid_counter.get();
    let expr = FilterExpr::Eq(
        FieldPath("authority".to_string()),
        Value::String(local8_literal().into()),
    );
    assert!(validate_tx_filter_adapter(&expr, &telemetry).is_err());
    assert_eq!(invalid_counter.get(), before_invalid + 1);
}
#[tokio::test(flavor = "current_thread")]
async fn account_filter_rejects_alias_literals() {
    let telemetry = MaybeTelemetry::for_tests();
    let mut expr = FilterExpr::Eq(
        FieldPath("id".to_string()),
        Value::String("alias@invalid-domain".into()),
    );
    let result =
        canonicalize_accounts_filter_literals(&mut expr, &telemetry, ENDPOINT_ACCOUNTS_QUERY);
    assert!(result.is_err());
}
#[tokio::test(flavor = "current_thread")]
async fn account_literal_metric_tracks_selection() {
    let telemetry = MaybeTelemetry::for_tests();
    let endpoint = ENDPOINT_ACCOUNTS_TRANSACTIONS_QUERY;
    let before = {
        let metrics = telemetry.metrics().await;
        metrics
            .torii_account_literal_total
            .with_label_values(&[endpoint, "i105"])
            .get()
    };
    record_account_literal_selection(&telemetry, endpoint);
    let after = {
        let metrics = telemetry.metrics().await;
        metrics
            .torii_account_literal_total
            .with_label_values(&[endpoint, "i105"])
            .get()
    };
    assert_eq!(after, before + 1);
}
#[tokio::test(flavor = "current_thread")]
async fn kaigi_sse_invalid_literal_records_metric() {
    let telemetry = MaybeTelemetry::for_tests();
    let metrics = telemetry.metrics().await;
    let literal = "sorainvalid@kaigi";
    let reason = AccountId::parse_encoded(literal).unwrap_err().reason();
    let before = metrics
        .torii_address_invalid_total
        .with_label_values(&[KAIGI_SSE_CONTEXT, reason])
        .get();
    assert!(parse_account_literal(literal, &telemetry, KAIGI_SSE_CONTEXT).is_err());
    let after = metrics
        .torii_address_invalid_total
        .with_label_values(&[KAIGI_SSE_CONTEXT, reason])
        .get();
    assert_eq!(after, before + 1);
}
struct DefaultDomainGuard {
    _lock: MutexGuard<'static, ()>,
    previous: String,
}
impl DefaultDomainGuard {
    fn set(label: &str) -> Self {
        let lock = DEFAULT_DOMAIN_LOCK.lock().unwrap();
        let previous = default_domain_name();
        set_default_domain_name(label.to_owned()).unwrap();
        Self {
            _lock: lock,
            previous: previous.to_string(),
        }
    }
}
impl Drop for DefaultDomainGuard {
    fn drop(&mut self) {
        let _ = set_default_domain_name(self.previous.clone());
    }
}
fn i105_literal(domain_label: &str) -> String {
    let _domain = DomainId::try_new(domain_label, "universal").unwrap();
    let kp = checked_routing_fixture_keypair(
        0x97,
        iroha_crypto::Algorithm::Ed25519,
        "derive account literal metric fixture key",
    );
    let account = AccountId::new(kp.public_key().clone());
    account.to_string()
}
#[tokio::test(flavor = "current_thread")]
async fn parse_account_literal_records_default_domain_metrics() {
    let _guard = DefaultDomainGuard::set("wonderland");
    let telemetry = MaybeTelemetry::for_tests();
    let endpoint = TEST_CONTEXT;
    let literal = i105_literal("wonderland");
    let label = AddressDomainKind::Default.as_str();
    let before = {
        let metrics = telemetry.metrics().await;
        metrics
            .torii_address_domain_total
            .with_label_values(&[endpoint, label])
            .get()
    };
    parse_account_literal(&literal, &telemetry, endpoint).unwrap();
    let after = {
        let metrics = telemetry.metrics().await;
        metrics
            .torii_address_domain_total
            .with_label_values(&[endpoint, label])
            .get()
    };
    assert_eq!(after, before + 1);
}
#[tokio::test(flavor = "current_thread")]
async fn kaigi_sse_accepts_i105_literal() {
    let telemetry = MaybeTelemetry::for_tests();
    let literal = "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE";
    let parsed = parse_account_literal(&literal, &telemetry, KAIGI_SSE_CONTEXT).unwrap();
    assert_eq!(parsed.canonical(), parsed.account_id().to_string());
}
