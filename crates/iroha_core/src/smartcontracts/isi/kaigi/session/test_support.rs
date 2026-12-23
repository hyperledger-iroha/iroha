//! A small ledger with a host, members and money, for tests of typed Kaigi calls.
//!
//! Every accepted step is one committed block. After it the ledger is checked the way a restarted
//! node checks its snapshot, so each test also proves that no step leaves State that a restart
//! would refuse.

use super::*;
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    runtime::{activate_additions_for_testing, catalog::additions::KAIGI_SESSIONS},
    smartcontracts::isi::{
        domain::monetary_test_support,
        kaigi::settlement::{kaigi_usage_custody_account_id, validate_restored_kaigi_custody},
    },
    state::{State, parameter_cell_block_for_testing, set_parameter_cell_for_testing},
    sumeragi::{lanes::routing, test_chain::crypto_fixture_policy},
};
use core::num::NonZeroU64;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    IntoKeyValue as _,
    account::Account,
    asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    block::{BlockHeader, consensus::SumeragiRootScope},
    kaigi::NewKaigi,
    nexus::AxtAssetIncarnationV1,
    prelude::{Domain, Registrable as _},
};
use iroha_primitives::numeric::{NumericSpec, Quantity};

/// First block time of every test ledger.
pub(in crate::smartcontracts::isi::kaigi) const START_MS: u64 = 1_000_000;
/// Money each member starts with.
pub(in crate::smartcontracts::isi::kaigi) const BALANCE: &str = "100";

pub(in crate::smartcontracts::isi::kaigi) fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key")
}

pub(in crate::smartcontracts::isi::kaigi) fn account(seed: u8) -> AccountId {
    AccountId::new(key(seed).public_key().clone())
}

pub(in crate::smartcontracts::isi::kaigi) fn quantity(text: &str) -> Quantity {
    text.parse().expect("fixture quantity")
}

/// An error with everything that caused it.
fn whole(error: &Error) -> String {
    let first: &dyn std::error::Error = error;
    std::iter::successors(Some(first), |error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

/// One ledger that holds one room.
pub(in crate::smartcontracts::isi::kaigi) struct Room {
    pub state: State,
    pub now_ms: u64,
    previous_ms: Option<u64>,
    height: u64,
    pub call: KaigiId,
    pub host: AccountId,
    /// Registered accounts that are not the host.
    pub members: Vec<AccountId>,
    /// Asset held by every member, with two decimal places unless a test asks for more.
    pub asset: AssetDefinitionId,
}

impl Room {
    /// A ledger that selects typed calls, before any call exists.
    pub fn new(members: u8) -> Self {
        let room = Self::before_selection(members);
        activate_additions_for_testing(&room.state.world, KAIGI_SESSIONS.module)
            .expect("select typed Kaigi calls");
        room
    }

    /// A ledger whose asset takes any decimal place the numeric domain has.
    pub fn with_fine_asset(members: u8) -> Self {
        let room = Self::with_spec(members, NumericSpec::unconstrained());
        activate_additions_for_testing(&room.state.world, KAIGI_SESSIONS.module)
            .expect("select typed Kaigi calls");
        room
    }

    /// The same ledger under the first selection, which keeps calls in domain metadata.
    pub fn before_selection(members: u8) -> Self {
        Self::with_spec(members, NumericSpec::fractional(2))
    }

    fn with_spec(members: u8, spec: NumericSpec) -> Self {
        let domain = DomainId::try_new("meet", "universal").expect("domain ID");
        let host = account(1);
        let members: Vec<_> = (0..members).map(|index| account(10 + index)).collect();
        let asset = AssetDefinitionId::derive_from_components(
            domain.clone(),
            "credit".parse().expect("asset name"),
        );
        let definition = AssetDefinition::new(
            asset.clone(),
            "Credit",
            spec,
            AssetBalancePolicy::Global,
            Some(domain.clone()),
        )
        .build(&host);
        let mut world = World::with_assets(
            [Domain::new(domain.clone()).build(&host)],
            members
                .iter()
                .chain([&host])
                .map(|id| Account::new(id.clone()).build(id)),
            [definition],
            members
                .iter()
                .map(|id| Asset::new(AssetId::new(asset.clone(), id.clone()), quantity(BALANCE))),
            [],
        );
        // What a signed genesis brings along: monetary and crypto policy, and the identity of every
        // asset. Leaving an account and creating one by a transfer need them.
        monetary_test_support::install(&mut world);
        world
            .set_parameter_for_testing(
                crypto_fixture_policy()
                    .into_parameter()
                    .expect("crypto policy"),
            )
            .expect("crypto policy");
        world.axt_asset_incarnations.insert(
            asset.clone(),
            AxtAssetIncarnationV1::try_from_bytes(*Hash::new(b"credit").as_ref())
                .expect("asset incarnation"),
        );
        // Boxed instructions run only where a genesis block has fixed the network's root.
        let mut parameters = parameter_cell_block_for_testing(&world).expect("parameter block");
        set_parameter_cell_for_testing(
            &mut parameters,
            routing::test_support::metadata(SumeragiRootScope::Global),
            world.sccp_committee_generations.allocation_budget(),
        )
        .expect("global root scope");
        parameters.commit();
        Self {
            state: State::new_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            ),
            now_ms: START_MS,
            previous_ms: None,
            height: 1,
            call: KaigiId::new(domain, "daily".parse().expect("call name")),
            host,
            members,
            asset,
        }
    }

    /// Execute `step` in one block, and keep its effects if it succeeds.
    pub fn block<R>(
        &mut self,
        step: impl FnOnce(&mut StateTransaction<'_, '_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.height += 1;
        let header = BlockHeader::new(
            NonZeroU64::new(self.height).expect("height"),
            self.state.view().latest_block_hash(),
            None,
            self.now_ms,
            0,
        );
        let mut block = self.state.block(header);
        let result = {
            let mut stx = block.transaction_for_callback_testing();
            let result = step(&mut stx);
            if result.is_ok() {
                stx.apply();
            }
            result
        };
        block
            .commit_world_overlay_for_testing()
            .expect("commit test block");
        self.check_restart()
            .unwrap_or_else(|reason| panic!("a restart refuses this State: {reason}"));
        self.previous_ms = Some(self.now_ms);
        result
    }

    /// Let `signer` execute one instruction through the handler that the selection names.
    pub fn run(
        &mut self,
        signer: &AccountId,
        instruction: impl Into<InstructionBox>,
    ) -> Result<(), Error> {
        let instruction = instruction.into();
        self.block(|stx| instruction.execute(signer, stx))
    }

    /// Like [`Self::run`], for a step that must succeed.
    pub fn ok(&mut self, signer: &AccountId, instruction: impl Into<InstructionBox>) {
        let instruction = instruction.into();
        let shown = format!("{instruction:?}");
        if let Err(error) = self.run(signer, instruction) {
            panic!("{shown} must succeed: {}", whole(&error));
        }
    }

    /// Like [`Self::run`], for a step that must fail for a reason that contains `reason`.
    pub fn refused(
        &mut self,
        signer: &AccountId,
        instruction: impl Into<InstructionBox>,
        reason: &str,
    ) {
        let instruction = instruction.into();
        let shown = format!("{instruction:?}");
        let error = self
            .run(signer, instruction)
            .expect_err(&format!("{shown} must fail"));
        let error = whole(&error);
        assert!(
            error.contains(reason),
            "{shown}: expected `{reason}`, got `{error}`"
        );
    }

    /// Run every check of a restarted node over the present State.
    pub fn check_restart(&mut self) -> Result<(), String> {
        let network = self.state.network_id;
        let live = dependencies(&self.state.world);
        rebuild_kaigi_account_dependencies_at(
            &mut self.state.world,
            Some(self.now_ms),
            self.previous_ms.or(Some(self.now_ms)),
        )
        .map_err(crate::execution_attempt::expect_completed_rejection)?;
        if dependencies(&self.state.world) != live {
            return Err("the account index differs from a rebuilt one".into());
        }
        let world = self.state.world.view();
        validate_rebuilt_kaigi_account_dependencies_at(&world, Some(self.now_ms))
            .map_err(crate::execution_attempt::expect_completed_rejection)?;
        validate_restored_kaigi_custody(&world, &network)
    }

    /// Open the call after `edit` changed its defaults.
    pub fn create(&mut self, edit: impl FnOnce(&mut NewKaigi)) {
        let mut call = NewKaigi::with_defaults(self.call.clone(), self.host.clone());
        edit(&mut call);
        let host = self.host.clone();
        self.ok(&host, create(call));
    }

    /// Invite a member and let it join.
    pub fn admit(&mut self, member: &AccountId) {
        let host = self.host.clone();
        self.ok(&host, join(&self.call.clone(), member));
        self.ok(member, join(&self.call.clone(), member));
    }

    pub fn header(&self) -> KaigiCallV1 {
        self.state
            .world
            .view()
            .kaigi_calls()
            .get(&self.call)
            .cloned()
            .expect("the call is stored")
    }

    pub fn seat(&self, owner: &AccountId) -> Option<KaigiSeatV1> {
        self.state
            .world
            .view()
            .kaigi_seats()
            .get(&seat_key(&self.call, owner))
            .copied()
    }

    /// Every live seat, in page order.
    pub fn roster(&self) -> Vec<KaigiLiveSeatV1> {
        let world = self.state.world.view();
        (0..self.header().pages.len())
            .filter_map(|page| {
                world.kaigi_roster_pages().get(&KaigiRosterPageKeyV1 {
                    call: self.call.clone(),
                    page: u16::try_from(page).expect("page number"),
                })
            })
            .flat_map(|page| page.seats.clone())
            .collect()
    }

    pub fn balance(&self, account: &AccountId) -> Quantity {
        self.state
            .world
            .view()
            .assets()
            .get(&AssetId::new(self.asset.clone(), account.clone()))
            .map_or_else(Quantity::zero, |balance| balance.as_ref().clone())
    }

    /// Money in Kaigi custody.
    pub fn custody(&self) -> Quantity {
        self.balance(&kaigi_usage_custody_account_id(&self.state.network_id))
    }

    /// Give an account that exists a longer history than any instruction follows.
    pub fn bury(&mut self, active: &AccountId) {
        self.block(|stx| {
            super::super::tests::seed_untraceable_account_history(stx, active);
            Ok(())
        })
        .expect("history fixture");
    }

    /// Register an account without asking whether its ID was given up.
    pub fn register(&mut self, account: &AccountId) {
        self.block(|stx| {
            let (id, value) = Account::new(account.clone())
                .build(account)
                .into_key_value();
            stx.world.accounts.insert(id, value);
            Ok(())
        })
        .expect("account fixture");
    }

    /// Give an account an alias, as an alias purchase does.
    pub fn name(&mut self, label: &str, account: &AccountId) {
        self.block(|stx| {
            super::super::tests::seed_account_alias(stx, label, account);
            Ok(())
        })
        .expect("alias fixture");
    }

    /// Give a registered account a new ID, as a rekey does.
    pub fn rekey(&mut self, label: &str, old: &AccountId, new: &AccountId) {
        self.register(new);
        self.block(|stx| {
            stx.world.accounts.remove(old.clone());
            super::super::tests::seed_active_account_id_rekey_lineage(stx, label, old, new);
            Ok(())
        })
        .expect("rekey fixture");
    }
}

fn dependencies(world: &World) -> BTreeSet<(AccountId, KaigiAccountDependencyLocator)> {
    world
        .view()
        .kaigi_account_dependencies()
        .iter()
        .map(|(row, ())| row.clone())
        .collect()
}

pub(in crate::smartcontracts::isi::kaigi) fn create(call: NewKaigi) -> CreateKaigi {
    CreateKaigi {
        call,
        commitment: None,
        nullifier: None,
        roster_root: None,
        proof: None,
    }
}

/// The host's invitation when the host signs it, the member's own join otherwise.
pub(in crate::smartcontracts::isi::kaigi) fn join(
    call_id: &KaigiId,
    participant: &AccountId,
) -> JoinKaigi {
    JoinKaigi {
        call_id: call_id.clone(),
        participant: participant.clone(),
        commitment: None,
        nullifier: None,
        roster_root: None,
        proof: None,
    }
}

/// The host's removal when the host signs it, the member's own departure otherwise.
pub(in crate::smartcontracts::isi::kaigi) fn leave(
    call_id: &KaigiId,
    participant: &AccountId,
) -> LeaveKaigi {
    LeaveKaigi {
        call_id: call_id.clone(),
        participant: participant.clone(),
        commitment: None,
        nullifier: None,
        roster_root: None,
        proof: None,
    }
}

pub(in crate::smartcontracts::isi::kaigi) fn end(call_id: &KaigiId) -> EndKaigi {
    EndKaigi {
        call_id: call_id.clone(),
        ended_at_ms: None,
        commitment: None,
        nullifier: None,
        roster_root: None,
        proof: None,
    }
}

/// A claim window between its bounds.
pub(in crate::smartcontracts::isi::kaigi) const CLAIM_WINDOW_MS: u64 = 60 * 60 * 1_000;
