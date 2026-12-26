//! A Kaigi call in the typed tables, made by signed instructions on a certified chain.
use std::sync::Arc;

use iroha_core::{
    runtime::{activate_additions_for_testing, keyed_state},
    state::{State, World},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::KeyPair;
use iroha_data_model::{
    Account, Registrable,
    account::AccountId,
    asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    domain::Domain,
    isi::{
        InstructionBox,
        kaigi::{CreateKaigi, JoinKaigi, LeaveKaigi},
    },
    kaigi::{KaigiId, NewKaigi},
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::{NumericSpec, Quantity};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, CARPENTER_ID};

/// Alice hosts the call. Bob and Carpenter are registered, have money and are in nobody's call.
pub(crate) struct KaigiCallFixture {
    chain: CertifiedTestChain,
    pub(crate) call: KaigiId,
    /// Asset of which Bob and Carpenter hold 100 each.
    pub(crate) asset: AssetDefinitionId,
}

impl KaigiCallFixture {
    pub(crate) fn new(edit: impl FnOnce(&mut NewKaigi)) -> Self {
        let call = KaigiId::new(
            DomainId::try_new("kaigi", "universal").unwrap(),
            "weekly".parse().unwrap(),
        );
        let accounts = [&ALICE_ID, &BOB_ID, &CARPENTER_ID]
            .map(|owner| Account::new((*owner).clone()).build(&ALICE_ID));
        let domain = Domain::new(call.domain_id.clone()).build(&ALICE_ID);
        let asset = AssetDefinitionId::derive_from_components(
            call.domain_id.clone(),
            "credit".parse().unwrap(),
        );
        let definition = AssetDefinition::new(
            asset.clone(),
            "Credit",
            NumericSpec::fractional(2),
            AssetBalancePolicy::Global,
            Some(call.domain_id.clone()),
        )
        .build(&ALICE_ID);
        let balances = [&BOB_ID, &CARPENTER_ID].map(|owner| {
            let id = AssetId::new(asset.clone(), (*owner).clone());
            Asset::new(id, Quantity::from(100_u32))
        });
        let mut world = World::with_assets([domain], accounts, [definition], balances, []);
        keyed_state::install_for_test(&mut world);
        activate_additions_for_testing(&world, "iroha.kaigi.sessions.v1").unwrap();
        let mut fixture = Self {
            chain: CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap(),
            call: call.clone(),
            asset,
        };
        let mut template = NewKaigi::with_defaults(call, ALICE_ID.clone());
        edit(&mut template);
        fixture.apply(
            &ALICE_KEYPAIR,
            CreateKaigi {
                call: template,
                commitment: None,
                nullifier: None,
                roster_root: None,
                proof: None,
            },
        );
        fixture
    }

    pub(crate) fn state(&self) -> &Arc<State> {
        self.chain.state()
    }

    /// Commit one block with one instruction, which must succeed.
    pub(crate) fn apply(&mut self, signer: &KeyPair, instruction: impl Into<InstructionBox>) {
        let chain = &mut self.chain;
        let now = chain
            .committed(chain.height())
            .block()
            .header()
            .creation_time_ms
            + 1;
        let signed = chain.sign(signer, [instruction.into()], now);
        assert_eq!(chain.commit(vec![signed]), vec![true]);
    }

    /// The host's invitation if the host signs it, and the member's own join otherwise.
    pub(crate) fn join(&mut self, signer: &KeyPair, participant: &AccountId) {
        let instruction = JoinKaigi {
            call_id: self.call.clone(),
            participant: participant.clone(),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        };
        self.apply(signer, instruction);
    }

    /// The host's eviction if the host signs it, and the member's own departure otherwise.
    pub(crate) fn leave(&mut self, signer: &KeyPair, participant: &AccountId) {
        let instruction = LeaveKaigi {
            call_id: self.call.clone(),
            participant: participant.clone(),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        };
        self.apply(signer, instruction);
    }
}
