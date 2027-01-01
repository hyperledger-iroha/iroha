// Bonds, repo agreements, NFT offers and confidential policies over the mounted routes. A caller
// without a grant sees public data spaces only, and a hidden record answers like a missing one.
#[cfg(feature = "app_api")]
mod asset_record_visibility_http {
    use std::collections::BTreeSet;

    use axum::http::{Method, StatusCode};
    use iroha_core::{smartcontracts::Execute as _, state::World};
    use iroha_crypto::{Hash, KeyPair};
    use iroha_data_model::{
        Level, Registrable,
        account::{Account, AccountId},
        asset::{
            AssetBalancePolicy, AssetBalanceScope, AssetDefinition, AssetDefinitionId, AssetId,
        },
        bond::{
            BondCashflowKind, BondCashflowTerms, BondDayCount, BondEntitlement, BondEntitlementId,
            BondIdentifiers, BondRecord, BondTerms,
        },
        domain::Domain,
        isi::{Log, nft_market::OfferNftV1},
        nexus::UniversalAccountId,
        nft::{Nft, NftId},
        repo::{RepoAgreement, RepoAgreementId, RepoCashLeg, RepoCollateralLeg, RepoGovernance},
    };
    use iroha_model_base::{domain::DomainId, metadata::Metadata};
    use iroha_primitives::numeric::Quantity;
    use norito::json::Value;

    use super::{
        bind_uaid_to_dataspace_manifest_for_test, checked_torii_test_account_id,
        checked_torii_test_ed25519_keypair,
        visibility_http::{RESTRICTED, Site, grant_restricted_read, id, ids, keys},
    };

    struct Fixture {
        site: Site,
        /// Registered, without a grant. Holds units of the public bond.
        stranger: KeyPair,
        /// Holds the read grant for the restricted data space.
        reader: KeyPair,
        /// Bound to the restricted data space. Holds units of both bonds.
        member: KeyPair,
        /// Asset definition and bond in a public data space.
        open: AssetDefinitionId,
        /// Asset definition and bond in the restricted data space.
        hidden: AssetDefinitionId,
        /// In the restricted data space, never registered.
        missing: AssetDefinitionId,
    }

    fn terms(issuer: &AccountId, payment_asset: &AssetDefinitionId) -> BondTerms {
        BondTerms {
            issuer: issuer.clone(),
            paying_agent: checked_torii_test_account_id(0xe5, "bond visibility paying agent"),
            payment_asset: payment_asset.clone(),
            denomination: Quantity::from(50_u32),
            coupon_rate_bps: 0,
            coupon_frequency: 0,
            day_count: BondDayCount::Act365Fixed,
            issue_date_ms: 1_000,
            maturity_date_ms: 2_000,
            redemption_price_bps: 10_000,
            payment_grace_ms: 0,
            call: None,
            cashflows: vec![BondCashflowTerms {
                index: 0,
                kind: BondCashflowKind::Redemption,
                record_date_ms: 1_900,
                payment_date_ms: 2_000,
                amount_per_unit: Quantity::from(50_u32),
            }],
            identifiers: BondIdentifiers {
                isin: None,
                cfi: None,
                issuer_lei: None,
                bdt_version: "bdt-1.0".to_owned(),
                bdt_document_sha256: None,
            },
            terms_sha256: [3; 32],
        }
    }

    /// An agreement whose legs are the balances `cash` and `collateral`.
    fn agreement(name: &str, cash: &AssetId, collateral: &AssetId) -> RepoAgreement {
        RepoAgreement::new(
            RepoAgreementId::new(name.parse().expect("agreement name")),
            collateral.account().clone(),
            cash.account().clone(),
            RepoCashLeg::new(cash.definition().clone(), 100_u32),
            cash.clone(),
            RepoCollateralLeg::new(collateral.definition().clone(), 110_u32),
            collateral.clone(),
            100,
            90_000,
            1_000,
            RepoGovernance::new(1_000, 0, false),
            None,
        )
    }

    /// Offer IDs in the key order of the list route.
    fn offer_id(hidden: bool) -> Hash {
        Hash::new(if hidden {
            b"hidden offer"
        } else {
            b"public offer"
        })
    }

    impl Fixture {
        fn start() -> Self {
            let [issuer, stranger, reader, member] = [0xe1, 0xe2, 0xe3, 0xe4]
                .map(|seed| checked_torii_test_ed25519_keypair(seed, "asset record visibility"));
            let owner = id(&issuer);
            let public = DomainId::try_new("treasury", "governance").expect("public domain");
            let restricted = DomainId::try_new("vault", "restricted").expect("restricted domain");
            let definition_id = |domain: &DomainId, name: &str| {
                AssetDefinitionId::derive_from_components(
                    domain.clone(),
                    name.parse().expect("asset name"),
                )
            };
            let open = definition_id(&public, "bond");
            let hidden = definition_id(&restricted, "bond");
            let missing = definition_id(&restricted, "missing");
            let nft_id =
                |domain: &DomainId| NftId::new(domain.clone(), "deed".parse().expect("NFT name"));
            let nfts = [nft_id(&public), nft_id(&restricted)];
            let uaid = UniversalAccountId::from_hash(Hash::new(b"asset record member"));
            let mut world = World::with_assets(
                [&public, &restricted].map(|domain| Domain::new(domain.clone()).build(&owner)),
                [
                    Account::new(id(&issuer)).build(&owner),
                    Account::new(id(&stranger)).build(&owner),
                    Account::new(id(&reader)).build(&owner),
                    Account::new(id(&member))
                        .with_uaid(Some(uaid))
                        .build(&owner),
                ],
                [(&open, &public), (&hidden, &restricted)].map(|(definition, home)| {
                    AssetDefinition::numeric(
                        definition.clone(),
                        "Bond",
                        AssetBalancePolicy::Global,
                        Some(home.clone()),
                    )
                    .build(&owner)
                }),
                [],
                nfts.clone()
                    .map(|nft| Nft::new(nft, Metadata::default()).build(&owner)),
            );
            bind_uaid_to_dataspace_manifest_for_test(&mut world, uaid, RESTRICTED);
            grant_restricted_read(&mut world, &id(&reader));
            for bond in [&open, &hidden] {
                world.insert_bond_record_for_testing(BondRecord::registered(
                    bond.clone(),
                    terms(&owner, &open),
                    Quantity::from(100_u32),
                ));
            }
            for (bond, holder) in [(&open, &stranger), (&open, &member), (&hidden, &member)] {
                world.insert_bond_entitlement_for_testing(BondEntitlement {
                    id: BondEntitlementId::new(bond.clone(), 0, id(holder)),
                    units: Quantity::from(10_u32),
                    amount: Quantity::from(500_u32),
                    claimed_at_ms: None,
                });
            }
            let balance = |definition: &AssetDefinitionId, scope| {
                AssetId::with_scope(definition.clone(), owner.clone(), scope)
            };
            let cash = balance(&open, AssetBalanceScope::Global);
            for (name, leg) in [
                ("open", cash.clone()),
                ("hidden_leg", balance(&hidden, AssetBalanceScope::Global)),
                (
                    "hidden_scope",
                    balance(&open, AssetBalanceScope::Dataspace(RESTRICTED)),
                ),
            ] {
                world.insert_repo_agreement_for_testing(&agreement(name, &cash, &leg));
                if name != "open" {
                    let mirrored = format!("{name}_as_cash");
                    world.insert_repo_agreement_for_testing(&agreement(&mirrored, &leg, &cash));
                }
            }
            let offers = nfts.map(|nft| {
                let hidden = nft.domain() == &restricted;
                OfferNftV1::new(
                    offer_id(hidden),
                    nft,
                    open.clone(),
                    Quantity::from(1_u32),
                    100,
                    None,
                )
            });
            let site = Site::start("asset-record-visibility", world, |chain| {
                // The Initial executor does not admit NFT sale instructions. Seed the read
                // fixture through the native owner and custody checks at the next height.
                chain.setup_world_at(2_000, |tx| {
                    for offer in offers {
                        offer.execute(&owner, tx).expect("owner reserves the NFT");
                    }
                });
                let marker = Log::new(Level::INFO, "asset record visibility".into());
                let signed = chain.sign(&issuer, [marker.into()], 1_999);
                assert_eq!(
                    chain.commit_at(2_000, vec![signed]),
                    [true],
                    "signed fixture transaction rejected: {:?}",
                    chain.committed(chain.height()).block().output_error(0)
                );
            });
            Self {
                site,
                stranger,
                reader,
                member,
                open,
                hidden,
                missing,
            }
        }

        /// The callers that see public data spaces only.
        fn outsiders(&self) -> [Option<&KeyPair>; 2] {
            [None, Some(&self.stranger)]
        }

        /// The callers that also see the restricted data space.
        fn insiders(&self) -> [Option<&KeyPair>; 2] {
            [Some(&self.reader), Some(&self.member)]
        }

        /// Read the hidden and the missing record of one route: an outsider must not be able to
        /// tell them apart, and an insider reads the hidden one.
        async fn assert_hidden_like_missing(&self, route: impl Fn(&AssetDefinitionId) -> String) {
            for caller in self.outsiders() {
                let hidden = self.site.get(&route(&self.hidden), caller).await;
                assert_eq!(hidden.0, StatusCode::NOT_FOUND, "{hidden:?}");
                assert_eq!(hidden, self.site.get(&route(&self.missing), caller).await);
                let (status, body) = self.site.get(&route(&self.open), caller).await;
                assert_eq!(status, StatusCode::OK, "{body:?}");
            }
            for caller in self.insiders() {
                let (status, body) = self.site.get(&route(&self.hidden), caller).await;
                assert_eq!(status, StatusCode::OK, "{body:?}");
                let missing = self.site.get(&route(&self.missing), caller).await;
                assert_eq!(missing.0, StatusCode::NOT_FOUND, "{missing:?}");
            }
        }
    }

    #[tokio::test]
    async fn callers_without_a_grant_read_public_bonds_and_holders_only() {
        let fixture = Fixture::start();
        let entitlements = |bond: &AssetDefinitionId| format!("/v1/bonds/{bond}/entitlements");
        let holders = |rows: &std::collections::BTreeMap<String, Value>| {
            rows.values()
                .map(|row| row["holder"].as_str().expect("holder").to_owned())
                .collect::<BTreeSet<_>>()
        };
        let (stranger, member) = (id(&fixture.stranger), id(&fixture.member));
        for caller in fixture.outsiders() {
            let rows = fixture.site.walk("/v1/bonds", &Method::GET, caller).await;
            assert_eq!(keys(&rows), ids([&fixture.open]));
            let rows = fixture
                .site
                .walk(&entitlements(&fixture.open), &Method::GET, caller)
                .await;
            assert_eq!(
                holders(&rows),
                ids([&stranger]),
                "the account of the other holder is bound to a restricted data space"
            );
        }
        for caller in fixture.insiders() {
            let rows = fixture.site.walk("/v1/bonds", &Method::GET, caller).await;
            assert_eq!(keys(&rows), ids([&fixture.open, &fixture.hidden]));
            let rows = fixture
                .site
                .walk(&entitlements(&fixture.open), &Method::GET, caller)
                .await;
            assert_eq!(holders(&rows), ids([&stranger, &member]));
        }
        fixture
            .assert_hidden_like_missing(|bond| format!("/v1/bonds/{bond}"))
            .await;
        fixture.assert_hidden_like_missing(entitlements).await;
        fixture.site.shutdown().await;
    }

    #[tokio::test]
    async fn a_hidden_confidential_policy_answers_like_a_missing_definition() {
        let fixture = Fixture::start();
        fixture
            .assert_hidden_like_missing(|definition| {
                format!("/v1/confidential/assets/{definition}/transitions")
            })
            .await;
        fixture.site.shutdown().await;
    }

    #[tokio::test]
    async fn a_repo_agreement_is_visible_only_with_both_of_its_legs() {
        let fixture = Fixture::start();
        let path = "/v1/repo/agreements";
        for (method, caller) in [
            (Method::GET, None),
            (Method::GET, Some(&fixture.stranger)),
            (Method::POST, Some(&fixture.stranger)),
        ] {
            let rows = fixture.site.walk(path, &method, caller).await;
            assert_eq!(keys(&rows), ids([&"open"]), "{method}");
        }
        for caller in fixture.insiders() {
            for method in [Method::GET, Method::POST] {
                let rows = fixture.site.walk(path, &method, caller).await;
                assert_eq!(
                    keys(&rows),
                    ids([
                        &"open",
                        &"hidden_leg",
                        &"hidden_leg_as_cash",
                        &"hidden_scope",
                        &"hidden_scope_as_cash",
                    ]),
                    "{method}"
                );
            }
        }
        fixture.site.shutdown().await;
    }

    #[tokio::test]
    async fn an_nft_offer_is_visible_only_with_the_domain_of_its_nft() {
        let fixture = Fixture::start();
        let listed = async |caller| {
            let (status, body) = fixture.site.get("/v1/nft-offers", caller).await;
            assert_eq!(status, StatusCode::OK, "{body:?}");
            let page: Value = norito::json::from_slice(&body).expect("page");
            assert!(page["next_cursor"].is_null());
            assert_eq!(page["has_more"], Value::Bool(false));
            page["items"]
                .as_array()
                .expect("items")
                .iter()
                .map(|row| row["offer"]["nft_id"].as_str().expect("NFT ID").to_owned())
                .collect::<BTreeSet<_>>()
        };
        let by_id = |offer: Hash| format!("/v1/nft-offers/{offer}");
        let missing = by_id(Hash::new(b"missing offer"));
        for caller in fixture.outsiders() {
            assert_eq!(listed(caller).await, ids([&"deed$treasury.governance"]));
            let hidden = fixture.site.get(&by_id(offer_id(true)), caller).await;
            assert_eq!(hidden.0, StatusCode::NOT_FOUND, "{hidden:?}");
            assert_eq!(hidden, fixture.site.get(&missing, caller).await);
            let open = fixture.site.get(&by_id(offer_id(false)), caller).await;
            assert_eq!(open.0, StatusCode::OK, "{open:?}");
        }
        for caller in fixture.insiders() {
            assert_eq!(
                listed(caller).await,
                ids([&"deed$treasury.governance", &"deed$vault.restricted"])
            );
            let hidden = fixture.site.get(&by_id(offer_id(true)), caller).await;
            assert_eq!(hidden.0, StatusCode::OK, "{hidden:?}");
        }
        fixture.site.shutdown().await;
    }
}
