// Citizens, referenda, Parliament invitations and the escrow court, read over signed HTTP from a
// ledger whose blocks carry the same signed instructions that a wallet sends. The answers are
// also the fixture that the JavaScript client reads (`governanceReadsV1.test.js`).
mod governance_account_reads_http {
    use std::sync::Arc;

    use axum::{
        body::Body,
        http::{HeaderMap, Method, Request, StatusCode, Uri},
    };
    use iroha_core::{
        governance::parliament::inviting_parliament_attempt_for_testing,
        runtime::activate_additions_for_testing,
        smartcontracts::isi::escrow::escrow_custody_account_id,
        state::{GovernanceProposalRecord, GovernanceProposalStatus, World, WorldReadOnly as _},
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_data_model::{
        Registrable,
        account::{Account, AccountId},
        asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
        domain::Domain,
        escrow::EscrowId,
        governance::types::{
            AbiVersion, ContractAbiHash, ContractCodeHash, DeployContractProposal,
            GovernanceAttemptId, ProposalKind,
        },
        isi::{
            Grant, InstructionBox,
            citizen_referendum::CreateCitizenReferendumV1,
            escrow::{
                AcceptAssetEscrow, MarkEscrowPaymentSent, OpenAssetEscrow, OpenEscrowDispute,
                ResolveEscrowDispute,
            },
            governance::{
                CastPlainBallot, ParliamentInvitationDecisionV1, ParliamentLifecycleTransitionV1,
                ParliamentRecordInvitationResponseV1, RegisterCitizen,
                SubmitParliamentLifecycleTransitionV1, UnregisterCitizen, UpdatePlainConviction,
            },
        },
        parameter::{BlockParameter, FastpqSourceLimitsV1, FastpqSourcePolicyV1, Parameter},
    };
    use iroha_executor_data_model::permission::{
        escrow::CanResolveEscrowDispute, governance::CanSubmitGovernanceBallot,
    };
    use iroha_model_base::domain::DomainId;
    use iroha_primitives::numeric::{NumericSpec, Quantity};
    use mv::storage::StorageReadOnly as _;
    use norito::json::Value;
    use tower::ServiceExt as _;

    use super::{RuntimeApiRouterFixture, ToriiRuntimeDeps, signed_network_app_headers};
    use crate::routing::MaybeTelemetry;

    const CHAIN: &str = "governance-account-reads";
    const BOND: u64 = 100;
    const REFERENDUM: &str = "park-lights-2026";
    /// A referendum that no citizen created. Ben alone holds the permission that names it.
    const COUNCIL: &str = "council-2026";
    const REFERENDA: &str = "/v1/gov/referenda";
    const ATTEMPTS: &str = "/v1/gov/parliament/attempts";
    const RELEASE: &str = "/v1/gov/citizenship/release";
    const ESCROWS: &str = "/v1/gov/escrows";
    const DISPUTES: &str = "/v1/gov/court/disputes";

    fn key(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key")
    }

    fn id(key: &KeyPair) -> AccountId {
        AccountId::new(key.public_key().clone())
    }

    struct Civic {
        chain: CertifiedTestChain,
        http: RuntimeApiRouterFixture,
        asset: AssetDefinitionId,
        ann: KeyPair,
        ben: KeyPair,
        judge: KeyPair,
        outsider: KeyPair,
    }

    impl Civic {
        fn start() -> Self {
            Self::start_with(true, true)
        }

        /// Start a ledger with or without citizen referenda, and with or without public voting.
        fn start_with(citizen_referenda: bool, plain_voting_enabled: bool) -> Self {
            Self::start_on(citizen_referenda, plain_voting_enabled, None)
        }

        /// Start a ledger whose genesis can set how many public ballots it retains.
        fn start_on(
            citizen_referenda: bool,
            plain_voting_enabled: bool,
            ballot_capacity: Option<FastpqSourcePolicyV1>,
        ) -> Self {
            Self::start_with_module(
                citizen_referenda.then_some("iroha.governance.referenda.v1"),
                plain_voting_enabled,
                ballot_capacity,
            )
        }

        fn start_with_module(
            module: Option<&'static str>,
            plain_voting_enabled: bool,
            ballot_capacity: Option<FastpqSourcePolicyV1>,
        ) -> Self {
            let [ann, ben, judge, outsider, treasury] = [31, 32, 33, 34, 35].map(key);
            let domain = DomainId::try_new("civic", "universal").expect("domain ID");
            let asset = AssetDefinitionId::derive_from_components(
                domain.clone(),
                "vote".parse().expect("asset name"),
            );
            let people = [&ann, &ben, &judge, &outsider];
            let keyless = module == Some("iroha.governance.referenda.keyless.v1");
            let world = World::with_assets(
                [Domain::new(domain).build(&id(&ann))],
                people
                    .into_iter()
                    .chain([&treasury])
                    .map(|key| Account::new(id(key)).build(&id(key))),
                // A referendum freezes the scale of the voting asset, so it must have one.
                [AssetDefinition::new(
                    asset.clone(),
                    "Vote",
                    if keyless {
                        NumericSpec::fractional(9)
                    } else {
                        NumericSpec::integer()
                    },
                    AssetBalancePolicy::Global,
                    None,
                )
                .build(&id(&ann))],
                people.map(|key| {
                    Asset::new(
                        AssetId::new(asset.clone(), id(key)),
                        Quantity::from(1_000_u64),
                    )
                }),
                [],
            );
            if let Some(module) = module {
                activate_additions_for_testing(&world, module).expect("select citizen referenda");
            }
            let mut config = TestChainConfig::new(world, 1_000);
            config.chain_id = CHAIN.into();
            config.genesis_parameters.extend(
                ballot_capacity
                    .map(|policy| Parameter::Block(BlockParameter::FastpqSource(policy))),
            );
            config
                .genesis_instructions
                .push(Grant::account_permission(CanResolveEscrowDispute, id(&judge)).into());
            let referendum_id = COUNCIL.to_owned();
            config.genesis_instructions.push(
                Grant::account_permission(CanSubmitGovernanceBallot { referendum_id }, id(&ben))
                    .into(),
            );
            config.governance = Some(iroha_config::parameters::actual::Governance {
                voting_asset_id: if keyless {
                    iroha_config::parameters::actual::Governance::default().voting_asset_id
                } else {
                    asset.clone()
                },
                citizenship_asset_id: asset.clone(),
                citizenship_bond_amount: BOND.into(),
                citizenship_escrow_account: id(&treasury),
                bond_escrow_account: id(&treasury),
                slash_receiver_account: id(&treasury),
                min_bond_amount: 10_u64.into(),
                min_enactment_delay: 2,
                window_span: 20,
                conviction_step_blocks: 5,
                max_conviction: 3,
                approval_threshold_q_num: 1,
                approval_threshold_q_den: 2,
                min_turnout: 1,
                plain_voting_enabled,
                ..Default::default()
            });
            let chain = CertifiedTestChain::start(config).expect("signed genesis");
            let http = RuntimeApiRouterFixture::with_configured_runtime(
                CHAIN,
                Arc::clone(chain.kura()),
                Arc::clone(chain.state()),
                ToriiRuntimeDeps::new(
                    crate::build_identity_test_fixture::build_identity(),
                    MaybeTelemetry::disabled(),
                ),
                |_| {},
            );
            Self {
                chain,
                http,
                asset,
                ann,
                ben,
                judge,
                outsider,
            }
        }

        fn next_time(&self) -> u64 {
            let tip = self.chain.committed(self.chain.height());
            tip.block().header().creation_time_ms + 1_000
        }

        /// Commit a block with one signed instruction, and say whether the ledger accepted it.
        fn send(&mut self, signer: &KeyPair, instruction: impl Into<InstructionBox>) -> bool {
            let time = self.next_time();
            let transaction = self.chain.sign(signer, [instruction.into()], time);
            let accepted = self.chain.commit(vec![transaction]) == [true];
            if !accepted {
                eprintln!("the ledger refused: {}", self.last_refusal());
            }
            accepted
        }

        /// Why the newest block refused its transaction.
        fn last_refusal(&self) -> String {
            let tip = self.chain.committed(self.chain.height());
            format!("{:?}", tip.block().output_error(0))
        }

        /// Bond `BOND` as a citizen.
        fn join(&mut self, citizen: &KeyPair) {
            let owner = id(citizen);
            let amount = BOND.into();
            assert!(self.send(citizen, RegisterCitizen { owner, amount }));
        }

        fn pass_blocks_to(&mut self, height: u64) {
            while self.chain.height() < height {
                let time = self.next_time();
                self.chain.commit_at(time, Vec::new());
            }
        }

        /// Authentication headers of `account` for a GET of `uri`, signed with `key`.
        fn sign_request(&self, uri: &str, account: &AccountId, key: &KeyPair) -> HeaderMap {
            let uri: Uri = uri.parse().expect("request target");
            let network = self.chain.network_id();
            signed_network_app_headers(&network, account, key, &Method::GET, &uri, b"")
        }

        async fn send_request(&self, uri: &str, signer: Option<&KeyPair>) -> (StatusCode, Value) {
            let headers =
                signer.map_or_else(HeaderMap::new, |key| self.sign_request(uri, &id(key), key));
            let (status, body) = self.send_headers(uri, headers).await;
            if signer.is_some() {
                let path = uri.split('?').next().expect("request path");
                let route = match path.strip_prefix("/v1/gov/escrows/") {
                    Some(_) => "/v1/gov/escrows/{escrow_id}",
                    None => path,
                };
                // The published schemas are closed, so no answer has a field too many or too few.
                crate::mcp::check_openapi_answer(route, status.as_u16(), &body)
                    .unwrap_or_else(|error| panic!("{uri}: {error}: {body:?}"));
            }
            (status, body)
        }

        async fn send_headers(&self, uri: &str, headers: HeaderMap) -> (StatusCode, Value) {
            let mut request = Request::builder()
                .uri(uri)
                .header(axum::http::header::ACCEPT, "application/json")
                .body(Body::empty())
                .expect("request");
            request.headers_mut().extend(headers);
            request
                .extensions_mut()
                .insert(crate::loopback_connect_info());
            let response = self
                .http
                .router
                .clone()
                .oneshot(request)
                .await
                .expect("response");
            let status = response.status();
            if status == StatusCode::OK {
                assert_eq!(response.headers()["cache-control"], "private, no-store");
            }
            let reject_code = response.headers().get("x-iroha-reject-code").cloned();
            let body = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .expect("response body");
            let body: Value = norito::json::from_slice(&body).unwrap_or(Value::Null);
            if let Some(code) = reject_code {
                assert_eq!(code.to_str().ok(), body["code"].as_str(), "{uri}");
            }
            (status, body)
        }

        /// Read an answer and check that its clock is the ledger's.
        async fn read(&self, uri: &str, signer: &KeyPair) -> Value {
            let (status, body) = self.send_request(uri, Some(signer)).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {body:?}");
            let tip = self.chain.committed(self.chain.height());
            let view = self.chain.state().query_view();
            let clock = [
                ("current_height", self.chain.height()),
                (
                    "current_block_timestamp_ms",
                    tip.block().header().creation_time_ms,
                ),
                (
                    "target_block_time_ms",
                    view.world().parameters().sumeragi().block_cadence_ms.into(),
                ),
            ];
            for (field, expected) in clock {
                assert_eq!(number(&body["clock"][field]), expected, "{uri}: {field}");
            }
            assert_eq!(body["version"].as_u64(), Some(1));
            body
        }

        async fn refused(&self, uri: &str, signer: &KeyPair) -> (u16, String) {
            let (status, body) = self.send_request(uri, Some(signer)).await;
            let code = body["code"].as_str().unwrap_or_default().to_owned();
            (status.as_u16(), code)
        }

        fn escrow_id(name: &str) -> EscrowId {
            EscrowId::new(Hash::new(name))
        }

        fn escrow_path(name: &str) -> String {
            format!("{ESCROWS}/{}", Self::escrow_id(name).as_hash())
        }
    }

    /// The answers in the fixture that the JavaScript client reads, and the ones that differ here.
    struct SharedAnswers {
        fixture: Value,
        stale: Vec<String>,
    }

    impl SharedAnswers {
        fn load() -> Self {
            let fixture = norito::json::from_str(include_str!(
                "../../../../../fixtures/governance/account_reads_v1.json"
            ))
            .expect("shared account-read fixture");
            Self {
                fixture,
                stale: Vec::new(),
            }
        }

        /// Compare one answer with its shared case, and print the answer when they differ.
        fn check(&mut self, name: &str, uri: &str, mut answer: Value) {
            // The custody account depends on the network of the test ledger, so the fixture names
            // the seller in its place.
            fn fix_custody(value: &mut Value) {
                match value {
                    Value::Object(fields) => {
                        if let Some(seller) = fields.get("seller").cloned() {
                            fields.insert("custody".to_owned(), seller);
                        }
                        fields.values_mut().for_each(fix_custody);
                    }
                    Value::Array(items) => items.iter_mut().for_each(fix_custody),
                    _ => {}
                }
            }
            fix_custody(&mut answer);
            let expected = self.fixture["cases"]
                .as_array()
                .expect("cases")
                .iter()
                .find(|case| case["name"].as_str() == Some(name))
                .unwrap_or_else(|| panic!("no shared case {name}"));
            assert_eq!(expected["target"].as_str(), Some(uri), "{name}");
            if expected["response"] != answer {
                let answer = norito::json::to_string(&answer).expect("answer JSON");
                eprintln!("shared answer {name}: {answer}");
                self.stale.push(name.to_owned());
            }
        }

        /// Every compared answer was the shared one.
        fn finish(self) {
            assert!(
                self.stale.is_empty(),
                "fixtures/governance/account_reads_v1.json is out of date; the answers above \
                 replace {:?}",
                self.stale
            );
        }
    }

    fn rows<'page>(page: &'page Value, list: &str) -> &'page [Value] {
        page[list].as_array().expect("a list of rows")
    }

    fn row(page: &Value) -> &Value {
        let [row] = rows(page, "referenda") else {
            panic!("expected one referendum");
        };
        row
    }

    fn names(list: &Value) -> Vec<&str> {
        let items = list.as_array().expect("a list of names");
        items
            .iter()
            .map(|name| name.as_str().expect("name"))
            .collect()
    }

    fn number(value: &Value) -> u64 {
        value.as_str().expect("decimal").parse().expect("u64")
    }

    fn create(start_height: u64, end_height: u64) -> CreateCitizenReferendumV1 {
        CreateCitizenReferendumV1 {
            referendum_id: REFERENDUM.to_owned(),
            title: "Keep the park lights on".to_owned(),
            question: "Should the park lights stay on until midnight?".to_owned(),
            details_digest: Some(Hash::new("plan of the park")),
            start_height,
            end_height,
        }
    }

    fn vote(voter: &KeyPair, amount: u64, duration_blocks: u64, direction: u8) -> CastPlainBallot {
        vote_in(REFERENDUM, voter, amount, duration_blocks, direction)
    }

    fn vote_in(
        referendum: &str,
        voter: &KeyPair,
        amount: u64,
        duration_blocks: u64,
        direction: u8,
    ) -> CastPlainBallot {
        CastPlainBallot {
            referendum_id: referendum.to_owned(),
            owner: id(voter),
            amount: amount.into(),
            duration_blocks,
            direction,
        }
    }

    #[tokio::test]
    async fn governance_supply_enrichment_uses_the_same_escrow_as_the_signed_ballot_policy() {
        use iroha_config::profile::{KeylessRole, ProfileId, keyless_role_account};
        let mut civic =
            Civic::start_with_module(Some("iroha.governance.referenda.keyless.v1"), true, None);
        let ann = civic.ann.clone();
        civic.join(&ann);
        let escrow = keyless_role_account(ProfileId::SoraNexusV1, KeylessRole::BondEscrow);
        let sink = keyless_role_account(ProfileId::SoraNexusV1, KeylessRole::SlashReceiver);
        assert_ne!(escrow, sink);
        let (status, caps) = civic.send_request("/v1/gov/capabilities", Some(&ann)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            caps["voting_asset_id"].as_str(),
            Some(civic.asset.to_string().as_str())
        );
        assert_eq!(caps["voting_asset_id"], caps["citizenship_asset_id"]);
        assert_eq!(
            caps["bond_escrow_account"].as_str(),
            Some(escrow.to_string().as_str())
        );
        assert_eq!(
            caps["citizenship_escrow_account"].as_str(),
            Some(id(&key(35)).to_string().as_str())
        );
        let page = civic.read(REFERENDA, &ann).await;
        let creation = &page["creation"];
        assert_eq!(creation["available"].as_bool(), Some(true));
        let start = number(&creation["earliest_start_height"]);
        let end = start + number(&creation["minimum_window_blocks"]) + 1;
        assert!(civic.send(&ann, create(start, end)));
        let page = civic.read(REFERENDA, &ann).await;
        let policy = &row(&page)["policy"];
        assert_eq!(policy["asset_definition_id"], caps["voting_asset_id"]);
        assert_eq!(policy["asset_scale"].as_u64(), Some(9));
        assert_eq!(policy["bond_escrow_account"], caps["bond_escrow_account"]);
        assert_eq!(
            policy["slash_receiver_account"].as_str(),
            Some(sink.to_string().as_str())
        );
    }

    #[tokio::test]
    async fn a_citizen_referendum_runs_from_bond_to_decision_and_back() {
        let mut shared = SharedAnswers::load();
        let mut civic = Civic::start();
        let [ann, ben, outsider] = [&civic.ann, &civic.ben, &civic.outsider].map(KeyPair::clone);

        let page = civic.read(REFERENDA, &ann).await;
        assert_eq!(
            page["creation"]["refusal"].as_str(),
            Some("CITIZENSHIP_REQUIRED")
        );
        assert!(page["referenda"].as_array().expect("rows").is_empty());
        let release = civic.read(RELEASE, &ann).await;
        assert_eq!(release["is_citizen"].as_bool(), Some(false));
        assert_eq!(release["releasable"].as_bool(), Some(false));
        assert!(release["bonded_amount"].is_null());
        assert!(
            !civic.send(&ann, create(10, 12)),
            "a stranger creates nothing"
        );

        civic.join(&ann);
        civic.join(&ben);
        let page = civic.read(REFERENDA, &ann).await;
        shared.check("creation_open", REFERENDA, page.clone());
        let creation = &page["creation"];
        assert_eq!(creation["available"].as_bool(), Some(true));
        // The listed limits are the ones that the next block applies.
        let start = number(&creation["earliest_start_height"]);
        let end = start + number(&creation["minimum_window_blocks"]) + 1;
        assert!(civic.send(&ann, create(start, end)));

        let page = civic.read(REFERENDA, &ann).await;
        assert_eq!(
            page["creation"]["refusal"].as_str(),
            Some("ACTIVE_REFERENDUM_EXISTS")
        );
        assert_eq!(
            page["creation"]["active_referendum_id"].as_str(),
            Some(REFERENDUM)
        );
        assert_eq!(row(&page)["status"].as_str(), Some("PROPOSED"));
        assert_eq!(
            row(&page)["ballot"]["refusal"].as_str(),
            Some("NOT_OPEN_YET")
        );
        // The referendum holds the bond of its author, and of nobody else.
        for (citizen, held) in [(&ann, true), (&ben, false)] {
            let release = civic.read(RELEASE, citizen).await;
            assert_eq!(release["releasable"].as_bool(), Some(!held));
            assert_eq!(rows(&release, "blockers").is_empty(), !held);
        }
        let owner = id(&ann);
        assert!(!civic.send(&ann, UnregisterCitizen { owner }));

        civic.pass_blocks_to(start - 1);
        let page = civic.read(REFERENDA, &ben).await;
        let advice = &row(&page)["ballot"];
        assert_eq!(advice["action"].as_str(), Some("CAST_PLAIN_BALLOT"));
        let shortest = number(&advice["minimum_duration_blocks"]);
        assert_eq!(advice["minimum_amount"].as_str(), Some("10"));
        assert!(civic.send(&ben, vote(&ben, 40, shortest, 0)));
        let release = civic.read(RELEASE, &ben).await;
        shared.check("bond_held_by_ballot", RELEASE, release.clone());
        assert_eq!(release["releasable"].as_bool(), Some(false));
        let leave = UnregisterCitizen { owner: id(&ben) };
        assert!(
            !civic.send(&ben, leave.clone()),
            "the ballot holds the bond"
        );
        let page = civic.read(REFERENDA, &ann).await;
        let shortest = number(&row(&page)["ballot"]["minimum_duration_blocks"]);
        assert!(civic.send(&ann, vote(&ann, 10, shortest, 1)));
        let release = civic.read(RELEASE, &ann).await;
        shared.check("bond_held_by_proposal", RELEASE, release.clone());
        let codes = rows(&release, "blockers").iter().map(|blocker| {
            assert_eq!(blocker["referendum_id"].as_str(), Some(REFERENDUM));
            assert!(blocker["governance_attempt_id"].is_null());
            blocker["code"].as_str().expect("code")
        });
        assert!(codes.eq(["OPEN_REFERENDUM_PROPOSAL", "OPEN_REFERENDUM_BALLOT"]));

        // Each citizen sees one ballot, and a stranger sees none.
        let own = civic.read(REFERENDA, &ben).await;
        shared.check("own_ballot", REFERENDA, own.clone());
        assert_eq!(row(&own)["own_ballot"]["direction"].as_str(), Some("AYE"));
        assert_eq!(row(&own)["own_ballot"]["amount"].as_str(), Some("40"));
        assert_eq!(row(&own)["tally"]["ballots"].as_str(), Some("2"));
        let other = civic.read(REFERENDA, &ann).await;
        assert_eq!(row(&other)["own_ballot"]["direction"].as_str(), Some("NAY"));
        assert_eq!(row(&other)["own_ballot"]["amount"].as_str(), Some("10"));
        let stranger = civic.read(REFERENDA, &outsider).await;
        assert!(row(&stranger)["own_ballot"].is_null());
        assert_eq!(
            row(&stranger)["ballot"]["refusal"].as_str(),
            Some("CITIZENSHIP_REQUIRED")
        );
        let text = norito::json::to_string(&stranger).expect("JSON");
        assert!(!text.contains(&id(&ben).to_string()), "a voter is named");

        civic.pass_blocks_to(end + 1);
        let page = civic.read(REFERENDA, &ben).await;
        assert_eq!(row(&page)["status"].as_str(), Some("CLOSED"));
        assert_eq!(row(&page)["decision"]["approved"].as_bool(), Some(true));
        for citizen in [&ann, &ben] {
            let release = civic.read(RELEASE, citizen).await;
            assert_eq!(release["releasable"].as_bool(), Some(true));
        }
        assert!(civic.send(&ben, leave));
        let release = civic.read(RELEASE, &ben).await;
        assert_eq!(release["is_citizen"].as_bool(), Some(false));
        let page = civic.read(REFERENDA, &ann).await;
        shared.check("decided", REFERENDA, page.clone());
        assert_eq!(
            page["creation"]["available"].as_bool(),
            Some(true),
            "a closed referendum frees its author"
        );
        shared.finish();
    }

    #[tokio::test]
    async fn only_the_invited_member_sees_and_answers_an_invitation() {
        let mut shared = SharedAnswers::load();
        let mut civic = Civic::start();
        let [ann, ben, outsider] = [&civic.ann, &civic.ben, &civic.outsider].map(KeyPair::clone);
        let network = civic.chain.network_id();
        let contract = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("fixed network ID"),
            &id(&ann),
            0,
            iroha_model_base::topology::DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let proposal = ProposalKind::DeployContract(DeployContractProposal {
            proposal_operator: id(&ann),
            contract_address: contract,
            code_hash: ContractCodeHash::new([0x11; 32]),
            abi_hash: ContractAbiHash::new([0x22; 32]),
            abi_version: AbiVersion::new(1),
            manifest_provenance: None,
        });
        let attempt = inviting_parliament_attempt_for_testing(
            &proposal,
            [&ann, &ben, &civic.judge].map(id).to_vec(),
            &network,
            2,
            20,
        );
        let time = civic.next_time();
        civic.chain.setup_world_at(time, |tx| {
            tx.world.governance_proposals_mut().insert(
                proposal.fingerprint(),
                GovernanceProposalRecord {
                    proposer: id(&ann),
                    kind: proposal.clone(),
                    created_height: 1,
                    status: GovernanceProposalStatus::Proposed,
                },
            );
            tx.world
                .put_parliament_attempt_for_testing(attempt.attempt().id, attempt.clone())
                .expect("retain the fixture attempt");
        });
        civic.chain.commit_at(time, Vec::new());

        let page = civic.read(ATTEMPTS, &ann).await;
        shared.check("invited", ATTEMPTS, page.clone());
        let row = &page["attempts"][0];
        assert_eq!(row["proposal_kind"].as_str(), Some("DEPLOY_CONTRACT"));
        let action = &row["actions"][0];
        assert_eq!(action["kind"].as_str(), Some("RECORD_INVITATION_RESPONSE"));
        assert_eq!(row["actions"].as_array().map(Vec::len), Some(1));

        // The listed IDs are all that the signed answer needs.
        let field = |value: &Value| norito::json::from_value(value.clone()).expect("listed ID");
        let governance_attempt_id: GovernanceAttemptId =
            norito::json::from_value(row["governance_attempt_id"].clone()).expect("attempt ID");
        let election_attempt_id = field(&action["election_attempt_id"]);
        let body = norito::json::from_value(action["body"].clone()).expect("listed body");
        let invitation_answer = |decision| SubmitParliamentLifecycleTransitionV1 {
            governance_attempt_id,
            transition: ParliamentLifecycleTransitionV1::RecordInvitationResponse(
                ParliamentRecordInvitationResponseV1 {
                    election_attempt_id,
                    body,
                    decision,
                },
            ),
        };
        let answer = invitation_answer(ParliamentInvitationDecisionV1::Accept);
        assert!(
            !civic.send(&outsider, answer.clone()),
            "nobody answers for another account"
        );
        assert!(civic.send(&ann, answer));

        let page = civic.read(ATTEMPTS, &ann).await;
        let row = &page["attempts"][0];
        let responses = row["own_invitations"].as_array().expect("invitations");
        assert_eq!(responses[0]["response"].as_str(), Some("ACCEPTED"));
        assert!(row["actions"].as_array().expect("actions").is_empty());
        let page = civic.read(ATTEMPTS, &ben).await;
        let responses = page["attempts"][0]["own_invitations"]
            .as_array()
            .expect("invitations");
        assert!(
            responses[0]["response"].is_null(),
            "each member answers alone"
        );
        let text = norito::json::to_string(&page).expect("JSON");
        assert!(
            !text.contains(&id(&civic.judge).to_string()),
            "a member is named"
        );
        let page = civic.read(ATTEMPTS, &outsider).await;
        for list in ["own_seats", "own_invitations", "actions"] {
            assert!(
                page["attempts"][0][list].as_array().expect(list).is_empty(),
                "{list}"
            );
        }
        let release = civic.read(RELEASE, &outsider).await;
        assert!(release["blockers"].as_array().expect("blockers").is_empty());

        // A place in a live attempt holds the bond of a citizen, and of nobody else.
        for citizen in [&ann, &outsider] {
            civic.join(citizen);
            let release = civic.read(RELEASE, citizen).await;
            let held = rows(&release, "blockers");
            let free = id(citizen) == id(&outsider);
            assert_eq!(held.is_empty(), free);
            assert_eq!(release["releasable"].as_bool(), Some(free));
            if let [blocker] = held {
                assert_eq!(blocker["code"].as_str(), Some("PARLIAMENT_ATTEMPT"));
                assert!(blocker["referendum_id"].is_null());
                assert_eq!(
                    blocker["governance_attempt_id"].as_str(),
                    Some(hex::encode(governance_attempt_id.as_bytes()).as_str())
                );
            }
            let owner = id(citizen);
            assert_eq!(civic.send(citizen, UnregisterCitizen { owner }), free);
        }

        // Ben declines, and the draw stays open to the last height that his row names.
        let page = civic.read(ATTEMPTS, &ben).await;
        let action = &rows(&page, "attempts")[0]["actions"][0];
        let last = number(&action["deadline_height"]);
        let invitation = &rows(&page, "attempts")[0]["own_invitations"][0];
        assert_eq!(invitation["close_height"], action["deadline_height"]);
        civic.pass_blocks_to(last - 1);
        let page = civic.read(ATTEMPTS, &ben).await;
        assert_eq!(rows(&rows(&page, "attempts")[0], "actions").len(), 1);
        assert!(civic.send(
            &ben,
            invitation_answer(ParliamentInvitationDecisionV1::Decline)
        ));
        let page = civic.read(ATTEMPTS, &ben).await;
        let row = &rows(&page, "attempts")[0];
        assert_eq!(
            row["own_invitations"][0]["response"].as_str(),
            Some("DECLINED")
        );
        assert!(rows(row, "actions").is_empty());
        let page = civic.read(ATTEMPTS, &civic.judge).await;
        let row = &rows(&page, "attempts")[0];
        assert!(row["own_invitations"][0]["response"].is_null());
        assert!(
            rows(row, "actions").is_empty(),
            "the time to answer is over"
        );
        shared.finish();
    }

    #[tokio::test]
    async fn the_court_docket_is_read_and_settled_by_the_court_alone() {
        let mut shared = SharedAnswers::load();
        let mut civic = Civic::start();
        let [ann, ben, judge, outsider] =
            [&civic.ann, &civic.ben, &civic.judge, &civic.outsider].map(KeyPair::clone);
        let asset = civic.asset.clone();
        let open = |name: &str| OpenAssetEscrow {
            escrow_id: Civic::escrow_id(name),
            asset_definition: asset.clone(),
            amount: 100_u64.into(),
            evidence_hashes: vec![Hash::new("offer")],
        };
        assert!(civic.send(&ann, open("bicycle")));
        let bicycle = Civic::escrow_path("bicycle");
        // An open offer is public to signed accounts, and only the seller lists it.
        let offer = civic.read(&bicycle, &outsider).await;
        shared.check("open_offer", &bicycle, offer.clone());
        assert_eq!(
            offer["escrow"]["custody"].as_str(),
            Some(
                escrow_custody_account_id(
                    &civic.chain.network_id(),
                    &Civic::escrow_id("bicycle"),
                    &asset,
                )
                .to_string()
                .as_str()
            )
        );
        let listed = civic.read(ESCROWS, &outsider).await;
        assert!(listed["escrows"].as_array().expect("rows").is_empty());
        // The docket refuses an account the same way before any dispute as after.
        let empty_docket = civic.send_request(DISPUTES, Some(&outsider)).await;
        assert_eq!(empty_docket.0, StatusCode::FORBIDDEN);
        assert!(rows(&civic.read(DISPUTES, &judge).await, "disputes").is_empty());

        let escrow_id = Civic::escrow_id("bicycle");
        assert!(civic.send(&ben, AcceptAssetEscrow { escrow_id }));
        assert_eq!(
            civic.refused(&bicycle, &outsider).await,
            (404, "escrow_not_found".to_owned())
        );
        assert_eq!(
            civic.refused(&bicycle, &judge).await,
            (404, "escrow_not_found".to_owned()),
            "the court has no business before a dispute"
        );
        assert_eq!(
            civic.send_request(&bicycle, Some(&outsider)).await,
            civic
                .send_request(&Civic::escrow_path("unknown"), Some(&outsider))
                .await,
            "a hidden escrow answers like one that does not exist"
        );
        assert!(civic.send(&ben, MarkEscrowPaymentSent { escrow_id }));
        assert!(civic.send(
            &ben,
            OpenEscrowDispute {
                escrow_id,
                evidence_hashes: vec![Hash::new("receipt")],
            },
        ));

        for caller in [&ann, &ben, &outsider] {
            assert_eq!(
                civic.refused(DISPUTES, caller).await,
                (403, "court_permission_required".to_owned())
            );
        }
        assert_eq!(
            civic.send_request(DISPUTES, Some(&outsider)).await,
            empty_docket
        );
        let docket = civic.read(DISPUTES, &judge).await;
        shared.check("docket", DISPUTES, docket.clone());
        assert_eq!(docket["status"].as_str(), Some("DISPUTED"));
        let case = &docket["disputes"][0];
        assert!(case["caller_role"].is_null());
        let read = civic.read(&bicycle, &judge).await;
        assert_eq!(&read["escrow"], case, "the court reads the same row alone");
        assert_eq!(case["evidence_hashes"].as_array().map(Vec::len), Some(2));
        assert_eq!(case["actions"][0].as_str(), Some("RESOLVE_ESCROW_DISPUTE"));
        let decision = |buyer: u64, seller: u64| ResolveEscrowDispute {
            escrow_id,
            buyer_amount: buyer.into(),
            seller_amount: seller.into(),
            evidence_hashes: vec![Hash::new("judgment")],
        };
        assert!(
            !civic.send(&ann, decision(0, 100)),
            "a party decides nothing"
        );
        assert!(
            !civic.send(&judge, decision(60, 60)),
            "both parts are the whole"
        );
        assert!(civic.send(&judge, decision(60, 40)));

        let docket = civic.read(DISPUTES, &judge).await;
        assert!(docket["disputes"].as_array().expect("rows").is_empty());
        let resolved = format!("{DISPUTES}?status=RESOLVED");
        let docket = civic.read(&resolved, &judge).await;
        assert_eq!(docket["status"].as_str(), Some("RESOLVED"));
        assert_eq!(docket["disputes"].as_array().map(Vec::len), Some(1));
        let read = civic.read(&bicycle, &judge).await;
        assert_eq!(read["escrow"], docket["disputes"][0]);
        assert_eq!(
            civic.refused(&bicycle, &outsider).await,
            (404, "escrow_not_found".to_owned()),
            "a decision is not public"
        );
        let own = civic.read(ESCROWS, &ben).await;
        shared.check("own_resolved_escrow", ESCROWS, own.clone());
        assert_eq!(own["escrows"][0]["caller_role"].as_str(), Some("BUYER"));
        assert_eq!(
            own["escrows"][0]["resolution"]["buyer_amount"].as_str(),
            Some("60")
        );

        // A second row pages with the cursor of the first.
        assert!(civic.send(&ann, open("piano")));
        let first = civic.read("/v1/gov/escrows?limit=1", &ann).await;
        let cursor = first["next_cursor"].as_str().expect("next page").to_owned();
        let second = civic
            .read(&format!("{ESCROWS}?limit=1&cursor={cursor}"), &ann)
            .await;
        assert!(second["next_cursor"].is_null());
        assert_ne!(first["escrows"][0], second["escrows"][0]);
        for (uri, code) in [
            (format!("{DISPUTES}?cursor={cursor}"), "invalid_cursor"),
            (format!("{ESCROWS}?limit=51"), "invalid_limit"),
            (format!("{DISPUTES}?status=OPEN"), "invalid_status"),
            (
                format!("{ESCROWS}/{}", "AB".repeat(32)),
                "invalid_escrow_id",
            ),
        ] {
            assert_eq!(
                civic.refused(&uri, &judge).await,
                (400, code.to_owned()),
                "{uri}"
            );
        }

        // The docket pages by status, and a cursor of one status is refused on the other.
        for name in ["piano", "violin"] {
            let escrow_id = Civic::escrow_id(name);
            if name == "violin" {
                assert!(civic.send(&ann, open(name)));
            }
            assert!(civic.send(&ben, AcceptAssetEscrow { escrow_id }));
            let evidence_hashes = Vec::new();
            assert!(civic.send(
                &ann,
                OpenEscrowDispute {
                    escrow_id,
                    evidence_hashes,
                },
            ));
        }
        let first = civic.read(&format!("{DISPUTES}?limit=1"), &judge).await;
        let cursor = first["next_cursor"].as_str().expect("next page").to_owned();
        let next = format!("{DISPUTES}?limit=1&cursor={cursor}");
        let second = civic.read(&next, &judge).await;
        assert!(second["next_cursor"].is_null());
        let listed = [&first, &second].map(|page| {
            let [case] = rows(page, "disputes") else {
                panic!("expected one dispute");
            };
            case["escrow_id"].as_str().expect("escrow ID").to_owned()
        });
        let mut expected = ["piano", "violin"].map(|name| {
            let literal = norito::json::to_value(Civic::escrow_id(name).as_hash());
            literal
                .expect("hash JSON")
                .as_str()
                .expect("literal")
                .to_owned()
        });
        expected.sort_unstable();
        assert_eq!(listed, expected);
        assert_eq!(
            civic
                .refused(&format!("{next}&status=RESOLVED"), &judge)
                .await,
            (400, "invalid_cursor".to_owned())
        );
        shared.finish();
    }

    #[tokio::test]
    async fn a_standalone_referendum_needs_the_permission_that_names_it() {
        let mut civic = Civic::start();
        let [ann, ben] = [&civic.ann, &civic.ben].map(KeyPair::clone);
        civic.join(&ann);
        civic.join(&ben);
        let page = civic.read(REFERENDA, &ann).await;
        let creation = &page["creation"];
        let start = number(&creation["earliest_start_height"]);
        // Four ballots follow, and the last read asks for one block more.
        let end = start + 5;
        assert!(civic.send(&ann, create(start, end)));
        // The same policy and window, without a citizen's words.
        let time = civic.next_time();
        let record = {
            let view = civic.chain.state().query_view();
            let referenda = view.world().governance_referenda();
            referenda.get(REFERENDUM).expect("referendum").clone()
        };
        civic.chain.setup_world_at(time, |tx| {
            tx.world
                .governance_referenda_mut()
                .insert(COUNCIL.to_owned(), record);
        });
        civic.pass_blocks_to(start - 1);

        let page = civic.read(REFERENDA, &ann).await;
        let [council, park] = rows(&page, "referenda") else {
            panic!("expected two referenda");
        };
        assert_eq!(council["referendum_id"].as_str(), Some(COUNCIL));
        assert_eq!(council["origin"].as_str(), Some("STANDALONE"));
        assert!(council["proposal"].is_null());
        assert_eq!(
            council["ballot"]["refusal"].as_str(),
            Some("BALLOT_PERMISSION_REQUIRED")
        );
        assert!(council["ballot"]["action"].is_null());
        assert_eq!(park["origin"].as_str(), Some("CITIZEN"));
        assert!(park["ballot"]["refusal"].is_null());
        let first = civic.read(&format!("{REFERENDA}?limit=1"), &ann).await;
        assert_eq!(row(&first), council);
        let cursor = first["next_cursor"].as_str().expect("next page");
        let next = format!("{REFERENDA}?cursor={cursor}&limit=1");
        let second = civic.read(&next, &ann).await;
        assert_eq!(row(&second), park);
        assert!(second["next_cursor"].is_null());
        assert_eq!(
            civic
                .refused(&format!("{ATTEMPTS}?cursor={cursor}"), &ann)
                .await,
            (400, "invalid_cursor".to_owned())
        );

        // The permission alone decides who can vote here.
        let council = |page: &Value| rows(page, "referenda")[0].clone();
        let advice = council(&civic.read(REFERENDA, &ben).await)["ballot"].clone();
        assert_eq!(advice["action"].as_str(), Some("CAST_PLAIN_BALLOT"));
        let blocks = number(&advice["minimum_duration_blocks"]);
        assert!(!civic.send(&ann, vote_in(COUNCIL, &ann, 10, blocks + 1, 2)));
        assert!(civic.send(&ben, vote_in(COUNCIL, &ben, 10, blocks + 1, 2)));

        // A second ballot raises the first, and the listed limits are the least it accepts.
        let own = council(&civic.read(REFERENDA, &ben).await);
        assert_eq!(own["own_ballot"]["direction"].as_str(), Some("ABSTAIN"));
        assert_eq!(own["own_ballot"]["weight"], own["tally"]["abstain"]);
        let advice = &own["ballot"];
        assert_eq!(advice["action"].as_str(), Some("UPDATE_PLAIN_CONVICTION"));
        assert_eq!(advice["minimum_amount"].as_str(), Some("10"));
        let duration_blocks = number(&advice["minimum_duration_blocks"]);
        let raise = |amount: u64, duration_blocks| UpdatePlainConviction {
            referendum_id: COUNCIL.to_owned(),
            owner: id(&ben),
            amount: amount.into(),
            duration_blocks,
        };
        assert!(!civic.send(&ben, raise(9, duration_blocks + 1)));
        let page = civic.read(REFERENDA, &ben).await;
        let duration_blocks = number(&council(&page)["ballot"]["minimum_duration_blocks"]);
        assert!(civic.send(&ben, raise(25, duration_blocks)));
        let own = council(&civic.read(REFERENDA, &ben).await);
        assert_eq!(own["own_ballot"]["amount"].as_str(), Some("25"));
        assert_eq!(own["own_ballot"]["slashed"].as_str(), Some("0"));

        // A slashed ballot cannot be raised.
        let time = civic.next_time();
        civic.chain.setup_world_at(time, |tx| {
            let mut ballots = tx
                .world
                .governance_locks()
                .get(COUNCIL)
                .expect("ballots")
                .clone();
            let ballot = ballots.locks.get_mut(&id(&ben)).expect("Ben's ballot");
            ballot.amount = Quantity::from(24_u64);
            ballot.slashed = Quantity::from(1_u64);
            tx.world
                .governance_locks_mut()
                .insert(COUNCIL.to_owned(), ballots);
        });
        let own = council(&civic.read(REFERENDA, &ben).await);
        assert_eq!(own["own_ballot"]["slashed"].as_str(), Some("1"));
        assert_eq!(own["ballot"]["refusal"].as_str(), Some("BALLOT_SLASHED"));

        // Abstentions alone approve nothing.
        assert!(own["decision"].is_null());
        civic.pass_blocks_to(end + 1);
        let closed = council(&civic.read(REFERENDA, &ben).await);
        assert_eq!(closed["status"].as_str(), Some("CLOSED"));
        assert_eq!(closed["ballot"]["refusal"].as_str(), Some("CLOSED"));
        let decision = &closed["decision"];
        assert_eq!(decision["approved"].as_bool(), Some(false));
        for side in ["approve", "reject", "abstain"] {
            assert_eq!(decision[side], closed["tally"][side], "{side}");
        }
        assert_ne!(decision["abstain"].as_str(), Some("0"));
    }

    /// What the caller is offered in each listed referendum: an action or a refusal.
    fn offers(page: &Value) -> Vec<&str> {
        let ballots = rows(page, "referenda").iter().map(|row| &row["ballot"]);
        ballots
            .map(|ballot| {
                ballot["action"]
                    .as_str()
                    .or_else(|| ballot["refusal"].as_str())
                    .expect("advice")
            })
            .collect()
    }

    /// A handler answers for the account that the authentication verified, and passes the read's
    /// refusal on.
    #[tokio::test]
    async fn a_handler_answers_for_the_verified_account() {
        use axum::extract::{Extension, Path, State as AppHandle};

        use crate::{
            Error, JsonBody, NoritoStringQuery,
            app_auth::VerifiedCanonicalRequest,
            gov::account_reads::{
                DocketQueryV1, NoQueryV1, PageQueryV1, handle_citizenship_release,
                handle_court_disputes, handle_escrow, handle_escrows, handle_parliament_attempts,
                handle_referenda,
            },
        };

        let mut civic = Civic::start();
        let [ann, judge] = [&civic.ann, &civic.judge].map(KeyPair::clone);
        civic.join(&ann);
        let escrow_id = Civic::escrow_id("bicycle");
        let offer = OpenAssetEscrow {
            escrow_id,
            asset_definition: civic.asset.clone(),
            amount: 100_u64.into(),
            evidence_hashes: vec![Hash::new("offer")],
        };
        assert!(civic.send(&ann, offer));

        let mut service = super::mk_native_app_state_for_tests();
        let writable = Arc::get_mut(&mut service).expect("isolated service fixture");
        writable.state = Arc::clone(civic.chain.state());
        writable.kura = Arc::clone(civic.chain.kura());
        let app = || AppHandle(Arc::clone(&service));
        let verified = |key: &KeyPair| {
            Extension(VerifiedCanonicalRequest {
                account: id(key),
                signer: key.public_key().clone(),
                verified_signers: vec![key.public_key().clone()],
                offchain_signing_key: false,
            })
        };
        let peer = crate::loopback_connect_info;
        let page = || NoritoStringQuery(PageQueryV1::default());
        let docket = || NoritoStringQuery(DocketQueryV1::default());
        let nothing = || NoritoStringQuery(NoQueryV1 {});
        let height = civic.chain.height().to_string();

        for (key, refusal) in [(&ann, None), (&judge, Some("CITIZENSHIP_REQUIRED"))] {
            let JsonBody(answer) =
                handle_referenda(app(), verified(key), HeaderMap::new(), peer(), page())
                    .await
                    .expect("referenda");
            assert_eq!(answer.creation.refusal, refusal);
            assert_eq!(answer.clock.current_height, height);
            assert!(answer.referenda.is_empty());
        }

        let JsonBody(answer) =
            handle_parliament_attempts(app(), verified(&ann), HeaderMap::new(), peer(), page())
                .await
                .expect("attempts");
        assert!(answer.attempts.is_empty() && answer.next_cursor.is_none());

        for (key, bond) in [(&ann, Some(BOND.to_string())), (&judge, None)] {
            let JsonBody(answer) = handle_citizenship_release(
                app(),
                verified(key),
                HeaderMap::new(),
                peer(),
                nothing(),
            )
            .await
            .expect("release");
            assert_eq!(answer.account_id, id(key).to_string());
            assert_eq!(answer.releasable, bond.is_some());
            assert_eq!(answer.bonded_amount, bond);
        }

        for (key, own) in [(&ann, vec![*escrow_id.as_hash()]), (&judge, Vec::new())] {
            let JsonBody(answer) =
                handle_escrows(app(), verified(key), HeaderMap::new(), peer(), page())
                    .await
                    .expect("own escrows");
            let listed = answer.escrows.iter().map(|row| row.escrow_id);
            assert_eq!(listed.collect::<Vec<_>>(), own);
        }

        for (key, role, action) in [
            (&ann, Some("SELLER"), "CANCEL_ASSET_ESCROW"),
            (&judge, None, "ACCEPT_ASSET_ESCROW"),
        ] {
            let path = Path(escrow_id.as_hash().to_string());
            let JsonBody(answer) = handle_escrow(
                app(),
                verified(key),
                HeaderMap::new(),
                peer(),
                path,
                nothing(),
            )
            .await
            .expect("an open offer");
            assert_eq!(answer.escrow.caller_role, role);
            assert_eq!(answer.escrow.actions, [action]);
        }
        let path = Path("bicycle".to_owned());
        let refused = handle_escrow(
            app(),
            verified(&ann),
            HeaderMap::new(),
            peer(),
            path,
            nothing(),
        );
        assert!(matches!(
            refused.await,
            Err(Error::AppQueryValidation {
                code: "invalid_escrow_id",
                ..
            })
        ));

        let JsonBody(answer) =
            handle_court_disputes(app(), verified(&judge), HeaderMap::new(), peer(), docket())
                .await
                .expect("the docket");
        assert_eq!(answer.status, "DISPUTED");
        assert!(answer.disputes.is_empty());
        let refused =
            handle_court_disputes(app(), verified(&ann), HeaderMap::new(), peer(), docket());
        assert!(matches!(
            refused.await,
            Err(Error::AppForbidden {
                code: "court_permission_required",
                ..
            })
        ));
    }

    #[tokio::test]
    async fn signed_economic_reads_bind_an_empty_result_to_the_exact_network_height_and_id() {
        use iroha_data_model::governance::economics::{
            MAX_OPERATION_BYTES, RefusalV1, read_frame,
            reads::{
                FacilityReadV1, MandateReadV1, OrderReadV1, ParticipationReadV1, PetitionReadV1,
                ReceiptReadV1,
            },
        };
        let civic = Civic::start();
        let subject = [0xab; 32];
        let id_hex = hex::encode(subject);
        let case = [0xcd; 32];
        for resource in [
            "facilities",
            "mandates",
            "orders",
            "receipts",
            "petition",
            "participation",
        ] {
            let path = match resource {
                "petition" => format!("facilities/{id_hex}/petitions/{}", hex::encode(case)),
                "participation" => format!("facilities/{id_hex}/participation"),
                _ => format!("{resource}/{id_hex}"),
            };
            let uri = format!("/v1/gov/economics/{path}");
            assert_eq!(
                civic.send_request(&uri, None).await.0,
                StatusCode::UNAUTHORIZED
            );
            let mut request = Request::builder()
                .uri(uri.as_str())
                .header("accept", crate::utils::NORITO_MIME_TYPE)
                .body(Body::empty())
                .unwrap();
            request
                .headers_mut()
                .extend(civic.sign_request(&uri, &id(&civic.ann), &civic.ann));
            request
                .extensions_mut()
                .insert(crate::loopback_connect_info());
            let answer = civic.http.router.clone().oneshot(request).await.unwrap();
            assert_eq!(answer.status(), StatusCode::OK);
            assert_eq!(
                answer.headers()["content-type"],
                crate::utils::NORITO_MIME_TYPE
            );
            assert_eq!(answer.headers()["cache-control"], "private, no-store");
            let bytes = axum::body::to_bytes(answer.into_body(), MAX_OPERATION_BYTES)
                .await
                .unwrap();
            let network = civic.chain.network_id();
            let height = civic.chain.height();
            if resource == "facilities" {
                assert_eq!(
                    read_frame(&bytes),
                    Ok(FacilityReadV1 {
                        network,
                        height,
                        facility: subject,
                        account: id(&civic.ann),
                        head: None,
                        claimable: 0,
                    })
                );
                // A signer cannot request another account's income.
                let invalid = format!("{uri}?account=another");
                let headers = civic.sign_request(&invalid, &id(&civic.ann), &civic.ann);
                assert_eq!(
                    civic.send_headers(&invalid, headers).await.0,
                    StatusCode::BAD_REQUEST
                );
            } else if resource == "mandates" {
                assert_eq!(
                    read_frame(&bytes),
                    Ok(MandateReadV1 {
                        network,
                        height,
                        mandate: subject,
                        summary: None,
                    })
                );
                for invalid in [
                    format!("/v1/gov/economics/mandates/{}", id_hex.to_ascii_uppercase()),
                    format!("{uri}?height=1"),
                ] {
                    let headers = civic.sign_request(&invalid, &id(&civic.ann), &civic.ann);
                    assert_eq!(
                        civic.send_headers(&invalid, headers).await.0,
                        StatusCode::BAD_REQUEST
                    );
                }
            } else if resource == "orders" {
                assert_eq!(
                    read_frame(&bytes),
                    Ok(OrderReadV1 {
                        network,
                        height,
                        order: subject,
                        status: None,
                    })
                );
            } else if resource == "petition" {
                assert_eq!(
                    read_frame(&bytes),
                    Ok(PetitionReadV1 {
                        network,
                        height,
                        facility: subject,
                        case,
                        docket: None,
                    })
                );
            } else if resource == "participation" {
                assert_eq!(
                    read_frame(&bytes),
                    Ok(ParticipationReadV1 {
                        network,
                        height,
                        facility: subject,
                        report: None,
                        refusal: Some(RefusalV1::Closed),
                    })
                );
            } else {
                assert_eq!(
                    read_frame(&bytes),
                    Ok(ReceiptReadV1 {
                        network,
                        height,
                        operation: subject,
                        receipt: None,
                    })
                );
            }
        }
    }

    #[tokio::test]
    async fn own_economic_participation_uses_only_the_authenticated_account() {
        use iroha_data_model::governance::economics::{
            MAX_OPERATION_BYTES, read_frame, reads::OwnParticipationReadV1,
        };
        let civic = Civic::start();
        let facility = [0xab; 32];
        let uri = format!(
            "/v1/gov/economics/facilities/{}/participation/me",
            hex::encode(facility)
        );
        assert_eq!(
            civic.send_request(&uri, None).await.0,
            StatusCode::UNAUTHORIZED
        );
        for key in [&civic.ann, &civic.ben] {
            let mut request = Request::builder()
                .uri(uri.as_str())
                .header("accept", crate::utils::NORITO_MIME_TYPE)
                .body(Body::empty())
                .unwrap();
            request
                .headers_mut()
                .extend(civic.sign_request(&uri, &id(key), key));
            request
                .extensions_mut()
                .insert(crate::loopback_connect_info());
            let reply = civic.http.router.clone().oneshot(request).await.unwrap();
            assert_eq!(reply.status(), StatusCode::OK);
            assert_eq!(
                reply.headers()["content-type"],
                crate::utils::NORITO_MIME_TYPE
            );
            assert_eq!(reply.headers()["cache-control"], "private, no-store");
            let bytes = axum::body::to_bytes(reply.into_body(), MAX_OPERATION_BYTES)
                .await
                .unwrap();
            assert_eq!(
                read_frame(&bytes),
                Ok(OwnParticipationReadV1 {
                    network: civic.chain.network_id(),
                    height: civic.chain.height(),
                    facility,
                    account: id(key),
                    assignment: None,
                })
            );
        }
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("account_id", &id(&civic.ben).to_string())
            .finish();
        let override_uri = format!("{uri}?{query}");
        let signed = civic.sign_request(&override_uri, &id(&civic.ann), &civic.ann);
        assert_eq!(
            civic.send_headers(&override_uri, signed).await.0,
            StatusCode::BAD_REQUEST
        );
    }

    /// The server mounts each published governance route once.
    #[tokio::test]
    async fn the_server_mounts_the_account_reads_with_the_governance_routes() {
        use iroha_torii_shared::route_catalog::{RouteCatalog, runtime_governance::ROUTES};

        use crate::router::builder::{RouterBuilder, compiled_route_features};

        let (kura, state) = RuntimeApiRouterFixture::native_state(CHAIN, World::default());
        let (torii, _worker, _data_dir) = RuntimeApiRouterFixture::server(
            CHAIN,
            kura,
            state,
            ToriiRuntimeDeps::new(
                crate::build_identity_test_fixture::build_identity(),
                MaybeTelemetry::disabled(),
            ),
            |_| {},
        );
        let mut builder = RouterBuilder::new(
            super::mk_native_app_state_for_tests(),
            RouteCatalog::new(ROUTES),
            compiled_route_features(),
        )
        .expect("governance route catalog");
        torii.add_cataloged_runtime_governance_routes(&mut builder);
        // A route that is missing, unknown or mounted twice fails here.
        let (_, manifest) = builder
            .finish()
            .expect("every governance route mounts once");
        for path in [
            REFERENDA,
            ATTEMPTS,
            RELEASE,
            ESCROWS,
            "/v1/gov/escrows/{escrow_id}",
            DISPUTES,
            "/v1/gov/economics/facilities/{id}",
            "/v1/gov/economics/mandates/{id}",
            "/v1/gov/economics/orders/{id}",
            "/v1/gov/economics/receipts/{id}",
            "/v1/gov/economics/facilities/{id}/petitions/{case}",
            "/v1/gov/economics/facilities/{id}/participation",
            "/v1/gov/economics/facilities/{id}/participation/me",
        ] {
            let mounted = manifest.explicit_routes().iter();
            assert_eq!(mounted.filter(|route| route.path() == path).count(), 1);
        }
    }

    /// A wallet reads the advice for one block, and the ledger can include the ballot some blocks
    /// later. The window here is longer than full conviction, so the shortest lock falls with
    /// every block, while the longest one stays the same.
    #[tokio::test]
    async fn a_ballot_included_later_keeps_its_lock_and_a_longer_lock_is_refused() {
        let mut civic = Civic::start();
        let [ann, ben] = [&civic.ann, &civic.ben].map(KeyPair::clone);
        civic.join(&ann);
        civic.join(&ben);
        let page = civic.read(REFERENDA, &ann).await;
        let start = number(&page["creation"]["earliest_start_height"]);
        assert!(civic.send(&ann, create(start, start + 14)));
        civic.pass_blocks_to(start - 1);

        let advice = civic.read(REFERENDA, &ben).await;
        let shortest = number(&row(&advice)["ballot"]["minimum_duration_blocks"]);
        // The limit as a client derives it from the row.
        let policy = &row(&advice)["policy"];
        let step = number(&policy["conviction_step_blocks"]);
        let full_conviction = (number(&policy["max_conviction"]) - 1) * step;
        let window = number(&row(&advice)["end_height"]) - number(&row(&advice)["start_height"]);
        let longest = step.max(full_conviction).max(window);
        assert!(full_conviction < window, "the window decides");
        assert_eq!((shortest, longest), (14, 14));

        civic.pass_blocks_to(start + 2);
        let page = civic.read(REFERENDA, &ben).await;
        let now = number(&row(&page)["ballot"]["minimum_duration_blocks"]);
        assert!(now < shortest, "the shortest lock fell to {now}");
        assert!(civic.send(&ben, vote(&ben, 10, shortest, 0)));

        // One block more is a refusal with a reason, and the limit itself is accepted.
        let too_long = format!("duration_blocks must be at most {longest}");
        assert!(!civic.send(&ann, vote(&ann, 10, longest + 1, 1)));
        assert!(civic.last_refusal().contains(&too_long));
        assert!(!civic.send(&ann, vote(&ann, 10, u64::MAX, 1)));
        assert!(civic.send(&ann, vote(&ann, 10, longest, 1)));

        // The same holds for an update, which never shortens the ballot that it replaces.
        let raise = |duration_blocks| UpdatePlainConviction {
            referendum_id: REFERENDUM.to_owned(),
            owner: id(&ben),
            amount: 25_u64.into(),
            duration_blocks,
        };
        assert!(!civic.send(&ben, raise(longest + 1)));
        assert!(civic.last_refusal().contains(&too_long));
        let advice = civic.read(REFERENDA, &ben).await;
        let ballot = &row(&advice)["ballot"];
        assert_eq!(ballot["action"].as_str(), Some("UPDATE_PLAIN_CONVICTION"));
        let shortest = number(&ballot["minimum_duration_blocks"]);
        assert_eq!(shortest, longest);
        civic.pass_blocks_to(civic.chain.height() + 2);
        assert!(civic.send(&ben, raise(shortest)));
        let page = civic.read(REFERENDA, &ben).await;
        let own_ballot = &row(&page)["own_ballot"];
        assert_eq!(own_ballot["amount"].as_str(), Some("25"));
        assert_eq!(number(&own_ballot["duration_blocks"]), longest);
        let expiry = civic.chain.height() + longest;
        assert_eq!(number(&own_ballot["expiry_height"]), expiry);
    }

    #[tokio::test]
    async fn a_full_ledger_takes_no_new_ballot_and_still_raises_an_old_one() {
        const LIBRARY: &str = "library-hours-2026";
        const CAST: &str = "CAST_PLAIN_BALLOT";
        const UPDATE: &str = "UPDATE_PLAIN_CONVICTION";
        const FULL: &str = "BALLOT_CAPACITY_REACHED";

        let mut policy = FastpqSourcePolicyV1::bootstrap();
        policy.mandatory.max_retained_obligations = 1;
        let mut civic = Civic::start_on(true, true, Some(policy));
        let [ann, ben, outsider] = [&civic.ann, &civic.ben, &civic.outsider].map(KeyPair::clone);
        civic.join(&ann);
        civic.join(&ben);
        let page = civic.read(REFERENDA, &ann).await;
        // Both open in one block, although the second is created one block later.
        let start = number(&page["creation"]["earliest_start_height"]) + 1;
        assert!(civic.send(&ann, create(start, start + 2)));
        let library = CreateCitizenReferendumV1 {
            referendum_id: LIBRARY.to_owned(),
            ..create(start, start + 14)
        };
        assert!(civic.send(&ben, library));
        civic.pass_blocks_to(start - 1);
        for citizen in [&ann, &ben] {
            let page = civic.read(REFERENDA, citizen).await;
            assert_eq!(offers(&page), [CAST, CAST]);
        }

        // One ballot fills this ledger, for every referendum and for its own voter too.
        let page = civic.read(REFERENDA, &ben).await;
        let least = |page: &Value, row: usize| {
            let ballot = &rows(page, "referenda")[row]["ballot"];
            number(&ballot["minimum_duration_blocks"])
        };
        assert!(civic.send(&ben, vote(&ben, 10, least(&page, 1), 0)));
        assert_eq!(offers(&civic.read(REFERENDA, &ann).await), [FULL, FULL]);
        let page = civic.read(REFERENDA, &ben).await;
        assert_eq!(offers(&page), [FULL, UPDATE]);
        // A person first learns what they can change.
        let stranger = civic.read(REFERENDA, &outsider).await;
        assert_eq!(offers(&stranger), ["CITIZENSHIP_REQUIRED"; 2]);

        // An update keeps its place, so a full ledger never refuses it.
        let raise = UpdatePlainConviction {
            referendum_id: REFERENDUM.to_owned(),
            owner: id(&ben),
            amount: 25_u64.into(),
            duration_blocks: least(&page, 1),
        };
        assert!(civic.send(&ben, raise));
        let page = civic.read(REFERENDA, &ben).await;
        assert_eq!(offers(&page), [FULL, UPDATE]);
        let own_ballot = &rows(&page, "referenda")[1]["own_ballot"];
        assert_eq!(own_ballot["amount"].as_str(), Some("25"));
        let expiry = number(&own_ballot["expiry_height"]);

        // In every block the ledger does what the read said before it, until the start of the
        // block after the expiry releases the ballot.
        let mut refused = 0;
        loop {
            let page = civic.read(REFERENDA, &ann).await;
            let next = civic.chain.height() + 1;
            let offer = offers(&page)[0];
            assert_eq!(offer, if next > expiry { CAST } else { FULL }, "{next}");
            let ballot = vote_in(LIBRARY, &ann, 10, least(&page, 0), 1);
            assert_eq!(civic.send(&ann, ballot), offer == CAST, "{next}");
            if offer == CAST {
                break;
            }
            refused += 1;
        }
        assert!(refused >= 2, "the closed referendum still held its ballot");
        let page = civic.read(REFERENDA, &ann).await;
        assert_eq!(offers(&page), [UPDATE, "CLOSED"]);
        let page = civic.read(REFERENDA, &ben).await;
        assert_eq!(offers(&page), [FULL, "CLOSED"]);
    }

    /// The pool of bytes is the allowance of one release times the number of ballots, so it is
    /// never used up before the number. Only a release that is too large by itself exceeds it.
    #[tokio::test]
    async fn a_ledger_that_cannot_release_one_ballot_takes_none() {
        let too_small: [fn(&mut FastpqSourceLimitsV1); 2] = [
            |release| release.max_input_transcript_bytes = 1,
            |release| {
                release.max_statement_bytes = 1;
                release.max_total_statement_bytes = 1;
            },
        ];
        for shrink in too_small {
            let mut policy = FastpqSourcePolicyV1::bootstrap();
            shrink(&mut policy.mandatory.per_obligation);
            let mut civic = Civic::start_on(true, true, Some(policy));
            let ann = civic.ann.clone();
            civic.join(&ann);
            let page = civic.read(REFERENDA, &ann).await;
            let start = number(&page["creation"]["earliest_start_height"]);
            assert!(civic.send(&ann, create(start, start + 2)));
            civic.pass_blocks_to(start - 1);
            let page = civic.read(REFERENDA, &ann).await;
            assert_eq!(offers(&page), ["BALLOT_CAPACITY_REACHED"]);
            let blocks = number(&row(&page)["ballot"]["minimum_duration_blocks"]);
            assert!(!civic.send(&ann, vote(&ann, 10, blocks, 0)));
        }
    }

    #[tokio::test]
    async fn creation_names_the_reason_that_the_whole_network_gives() {
        for (citizen_referenda, plain_voting, refusal) in [
            (false, true, "FEATURE_NOT_ACTIVE"),
            (false, false, "FEATURE_NOT_ACTIVE"),
            (true, false, "PLAIN_VOTING_DISABLED"),
        ] {
            let mut civic = Civic::start_with(citizen_referenda, plain_voting);
            let ann = civic.ann.clone();
            civic.join(&ann);
            let page = civic.read(REFERENDA, &ann).await;
            let creation = &page["creation"];
            assert_eq!(creation["refusal"].as_str(), Some(refusal));
            assert_eq!(creation["available"].as_bool(), Some(false));
            assert!(creation["active_referendum_id"].is_null());
            // The limits are listed for an account that is refused, too.
            let start = number(&creation["earliest_start_height"]);
            assert!(number(&creation["latest_start_height"]) >= start);
            let blocks = number(&creation["minimum_window_blocks"]);
            assert!(number(&creation["maximum_window_blocks"]) >= blocks);
            assert!(!civic.send(&ann, create(start, start + blocks - 1)));
        }
    }

    #[tokio::test]
    async fn at_most_fifty_bond_blockers_are_listed_and_the_own_referendum_is_first() {
        let mut civic = Civic::start();
        let ann = civic.ann.clone();
        civic.join(&ann);
        let page = civic.read(REFERENDA, &ann).await;
        let creation = &page["creation"];
        let start = number(&creation["earliest_start_height"]);
        let end = start + number(&creation["minimum_window_blocks"]) - 1;
        assert!(civic.send(&ann, create(start, end)));
        civic.pass_blocks_to(start - 1);
        let page = civic.read(REFERENDA, &ann).await;
        let blocks = number(&row(&page)["ballot"]["minimum_duration_blocks"]);
        assert!(civic.send(&ann, vote(&ann, 10, blocks, 0)));
        let (record, ballots) = {
            let view = civic.chain.state().query_view();
            let world = view.world();
            (
                world
                    .governance_referenda()
                    .get(REFERENDUM)
                    .expect("referendum")
                    .clone(),
                world
                    .governance_locks()
                    .get(REFERENDUM)
                    .expect("ballots")
                    .clone(),
            )
        };
        // The own referendum and its ballot are two reasons, so 48 copies fill the list and one
        // more cuts it.
        for (copies, truncated) in [(0..48, false), (48..49, true)] {
            civic.chain.setup_world_at(civic.next_time(), |tx| {
                for copy in copies {
                    let name = format!("copy-{copy}");
                    tx.world
                        .governance_referenda_mut()
                        .insert(name.clone(), record.clone());
                    tx.world
                        .governance_locks_mut()
                        .insert(name, ballots.clone());
                }
            });
            let release = civic.read(RELEASE, &ann).await;
            let blockers = rows(&release, "blockers");
            assert_eq!(blockers.len(), 50);
            for (index, blocker) in blockers.iter().enumerate() {
                let code = ["OPEN_REFERENDUM_PROPOSAL", "OPEN_REFERENDUM_BALLOT"][index.min(1)];
                assert_eq!(blocker["code"].as_str(), Some(code), "{index}");
                assert!(rows(blocker, "pending_pulse_slots").is_empty());
                assert!(blocker["pulse_remedy"].is_null());
            }
            assert_eq!(release["blockers_truncated"].as_bool(), Some(truncated));
            assert_eq!(release["releasable"].as_bool(), Some(false));
        }
        let page = civic.read(REFERENDA, &ann).await;
        assert_eq!(rows(&page, "referenda").len(), 25, "the default page");
        assert!(page["next_cursor"].as_str().is_some());
    }

    #[tokio::test]
    async fn the_reads_are_advertised_and_refuse_unknown_parameters() {
        let civic = Civic::start();
        let single = Civic::escrow_path("bicycle");
        // Torii refuses an empty value of any parameter before the route reads it.
        for uri in [REFERENDA, ATTEMPTS, RELEASE, ESCROWS, &single, DISPUTES] {
            for query in ["page=2", "limit=", "cursor="] {
                assert_eq!(
                    civic.refused(&format!("{uri}?{query}"), &civic.judge).await,
                    (400, "request_query_invalid".to_owned()),
                    "{uri}?{query}"
                );
            }
        }
        for uri in [REFERENDA, ATTEMPTS, ESCROWS, DISPUTES] {
            for (query, code) in [
                ("limit=0", "invalid_limit"),
                ("limit=05", "invalid_limit"),
                ("cursor=00", "invalid_cursor"),
            ] {
                assert_eq!(
                    civic.refused(&format!("{uri}?{query}"), &civic.judge).await,
                    (400, code.to_owned()),
                    "{uri}?{query}"
                );
            }
        }
        let (status, capabilities) = civic
            .send_request("/v1/gov/capabilities", Some(&civic.ann))
            .await;
        assert_eq!(status, StatusCode::OK);
        let routes = names(&capabilities["supported_routes"]);
        assert_eq!(
            routes[routes.len() - 6..],
            [
                REFERENDA,
                ATTEMPTS,
                RELEASE,
                ESCROWS,
                "/v1/gov/escrows/{escrow_id}",
                DISPUTES
            ]
        );
    }

    /// The existing signed governance read that the six new ones must not differ from.
    const CAPABILITIES: &str = "/v1/gov/capabilities";

    /// The six reads, and the existing read that they must agree with.
    fn signed_reads() -> [String; 7] {
        [
            CAPABILITIES.to_owned(),
            REFERENDA.to_owned(),
            ATTEMPTS.to_owned(),
            RELEASE.to_owned(),
            ESCROWS.to_owned(),
            Civic::escrow_path("bicycle"),
            DISPUTES.to_owned(),
        ]
    }

    /// Status, code and message of a refusal, which has no other field.
    fn refusal((status, body): (StatusCode, Value)) -> (u16, String, String) {
        let fields = body.as_object().expect("error envelope");
        assert_eq!(fields.len(), 2, "{body:?}");
        let text = |field: &str| body[field].as_str().expect("error text").to_owned();
        (status.as_u16(), text("code"), text("message"))
    }

    fn expected(status: u16, code: &str, message: &str) -> (u16, String, String) {
        (status, code.to_owned(), message.to_owned())
    }

    #[tokio::test]
    async fn every_account_read_requires_a_signature() {
        let civic = Civic::start();
        for uri in signed_reads() {
            assert_eq!(
                refusal(civic.send_request(&uri, None).await),
                expected(
                    401,
                    "canonical_authentication_required",
                    "canonical account request authentication is required",
                ),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn every_account_read_refuses_a_signature_that_is_not_the_callers() {
        let civic = Civic::start();
        let ann = id(&civic.ann);
        for uri in signed_reads() {
            // A valid signature of the same account, but of another request.
            let mut replaced = civic.sign_request(&uri, &ann, &civic.ann);
            let other = civic.sign_request(&uri, &ann, &civic.ann);
            replaced.insert(
                crate::HEADER_SIGNATURE,
                other[crate::HEADER_SIGNATURE].clone(),
            );
            let elsewhere = civic.sign_request("/v1/gov/tally/other", &ann, &civic.ann);
            for headers in [replaced, elsewhere] {
                assert_eq!(
                    refusal(civic.send_headers(&uri, headers).await),
                    expected(
                        403,
                        "query_validation_failed",
                        "Operation is not permitted: query signature failed verification",
                    ),
                    "{uri}"
                );
            }
            // Ben signs in Ann's name.
            let borrowed = civic.sign_request(&uri, &ann, &civic.ben);
            let (status, code, message) = refusal(civic.send_headers(&uri, borrowed).await);
            assert_eq!(
                (status, code.as_str()),
                (403, "query_validation_failed"),
                "{uri}"
            );
            assert!(
                message.contains("X-Iroha-Public-Key does not bind the canonical request account"),
                "{uri}: {message}"
            );
        }
    }

    #[tokio::test]
    async fn every_account_read_names_an_account_that_is_not_on_the_ledger() {
        let civic = Civic::start();
        let newcomer = key(36);
        let unknown = expected(
            403,
            "canonical_account_not_registered",
            "Operation is not permitted: canonical request account is not registered",
        );
        // The signer is refused before the query and before the court permission, so the docket
        // does not answer `invalid_status` or `court_permission_required` here.
        let bad_queries = ["status=OPEN", "limit=0"].map(|query| format!("{DISPUTES}?{query}"));
        for uri in signed_reads().into_iter().chain(bad_queries) {
            let headers = civic.sign_request(&uri, &id(&newcomer), &newcomer);
            assert_eq!(
                refusal(civic.send_headers(&uri, headers).await),
                unknown,
                "{uri}"
            );
            // The account is looked up before the signature is checked, so this answer does not
            // say that the signature was good.
            let borrowed = civic.sign_request(&uri, &id(&newcomer), &civic.ann);
            assert_eq!(
                refusal(civic.send_headers(&uri, borrowed).await),
                unknown,
                "{uri}"
            );
        }
        // A registered account without the permission gets the docket's own code.
        assert_eq!(
            civic.refused(DISPUTES, &civic.outsider).await,
            (403, "court_permission_required".to_owned())
        );
    }

    /// A route that classifies the refusal as failed authentication answers 401 to each of them.
    #[cfg(feature = "telemetry")]
    #[tokio::test]
    async fn an_explorer_read_names_an_unknown_account_and_keeps_its_own_status() {
        const METRICS: &str = "/v1/explorer/metrics";
        let civic = Civic::start();
        let newcomer = key(36);
        let ann = id(&civic.ann);
        let mut wrong_signature = civic.sign_request(METRICS, &ann, &civic.ann);
        let other = civic.sign_request(METRICS, &ann, &civic.ann);
        wrong_signature.insert(
            crate::HEADER_SIGNATURE,
            other[crate::HEADER_SIGNATURE].clone(),
        );
        for (headers, code, message) in [
            (
                HeaderMap::new(),
                "canonical_authentication_required",
                "canonical account request authentication is required",
            ),
            (
                wrong_signature,
                "canonical_authentication_invalid",
                "query signature failed verification",
            ),
            (
                civic.sign_request(METRICS, &id(&newcomer), &newcomer),
                "canonical_account_not_registered",
                "canonical request account is not registered",
            ),
        ] {
            assert_eq!(
                refusal(civic.send_headers(METRICS, headers).await),
                expected(401, code, message)
            );
        }
        // A registered account without the permission is not a refused credential.
        let headers = civic.sign_request(METRICS, &ann, &civic.ann);
        assert_eq!(
            refusal(civic.send_headers(METRICS, headers).await),
            expected(
                403,
                "query_validation_failed",
                "Operation is not permitted: \
                 CanReadAllLedgerData permission is required for v1/explorer/metrics",
            )
        );
    }
}
