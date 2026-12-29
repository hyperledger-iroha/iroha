//! Shared CLI multisig JSON tests.

use super::*;
use iroha::crypto::{Algorithm, KeyPair};
use iroha::data_model::{
    account::AccountId,
    domain::DomainId,
    isi::{CustomInstruction, InstructionBox},
    metadata::Metadata,
};
use iroha::executor_data_model::isi::multisig::{
    DEFAULT_MULTISIG_TTL_MS, MultisigRegister, MultisigSpec,
};
use std::collections::BTreeMap;
use std::num::{NonZeroU16, NonZeroU64};

fn fixture_key_pair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair")
}

fn sample_account_id(_domain: &str, seed: u8) -> AccountId {
    AccountId::new(fixture_key_pair(seed).public_key().clone())
}

fn domain_fixture(
    name: &str,
    owner_domain: &str,
    owner_seed: u8,
) -> iroha::data_model::domain::Domain {
    let owner = sample_account_id(owner_domain, owner_seed);
    iroha::data_model::domain::Domain::new(DomainId::try_new(name, "universal").unwrap())
        .build(owner.account())
}

fn numeric_asset_definition_fixture(
    id: iroha::data_model::asset::id::AssetDefinitionId,
    owner: &AccountId,
) -> iroha::data_model::asset::definition::AssetDefinition {
    iroha::data_model::asset::definition::AssetDefinition::numeric(id.clone())
        .with_name(id.name().to_string())
        .build(owner.account())
}

fn rank_sorting(
    order: iroha::data_model::query::parameters::SortOrder,
) -> iroha::data_model::query::parameters::Sorting {
    iroha::data_model::query::parameters::Sorting {
        sort_by_metadata_key: Some("rank".parse().unwrap()),
        order: Some(order),
    }
}

fn insert_rank(metadata: &mut Metadata, rank: i64) {
    metadata.insert("rank".parse().unwrap(), Json::from(norito::json!(rank)));
}

#[cfg(all(test, feature = "cli_integration_harness"))]
fn sort_and_bounds<T, Get>(
    items: &mut Vec<T>,
    key: Option<Name>,
    desc: bool,
    get: Get,
    offset: usize,
    limit: Option<usize>,
) -> (usize, usize)
where
    Get: for<'a> Fn(&'a T, &'a Name) -> Option<&'a Json>,
{
    if let Some(key) = key {
        items.sort_by(|left, right| match (get(left, &key), get(right, &key)) {
            (Some(left), Some(right)) => {
                let order = left.cmp(right);
                if desc { order.reverse() } else { order }
            }
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        });
    }
    let start = offset.min(items.len());
    let end = limit
        .map(|limit| (start + limit).min(items.len()))
        .unwrap_or(items.len());
    (start, end)
}

#[cfg(all(test, feature = "cli_integration_harness"))]
enum PageAdvance {
    Exact,
    Saturating,
}

#[cfg(all(test, feature = "cli_integration_harness"))]
struct PageCursor<T> {
    items: Vec<T>,
    idx: usize,
    end: usize,
    fetch: usize,
    continuations: Option<&'static std::sync::atomic::AtomicUsize>,
    advance: PageAdvance,
}

#[cfg(all(test, feature = "cli_integration_harness"))]
impl<T: Clone> PageCursor<T> {
    fn at(items: Vec<T>, idx: usize, fetch: usize) -> Self {
        let end = items.len();
        Self {
            items,
            idx,
            end,
            fetch,
            continuations: None,
            advance: PageAdvance::Exact,
        }
    }

    fn next_page(mut self) -> (Vec<T>, u64, Option<Self>) {
        if let Some(continuations) = self.continuations {
            continuations.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        let next_end = match self.advance {
            PageAdvance::Exact => self.idx + self.fetch,
            PageAdvance::Saturating => self.idx.saturating_add(self.fetch),
        }
        .min(self.end);
        let batch = self.items[self.idx..next_end].to_vec();
        let remaining = self.end.saturating_sub(next_end) as u64;
        self.idx = next_end;
        let next = (remaining > 0).then_some(self);
        (batch, remaining, next)
    }
}

#[cfg(all(test, feature = "cli_integration_harness"))]
fn first_page<T: Clone>(
    items: Vec<T>,
    start: usize,
    end: usize,
    fetch: usize,
    continuations: &'static std::sync::atomic::AtomicUsize,
) -> (Vec<T>, u64, Option<PageCursor<T>>) {
    let first_end = start.saturating_add(fetch).min(end);
    let first = items[start..first_end].to_vec();
    let remaining = end.saturating_sub(first_end) as u64;
    let next = (remaining > 0).then_some(PageCursor {
        items,
        idx: first_end,
        end,
        fetch,
        continuations: Some(continuations),
        advance: PageAdvance::Saturating,
    });
    (first, remaining, next)
}

fn assert_checked_seed_derivation(seed: u8) {
    assert_eq!(fixture_key_pair(seed).algorithm(), Algorithm::Ed25519);
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}

fn multisig_account() -> AccountId {
    let key_pair = fixture_key_pair(0xD6);
    AccountId::new(key_pair.public_key().clone())
}

#[test]
fn fixture_key_pair_uses_checked_seed_derivation() {
    assert_checked_seed_derivation(0xD6);
}

#[test]
fn multisig_register_payload_contains_account() {
    let account = multisig_account();
    let mut signatories = BTreeMap::new();
    signatories.insert(account.clone(), 1);
    let spec = MultisigSpec::new(
        signatories,
        NonZeroU16::new(1).expect("nonzero quorum"),
        NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS).expect("nonzero ttl"),
    );
    let register = MultisigRegister::with_account(account.clone(), None::<DomainId>, spec);
    let instruction: InstructionBox = register.into();
    let payload = instruction
        .as_any()
        .downcast_ref::<CustomInstruction>()
        .expect("custom multisig instruction")
        .payload()
        .as_ref()
        .to_owned();
    assert!(
        payload.contains("\"account\""),
        "serialized payload missing account field: {payload}"
    );
}

#[cfg(all(test, feature = "cli_integration_harness"))]
mod cli_integration_harness_tests {
    use super::*;
    use iroha::data_model::query::{
        QueryOutputBatchBox, QueryOutputBatchBoxTuple, QueryWithParams,
        builder::{QueryBuilder, QueryExecutor},
        parameters::{FetchSize, Pagination, SortOrder, Sorting},
    };
    use iroha::data_model::{
        domain::{Domain, DomainId},
        prelude::FindDomains,
    };
    use std::num::NonZeroU64;

    struct DummyExec;

    impl QueryExecutor for DummyExec {
        type Cursor = ();
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            _query: iroha::data_model::query::SingularQueryBox,
        ) -> Result<iroha::data_model::query::SingularQueryOutputBox, Self::Error> {
            unreachable!("not used in this test")
        }

        fn start_query(
            &self,
            _query: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            // Return an empty Domain batch to satisfy type expectations
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Domain(vec![])),
                Some(0),
                None,
            ))
        }

        fn continue_query(
            _cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            unreachable!("no continuation in this test")
        }
    }

    #[test]
    fn fixture_key_pair_uses_checked_seed_derivation() {
        assert_checked_seed_derivation(1);
    }

    #[test]
    fn compound_predicate_json_roundtrip() {
        use iroha::data_model::query::dsl::CompoundPredicate;

        let owner = sample_account_id("wonderland", 1);
        let raw = format!(r#"{{"op":"eq","args":[{{"FieldPath":"authority"}},"{owner}"]}}"#);
        let predicate = super::parse_json::<CompoundPredicate<Domain>>(&raw)
            .expect("predicate JSON should parse");

        let serialized = norito::json::to_json(&predicate).expect("serialize predicate");
        assert!(serialized.contains("\"authority\""));
        assert_eq!(
            predicate
                .json_payload()
                .expect("json payload should be stored"),
            serialized.as_str()
        );

        let encoded = norito::codec::Encode::encode(&predicate);
        let decoded: CompoundPredicate<Domain> =
            norito::codec::Decode::decode(&mut encoded.as_slice()).expect("decode predicate");
        let decoded_json = norito::json::to_json(&decoded).expect("re-serialize predicate");
        assert_eq!(decoded_json, serialized);
    }

    #[test]
    fn compound_predicate_json_invalid() {
        use iroha::data_model::query::dsl::CompoundPredicate;

        let err = super::parse_json::<CompoundPredicate<Domain>>("{invalid}")
            .expect_err("invalid JSON must fail");
        assert!(err.to_string().contains("failed to parse JSON"));
    }

    fn query_page_request(query: &QueryWithParams) -> (usize, Option<usize>, usize) {
        let offset = query.params.pagination.offset_value() as usize;
        let limit = query
            .params
            .pagination
            .limit_value()
            .map(|value| value.get() as usize);
        let fetch = query
            .params
            .fetch_size
            .fetch_size
            .unwrap_or(iroha::data_model::query::parameters::DEFAULT_FETCH_SIZE)
            .get()
            .try_into()
            .unwrap_or(100);
        (offset, limit, fetch)
    }

    fn paged_query_parameters() -> (Pagination, FetchSize) {
        (
            Pagination {
                limit: Some(NonZeroU64::new(3).unwrap()),
                offset: 1,
            },
            FetchSize {
                fetch_size: Some(NonZeroU64::new(2).unwrap()),
            },
        )
    }

    #[test]
    fn parse_selector_and_apply_to_builder() {
        // Selector tuple parses from null under the lightweight DSL.
        let tuple: iroha::data_model::query::dsl::SelectorTuple<Domain> =
            super::parse_json("null").expect("parse selector JSON");

        // Build a query with a non-default selector and ensure it executes via a dummy executor
        let exec = DummyExec;
        let builder = QueryBuilder::new(&exec, FindDomains).with_selector_tuple(tuple);
        // Also exercise other params to ensure they pass through
        let builder = builder
            .with_sorting(Sorting::default())
            .with_pagination(Pagination::default())
            .with_fetch_size(FetchSize::default());

        let out: Vec<Domain> = builder.execute_all().expect("exec ok");
        assert!(out.is_empty());
    }

    struct SortExec;

    impl QueryExecutor for SortExec {
        type Cursor = ();
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            _query: iroha::data_model::query::SingularQueryBox,
        ) -> Result<iroha::data_model::query::SingularQueryOutputBox, Self::Error> {
            unreachable!("not used in this test")
        }

        fn start_query(
            &self,
            q: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            // Build three domains with metadata key `rank`: 2, 1, and None
            let mut d1 = domain_fixture("d1", "land", 0x10);
            let mut d2 = domain_fixture("d2", "land", 0x11);
            let d3 = domain_fixture("d3", "land", 0x12);
            insert_rank(d1.metadata_mut(), 2);
            insert_rank(d2.metadata_mut(), 1);

            let mut v = vec![d1, d2, d3];
            let desc = matches!(q.params.sorting.order, Some(SortOrder::Desc));
            sort_and_bounds(
                &mut v,
                q.params.sorting.sort_by_metadata_key.clone(),
                desc,
                |domain, key| domain.metadata().get(key),
                0,
                None,
            );

            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Domain(v)),
                Some(0),
                None,
            ))
        }

        fn continue_query(
            _cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            unreachable!("single batch only")
        }
    }

    fn sorted_domain_names(order: iroha::data_model::query::parameters::SortOrder) -> Vec<String> {
        let exec = SortExec;
        let tuple: iroha::data_model::query::dsl::SelectorTuple<Domain> =
            super::parse_json("null").expect("parse selector JSON");
        let out: Vec<Domain> = QueryBuilder::new(&exec, FindDomains)
            .with_selector_tuple(tuple)
            .with_sorting(rank_sorting(order))
            .execute_all()
            .expect("exec ok");
        out.iter()
            .map(|domain| domain.id().name().to_string())
            .collect()
    }

    #[test]
    fn metadata_sorting_end_to_end() {
        assert_eq!(sorted_domain_names(SortOrder::Asc), ["d2", "d1", "d3"]);
    }

    #[test]
    fn metadata_sorting_domains_desc_end_to_end() {
        assert_eq!(sorted_domain_names(SortOrder::Desc), ["d1", "d2", "d3"]);
    }

    struct SortAccountsExec;

    impl QueryExecutor for SortAccountsExec {
        type Cursor = ();
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            _query: iroha::data_model::query::SingularQueryBox,
        ) -> Result<iroha::data_model::query::SingularQueryOutputBox, Self::Error> {
            unreachable!("not used in this test")
        }

        fn start_query(
            &self,
            q: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            use iroha::data_model::account::Account;
            use iroha::data_model::domain::DomainId;

            let _domain: DomainId = DomainId::try_new("land", "universal").unwrap();
            let id1 = sample_account_id("land", 0x20);
            let id2 = sample_account_id("land", 0x21);
            let id3 = sample_account_id("land", 0x22);

            // Build accounts; builder API needs an authority, use id1 for simplicity
            let mut a1 = Account::new(id1.clone()).build(&id1);
            let mut a2 = Account::new(id2.clone()).build(&id1);
            let a3 = Account::new(id3.clone()).build(&id1);

            // Insert ranks: a2=1, a1=2, a3=None
            insert_rank(&mut a1.metadata, 2);
            insert_rank(&mut a2.metadata, 1);

            let mut v = vec![a1, a2, a3];
            let desc = matches!(q.params.sorting.order, Some(SortOrder::Desc));
            sort_and_bounds(
                &mut v,
                q.params.sorting.sort_by_metadata_key.clone(),
                desc,
                |account, key| account.metadata().get(key),
                0,
                None,
            );

            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Account(v)),
                Some(0),
                None,
            ))
        }

        fn continue_query(
            _cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            unreachable!("single batch only")
        }
    }

    fn sorted_account_ranks(
        order: iroha::data_model::query::parameters::SortOrder,
    ) -> Vec<Option<i64>> {
        use iroha::data_model::account::Account;
        use iroha::data_model::prelude::FindAccounts;

        let exec = SortAccountsExec;
        let tuple: iroha::data_model::query::dsl::SelectorTuple<Account> =
            super::parse_json("null").expect("parse selector JSON");
        let out: Vec<Account> = QueryBuilder::new(&exec, FindAccounts)
            .with_selector_tuple(tuple)
            .with_sorting(rank_sorting(order))
            .execute_all()
            .expect("exec ok");
        let key: Name = "rank".parse().unwrap();
        out.iter()
            .map(|account| {
                account
                    .metadata()
                    .get(&key)
                    .and_then(|value| value.try_into_any_norito::<i64>().ok())
            })
            .collect()
    }

    #[test]
    fn metadata_sorting_accounts_end_to_end() {
        assert_eq!(
            sorted_account_ranks(SortOrder::Asc),
            [Some(1), Some(2), None]
        );
    }

    #[test]
    fn metadata_sorting_accounts_desc_end_to_end() {
        assert_eq!(
            sorted_account_ranks(SortOrder::Desc),
            [Some(2), Some(1), None]
        );
    }

    struct SortAssetDefsExec;

    impl QueryExecutor for SortAssetDefsExec {
        type Cursor = ();
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            _query: iroha::data_model::query::SingularQueryBox,
        ) -> Result<iroha::data_model::query::SingularQueryOutputBox, Self::Error> {
            unreachable!("not used in this test")
        }

        fn start_query(
            &self,
            q: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            use iroha::data_model::asset::id::AssetDefinitionId;
            use iroha::data_model::domain::DomainId;

            let _domain: DomainId = DomainId::try_new("land", "universal").unwrap();
            let owner = sample_account_id("land", 0x30);
            let id1: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
                DomainId::try_new("land", "universal").unwrap(),
                "gold".parse().unwrap(),
            );
            let id2: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
                DomainId::try_new("land", "universal").unwrap(),
                "silver".parse().unwrap(),
            );
            let id3: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
                DomainId::try_new("land", "universal").unwrap(),
                "bronze".parse().unwrap(),
            );

            let mut ad1 = numeric_asset_definition_fixture(id1, &owner);
            let mut ad2 = numeric_asset_definition_fixture(id2, &owner);
            let ad3 = numeric_asset_definition_fixture(id3, &owner);

            // Insert ranks: ad1=2, ad2=1, ad3=None
            insert_rank(ad1.metadata_mut(), 2);
            insert_rank(ad2.metadata_mut(), 1);

            let mut v = vec![ad1, ad2, ad3];
            let desc = matches!(q.params.sorting.order, Some(SortOrder::Desc));
            sort_and_bounds(
                &mut v,
                q.params.sorting.sort_by_metadata_key.clone(),
                desc,
                |definition, key| definition.metadata().get(key),
                0,
                None,
            );

            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::AssetDefinition(v)),
                Some(0),
                None,
            ))
        }

        fn continue_query(
            _cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            unreachable!("single batch only")
        }
    }

    fn sorted_asset_definition_names(
        order: iroha::data_model::query::parameters::SortOrder,
    ) -> Vec<String> {
        use iroha::data_model::asset::definition::AssetDefinition;
        use iroha::data_model::prelude::FindAssetsDefinitions;

        let exec = SortAssetDefsExec;
        let tuple: iroha::data_model::query::dsl::SelectorTuple<AssetDefinition> =
            super::parse_json("null").expect("parse selector JSON");
        let out: Vec<AssetDefinition> = QueryBuilder::new(&exec, FindAssetsDefinitions)
            .with_selector_tuple(tuple)
            .with_sorting(rank_sorting(order))
            .execute_all()
            .expect("exec ok");
        out.iter()
            .map(|definition| definition.id().name().to_string())
            .collect()
    }

    #[test]
    fn metadata_sorting_asset_defs_end_to_end() {
        assert_eq!(
            sorted_asset_definition_names(SortOrder::Asc),
            ["silver", "gold", "bronze"]
        );
    }

    #[test]
    fn metadata_sorting_asset_defs_desc_end_to_end() {
        assert_eq!(
            sorted_asset_definition_names(SortOrder::Desc),
            ["gold", "silver", "bronze"]
        );
    }

    // Pagination + fetch_size over Domains: ensure offset/limit and batching are respected
    use std::sync::atomic::{AtomicUsize, Ordering};

    static PAGED_DOMAINS_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PAGED_DOMAINS_CONTS: AtomicUsize = AtomicUsize::new(0);

    struct PaginatedDomainsExec;

    type DomCursor = PageCursor<Domain>;

    impl QueryExecutor for PaginatedDomainsExec {
        type Cursor = DomCursor;
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            _query: iroha::data_model::query::SingularQueryBox,
        ) -> Result<iroha::data_model::query::SingularQueryOutputBox, Self::Error> {
            unreachable!("not used in this test")
        }

        fn start_query(
            &self,
            q: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            PAGED_DOMAINS_STARTS.fetch_add(1, Ordering::SeqCst);
            // Build 5 domains d0..d4
            let mut domains = Vec::new();
            for i in 0..5 {
                let name = format!("d{i}");
                domains.push(domain_fixture(&name, "universal", 0x40 + i as u8));
            }

            let (offset, limit, fetch) = query_page_request(&q);
            let start = offset.min(domains.len());
            let end = limit
                .map(|l| (start + l).min(domains.len()))
                .unwrap_or(domains.len());
            let (first, remaining, next) =
                first_page(domains, start, end, fetch, &PAGED_DOMAINS_CONTS);
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Domain(first)),
                Some(remaining),
                next,
            ))
        }

        fn continue_query(
            cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            let (batch, remaining, next) = cursor.next_page();
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Domain(batch)),
                Some(remaining),
                next,
            ))
        }
    }

    #[test]
    fn pagination_and_fetch_size_domains() {
        let exec = PaginatedDomainsExec;
        PAGED_DOMAINS_STARTS.store(0, Ordering::SeqCst);
        PAGED_DOMAINS_CONTS.store(0, Ordering::SeqCst);
        let (pagination, fetch_size) = paged_query_parameters();

        let builder = QueryBuilder::new(&exec, FindDomains)
            .with_pagination(pagination)
            .with_fetch_size(fetch_size);

        let out: Vec<Domain> = builder.execute_all().expect("exec ok");
        // Expect exactly 3 items: d1, d2, d3 (offset=1, limit=3), split across batches of 2 and 1 internally
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].id().name().as_ref(), "d1");
        assert_eq!(out[1].id().name().as_ref(), "d2");
        assert_eq!(out[2].id().name().as_ref(), "d3");
        // Cross-check that batches followed fetch_size boundary: first 2, then 1 → 2 batches total
        assert_eq!(PAGED_DOMAINS_STARTS.load(Ordering::SeqCst), 1);
        assert_eq!(PAGED_DOMAINS_CONTS.load(Ordering::SeqCst), 1);
    }

    // Pagination + sorting combined for Domains (ascending and descending)
    type PSDCursor = PageCursor<Domain>;

    static PSD_ASC_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PSD_ASC_CONTS: AtomicUsize = AtomicUsize::new(0);
    static PSD_DESC_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PSD_DESC_CONTS: AtomicUsize = AtomicUsize::new(0);
    struct PagedSortedDomainsExec {
        starts: &'static AtomicUsize,
        continuations: &'static AtomicUsize,
        owner_seed: u8,
    }

    impl QueryExecutor for PagedSortedDomainsExec {
        type Cursor = PSDCursor;
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            _query: iroha::data_model::query::SingularQueryBox,
        ) -> Result<iroha::data_model::query::SingularQueryOutputBox, Self::Error> {
            unreachable!("not used in this test")
        }

        fn start_query(
            &self,
            q: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            self.starts.fetch_add(1, Ordering::SeqCst);
            // Build domains d0..d4 with ranks: d0=2, d1=4, d2=None, d3=1, d4=3
            let mut domains = Vec::new();
            let mk = |name: &str, rank: Option<i64>| {
                let mut d = domain_fixture(name, "universal", self.owner_seed);
                if let Some(r) = rank {
                    insert_rank(d.metadata_mut(), r);
                }
                d
            };
            domains.push(mk("d0", Some(2)));
            domains.push(mk("d1", Some(4)));
            domains.push(mk("d2", None));
            domains.push(mk("d3", Some(1)));
            domains.push(mk("d4", Some(3)));

            let desc = matches!(
                q.params.sorting.order,
                Some(iroha::data_model::query::parameters::SortOrder::Desc)
            );
            let (offset, limit, fetch) = query_page_request(&q);
            let (start, end) = sort_and_bounds(
                &mut domains,
                q.params.sorting.sort_by_metadata_key.clone(),
                desc,
                |d, k| d.metadata().get(k),
                offset,
                limit,
            );
            let (first, remaining, next) =
                first_page(domains, start, end, fetch, self.continuations);
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Domain(first)),
                Some(remaining),
                next,
            ))
        }

        fn continue_query(
            cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            let (batch, remaining, next) = cursor.next_page();
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Domain(batch)),
                Some(remaining),
                next,
            ))
        }
    }

    fn paged_domain_names(
        order: iroha::data_model::query::parameters::SortOrder,
        owner_seed: u8,
        starts: &'static AtomicUsize,
        continuations: &'static AtomicUsize,
    ) -> Vec<String> {
        starts.store(0, Ordering::SeqCst);
        continuations.store(0, Ordering::SeqCst);
        let exec = PagedSortedDomainsExec {
            starts,
            continuations,
            owner_seed,
        };
        let (pagination, fetch_size) = paged_query_parameters();
        let out: Vec<Domain> = QueryBuilder::new(&exec, FindDomains)
            .with_sorting(rank_sorting(order))
            .with_pagination(pagination)
            .with_fetch_size(fetch_size)
            .execute_all()
            .expect("exec ok");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(continuations.load(Ordering::SeqCst), 1);
        out.iter()
            .map(|domain| domain.id().name().to_string())
            .collect()
    }

    #[test]
    fn pagination_sorting_domains_asc() {
        assert_eq!(
            paged_domain_names(SortOrder::Asc, 0x50, &PSD_ASC_STARTS, &PSD_ASC_CONTS),
            ["d0", "d4", "d1"]
        );
    }

    #[test]
    fn pagination_sorting_domains_desc() {
        assert_eq!(
            paged_domain_names(SortOrder::Desc, 0x51, &PSD_DESC_STARTS, &PSD_DESC_CONTS),
            ["d4", "d0", "d3"]
        );
    }

    // Sorting + pagination + batching for Accounts
    static PSA_ASC_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PSA_ASC_CONTS: AtomicUsize = AtomicUsize::new(0);
    static PSA_DESC_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PSA_DESC_CONTS: AtomicUsize = AtomicUsize::new(0);
    #[derive(Clone, Copy)]
    enum AccountPageFixture {
        Ranked { seed_base: u8 },
        Positional,
    }

    struct PagedSortedAccountsExec {
        starts: &'static AtomicUsize,
        continuations: &'static AtomicUsize,
        fixture: AccountPageFixture,
    }

    type PSACursor = PageCursor<iroha::data_model::account::Account>;

    impl QueryExecutor for PagedSortedAccountsExec {
        type Cursor = PSACursor;
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            _query: iroha::data_model::query::SingularQueryBox,
        ) -> Result<iroha::data_model::query::SingularQueryOutputBox, Self::Error> {
            unreachable!("not used in this test")
        }

        fn start_query(
            &self,
            q: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            self.starts.fetch_add(1, Ordering::SeqCst);
            use iroha::data_model::account::Account;
            use iroha::data_model::domain::DomainId;

            let _domain: DomainId = DomainId::try_new("land", "universal").unwrap();
            let seed_base = match self.fixture {
                AccountPageFixture::Ranked { seed_base } => seed_base,
                AccountPageFixture::Positional => 0x80,
            };
            let mut accounts: Vec<Account> = (0..5)
                .map(|index| {
                    let id = sample_account_id("land", seed_base + index as u8);
                    // owner for builder is arbitrary for this harness
                    let mut account = Account::new(id.clone()).build(&id);
                    if matches!(self.fixture, AccountPageFixture::Positional) {
                        account
                            .metadata
                            .insert("pos".parse().unwrap(), Json::from(norito::json!(index)));
                    }
                    account
                })
                .collect();
            if matches!(self.fixture, AccountPageFixture::Ranked { .. }) {
                for (index, rank) in [(0, 2), (1, 4), (3, 1), (4, 3)] {
                    insert_rank(&mut accounts[index].metadata, rank);
                }
            }

            let desc = matches!(
                q.params.sorting.order,
                Some(iroha::data_model::query::parameters::SortOrder::Desc)
            );
            let (offset, limit, fetch) = query_page_request(&q);
            let (start, end) = sort_and_bounds(
                &mut accounts,
                q.params.sorting.sort_by_metadata_key.clone(),
                desc,
                |a, k| a.metadata().get(k),
                offset,
                limit,
            );
            let (first, remaining, next) =
                first_page(accounts, start, end, fetch, self.continuations);
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Account(first)),
                Some(remaining),
                next,
            ))
        }

        fn continue_query(
            cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            let (batch, remaining, next) = cursor.next_page();
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Account(batch)),
                Some(remaining),
                next,
            ))
        }
    }

    fn paged_account_values(
        order: Option<iroha::data_model::query::parameters::SortOrder>,
        fixture: AccountPageFixture,
        metadata_key: &str,
        starts: &'static AtomicUsize,
        continuations: &'static AtomicUsize,
    ) -> Vec<Option<i64>> {
        use iroha::data_model::prelude::FindAccounts;
        starts.store(0, Ordering::SeqCst);
        continuations.store(0, Ordering::SeqCst);
        let exec = PagedSortedAccountsExec {
            starts,
            continuations,
            fixture,
        };
        let (pagination, fetch_size) = paged_query_parameters();
        let out: Vec<iroha::data_model::account::Account> = QueryBuilder::new(&exec, FindAccounts)
            .with_sorting(order.map(rank_sorting).unwrap_or_default())
            .with_pagination(pagination)
            .with_fetch_size(fetch_size)
            .execute_all()
            .expect("exec ok");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(continuations.load(Ordering::SeqCst), 1);
        let key: Name = metadata_key.parse().unwrap();
        out.iter()
            .map(|account| {
                account
                    .metadata()
                    .get(&key)
                    .and_then(|value| value.try_into_any_norito::<i64>().ok())
            })
            .collect()
    }

    #[test]
    fn pagination_sorting_accounts_asc() {
        assert_eq!(
            paged_account_values(
                Some(SortOrder::Asc),
                AccountPageFixture::Ranked { seed_base: 0xA0 },
                "rank",
                &PSA_ASC_STARTS,
                &PSA_ASC_CONTS,
            ),
            [Some(2), Some(3), Some(4)]
        );
    }

    #[test]
    fn pagination_sorting_accounts_desc() {
        assert_eq!(
            paged_account_values(
                Some(SortOrder::Desc),
                AccountPageFixture::Ranked { seed_base: 0xB0 },
                "rank",
                &PSA_DESC_STARTS,
                &PSA_DESC_CONTS,
            ),
            [Some(3), Some(2), Some(1)]
        );
    }

    // Sorting + pagination + batching for AssetDefinitions
    static PSAD_ASC_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PSAD_ASC_CONTS: AtomicUsize = AtomicUsize::new(0);
    static PSAD_DESC_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PSAD_DESC_CONTS: AtomicUsize = AtomicUsize::new(0);
    #[derive(Clone, Copy)]
    enum AssetDefinitionPageFixture {
        Ranked { owner_seed: u8 },
        Positional,
    }

    struct PagedSortedAssetDefsExec {
        starts: &'static AtomicUsize,
        continuations: &'static AtomicUsize,
        fixture: AssetDefinitionPageFixture,
    }

    type PSADCursor = PageCursor<iroha::data_model::asset::definition::AssetDefinition>;

    impl QueryExecutor for PagedSortedAssetDefsExec {
        type Cursor = PSADCursor;
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            _query: iroha::data_model::query::SingularQueryBox,
        ) -> Result<iroha::data_model::query::SingularQueryOutputBox, Self::Error> {
            unreachable!("not used in this test")
        }

        fn start_query(
            &self,
            q: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            self.starts.fetch_add(1, Ordering::SeqCst);
            use iroha::data_model::asset::definition::AssetDefinition;
            use iroha::data_model::asset::id::AssetDefinitionId;
            use iroha::data_model::domain::DomainId;

            let domain: DomainId = DomainId::try_new("land", "universal").unwrap();
            let owner_seed = match self.fixture {
                AssetDefinitionPageFixture::Ranked { owner_seed } => owner_seed,
                AssetDefinitionPageFixture::Positional => 0x90,
            };
            let owner = sample_account_id("land", owner_seed);

            let ids: Vec<AssetDefinitionId> = (0..5)
                .map(|i| AssetDefinitionId::new(domain.clone(), format!("ad{i}").parse().unwrap()))
                .collect();
            let mut defs: Vec<AssetDefinition> = ids
                .into_iter()
                .enumerate()
                .map(|(index, id)| {
                    let mut definition = numeric_asset_definition_fixture(id, &owner);
                    if matches!(self.fixture, AssetDefinitionPageFixture::Positional) {
                        definition
                            .metadata_mut()
                            .insert("pos".parse().unwrap(), Json::from(norito::json!(index)));
                    }
                    definition
                })
                .collect();
            if matches!(self.fixture, AssetDefinitionPageFixture::Ranked { .. }) {
                for (index, rank) in [(0, 2), (1, 4), (3, 1), (4, 3)] {
                    insert_rank(defs[index].metadata_mut(), rank);
                }
            }

            let desc = matches!(
                q.params.sorting.order,
                Some(iroha::data_model::query::parameters::SortOrder::Desc)
            );
            let (offset, limit, fetch) = query_page_request(&q);
            let (start, end) = sort_and_bounds(
                &mut defs,
                q.params.sorting.sort_by_metadata_key.clone(),
                desc,
                |ad, k| ad.metadata().get(k),
                offset,
                limit,
            );
            let (first, remaining, next) = first_page(defs, start, end, fetch, self.continuations);
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::AssetDefinition(first)),
                Some(remaining),
                next,
            ))
        }

        fn continue_query(
            cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            let (batch, remaining, next) = cursor.next_page();
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::AssetDefinition(batch)),
                Some(remaining),
                next,
            ))
        }
    }

    fn paged_asset_definition_values(
        order: Option<iroha::data_model::query::parameters::SortOrder>,
        fixture: AssetDefinitionPageFixture,
        metadata_key: &str,
        starts: &'static AtomicUsize,
        continuations: &'static AtomicUsize,
    ) -> Vec<Option<i64>> {
        use iroha::data_model::prelude::FindAssetsDefinitions;
        starts.store(0, Ordering::SeqCst);
        continuations.store(0, Ordering::SeqCst);
        let exec = PagedSortedAssetDefsExec {
            starts,
            continuations,
            fixture,
        };
        let (pagination, fetch_size) = paged_query_parameters();
        let out: Vec<iroha::data_model::asset::definition::AssetDefinition> =
            QueryBuilder::new(&exec, FindAssetsDefinitions)
                .with_sorting(order.map(rank_sorting).unwrap_or_default())
                .with_pagination(pagination)
                .with_fetch_size(fetch_size)
                .execute_all()
                .expect("exec ok");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(continuations.load(Ordering::SeqCst), 1);
        let key: Name = metadata_key.parse().unwrap();
        out.iter()
            .map(|definition| {
                definition
                    .metadata()
                    .get(&key)
                    .and_then(|value| value.try_into_any_norito::<i64>().ok())
            })
            .collect()
    }

    #[test]
    fn pagination_sorting_asset_defs_asc() {
        assert_eq!(
            paged_asset_definition_values(
                Some(SortOrder::Asc),
                AssetDefinitionPageFixture::Ranked { owner_seed: 0x60 },
                "rank",
                &PSAD_ASC_STARTS,
                &PSAD_ASC_CONTS,
            ),
            [Some(2), Some(3), Some(4)]
        );
    }

    #[test]
    fn pagination_sorting_asset_defs_desc() {
        assert_eq!(
            paged_asset_definition_values(
                Some(SortOrder::Desc),
                AssetDefinitionPageFixture::Ranked { owner_seed: 0x61 },
                "rank",
                &PSAD_DESC_STARTS,
                &PSAD_DESC_CONTS,
            ),
            [Some(3), Some(2), Some(1)]
        );
    }

    // NFT sorting by content metadata
    struct SortNftsExec;

    impl QueryExecutor for SortNftsExec {
        type Cursor = ();
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            _query: iroha::data_model::query::SingularQueryBox,
        ) -> Result<iroha::data_model::query::SingularQueryOutputBox, Self::Error> {
            unreachable!("not used in this test")
        }

        fn start_query(
            &self,
            q: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            use iroha::data_model::domain::DomainId;
            use iroha::data_model::nft::{Nft, NftId};

            let _domain: DomainId = DomainId::try_new("art", "universal").unwrap();
            let owner = sample_account_id("art", 0x70);
            let id1: NftId = "n1$art".parse().unwrap();
            let id2: NftId = "n2$art".parse().unwrap();
            let id3: NftId = "n3$art".parse().unwrap();

            let mut n1 = Nft::new(id1, Default::default()).build(owner.account());
            let mut n2 = Nft::new(id2, Default::default()).build(owner.account());
            let n3 = Nft::new(id3, Default::default()).build(owner.account());

            insert_rank(&mut n1.content, 2);
            insert_rank(&mut n2.content, 1);

            let mut v = vec![n1, n2, n3];
            let desc = matches!(
                q.params.sorting.order,
                Some(iroha::data_model::query::parameters::SortOrder::Desc)
            );
            sort_and_bounds(
                &mut v,
                q.params.sorting.sort_by_metadata_key.clone(),
                desc,
                |nft, key| nft.content().get(key),
                0,
                None,
            );

            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Nft(v)),
                Some(0),
                None,
            ))
        }

        fn continue_query(
            _cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            unreachable!("single batch only")
        }
    }

    fn sorted_nft_names(order: iroha::data_model::query::parameters::SortOrder) -> Vec<String> {
        use iroha::data_model::nft::Nft;
        use iroha::data_model::prelude::FindNfts;

        let exec = SortNftsExec;
        let tuple: iroha::data_model::query::dsl::SelectorTuple<Nft> =
            super::parse_json("null").expect("parse selector JSON");
        let out: Vec<Nft> = QueryBuilder::new(&exec, FindNfts)
            .with_selector_tuple(tuple)
            .with_sorting(rank_sorting(order))
            .execute_all()
            .expect("exec ok");
        out.iter().map(|nft| nft.id().name().to_string()).collect()
    }

    #[test]
    fn metadata_sorting_nfts_end_to_end() {
        assert_eq!(sorted_nft_names(SortOrder::Asc), ["n2", "n1", "n3"]);
    }

    #[test]
    fn metadata_sorting_nfts_desc_end_to_end() {
        assert_eq!(sorted_nft_names(SortOrder::Desc), ["n1", "n2", "n3"]);
    }

    // Sorting + pagination + batching for NFTs
    static PSN_ASC_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PSN_ASC_CONTS: AtomicUsize = AtomicUsize::new(0);
    static PSN_DESC_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PSN_DESC_CONTS: AtomicUsize = AtomicUsize::new(0);
    struct PagedSortedNftsExec {
        starts: &'static AtomicUsize,
        continuations: &'static AtomicUsize,
        owner_seed: u8,
    }

    type PSNCursor = PageCursor<iroha::data_model::nft::Nft>;

    impl QueryExecutor for PagedSortedNftsExec {
        type Cursor = PSNCursor;
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            _query: iroha::data_model::query::SingularQueryBox,
        ) -> Result<iroha::data_model::query::SingularQueryOutputBox, Self::Error> {
            unreachable!("not used in this test")
        }

        fn start_query(
            &self,
            q: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            self.starts.fetch_add(1, Ordering::SeqCst);
            use iroha::data_model::domain::DomainId;
            use iroha::data_model::nft::{Nft, NftId};

            let _domain: DomainId = DomainId::try_new("art", "universal").unwrap();
            let owner = sample_account_id("art", self.owner_seed);

            // Build NFTs n0..n4 with ranks: n0=2, n1=4, n2=None, n3=1, n4=3
            let ids: Vec<NftId> = (0..5)
                .map(|i| format!("n{i}$art").parse().unwrap())
                .collect();
            let mut nfts: Vec<Nft> = ids
                .into_iter()
                .map(|id| Nft::new(id, Default::default()).build(owner.account()))
                .collect();
            for (index, rank) in [(0, 2), (1, 4), (3, 1), (4, 3)] {
                insert_rank(&mut nfts[index].content, rank);
            }

            let desc = matches!(
                q.params.sorting.order,
                Some(iroha::data_model::query::parameters::SortOrder::Desc)
            );
            let (offset, limit, fetch) = query_page_request(&q);
            let (start, end) = sort_and_bounds(
                &mut nfts,
                q.params.sorting.sort_by_metadata_key.clone(),
                desc,
                |nft, key| nft.content().get(key),
                offset,
                limit,
            );
            let (first, remaining, next) = first_page(nfts, start, end, fetch, self.continuations);
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Nft(first)),
                Some(remaining),
                next,
            ))
        }

        fn continue_query(
            cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            let (batch, remaining, next) = cursor.next_page();
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Nft(batch)),
                Some(remaining),
                next,
            ))
        }
    }

    fn paged_nft_names(
        order: iroha::data_model::query::parameters::SortOrder,
        owner_seed: u8,
        starts: &'static AtomicUsize,
        continuations: &'static AtomicUsize,
    ) -> Vec<String> {
        use iroha::data_model::prelude::FindNfts;
        starts.store(0, Ordering::SeqCst);
        continuations.store(0, Ordering::SeqCst);
        let exec = PagedSortedNftsExec {
            starts,
            continuations,
            owner_seed,
        };
        let (pagination, fetch_size) = paged_query_parameters();
        let out: Vec<iroha::data_model::nft::Nft> = QueryBuilder::new(&exec, FindNfts)
            .with_sorting(rank_sorting(order))
            .with_pagination(pagination)
            .with_fetch_size(fetch_size)
            .execute_all()
            .expect("exec ok");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(continuations.load(Ordering::SeqCst), 1);
        out.iter().map(|nft| nft.id().name().to_string()).collect()
    }

    #[test]
    fn pagination_sorting_nfts_asc() {
        assert_eq!(
            paged_nft_names(SortOrder::Asc, 0x71, &PSN_ASC_STARTS, &PSN_ASC_CONTS),
            ["n0", "n4", "n1"]
        );
    }

    #[test]
    fn pagination_sorting_nfts_desc() {
        assert_eq!(
            paged_nft_names(SortOrder::Desc, 0x72, &PSN_DESC_STARTS, &PSN_DESC_CONTS),
            ["n4", "n0", "n3"]
        );
    }

    // Pagination for Accounts and Asset Definitions
    static PAGED_ACCOUNTS_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PAGED_ACCOUNTS_CONTS: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn pagination_and_fetch_size_accounts() {
        assert_eq!(
            paged_account_values(
                None,
                AccountPageFixture::Positional,
                "pos",
                &PAGED_ACCOUNTS_STARTS,
                &PAGED_ACCOUNTS_CONTS,
            ),
            [Some(1), Some(2), Some(3)]
        );
    }

    static PAGED_ADS_STARTS: AtomicUsize = AtomicUsize::new(0);
    static PAGED_ADS_CONTS: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn pagination_and_fetch_size_asset_defs() {
        assert_eq!(
            paged_asset_definition_values(
                None,
                AssetDefinitionPageFixture::Positional,
                "pos",
                &PAGED_ADS_STARTS,
                &PAGED_ADS_CONTS,
            ),
            [Some(1), Some(2), Some(3)]
        );
    }
}

// Experimental: feature-gated integration harness for CLI queries.
//
// This module sketches how to exercise CLI query flows against a mock server or
// embedded state once server-side selectors/projections are fully enabled.
// It is intentionally behind a feature and unused by default to avoid pulling
// additional dependencies or affecting production builds.
#[cfg(all(test, feature = "cli_integration_harness"))]
mod cli_integration_harness {
    use super::*;
    use std::{collections::BTreeMap, num::NonZeroU64};

    use eyre::eyre;
    #[cfg(feature = "ids_projection")]
    use iroha::data_model::query::QueryItemKind;
    use iroha::data_model::query::runtime::AbiVersion;
    use iroha::data_model::{
        account::{Account, AccountId},
        asset::{Asset, AssetId},
        domain::{Domain, DomainId},
        executor::ExecutorDataModel,
        parameter::Parameters,
        proof::{ProofId, ProofRecord},
        query::{
            QueryOutputBatchBox, QueryOutputBatchBoxTuple, QueryWithParams, SingularQueryBox,
            SingularQueryOutputBox,
            builder::{QueryBuilder, QueryExecutor},
            parameters::{FetchSize, SortOrder},
        },
        smart_contract::manifest::ContractManifest,
    };
    use iroha_crypto::Hash;
    #[cfg(feature = "ids_projection")]
    use norito::codec::Decode;

    /// Minimal mock server for iterable queries; returns static payloads by type.
    #[derive(Default)]
    pub struct MockQueryServer {
        pub domains: Vec<iroha::data_model::domain::Domain>,
        pub accounts: Vec<iroha::data_model::account::Account>,
        pub triggers: Vec<iroha::data_model::trigger::Trigger>,
        pub asset_defs: Vec<iroha::data_model::asset::definition::AssetDefinition>,
        pub executor_data_model: Option<ExecutorDataModel>,
        pub parameters: Option<Parameters>,
        pub proof_records: BTreeMap<ProofId, ProofRecord>,
        pub manifests: BTreeMap<Hash, ContractManifest>,
        pub abi_version: Option<AbiVersion>,
        pub assets: BTreeMap<AssetId, Asset>,
    }

    #[test]
    fn fixture_key_pair_uses_checked_seed_derivation() {
        assert_checked_seed_derivation(1);
    }

    #[cfg(feature = "ids_projection")]
    mod projection_fixtures {
        use super::*;
        use iroha::data_model::{
            asset::{definition::AssetDefinition, id::AssetDefinitionId},
            prelude::NumericSpec,
            query::{
                QueryWithFilter,
                dsl::{CompoundPredicate, SelectorTuple},
                parameters::QueryParams,
            },
        };

        pub(super) fn domain_ids_query(params: QueryParams) -> QueryWithParams {
            let query = QueryWithFilter::new_with_query(
                (),
                CompoundPredicate::<Domain>::PASS,
                SelectorTuple::<Domain>::ids_only(),
            );
            let qbox: iroha::data_model::query::QueryBox<QueryOutputBatchBox> = query.into();
            QueryWithParams::new(&qbox, params)
        }

        pub(super) fn account_ids_query(params: QueryParams) -> QueryWithParams {
            let query = QueryWithFilter::new_with_query(
                (),
                CompoundPredicate::<Account>::PASS,
                SelectorTuple::<Account>::ids_only(),
            );
            let qbox: iroha::data_model::query::QueryBox<QueryOutputBatchBox> = query.into();
            QueryWithParams::new(&qbox, params)
        }

        pub(super) fn asset_definition_ids_query(params: QueryParams) -> QueryWithParams {
            let query = QueryWithFilter::new_with_query(
                (),
                CompoundPredicate::<AssetDefinition>::PASS,
                SelectorTuple::<AssetDefinition>::ids_only(),
            );
            let qbox: iroha::data_model::query::QueryBox<QueryOutputBatchBox> = query.into();
            QueryWithParams::new(&qbox, params)
        }

        pub(super) fn asset_definition_id(name: &str) -> AssetDefinitionId {
            AssetDefinitionId::new(
                DomainId::try_new("w", "universal").unwrap(),
                name.parse().unwrap(),
            )
        }

        pub(super) fn asset_definition(owner: &AccountId, name: &str) -> AssetDefinition {
            let id = asset_definition_id(name);
            AssetDefinition::new(id.clone(), NumericSpec::default())
                .with_name(id.name().to_string())
                .build(owner.account())
        }
    }

    #[cfg(feature = "ids_projection")]
    fn query_projects_domain_ids(query: &QueryWithParams) -> bool {
        query
            .query_box()
            .and_then(
                iroha::data_model::query::iter_query_inner::<iroha::data_model::domain::Domain>,
            )
            .is_some_and(|erased| erased.selector().is_ids_only())
            || query
                .fast_dsl_parts()
                .is_some_and(|(item_kind, _, selector_bytes, _)| {
                    if item_kind != QueryItemKind::Domain {
                        return false;
                    }
                    let mut cursor = selector_bytes;
                    let selector: iroha::data_model::query::dsl::SelectorTuple<
                        iroha::data_model::domain::Domain,
                    > = match Decode::decode(&mut cursor) {
                        Ok(selector) => selector,
                        Err(_) => return false,
                    };
                    selector.is_ids_only()
                })
    }

    #[cfg(feature = "ids_projection")]
    fn query_projects_account_ids(query: &QueryWithParams) -> bool {
        query
            .query_box()
            .and_then(
                iroha::data_model::query::iter_query_inner::<iroha::data_model::account::Account>,
            )
            .is_some_and(|erased| erased.selector().is_ids_only())
            || query
                .fast_dsl_parts()
                .is_some_and(|(item_kind, _, selector_bytes, _)| {
                    if item_kind != QueryItemKind::Account {
                        return false;
                    }
                    let mut cursor = selector_bytes;
                    let selector: iroha::data_model::query::dsl::SelectorTuple<
                        iroha::data_model::account::Account,
                    > = match Decode::decode(&mut cursor) {
                        Ok(selector) => selector,
                        Err(_) => return false,
                    };
                    selector.is_ids_only()
                })
    }

    #[cfg(feature = "ids_projection")]
    fn query_projects_asset_definition_ids(query: &QueryWithParams) -> bool {
        query
            .query_box()
            .and_then(
                iroha::data_model::query::iter_query_inner::<
                    iroha::data_model::asset::definition::AssetDefinition,
                >,
            )
            .is_some_and(|erased| erased.selector().is_ids_only())
            || query
                .fast_dsl_parts()
                .is_some_and(|(item_kind, _, selector_bytes, _)| {
                    if item_kind != QueryItemKind::AssetDefinition {
                        return false;
                    }
                    let mut cursor = selector_bytes;
                    let selector: iroha::data_model::query::dsl::SelectorTuple<
                        iroha::data_model::asset::definition::AssetDefinition,
                    > = match Decode::decode(&mut cursor) {
                        Ok(selector) => selector,
                        Err(_) => return false,
                    };
                    selector.is_ids_only()
                })
    }

    // Cursor that carries the remaining items and fetch size
    pub enum MockCursor {
        Domains {
            items: Vec<iroha::data_model::domain::Domain>,
            idx: usize,
            fetch: usize,
        },
        Accounts {
            items: Vec<iroha::data_model::account::Account>,
            idx: usize,
            fetch: usize,
        },
        AssetDefs {
            items: Vec<iroha::data_model::asset::definition::AssetDefinition>,
            idx: usize,
            fetch: usize,
        },
        #[cfg(feature = "ids_projection")]
        DomainIds {
            ids: Vec<iroha::data_model::domain::DomainId>,
            idx: usize,
            fetch: usize,
        },
        #[cfg(feature = "ids_projection")]
        AccountIds {
            ids: Vec<iroha::data_model::account::AccountId>,
            idx: usize,
            fetch: usize,
        },
        #[cfg(feature = "ids_projection")]
        AssetDefIds {
            ids: Vec<iroha::data_model::asset::id::AssetDefinitionId>,
            idx: usize,
            fetch: usize,
        },
    }

    impl QueryExecutor for MockQueryServer {
        type Cursor = MockCursor;
        type Error = eyre::Report;

        fn execute_singular_query(
            &self,
            query: SingularQueryBox,
        ) -> Result<SingularQueryOutputBox, Self::Error> {
            match query {
                SingularQueryBox::FindExecutorDataModel(_) => self
                    .executor_data_model
                    .clone()
                    .map(SingularQueryOutputBox::ExecutorDataModel)
                    .ok_or_else(|| eyre!("executor data model not configured in MockQueryServer")),
                SingularQueryBox::FindParameters(_) => self
                    .parameters
                    .clone()
                    .map(SingularQueryOutputBox::Parameters)
                    .ok_or_else(|| eyre!("parameters not configured in MockQueryServer")),
                SingularQueryBox::FindAccountById(req) => self
                    .accounts
                    .iter()
                    .find(|account| account.id() == req.account_id())
                    .cloned()
                    .map(SingularQueryOutputBox::Account)
                    .ok_or_else(|| eyre!(format!("account `{}` not found", req.account_id()))),
                SingularQueryBox::FindProofRecordById(req) => self
                    .proof_records
                    .get(&req.id)
                    .cloned()
                    .map(SingularQueryOutputBox::ProofRecord)
                    .ok_or_else(|| eyre!(format!("proof record `{}` not found", req.id))),
                SingularQueryBox::FindContractManifestByCodeHash(req) => self
                    .manifests
                    .get(&req.code_hash)
                    .cloned()
                    .map(SingularQueryOutputBox::ContractManifest)
                    .ok_or_else(|| eyre!("contract manifest not found for supplied code hash")),
                SingularQueryBox::FindAbiVersion(_) => self
                    .abi_version
                    .clone()
                    .map(SingularQueryOutputBox::AbiVersion)
                    .ok_or_else(|| eyre!("ABI version not configured in MockQueryServer")),
                SingularQueryBox::FindAssetById(req) => self
                    .assets
                    .get(req.asset_id())
                    .cloned()
                    .map(SingularQueryOutputBox::Asset)
                    .ok_or_else(|| eyre!(format!("asset `{}` not found", req.asset_id()))),
                SingularQueryBox::FindTriggerById(req) => self
                    .triggers
                    .iter()
                    .find(|trigger| trigger.id() == req.trigger_id())
                    .cloned()
                    .map(SingularQueryOutputBox::Trigger)
                    .ok_or_else(|| eyre!(format!("trigger `{}` not found", req.trigger_id()))),
                other => Err(eyre!(format!(
                    "query `{other:?}` not supported in MockQueryServer"
                ))),
            }
        }

        fn start_query(
            &self,
            query: QueryWithParams,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            // Apply simple sorting by metadata key for known item types
            let sort_by = query.params.sorting.sort_by_metadata_key.clone();
            let desc = matches!(
                query.params.sorting.order,
                Some(iroha::data_model::query::parameters::SortOrder::Desc)
            );
            let fetch: usize = query
                .params
                .fetch_size
                .fetch_size
                .unwrap_or(iroha::data_model::query::parameters::DEFAULT_FETCH_SIZE)
                .get()
                .try_into()
                .unwrap_or(100);
            let offset: usize = query.params.pagination.offset_value() as usize;
            let limit: Option<usize> = query
                .params
                .pagination
                .limit_value()
                .map(|n| n.get() as usize);

            if !self.domains.is_empty() {
                let mut v = self.domains.clone();
                let (start, end) = sort_and_bounds(
                    &mut v,
                    sort_by,
                    desc,
                    |domain, key| domain.metadata().get(key),
                    offset,
                    limit,
                );
                let first_end = start.saturating_add(fetch).min(end);
                let first = v[start..first_end].to_vec();
                let remaining = end.saturating_sub(first_end) as u64;
                // Detect ids-only selector for domains
                #[cfg(feature = "ids_projection")]
                if query_projects_domain_ids(&query) {
                    let first_ids: Vec<_> = first.iter().map(|d| d.id().clone()).collect();
                    let remaining_ids: Vec<_> =
                        v[first_end..end].iter().map(|d| d.id().clone()).collect();
                    let next = if remaining > 0 {
                        Some(MockCursor::DomainIds {
                            ids: remaining_ids,
                            idx: 0,
                            fetch,
                        })
                    } else {
                        None
                    };
                    return Ok((
                        QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::DomainId(
                            first_ids,
                        )),
                        Some(remaining),
                        next,
                    ));
                }
                let next = if remaining > 0 {
                    Some(MockCursor::Domains {
                        items: v[first_end..end].to_vec(),
                        idx: 0,
                        fetch,
                    })
                } else {
                    None
                };
                return Ok((
                    QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Domain(first)),
                    Some(remaining),
                    next,
                ));
            }
            if !self.accounts.is_empty() {
                let mut v = self.accounts.clone();
                let (start, end) = sort_and_bounds(
                    &mut v,
                    sort_by,
                    desc,
                    |account, key| account.metadata().get(key),
                    offset,
                    limit,
                );
                let first_end = start.saturating_add(fetch).min(end);
                let first = v[start..first_end].to_vec();
                let remaining = end.saturating_sub(first_end) as u64;
                #[cfg(feature = "ids_projection")]
                if query_projects_account_ids(&query) {
                    let first_ids: Vec<_> = first.iter().map(|a| a.id().clone()).collect();
                    let remaining_ids: Vec<_> =
                        v[first_end..end].iter().map(|a| a.id().clone()).collect();
                    let next = if remaining > 0 {
                        Some(MockCursor::AccountIds {
                            ids: remaining_ids,
                            idx: 0,
                            fetch,
                        })
                    } else {
                        None
                    };
                    return Ok((
                        QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::AccountId(
                            first_ids,
                        )),
                        Some(remaining),
                        next,
                    ));
                }
                let next = if remaining > 0 {
                    Some(MockCursor::Accounts {
                        items: v[first_end..end].to_vec(),
                        idx: 0,
                        fetch,
                    })
                } else {
                    None
                };
                return Ok((
                    QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Account(first)),
                    Some(remaining),
                    next,
                ));
            }
            if !self.asset_defs.is_empty() {
                let mut v = self.asset_defs.clone();
                let (start, end) = sort_and_bounds(
                    &mut v,
                    sort_by,
                    desc,
                    |definition, key| definition.metadata().get(key),
                    offset,
                    limit,
                );
                let first_end = start.saturating_add(fetch).min(end);
                let first = v[start..first_end].to_vec();
                let remaining = end.saturating_sub(first_end) as u64;
                #[cfg(feature = "ids_projection")]
                if query_projects_asset_definition_ids(&query) {
                    let first_ids: Vec<_> = first.iter().map(|ad| ad.id().clone()).collect();
                    let remaining_ids: Vec<_> =
                        v[first_end..end].iter().map(|ad| ad.id().clone()).collect();
                    let next = if remaining > 0 {
                        Some(MockCursor::AssetDefIds {
                            ids: remaining_ids,
                            idx: 0,
                            fetch,
                        })
                    } else {
                        None
                    };
                    return Ok((
                        QueryOutputBatchBoxTuple::from_batch(
                            QueryOutputBatchBox::AssetDefinitionId(first_ids),
                        ),
                        Some(remaining),
                        next,
                    ));
                }
                let next = if remaining > 0 {
                    Some(MockCursor::AssetDefs {
                        items: v[first_end..end].to_vec(),
                        idx: 0,
                        fetch,
                    })
                } else {
                    None
                };
                return Ok((
                    QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::AssetDefinition(
                        first,
                    )),
                    Some(remaining),
                    next,
                ));
            }
            Ok((
                QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::String(vec![])),
                Some(0),
                None,
            ))
        }

        fn continue_query(
            cursor: Self::Cursor,
        ) -> Result<(QueryOutputBatchBoxTuple, Option<u64>, Option<Self::Cursor>), Self::Error>
        {
            match cursor {
                MockCursor::Domains { items, idx, fetch } => {
                    let (batch, remaining, next) = PageCursor::at(items, idx, fetch).next_page();
                    let next = next.map(|cursor| MockCursor::Domains {
                        items: cursor.items,
                        idx: cursor.idx,
                        fetch: cursor.fetch,
                    });
                    Ok((
                        QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Domain(batch)),
                        Some(remaining),
                        next,
                    ))
                }
                MockCursor::Accounts { items, idx, fetch } => {
                    let (batch, remaining, next) = PageCursor::at(items, idx, fetch).next_page();
                    let next = next.map(|cursor| MockCursor::Accounts {
                        items: cursor.items,
                        idx: cursor.idx,
                        fetch: cursor.fetch,
                    });
                    Ok((
                        QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Account(batch)),
                        Some(remaining),
                        next,
                    ))
                }
                MockCursor::AssetDefs { items, idx, fetch } => {
                    let (batch, remaining, next) = PageCursor::at(items, idx, fetch).next_page();
                    let next = next.map(|cursor| MockCursor::AssetDefs {
                        items: cursor.items,
                        idx: cursor.idx,
                        fetch: cursor.fetch,
                    });
                    Ok((
                        QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::AssetDefinition(
                            batch,
                        )),
                        Some(remaining),
                        next,
                    ))
                }
                #[cfg(feature = "ids_projection")]
                MockCursor::DomainIds { ids, idx, fetch } => {
                    let (batch, remaining, next) = PageCursor::at(ids, idx, fetch).next_page();
                    let next = next.map(|cursor| MockCursor::DomainIds {
                        ids: cursor.items,
                        idx: cursor.idx,
                        fetch: cursor.fetch,
                    });
                    Ok((
                        QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::DomainId(batch)),
                        Some(remaining),
                        next,
                    ))
                }
                #[cfg(feature = "ids_projection")]
                MockCursor::AccountIds { ids, idx, fetch } => {
                    let (batch, remaining, next) = PageCursor::at(ids, idx, fetch).next_page();
                    let next = next.map(|cursor| MockCursor::AccountIds {
                        ids: cursor.items,
                        idx: cursor.idx,
                        fetch: cursor.fetch,
                    });
                    Ok((
                        QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::AccountId(batch)),
                        Some(remaining),
                        next,
                    ))
                }
                #[cfg(feature = "ids_projection")]
                MockCursor::AssetDefIds { ids, idx, fetch } => {
                    let (batch, remaining, next) = PageCursor::at(ids, idx, fetch).next_page();
                    let next = next.map(|cursor| MockCursor::AssetDefIds {
                        ids: cursor.items,
                        idx: cursor.idx,
                        fetch: cursor.fetch,
                    });
                    Ok((
                        QueryOutputBatchBoxTuple::from_batch(
                            QueryOutputBatchBox::AssetDefinitionId(batch),
                        ),
                        Some(remaining),
                        next,
                    ))
                }
            }
        }
    }

    #[test]
    fn mock_query_domains_roundtrip() {
        use iroha::data_model::prelude::FindDomains;

        // Prepare a mock server with two domains
        let mut server = MockQueryServer::default();
        server.domains = vec![
            domain_fixture("w1", "w1", 9),
            domain_fixture("w2", "w2", 10),
        ];

        // Build and execute the query via QueryBuilder against the mock server
        let builder = QueryBuilder::new(&server, FindDomains);
        let out: Vec<Domain> = builder.execute_all().expect("exec ok");
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn mock_query_domains_sorting_desc() {
        use iroha::data_model::prelude::FindDomains;

        // Mock server with three domains; two have a rank key
        let mut server = MockQueryServer::default();
        let mut w1 = domain_fixture("w1", "w1", 11);
        let mut w2 = domain_fixture("w2", "w2", 12);
        let w3 = domain_fixture("w3", "w3", 13); // no rank
        insert_rank(w1.metadata_mut(), 1);
        insert_rank(w2.metadata_mut(), 2);
        server.domains = vec![w1.clone(), w2.clone(), w3.clone()];

        let sorting = rank_sorting(SortOrder::Desc);
        let builder = QueryBuilder::new(&server, FindDomains).with_sorting(sorting);
        let out: Vec<Domain> = builder.execute_all().expect("exec ok");
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].id(), w2.id());
        assert_eq!(out[1].id(), w1.id());
        assert_eq!(out[2].id(), w3.id());
    }

    #[cfg(feature = "ids_projection")]
    #[test]
    fn mock_query_domains_ids_projection() {
        use iroha::data_model::query::parameters::QueryParams;
        use iroha::data_model::query::{self};

        let mut server = MockQueryServer::default();
        server.domains = vec![domain_fixture("w1", "w1", 1), domain_fixture("w2", "w2", 2)];

        let qwp = projection_fixtures::domain_ids_query(QueryParams::default());

        let (batch, _rem, _cur) = server.start_query(qwp).expect("start ok");
        let ids = match batch.into_iter().next().expect("slice") {
            query::QueryOutputBatchBox::DomainId(v) => v,
            other => panic!("unexpected batch variant: {other:?}"),
        };
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], DomainId::try_new("w1", "universal").unwrap());
        assert_eq!(ids[1], DomainId::try_new("w2", "universal").unwrap());
    }

    #[cfg(feature = "ids_projection")]
    #[test]
    fn mock_query_accounts_ids_projection() {
        use iroha::data_model::query::parameters::QueryParams;
        use iroha::data_model::query::{self};

        let alice = sample_account_id("w", 1);
        let bob = sample_account_id("w", 2);
        let mut server = MockQueryServer::default();
        server.accounts = vec![
            Account::new(alice.clone()).build(&alice),
            Account::new(bob.clone()).build(&bob),
        ];

        let qwp = projection_fixtures::account_ids_query(QueryParams::default());

        let (batch, _rem, _cur) = server.start_query(qwp).expect("start ok");
        let ids = match batch.into_iter().next().expect("slice") {
            query::QueryOutputBatchBox::AccountId(v) => v,
            other => panic!("unexpected batch variant: {other:?}"),
        };
        assert_eq!(ids.len(), 2);
        assert!(ids.iter().any(|id| id == &alice));
        assert!(ids.iter().any(|id| id == &bob));
    }

    #[cfg(feature = "ids_projection")]
    #[test]
    fn mock_query_asset_defs_ids_projection() {
        use iroha::data_model::query::parameters::QueryParams;
        use iroha::data_model::query::{self};

        let owner_w = sample_account_id("w", 1);
        let mut server = MockQueryServer::default();
        server.asset_defs = ["rose", "tulip"]
            .map(|name| projection_fixtures::asset_definition(&owner_w, name))
            .into();

        let qwp = projection_fixtures::asset_definition_ids_query(QueryParams::default());

        let (batch, _rem, _cur) = server.start_query(qwp).expect("start ok");
        let ids = match batch.into_iter().next().expect("slice") {
            query::QueryOutputBatchBox::AssetDefinitionId(v) => v,
            other => panic!("unexpected batch variant: {other:?}"),
        };
        assert_eq!(ids.len(), 2);
        assert!(
            ids.iter()
                .any(|id| id == &projection_fixtures::asset_definition_id("rose"))
        );
        assert!(
            ids.iter()
                .any(|id| id == &projection_fixtures::asset_definition_id("tulip"))
        );
    }

    #[cfg(feature = "ids_projection")]
    #[test]
    fn mock_query_asset_defs_ids_projection_batched() {
        use iroha::data_model::query::parameters::QueryParams;
        use iroha::data_model::query::{self};

        let owner_w = sample_account_id("w", 2);
        let mut server = MockQueryServer::default();
        server.asset_defs = ["rose", "tulip", "peony"]
            .map(|name| projection_fixtures::asset_definition(&owner_w, name))
            .into();

        let mut params = QueryParams::default();
        params.fetch_size = FetchSize::new(Some(NonZeroU64::new(2).unwrap()));
        let qwp = projection_fixtures::asset_definition_ids_query(params);

        let (batch1, rem, cur) = server.start_query(qwp).expect("start ok");
        let ids1 = match batch1.into_iter().next().expect("slice") {
            query::QueryOutputBatchBox::AssetDefinitionId(v) => v,
            other => panic!("unexpected batch variant: {other:?}"),
        };
        assert_eq!(ids1.len(), 2);
        assert!(ids1.contains(&projection_fixtures::asset_definition_id("rose")));
        assert!(ids1.contains(&projection_fixtures::asset_definition_id("tulip")));
        assert_eq!(rem, Some(1));
        let cur = cur.expect("should continue");

        let (batch2, rem2, cur2) =
            <MockQueryServer as query::builder::QueryExecutor>::continue_query(cur)
                .expect("cont ok");
        let ids2 = match batch2.into_iter().next().expect("slice") {
            query::QueryOutputBatchBox::AssetDefinitionId(v) => v,
            other => panic!("unexpected batch variant: {other:?}"),
        };
        assert_eq!(ids2.len(), 1);
        assert!(ids2.contains(&projection_fixtures::asset_definition_id("peony")));
        assert_eq!(rem2, Some(0));
        assert!(cur2.is_none());
    }

    #[cfg(feature = "ids_projection")]
    #[test]
    fn mock_query_accounts_ids_projection_batched() {
        use iroha::data_model::query::parameters::QueryParams;
        use iroha::data_model::query::{self};

        let alice = sample_account_id("w", 3);
        let bob = sample_account_id("w", 4);
        let carol = sample_account_id("w", 5);
        let mut server = MockQueryServer::default();
        server.accounts = vec![
            Account::new(alice.clone()).build(&alice),
            Account::new(bob.clone()).build(&bob),
            Account::new(carol.clone()).build(&carol),
        ];

        let mut params = QueryParams::default();
        params.fetch_size = FetchSize::new(Some(NonZeroU64::new(2).unwrap()));
        let qwp = projection_fixtures::account_ids_query(params);

        let (batch1, rem, cur) = server.start_query(qwp).expect("start ok");
        let ids1 = match batch1.into_iter().next().expect("slice") {
            query::QueryOutputBatchBox::AccountId(v) => v,
            other => panic!("unexpected batch variant: {other:?}"),
        };
        assert_eq!(ids1.len(), 2);
        assert!(ids1.contains(&alice));
        assert!(ids1.contains(&bob));
        assert_eq!(rem, Some(1));
        let cur = cur.expect("should continue");

        let (batch2, rem2, cur2) =
            <MockQueryServer as query::builder::QueryExecutor>::continue_query(cur)
                .expect("cont ok");
        let ids2 = match batch2.into_iter().next().expect("slice") {
            query::QueryOutputBatchBox::AccountId(v) => v,
            other => panic!("unexpected batch variant: {other:?}"),
        };
        assert_eq!(ids2.len(), 1);
        assert!(ids2.contains(&carol));
        assert_eq!(rem2, Some(0));
        assert!(cur2.is_none());
    }

    #[cfg(feature = "ids_projection")]
    #[test]
    fn mock_query_domains_ids_projection_batched() {
        use iroha::data_model::query::parameters::QueryParams;
        use iroha::data_model::query::{self};

        let mut server = MockQueryServer::default();
        server.domains = vec![
            domain_fixture("d1", "d1", 1),
            domain_fixture("d2", "d2", 2),
            domain_fixture("d3", "d3", 3),
        ];

        let mut params = QueryParams::default();
        params.fetch_size = FetchSize::new(Some(NonZeroU64::new(2).unwrap()));
        let qwp = projection_fixtures::domain_ids_query(params);

        let (batch1, rem, cur) = server.start_query(qwp).expect("start ok");
        let ids1 = match batch1.into_iter().next().expect("slice") {
            query::QueryOutputBatchBox::DomainId(v) => v,
            other => panic!("unexpected batch variant: {other:?}"),
        };
        assert_eq!(ids1.len(), 2);
        assert!(ids1.contains(&DomainId::try_new("d1", "universal").unwrap()));
        assert!(ids1.contains(&DomainId::try_new("d2", "universal").unwrap()));
        assert_eq!(rem, Some(1));
        let cur = cur.expect("should continue");

        let (batch2, rem2, cur2) =
            <MockQueryServer as query::builder::QueryExecutor>::continue_query(cur)
                .expect("cont ok");
        let ids2 = match batch2.into_iter().next().expect("slice") {
            query::QueryOutputBatchBox::DomainId(v) => v,
            other => panic!("unexpected batch variant: {other:?}"),
        };
        assert_eq!(ids2.len(), 1);
        assert!(ids2.contains(&DomainId::try_new("d3", "universal").unwrap()));
        assert_eq!(rem2, Some(0));
        assert!(cur2.is_none());
    }

    #[test]
    fn mock_query_domains_sorting_desc_batched() {
        use iroha::data_model::prelude::FindDomains;

        let mut server = MockQueryServer::default();
        let mut w1 = domain_fixture("w1", "w1", 6);
        let mut w2 = domain_fixture("w2", "w2", 7);
        let mut w3 = domain_fixture("w3", "w3", 8);
        insert_rank(w1.metadata_mut(), 1);
        insert_rank(w2.metadata_mut(), 2);
        insert_rank(w3.metadata_mut(), 0);
        server.domains = vec![w1.clone(), w2.clone(), w3.clone()];

        let sorting = rank_sorting(SortOrder::Desc);
        let fetch = FetchSize::new(Some(NonZeroU64::new(2).unwrap()));
        let mut iter = QueryBuilder::new(&server, FindDomains)
            .with_sorting(sorting)
            .with_fetch_size(fetch)
            .execute()
            .expect("iter ok");
        let first = iter.next().unwrap().unwrap();
        let second = iter.next().unwrap().unwrap();
        let third = iter.next().unwrap().unwrap();
        assert_eq!(first.id(), w2.id());
        assert_eq!(second.id(), w1.id());
        assert_eq!(third.id(), w3.id());
        assert!(iter.next().is_none());
    }

    #[test]
    fn harness_singular_asset_roundtrip() {
        use iroha::data_model::{
            asset::{Asset, AssetId, id::AssetDefinitionId},
            query::asset::prelude::FindAssetById,
        };

        let mut server = MockQueryServer::default();
        let asset_def_id = AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "coin".parse().unwrap(),
        );
        let account_id = sample_account_id("wonderland", 14);
        let asset_id = AssetId::new(asset_def_id, account_id.account().clone());
        let asset = Asset::new(asset_id.clone(), 77_u32);
        server.assets.insert(asset_id.clone(), asset.clone());

        let out = server
            .execute_singular_query(SingularQueryBox::FindAssetById(FindAssetById::new(
                asset_id.clone(),
            )))
            .expect("asset present");
        match out {
            SingularQueryOutputBox::Asset(found) => {
                assert_eq!(found.id, asset.id);
                assert_eq!(found.value(), asset.value());
            }
            other => panic!("unexpected output variant: {other:?}"),
        }
    }

    #[test]
    fn harness_singular_account_roundtrip() {
        use iroha::data_model::query::account::prelude::FindAccountById;

        let account_id = sample_account_id("wonderland", 15);
        let account = Account::new(account_id.clone()).build(&account_id);

        let mut server = MockQueryServer::default();
        server.accounts = vec![account.clone()];

        let out = server
            .execute_singular_query(SingularQueryBox::FindAccountById(FindAccountById::new(
                account_id.account().clone(),
            )))
            .expect("account present");
        match out {
            SingularQueryOutputBox::Account(found) => assert_eq!(found.id(), account.id()),
            other => panic!("unexpected output variant: {other:?}"),
        }
    }

    #[test]
    fn harness_singular_trigger_roundtrip() {
        use iroha::data_model::{
            events::execute_trigger::ExecuteTriggerEventFilter,
            query::trigger::prelude::FindTriggerById,
            transaction::{Executable, IvmBytecode},
            trigger::{
                Trigger, TriggerId,
                action::{Action, Repeats},
            },
        };

        let authority = sample_account_id("wonderland", 16);
        let trigger_id: TriggerId = "demo_trigger".parse().expect("trigger id");
        let action = Action::new(
            Executable::Ivm(IvmBytecode::from_compiled(Vec::new())),
            Repeats::Exactly(1),
            authority.account().clone(),
            ExecuteTriggerEventFilter::new().for_trigger(trigger_id.clone()),
        );
        let trigger = Trigger::new(trigger_id.clone(), action);

        let mut server = MockQueryServer::default();
        server.triggers = vec![trigger.clone()];

        let out = server
            .execute_singular_query(SingularQueryBox::FindTriggerById(FindTriggerById::new(
                trigger_id.clone(),
            )))
            .expect("trigger present");
        match out {
            SingularQueryOutputBox::Trigger(found) => assert_eq!(found.id(), trigger.id()),
            other => panic!("unexpected output variant: {other:?}"),
        }
    }

    #[test]
    fn harness_singular_contract_manifest() {
        use iroha::data_model::query::smart_contract::prelude::FindContractManifestByCodeHash;

        let mut server = MockQueryServer::default();
        let code_hash = Hash::new(b"manifest-demo");
        let manifest = ContractManifest {
            seiyaku_name: None,
            code_hash: Some(code_hash.clone()),
            abi_hash: None,
            compiler_fingerprint: Some("kotodama-compiler".into()),
            features_bitmap: Some(0b1010),
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_codes: None,
            provenance: None,
        };
        server.manifests.insert(code_hash.clone(), manifest.clone());

        let out = server
            .execute_singular_query(SingularQueryBox::FindContractManifestByCodeHash(
                FindContractManifestByCodeHash { code_hash },
            ))
            .expect("manifest present");
        match out {
            SingularQueryOutputBox::ContractManifest(found) => assert_eq!(found, manifest),
            other => panic!("unexpected output variant: {other:?}"),
        }
    }

    #[test]
    fn harness_singular_proof_record() {
        use iroha::data_model::{
            proof::{ProofId, ProofRecord, ProofStatus, VerifyingKeyId},
            query::proof::prelude::FindProofRecordById,
        };

        let mut server = MockQueryServer::default();
        let proof_id = ProofId {
            backend: "halo2/ipa".into(),
            proof_hash: [0xAB; 32],
        };
        let record = ProofRecord {
            id: proof_id.clone(),
            vk_ref: Some(VerifyingKeyId::new("halo2/ipa", "vk_demo")),
            vk_commitment: Some([0x11; 32]),
            status: ProofStatus::Verified,
            verified_at_height: Some(123),
            bridge: None,
        };
        server
            .proof_records
            .insert(proof_id.clone(), record.clone());

        let out = server
            .execute_singular_query(SingularQueryBox::FindProofRecordById(FindProofRecordById {
                id: proof_id,
            }))
            .expect("proof record present");
        match out {
            SingularQueryOutputBox::ProofRecord(found) => assert_eq!(found, record),
            other => panic!("unexpected output variant: {other:?}"),
        }
    }

    #[test]
    fn harness_singular_executor_and_parameters() {
        use iroha::data_model::{
            executor::ExecutorDataModel,
            parameter::Parameters,
            query::{
                executor::prelude::{FindExecutorDataModel, FindParameters},
                runtime::{AbiVersion, prelude::FindAbiVersion},
            },
        };
        use std::collections::BTreeSet;

        let mut server = MockQueryServer::default();
        let executor_model = ExecutorDataModel {
            parameters: Default::default(),
            instructions: BTreeSet::new(),
            permissions: BTreeSet::new(),
            schema: Json::from(norito::json!({ "kind": "demo" })),
        };
        server.executor_data_model = Some(executor_model.clone());
        server.parameters = Some(Parameters::default());
        server.abi_version = Some(AbiVersion { abi_version: 1 });

        let exec_out = server
            .execute_singular_query(SingularQueryBox::FindExecutorDataModel(
                FindExecutorDataModel,
            ))
            .expect("executor data model present");
        match exec_out {
            SingularQueryOutputBox::ExecutorDataModel(model) => assert_eq!(model, executor_model),
            other => panic!("unexpected output variant: {other:?}"),
        }

        let params_out = server
            .execute_singular_query(SingularQueryBox::FindParameters(FindParameters))
            .expect("parameters present");
        match params_out {
            SingularQueryOutputBox::Parameters(params) => assert_eq!(params, Parameters::default()),
            other => panic!("unexpected output variant: {other:?}"),
        }

        let abi_out = server
            .execute_singular_query(SingularQueryBox::FindAbiVersion(FindAbiVersion))
            .expect("ABI version present");
        match abi_out {
            SingularQueryOutputBox::AbiVersion(versions) => {
                assert_eq!(versions, AbiVersion { abi_version: 1 })
            }
            other => panic!("unexpected output variant: {other:?}"),
        }
    }
}
