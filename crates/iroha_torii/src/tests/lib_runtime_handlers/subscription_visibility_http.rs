// Subscription and plan reads over the mounted routes. A caller without a grant sees public data
// spaces only, and nothing in an answer tells that a hidden row exists.
#[cfg(feature = "app_api")]
mod subscription_visibility_http {
    use std::collections::BTreeMap;

    use axum::{
        body::Bytes,
        http::{Method, StatusCode},
    };
    use iroha_core::state::World;
    use iroha_crypto::KeyPair;
    use iroha_data_model::{
        Registrable,
        account::{Account, AccountId},
        asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId},
        domain::Domain,
        nft::{Nft, NftId},
        subscription::{
            SUBSCRIPTION_METADATA_KEY, SUBSCRIPTION_PLAN_METADATA_KEY, SubscriptionBillFor,
            SubscriptionBilling, SubscriptionCadence, SubscriptionFixedPeriodCadence,
            SubscriptionFixedPricing, SubscriptionPlan, SubscriptionPricing, SubscriptionState,
            SubscriptionStatus,
        },
    };
    use iroha_model_base::{domain::DomainId, metadata::Metadata};
    use iroha_primitives::{json::Json, numeric::Quantity};
    use norito::json::Value;

    use super::{
        checked_torii_test_ed25519_keypair,
        visibility_http::{Site, grant_restricted_read, id, ids, keys},
    };

    const SUBSCRIPTIONS: &str = "/v1/subscriptions";
    const PLANS: &str = "/v1/subscriptions/plans";

    struct Fixture {
        site: Site,
        /// Holds the read grant for the restricted data space.
        reader: KeyPair,
        /// Registered, without a grant.
        stranger: KeyPair,
        public_plan: AssetDefinitionId,
        hidden_plan: AssetDefinitionId,
        /// Public, on the public plan.
        open: NftId,
        /// Public, on the hidden plan.
        mixed: NftId,
        /// In the restricted data space, on the public plan.
        hidden: NftId,
        /// In the restricted data space, never registered.
        missing: NftId,
    }

    fn plan(provider: &AccountId, charged: &AssetDefinitionId) -> SubscriptionPlan {
        SubscriptionPlan {
            provider: provider.clone(),
            billing: SubscriptionBilling {
                cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                    period_ms: 1_000,
                }),
                bill_for: SubscriptionBillFor::NextPeriod,
                retry_backoff_ms: 0,
                max_failures: 0,
                grace_ms: 0,
            },
            pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
                amount: Quantity::from(10_u32),
                asset_definition: charged.clone(),
            }),
        }
    }

    impl Fixture {
        fn start() -> Self {
            let [provider, reader, stranger] = [0xd1, 0xd2, 0xd3]
                .map(|seed| checked_torii_test_ed25519_keypair(seed, "subscription visibility"));
            let owner = id(&provider);
            let public = DomainId::try_new("treasury", "governance").expect("public domain");
            let restricted = DomainId::try_new("vault", "restricted").expect("restricted domain");
            let definition_id = |domain: &DomainId| {
                AssetDefinitionId::derive_from_components(
                    domain.clone(),
                    "plan".parse().expect("asset name"),
                )
            };
            let public_plan = definition_id(&public);
            let hidden_plan = definition_id(&restricted);
            let nft_id = |domain: &DomainId, name: &str| {
                NftId::new(domain.clone(), name.parse().expect("NFT name"))
            };
            let open = nft_id(&public, "open");
            let mixed = nft_id(&public, "mixed");
            let hidden = nft_id(&restricted, "hidden");
            let missing = nft_id(&restricted, "missing");
            let definitions =
                [(&public_plan, &public), (&hidden_plan, &restricted)].map(|(definition, home)| {
                    let mut row = AssetDefinition::numeric(
                        definition.clone(),
                        "Plan",
                        AssetBalancePolicy::Global,
                        Some(home.clone()),
                    )
                    .build(&owner);
                    row.metadata.insert(
                        SUBSCRIPTION_PLAN_METADATA_KEY.parse().expect("plan key"),
                        Json::new(plan(&owner, &public_plan)),
                    );
                    row
                });
            let subscriptions = [
                (&open, &public_plan),
                (&mixed, &hidden_plan),
                (&hidden, &public_plan),
            ]
            .map(|(subscription, plan_id)| {
                let state = SubscriptionState {
                    plan_id: plan_id.clone(),
                    provider: owner.clone(),
                    subscriber: owner.clone(),
                    status: SubscriptionStatus::Active,
                    current_period_start_ms: 0,
                    current_period_end_ms: 1_000,
                    next_charge_ms: 1_000,
                    cancel_at_period_end: false,
                    cancel_at_ms: None,
                    failure_count: 0,
                    usage_accumulated: BTreeMap::new(),
                    billing_trigger_id: "bill_visibility".parse().expect("trigger ID"),
                };
                let mut metadata = Metadata::default();
                metadata.insert(
                    SUBSCRIPTION_METADATA_KEY.parse().expect("state key"),
                    Json::new(state),
                );
                Nft::new(subscription.clone(), metadata).build(&owner)
            });
            let mut world = World::with_assets(
                [
                    Domain::new(public).build(&owner),
                    Domain::new(restricted).build(&owner),
                ],
                [&provider, &reader, &stranger].map(|key| Account::new(id(key)).build(&id(key))),
                definitions,
                [],
                subscriptions,
            );
            grant_restricted_read(&mut world, &id(&reader));
            let site = Site::start("subscription-visibility", world, |_| {});
            Self {
                site,
                reader,
                stranger,
                public_plan,
                hidden_plan,
                open,
                mixed,
                hidden,
                missing,
            }
        }

        /// Walk a collection by `GET` and by `POST .../query`; both must read the same rows.
        async fn walk(&self, path: &str, signer: Option<&KeyPair>) -> BTreeMap<String, Value> {
            let listed = self.site.walk(path, &Method::GET, signer).await;
            let queried = self.site.walk(path, &Method::POST, signer).await;
            assert_eq!(listed, queried, "{path}: GET and POST read the same rows");
            listed
        }

        async fn get(&self, subscription: &NftId, signer: Option<&KeyPair>) -> (StatusCode, Bytes) {
            let target = format!("{SUBSCRIPTIONS}/{}", encoded(subscription));
            self.site.get(&target, signer).await
        }
    }

    /// The `$` of an NFT ID, percent-encoded for the path.
    fn encoded(subscription: &NftId) -> String {
        subscription.to_string().replace('$', "%24")
    }

    #[tokio::test]
    async fn callers_without_a_grant_list_public_subscriptions_and_plans_only() {
        let fixture = Fixture::start();
        for signer in [None, Some(&fixture.stranger)] {
            let rows = fixture.walk(SUBSCRIPTIONS, signer).await;
            assert_eq!(keys(&rows), ids([&fixture.open, &fixture.mixed]));
            assert!(!rows[&fixture.open.to_string()]["plan"].is_null());
            assert!(
                rows[&fixture.mixed.to_string()]["plan"].is_null(),
                "a public subscription must not show the plan of a hidden definition"
            );
            let rows = fixture.walk(PLANS, signer).await;
            assert_eq!(keys(&rows), ids([&fixture.public_plan]));
        }

        let reader = Some(&fixture.reader);
        let rows = fixture.walk(SUBSCRIPTIONS, reader).await;
        assert_eq!(
            keys(&rows),
            ids([&fixture.open, &fixture.mixed, &fixture.hidden])
        );
        assert!(rows.values().all(|row| !row["plan"].is_null()));
        let rows = fixture.walk(PLANS, reader).await;
        assert_eq!(
            keys(&rows),
            ids([&fixture.public_plan, &fixture.hidden_plan])
        );
        fixture.site.shutdown().await;
    }

    #[tokio::test]
    async fn a_hidden_subscription_answers_exactly_like_one_that_was_never_registered() {
        let fixture = Fixture::start();
        for signer in [None, Some(&fixture.stranger)] {
            let hidden = fixture.get(&fixture.hidden, signer).await;
            assert_eq!(hidden.0, StatusCode::NOT_FOUND, "{hidden:?}");
            assert_eq!(hidden, fixture.get(&fixture.missing, signer).await);

            let (status, body) = fixture.get(&fixture.mixed, signer).await;
            assert_eq!(status, StatusCode::OK, "{body:?}");
            let body: Value = norito::json::from_slice(&body).expect("subscription");
            assert!(body["plan"].is_null(), "the plan's definition is hidden");
        }

        let reader = Some(&fixture.reader);
        let (status, body) = fixture.get(&fixture.hidden, reader).await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
        let body: Value = norito::json::from_slice(&body).expect("subscription");
        assert_eq!(
            body["subscription_id"].as_str(),
            Some(fixture.hidden.to_string().as_str())
        );
        let (status, body) = fixture.get(&fixture.mixed, reader).await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
        let body: Value = norito::json::from_slice(&body).expect("subscription");
        assert!(!body["plan"].is_null());
        fixture.site.shutdown().await;
    }
}
