//! Typed Kaigi calls on four validators, after Parliament voted to activate them.
//!
//! The network takes the certified keyed State steps, installs the Parliament family and enacts
//! `iroha.kaigi.sessions.v1` with real ballots, notice and all four support signatures. Then
//! every member talks to its own validator through the ordinary SDK. A member believes a roster
//! only after it has checked the proof against a block it verified from the signed genesis, and
//! against a State schema that this test computes from the enacted selection.
//!
//! The host issues route tickets against its certified view. All room messages travel through
//! real loopback SoraNet relay processes and a separate `kaigi-hub` process.
//!
//! This is a diagnostic of a disposable network. The daemon differs from the release in the
//! genesis identity that the Taira certificates name, so it is no evidence for a signed release.

use std::{thread, time::Duration};

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::{
    blocking::Client,
    client::{AccountTransactionDraft, FeeQuoteRequest, TransactionWaitOptions},
    data_model::{
        ValidationFail, prelude::*, query::prelude::FindAssetById,
        transaction::error::TransactionRejectionReason,
    },
    kaigi::{
        KaigiMediaError, KaigiMediaIdentity, KaigiMediaOffer, KaigiMediaView,
        certified::{CertifiedKaigiMediaRoster, CertifiedRosterError},
        usage::{KaigiUsagePayee, KaigiUsagePayer},
    },
};
use iroha_core::{
    privacy_release_evidence::kaigi::{
        KaigiAuthorizationStateV1, KaigiReleaseAuthorizationV1, authorize_kaigi_release_state_v1,
        kaigi_release_verifier_references_v1, kaigi_release_verifier_registrations_v1,
        prove_kaigi_release_usage_v1,
    },
    runtime::{keyed_state::schema_digest, release_catalog},
    smartcontracts::isi::kaigi::kaigi_usage_custody_account_id,
    zk_validity_policy::{ZkValidityPolicyV1, ZkVerifyingKeyRefV1},
};
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    asset::AssetBalancePolicy,
    isi::{
        error::{InstructionExecutionError, InvalidParameterError},
        kaigi::{CreateKaigi, EndKaigi, JoinKaigi, LeaveKaigi, RecordKaigiUsage},
        kaigi_session::{ClaimKaigiUsageV1, PruneKaigiV1, RefundKaigiUsageV1, SetKaigiTariffV1},
    },
    kaigi::{
        KAIGI_STALE_USAGE_CONTEXT_ERROR_V1, KaigiId, KaigiPrivacyMode, NewKaigi,
        kaigi_cumulative_gas_v1,
        session::{
            KAIGI_CLAIM_WINDOW_MIN_MS_V1, KaigiDepositV1, KaigiRosterPageKeyV1, KaigiTariffV1,
            KaigiUsageVoucherV1,
        },
    },
    parameter::Parameter,
    runtime::lifecycle::ChangeSetV1,
    sumeragi_finality::{
        KeyedStateRowsV1, SelectedStateSchemaV1, VerifiedSumeragiBlock, keyed_state::StateKeyV1,
    },
};
use iroha_executor_data_model::permission::{
    domain::CanModifyDomainMetadata, governance::CanManageVerifyingKeys, query::CanReadStateRow,
};
use iroha_model_base::{domain::DomainId, metadata::Metadata};
use iroha_primitives::numeric::NumericSpec;
use iroha_test_network::NetworkBuilder;

use super::{CITIZENS, CampaignCut, Fixture, bootstrap, decision, policy, settlement, upgrades};
use crate::{fee, selection, tip, wait_until};

#[path = "kaigi/media.rs"]
mod media;
use media::{Media, Profile, Programs, Seat};

const SESSIONS: &str = "iroha.kaigi.sessions.v1";
const CALLS: &str = "world.kaigi_calls";
const PAGES: &str = "world.kaigi_roster_pages";
/// XOR that every member gets for its transaction fees.
const FEES: u32 = 1_000;
/// Credits of the paying member before its deposit.
const BALANCE: u32 = 500;
/// The credit asset has two decimal places.
const SCALE: u32 = 2;
/// How long a read may chase the tip or wait for proof capacity.
const READ_TIME: Duration = Duration::from_secs(180);
/// Seat of the validator that sits out an eviction.
const ABSENT: usize = 2;

fn id(key: &KeyPair) -> AccountId {
    AccountId::new(key.public_key().clone())
}

/// The accounts of this test, each with the validator it talks to.
struct Cast {
    host: KeyPair,
    bob: KeyPair,
    carol: KeyPair,
    /// Has no seat. Reads the call only while the ledger administrator grants it rows.
    auditor: KeyPair,
}

impl Cast {
    fn new() -> Self {
        let key = |seed| {
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixed member key")
        };
        Self {
            host: key(0x91),
            bob: key(0x92),
            carol: key(0x93),
            auditor: key(0x94),
        }
    }

    fn all(&self) -> [(usize, &KeyPair); 4] {
        [
            (0, &self.host),
            (1, &self.bob),
            (ABSENT, &self.carol),
            (3, &self.auditor),
        ]
    }
}

fn domain() -> Result<DomainId> {
    Ok(DomainId::try_new("kaigi", "universal")?)
}

fn credit() -> Result<AssetDefinitionId> {
    Ok(AssetDefinitionId::derive_from_components(
        domain()?,
        "credit".parse()?,
    ))
}

/// Put the accounts, the paid asset and the governed proof keys into the signed genesis.
///
/// Only genesis can register these keys under the default executor. It also names them in the
/// committed policy, so no node chooses its own.
fn found(builder: NetworkBuilder, genesis: &KeyPair, cast: &Cast) -> Result<NetworkBuilder> {
    let mut zk = ZkValidityPolicyV1::protocol_default();
    let [authorization, usage] =
        kaigi_release_verifier_references_v1().map(|key| ZkVerifyingKeyRefV1 {
            backend: key.backend,
            name: key.name,
        });
    zk.proofs.kaigi_authorization_vk = Some(authorization);
    zk.proofs.kaigi_usage_vk = Some(usage);
    let mut builder = builder
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            zk.into_custom_parameter(),
        )))
        .with_genesis_instruction(Register::domain(Domain::new(domain()?)))
        .with_genesis_instruction(Grant::account_permission(
            CanManageVerifyingKeys,
            id(genesis),
        ));
    for registration in kaigi_release_verifier_registrations_v1() {
        builder = builder.with_genesis_instruction(registration);
    }
    for (_, key) in cast.all() {
        builder = builder.with_genesis_instruction(Register::account(Account::new(id(key))));
    }
    Ok(builder
        .with_genesis_instruction(Grant::account_permission(
            CanModifyDomainMetadata { domain: domain()? },
            id(&cast.host),
        ))
        .with_genesis_instruction(Register::asset_definition(AssetDefinition::new(
            credit()?,
            "Kaigi credit".to_owned(),
            NumericSpec::fractional(SCALE),
            AssetBalancePolicy::Global,
            Some(domain()?),
        )))
        .with_genesis_instruction(Mint::asset_quantity(
            BALANCE,
            AssetId::new(credit()?, id(&cast.bob)),
        )))
}

/// A failed read that a new block or a free proof slot can cure.
fn is_transient(error: &CertifiedRosterError) -> bool {
    matches!(error, CertifiedRosterError::Read(error) if matches!(error.http_status(), Some(429 | 503)))
}

/// The running network and the schema that the enacted selection fixes.
struct Gate<'a> {
    f: &'a Fixture,
    schema: SelectedStateSchemaV1,
    /// Schema before the addition. It has no typed Kaigi tables.
    earlier: SelectedStateSchemaV1,
}

impl<'a> Gate<'a> {
    fn new(f: &'a Fixture, change: &ChangeSetV1, earlier: SelectedStateSchemaV1) -> Result<Self> {
        let selected = selection(&f.network.peers()[0])?;
        ensure!(
            selected.id()? == change.successor,
            "the network does not run the enacted selection"
        );
        let schema =
            SelectedStateSchemaV1::from_selection(&selected, &release_catalog()?.definitions)?;
        ensure!(
            schema.digest() == schema_digest(&selected).map_err(|error| eyre!(error))?
                && schema.digest() != earlier.digest(),
            "the enacted selection does not install its own State schema"
        );
        Ok(Self { f, schema, earlier })
    }

    fn client(&self, seat: usize, key: &KeyPair) -> Client {
        self.f.network.peers()[seat].client_for(&id(key), key.private_key().clone())
    }

    fn network(&self) -> NetworkId {
        self.f.network.network_id()
    }

    /// Verify the newest block that `client`'s own validator has applied.
    fn block(&self, client: &Client) -> Result<VerifiedSumeragiBlock> {
        let status = client.client().get_sumeragi_status()?;
        ensure!(status.halted.is_none(), "a validator halted");
        decision::certified_cut(self.f, status.applied_height)
    }

    /// Authenticate the roster at the validator's tip. Try again if the tip moves meanwhile.
    fn refresh(&self, member: &mut Member) -> Result<VerifiedSumeragiBlock> {
        let mut found = None;
        wait_until("a certified Kaigi roster", READ_TIME, || {
            let block = self.block(&member.client)?;
            let read = self
                .f
                .runtime
                .block_on(member.reader.refresh(&block, &self.schema))
                .map(|_| ());
            match read {
                Ok(()) => {
                    found = Some(block);
                    Ok(true)
                }
                Err(error) if is_transient(&error) => Ok(false),
                Err(error) => Err(error).wrap_err("certified roster read"),
            }
        })?;
        found.ok_or_else(|| eyre!("a finished read has no block"))
    }

    /// Read a deposit from certified State. A new block during the read only repeats it.
    fn deposit(&self, member: &Member, payer: &AccountId) -> Result<Option<KaigiDepositV1>> {
        let mut found = None;
        wait_until("a certified Kaigi deposit", READ_TIME, || {
            let block = self.block(&member.client)?;
            match self
                .f
                .runtime
                .block_on(member.reader.deposit(&block, &self.schema, payer))
            {
                Ok(deposit) => {
                    found = Some(deposit);
                    Ok(true)
                }
                Err(error) if is_transient(&error) => Ok(false),
                Err(error) => Err(error).wrap_err("certified deposit read"),
            }
        })?;
        found.ok_or_else(|| eyre!("a finished read has no answer"))
    }

    /// Require that Torii refuses the roster to this account, and that no older view survives.
    fn refused(&self, member: &mut Member) -> Result<()> {
        wait_until("a refused Kaigi roster", READ_TIME, || {
            let block = self.block(&member.client)?;
            let read = self
                .f
                .runtime
                .block_on(member.reader.refresh(&block, &self.schema))
                .map(|_| ());
            match read {
                Ok(()) => Err(eyre!("an account without a seat or grant read the roster")),
                Err(error) if is_transient(&error) => Ok(false),
                Err(CertifiedRosterError::Read(error)) if error.http_status() == Some(403) => {
                    Ok(true)
                }
                Err(error) => Err(error).wrap_err("expected a refused read"),
            }
        })?;
        ensure!(
            matches!(member.reader.view(), Err(CertifiedRosterError::Unavailable)),
            "a refused read left a usable view"
        );
        Ok(())
    }

    fn certified_end(&self, member: &mut Member) -> Result<()> {
        wait_until("the certified end of a call", READ_TIME, || {
            let block = self.block(&member.client)?;
            let read = self
                .f
                .runtime
                .block_on(member.reader.refresh(&block, &self.schema))
                .map(|_| ());
            match read {
                Err(CertifiedRosterError::Media(KaigiMediaError::Inactive)) => Ok(true),
                Ok(()) => Ok(false),
                Err(error) if is_transient(&error) => Ok(false),
                Err(error) => Err(error).wrap_err("a member reads the closed call"),
            }
        })
    }

    /// Commit one transaction and wait until all running validators applied it.
    fn apply(&self, client: &Client, instructions: Vec<InstructionBox>) -> Result<u64> {
        let hash = client.submit_all(instructions, fee())?;
        self.settle(client, hash)
    }

    fn settle(&self, client: &Client, hash: HashOf<SignedTransaction>) -> Result<u64> {
        let height = client
            .wait_for_transaction_applied(hash, TransactionWaitOptions::default())?
            .block_height
            .ok_or_else(|| eyre!("the applied transaction reports no block height"))?;
        wait_until("a block on all running validators", READ_TIME, || {
            for peer in self.f.network.peers() {
                if peer.is_running()
                    && peer.client().client().get_sumeragi_status()?.applied_height < height
                {
                    return Ok(false);
                }
            }
            Ok(true)
        })?;
        Ok(height)
    }

    /// Quote and sign both joins before sending either, then dispatch on separate validators.
    fn join_together(
        &self,
        first: (&Member, Vec<InstructionBox>),
        second: (&Member, Vec<InstructionBox>),
    ) -> Result<()> {
        let (a, b) = (&first.0.client, &second.0.client);
        let one = Self::signed(a, first.1)?;
        let two = Self::signed(b, second.1)?;
        let (left, right) = self.f.runtime.block_on(async {
            tokio::join!(
                a.account_client().submit_transaction_and_wait(&one),
                b.account_client().submit_transaction_and_wait(&two),
            )
        });
        let (left, right) = (left?, right?);
        ensure!(
            left == one.hash() && right == two.hash(),
            "another join was accepted"
        );
        let h1 = self.settle(a, left)?;
        let h2 = self.settle(b, right)?;
        eprintln!("KAIGI_CONCURRENT_JOINS first_height={h1} second_height={h2}");
        Ok(())
    }

    fn signed(client: &Client, instructions: Vec<InstructionBox>) -> Result<SignedTransaction> {
        let account = client.account_client();
        let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
            instructions,
            fee(),
            Metadata::default(),
        ))?;
        let quote = client.quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })?;
        ensure!(
            payload
                .fee_payment
                .has_same_payer_and_gas_bound(&quote.intent),
            "fee quote changed the payer or gas bound"
        );
        payload.fee_payment = quote.intent;
        Ok(account.sign_transaction(payload)?)
    }

    /// Require one exact native rejection.
    fn rejected(
        &self,
        client: &Client,
        instruction: impl Into<InstructionBox>,
        expected: InstructionExecutionError,
    ) -> Result<()> {
        let transaction = Self::signed(client, vec![instruction.into()])?;
        let hash = client.submit_transaction(&transaction)?;
        ensure!(
            client
                .wait_for_transaction_applied(hash, TransactionWaitOptions::default())
                .is_err(),
            "the ledger applied an instruction it must reject with {expected:?}"
        );
        let reason = client
            .client()
            .get_transaction_rejection_reason(&transaction)?;
        ensure!(
            reason
                == TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                    expected.clone()
                )),
            "expected {expected:?}, the ledger reports {reason:?}"
        );
        Ok(())
    }

    fn balance(&self, owner: AccountId) -> Result<Quantity> {
        Ok(self
            .f
            .network
            .client()
            .client()
            .query_single(FindAssetById::new(AssetId::new(credit()?, owner)))?
            .value()
            .clone())
    }
}

/// One endpoint: an account, its validator, its media key and its certified view of a call.
struct Member {
    client: Client,
    account: AccountId,
    call: KaigiId,
    identity: KaigiMediaIdentity,
    reader: CertifiedKaigiMediaRoster,
}

impl Member {
    fn new(gate: &Gate<'_>, seat: usize, key: &KeyPair, call: &KaigiId) -> Result<Self> {
        let client = gate.client(seat, key);
        let reader = CertifiedKaigiMediaRoster::new(client.account_client(), call.clone());
        Ok(Self {
            client,
            account: id(key),
            call: call.clone(),
            identity: KaigiMediaIdentity::generate(id(key))?,
            reader,
        })
    }

    fn view(&self) -> Result<KaigiMediaView<'_>> {
        Ok(self.reader.view()?)
    }

    fn install(&self) -> InstructionBox {
        self.identity.install(self.call.clone()).into()
    }

    /// The member's own transparent join, together with its media key.
    fn join(&self) -> Vec<InstructionBox> {
        vec![admit(&self.call, &self.account), self.install()]
    }

    /// The member's own private join, together with its media key.
    fn join_with(&self, proof: &KaigiReleaseAuthorizationV1) -> Vec<InstructionBox> {
        vec![proof.join(&self.call, &self.account).into(), self.install()]
    }
}

/// The host's invitation if the host signs it, and the member's own join otherwise.
fn admit(call: &KaigiId, participant: &AccountId) -> InstructionBox {
    JoinKaigi {
        call_id: call.clone(),
        participant: participant.clone(),
        commitment: None,
        nullifier: None,
        roster_root: None,
        proof: None,
    }
    .into()
}

/// The host's removal of a member.
fn evict(call: &KaigiId, participant: &AccountId) -> InstructionBox {
    LeaveKaigi {
        call_id: call.clone(),
        participant: participant.clone(),
        commitment: None,
        nullifier: None,
        roster_root: None,
        proof: None,
    }
    .into()
}

fn refusal(message: &str) -> InstructionExecutionError {
    InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
        message.into(),
    ))
}

/// Every validator must prove the same call and roster to the host at its own tip.
fn proven_everywhere(gate: &Gate<'_>, host: &KeyPair, call: &KaigiId, size: usize) -> Result<()> {
    let mut agreed = None;
    for seat in 0..gate.f.network.peers().len() {
        let mut reader = Member::new(gate, seat, host, call)?;
        gate.refresh(&mut reader)?;
        let view = reader.view()?;
        ensure!(
            view.members().len() == size && view.parties().count() == size,
            "seat {seat} proves {} members instead of {size}",
            view.members().len()
        );
        let found = (
            reader.reader.call()?.clone(),
            view.members().cloned().collect::<Vec<_>>(),
        );
        ensure!(
            *agreed.get_or_insert_with(|| found.clone()) == found,
            "seat {seat} proves another roster"
        );
    }
    Ok(())
}

/// Real rows from a real validator, then the same rows incomplete, changed or out of place.
fn proofs_bind_block_schema_and_rows(gate: &Gate<'_>, host: &mut Member) -> Result<()> {
    let earlier = gate.refresh(host)?;
    gate.apply(
        &host.client,
        vec![Log::new(Level::INFO, "a later block".to_owned()).into()],
    )?;
    let position = |table: &str, key: Vec<u8>| StateKeyV1 {
        table: table.into(),
        key,
    };
    let keys = [
        position(CALLS, host.call.encode()),
        position(
            PAGES,
            KaigiRosterPageKeyV1 {
                call: host.call.clone(),
                page: 0,
            }
            .encode(),
        ),
    ];
    let mut read = None;
    wait_until("the call's rows", READ_TIME, || {
        let block = gate.block(&host.client)?;
        match gate.f.runtime.block_on(
            host.client
                .account_client()
                .state_rows(block.height(), &keys),
        ) {
            Ok(rows) => {
                read = Some((block, rows));
                Ok(true)
            }
            Err(error) if matches!(error.http_status(), Some(429 | 503)) => Ok(false),
            Err(error) => Err(error).wrap_err("read the call's rows"),
        }
    })?;
    let (block, rows) = read.ok_or_else(|| eyre!("a finished read has no rows"))?;
    rows.verify(&block, &gate.schema, &keys)?;
    ensure!(
        rows.rows.iter().all(|row| row.value.is_some()),
        "a proven call or page is missing"
    );
    let spoiled = |edit: fn(&mut KeyedStateRowsV1)| {
        let mut changed = rows.clone();
        edit(&mut changed);
        changed.verify(&block, &gate.schema, &keys).is_err()
    };
    ensure!(
        spoiled(|rows| {
            rows.rows.pop();
        }),
        "an incomplete batch verified"
    );
    ensure!(
        spoiled(|rows| rows.rows.swap(0, 1)),
        "a reordered batch verified"
    );
    ensure!(
        spoiled(|rows| rows.rows[1].value = None),
        "a hidden roster page verified as absent"
    );
    ensure!(
        spoiled(|rows| {
            let last = rows.rows[1]
                .value
                .as_mut()
                .and_then(|value| value.last_mut());
            *last.expect("a page is never empty") ^= 1;
        }),
        "a changed roster page verified"
    );
    ensure!(
        rows.verify(&earlier, &gate.schema, &keys).is_err(),
        "rows verified against an earlier block"
    );
    ensure!(
        rows.verify(&block, &gate.earlier, &keys).is_err(),
        "rows verified against an earlier State schema"
    );

    // The SDK takes no step back, and knows no typed call in a schema without the tables.
    gate.refresh(host)?;
    let runtime = &gate.f.runtime;
    ensure!(
        matches!(
            runtime.block_on(host.reader.refresh(&earlier, &gate.schema)),
            Err(CertifiedRosterError::Stale)
        ),
        "the reader accepted an earlier block"
    );
    let newest = gate.block(&host.client)?;
    ensure!(
        matches!(
            runtime.block_on(host.reader.refresh(&newest, &gate.earlier)),
            Err(CertifiedRosterError::Schema)
        ),
        "the reader accepted a State schema without typed calls"
    );
    gate.refresh(host)?;
    Ok(())
}

/// An auditor reads by grant, and a grant never makes it a member.
fn auditor_reads_by_grant(gate: &Gate<'_>, cast: &Cast, call: &KaigiId) -> Result<()> {
    let administrator = gate.f.network.client();
    let mut auditor = Member::new(gate, 3, &cast.auditor, call)?;
    let row = |table: &str, key: Vec<u8>| CanReadStateRow {
        table: table.into(),
        key_hex: hex::encode(key),
    };
    let header = row(CALLS, call.encode());
    let page = row(
        PAGES,
        KaigiRosterPageKeyV1 {
            call: call.clone(),
            page: 0,
        }
        .encode(),
    );
    let grant = |row: &CanReadStateRow| -> InstructionBox {
        Grant::account_permission(row.clone(), id(&cast.auditor)).into()
    };
    gate.refused(&mut auditor)?;
    gate.apply(&administrator, vec![grant(&header)])?;
    gate.refused(&mut auditor)?;
    gate.apply(&administrator, vec![grant(&page)])?;
    gate.refresh(&mut auditor)?;
    ensure!(
        auditor.view()?.members().len() == 3
            && matches!(
                KaigiMediaOffer::start(auditor.view()?, &auditor.identity, &id(&cast.host)),
                Err(KaigiMediaError::Membership)
            ),
        "a read grant differs from a seat"
    );
    gate.apply(
        &administrator,
        vec![Revoke::account_permission(page.clone(), id(&cast.auditor)).into()],
    )?;
    gate.refused(&mut auditor)?;
    gate.apply(&administrator, vec![grant(&page)])?;
    gate.refresh(&mut auditor)?;
    gate.apply(
        &administrator,
        [page, header]
            .into_iter()
            .map(|row| Revoke::account_permission(row, id(&cast.auditor)).into())
            .collect(),
    )?;
    gate.refused(&mut auditor)
}

/// Members of one call and the routes bound to their certified views.
struct Room {
    host: Member,
    bob: Member,
    carol: Member,
    media: Media,
}

/// Open a room, invite two members and let both join at once through different validators.
fn open_room(gate: &Gate<'_>, cast: &Cast, call: &KaigiId, programs: &Programs) -> Result<Room> {
    let mut host = Member::new(gate, 0, &cast.host, call)?;
    let mut bob = Member::new(gate, 1, &cast.bob, call)?;
    let mut carol = Member::new(gate, ABSENT, &cast.carol, call)?;
    let template = NewKaigi::with_defaults(call.clone(), host.account.clone());
    gate.apply(
        &host.client,
        vec![
            CreateKaigi {
                call: template,
                commitment: None,
                nullifier: None,
                roster_root: None,
                proof: None,
            }
            .into(),
            host.install(),
        ],
    )?;
    gate.refused(&mut bob)?;
    gate.rejected(
        &bob.client,
        admit(call, &bob.account),
        refusal("Kaigi admission requires a fresh host invitation"),
    )?;
    gate.rejected(
        &bob.client,
        admit(call, &carol.account),
        refusal("only the host may invite other accounts"),
    )?;
    gate.apply(
        &host.client,
        vec![admit(call, &bob.account), admit(call, &carol.account)],
    )?;
    // An invitation opens the call, whose roster still holds nobody but the host.
    gate.refresh(&mut bob)?;
    ensure!(
        bob.view()?.members().eq([&host.account]),
        "an invitation made a member"
    );
    gate.join_together((&bob, bob.join()), (&carol, carol.join()))?;
    proven_everywhere(gate, &cast.host, call, 3)?;
    // The negative controls deliberately invalidate the reader. Open the routes only
    // after the host restored trust and all members verified their own current cut.
    proofs_bind_block_schema_and_rows(gate, &mut host)?;
    auditor_reads_by_grant(gate, cast, call)?;
    for member in [&mut host, &mut bob, &mut carol] {
        gate.refresh(member)?;
    }
    let media = gate
        .f
        .runtime
        .block_on(Media::open(programs, [&host, &bob, &carol].map(Seat::from)))?;
    Ok(Room {
        host,
        bob,
        carol,
        media,
    })
}

/// Evict a member while its validator is down, and restart that validator from its own store.
fn evict_across_a_restart(gate: &Gate<'_>, cast: &Cast, room: &mut Room) -> Result<()> {
    let Room {
        host,
        bob,
        carol,
        media,
    } = room;
    let network = &gate.f.network;
    let peer = &network.peers()[ABSENT];
    let before = gate
        .f
        .runtime
        .block_on(peer.process_id())
        .ok_or_else(|| eyre!("no running validator"))?;
    let epoch = host.reader.call()?.epoch;
    gate.f.runtime.block_on(async {
        ensure!(peer.shutdown_if_started().await, "the validator was not up");
        Ok::<_, eyre::Report>(())
    })?;
    gate.apply(&host.client, vec![evict(&host.call, &carol.account)])?;
    gate.refresh(host)?;
    gate.refresh(bob)?;
    ensure!(
        host.reader.call()?.epoch > epoch
            && host.view()?.members().len() == 2
            && bob.view()?.members().all(|member| member != &carol.account)
            && matches!(
                KaigiMediaOffer::start(host.view()?, &host.identity, &carol.account),
                Err(KaigiMediaError::Membership)
            ),
        "the eviction left the guest in the roster"
    );
    // Leave the guest's reader on the earlier block until it sees the real revocation.
    gate.f.runtime.block_on(media.remove_guest())?;

    // The validator starts from its store and catches up with the blocks it missed.
    let layers: Vec<_> = network.config_layers_for_peer(peer).collect();
    gate.f
        .runtime
        .block_on(peer.restart_with_development_daemon(layers.iter(), &gate.f.daemon))?;
    let height = tip(&network.client())?;
    wait_until("the restarted validator", Duration::from_secs(300), || {
        Ok(peer.is_running()
            && peer
                .client()
                .client()
                .get_sumeragi_status()
                .is_ok_and(|status| status.applied_height >= height))
    })?;
    let after = gate
        .f
        .runtime
        .block_on(peer.process_id())
        .ok_or_else(|| eyre!("no restarted validator"))?;
    ensure!(before != after, "validator did not restart");
    gate.refused(carol)?;
    proven_everywhere(gate, &cast.host, &host.call, 2)?;

    // A new invitation admits the guest again. Its old room is of no use.
    gate.rejected(
        &carol.client,
        admit(&host.call, &carol.account),
        refusal("Kaigi admission requires a fresh host invitation"),
    )?;
    gate.apply(&host.client, vec![admit(&host.call, &carol.account)])?;
    let old_key = carol.identity.media_key().clone();
    carol.identity = KaigiMediaIdentity::generate(carol.account.clone())?;
    ensure!(
        carol.identity.media_key() != &old_key,
        "reused the guest's media identity"
    );
    gate.apply(&carol.client, carol.join())?;
    for member in [&mut *host, &mut *bob, &mut *carol] {
        gate.refresh(member)?;
    }
    proven_everywhere(gate, &cast.host, &host.call, 3)?;
    gate.f.runtime.block_on(media.rejoin(Seat::from(&*carol)))?;
    gate.f.runtime.block_on(media.interruptions())
}

/// Restart all four validators from their stores. The call goes on where it was.
fn restart_everything(gate: &Gate<'_>, cast: &Cast, room: &mut Room) -> Result<()> {
    settlement::restart_staging(gate.f)?;
    proven_everywhere(gate, &cast.host, &room.host.call, 3)?;
    let Room {
        host,
        bob,
        carol,
        media,
    } = room;
    for member in [&mut *host, &mut *bob, &mut *carol] {
        gate.refresh(member)?;
    }
    gate.f.runtime.block_on(media.resumed())
}

/// Pay for received service with the member's voucher, and for nothing else.
fn settle(gate: &Gate<'_>, cast: &Cast, room: &mut Room) -> Result<()> {
    let Room {
        host,
        bob,
        carol,
        media,
    } = room;
    let call = host.call.clone();
    gate.apply(
        &host.client,
        vec![
            SetKaigiTariffV1 {
                call_id: call.clone(),
                tariff: KaigiTariffV1 {
                    asset: credit()?,
                    price_per_minute: Quantity::from(60_u32),
                    claim_window_ms: KAIGI_CLAIM_WINDOW_MIN_MS_V1,
                },
            }
            .into(),
        ],
    )?;
    gate.refresh(bob)?;
    let voucher_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)?;
    let fund = KaigiUsagePayer::fund(bob.reader.call()?, &voucher_key, Quantity::from(100_u32))?;
    let tariff = fund.tariff.clone();
    gate.apply(&bob.client, vec![fund.into()])?;
    let held = |amount: &Quantity| -> Result<()> {
        ensure!(
            gate.balance(kaigi_usage_custody_account_id(&gate.network()))? == *amount,
            "custody does not hold {amount}"
        );
        Ok(())
    };
    held(&Quantity::from(100_u32))?;

    // Both sides read the deposit from certified State.
    let network = gate.network();
    gate.refresh(bob)?;
    let read = |member: &Member| {
        gate.deposit(member, &bob_id(cast))?
            .ok_or_else(|| eyre!("the deposit is missing"))
    };
    let deposit = read(bob)?;
    let mut payer = KaigiUsagePayer::new(
        &network,
        bob.reader.call()?,
        bob.account.clone(),
        &deposit,
        voucher_key,
        0,
        60_000,
    )?;
    gate.refresh(host)?;
    let mut payee = KaigiUsagePayee::new(
        &network,
        host.reader.call()?,
        bob.account.clone(),
        read(host)?,
    )?;

    // What the host reports moves no money. Neither does a session that carries nothing.
    gate.apply(
        &host.client,
        vec![
            RecordKaigiUsage {
                call_id: call.clone(),
                duration_ms: 1_000,
                billed_gas: 0,
                usage_commitment: None,
                proof: None,
            }
            .into(),
        ],
    )?;
    ensure!(
        payer.acknowledge()?.is_none() && payee.claim().is_none(),
        "service without a frame was billable"
    );
    held(&Quantity::from(100_u32))?;

    for member in [&mut *host, &mut *bob, &mut *carol] {
        gate.refresh(member)?;
    }
    for _ in 0..6 {
        // Count only a frame the payer has opened and authenticated on the actual route.
        gate.f.runtime.block_on(media.paid_frame())?;
        payer.frame_received();
        thread::sleep(Duration::from_millis(400));
    }
    let voucher = payer
        .acknowledge()?
        .ok_or_else(|| eyre!("received service was not acknowledged"))?;
    let acknowledged = payee.accept(voucher.clone())?;
    ensure!(
        (2_000..60_000).contains(&acknowledged),
        "the voucher acknowledges {acknowledged} ms"
    );
    let mut forged = voucher.clone();
    forged.body.cumulative_ms = forged.body.cumulative_ms.saturating_add(10_000);
    ensure!(
        payee.accept(forged.clone()) == Err(KaigiMediaError::Authentication),
        "the host kept a forged voucher"
    );
    let claim = |voucher: KaigiUsageVoucherV1| ClaimKaigiUsageV1 {
        call_id: call.clone(),
        voucher,
    };
    gate.rejected(
        &host.client,
        claim(forged),
        InstructionExecutionError::InvariantViolation(
            "Kaigi usage voucher is not authentic".into(),
        ),
    )?;

    // Any account can carry the voucher to the ledger. The money goes to the host, once.
    gate.apply(&carol.client, vec![claim(voucher.clone()).into()])?;
    gate.apply(&host.client, vec![claim(voucher).into()])?;
    let paid = read(host)?;
    let price = tariff.charge(acknowledged, SCALE)?;
    ensure!(
        paid.claimed_ms == acknowledged
            && paid.paid == price
            && gate.balance(host.account.clone())? == price,
        "the claim paid {} for {acknowledged} ms instead of {price}",
        paid.paid
    );
    held(&paid.held()?)?;
    payee.refresh(paid)?;
    ensure!(payee.claim().is_none(), "a paid voucher is claimable again");
    gate.rejected(
        &bob.client,
        RefundKaigiUsageV1 {
            call_id: call,
            payer: bob.account.clone(),
        },
        refusal("only the host may return a Kaigi deposit before its claim time ends"),
    )
}

fn bob_id(cast: &Cast) -> AccountId {
    id(&cast.bob)
}

/// End the paid call and return what is left of the deposit. The members learn of the end from
/// certified State, and nobody can remove it from under them.
fn close(gate: &Gate<'_>, cast: &Cast, mut room: Room) -> Result<()> {
    let call = room.host.call.clone();
    let prune = || PruneKaigiV1 {
        call_id: call.clone(),
    };
    let host = &mut room.host;
    gate.rejected(
        &host.client,
        prune(),
        refusal("only a closed Kaigi can be removed"),
    )?;
    let earned = gate.balance(host.account.clone())?;
    gate.apply(
        &host.client,
        vec![
            EndKaigi {
                call_id: call.clone(),
                ended_at_ms: None,
                commitment: None,
                nullifier: None,
                roster_root: None,
                proof: None,
            }
            .into(),
            RefundKaigiUsageV1 {
                call_id: call.clone(),
                payer: bob_id(cast),
            }
            .into(),
        ],
    )?;
    ensure!(
        gate.balance(bob_id(cast))?.checked_add(&earned)? == Quantity::from(BALANCE)
            && gate.balance(host.account.clone())? == earned,
        "closing the call changed what was earned"
    );
    for member in [&mut *host, &mut room.bob, &mut room.carol] {
        gate.certified_end(member)?;
    }
    gate.f.runtime.block_on(room.media.end())?;
    ensure!(
        gate.deposit(host, &bob_id(cast))?.is_none(),
        "a returned deposit is still open"
    );
    gate.rejected(
        &host.client,
        prune(),
        refusal("a closed Kaigi stays readable until its retention time has passed"),
    )
}

fn private_call_template(call: &KaigiId, host: &AccountId) -> NewKaigi {
    let mut template = NewKaigi::with_defaults(call.clone(), host.clone());
    template.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
    // prove_kaigi_release_usage_v1 proves 345 gas per 1,200 ms.
    template.gas_rate_per_minute = 17_250;
    template
}

/// A private call: every presence is proven, and members still find each other's media keys.
fn private_room(gate: &Gate<'_>, cast: &Cast, call: &KaigiId, programs: &Programs) -> Result<()> {
    let network = gate.network();
    let mut host = Member::new(gate, 0, &cast.host, call)?;
    let mut bob = Member::new(gate, 1, &cast.bob, call)?;
    let mut carol = Member::new(gate, ABSENT, &cast.carol, call)?;
    let mut auditor = Member::new(gate, 3, &cast.auditor, call)?;
    let host_id = host.account.clone();
    let prove = |subject: &AccountId, sequence, state| {
        authorize_kaigi_release_state_v1(network, call, &host_id, subject, sequence, state)
    };
    let template = private_call_template(call, &host_id);
    let created = prove(&host_id, 0, KaigiAuthorizationStateV1::HostCreate);
    gate.apply(
        &host.client,
        vec![
            created.create(template).into(),
            host.install(),
            admit(call, &bob.account),
            admit(call, &carol.account),
        ],
    )?;
    gate.refresh(&mut host)?;
    // The host prepares its end now. Members come and go before it takes effect.
    let ended = prove(
        &host_id,
        0,
        KaigiAuthorizationStateV1::HostEnd(host.reader.call()?.authorization_root()),
    );

    let bob_joins = prove(&bob.account, 1, KaigiAuthorizationStateV1::Join);
    let carol_joins = prove(&carol.account, 1, KaigiAuthorizationStateV1::Join);
    gate.rejected(
        &carol.client,
        bob_joins.join(call, &carol.account),
        refusal("Kaigi authorization digest differs from authenticated participant standing"),
    )?;
    gate.join_together(
        (&bob, bob.join_with(&bob_joins)),
        (&carol, carol.join_with(&carol_joins)),
    )?;
    proven_everywhere(gate, &cast.host, call, 3)?;
    gate.refused(&mut auditor)?;
    for member in [&mut host, &mut bob, &mut carol] {
        gate.refresh(member)?;
    }
    // Bob is the last route and will leave voluntarily.
    let mut media = gate
        .f
        .runtime
        .block_on(Media::open(programs, [&host, &carol, &bob].map(Seat::from)))?;

    let leaves = prove(
        &bob.account,
        1,
        KaigiAuthorizationStateV1::Leave(bob_joins.commitment.commitment),
    );
    let joined_epoch = host.reader.call()?.epoch;
    gate.apply(&bob.client, vec![leaves.leave(call, &bob.account).into()])?;
    gate.refresh(&mut host)?;
    gate.refresh(&mut carol)?;
    let left_epoch = host.reader.call()?.epoch;
    ensure!(
        left_epoch > joined_epoch
            && carol.reader.call()?.epoch == left_epoch
            && host.view()?.members().len() == 2
            && carol.view()?.members().all(|member| member != &bob.account),
        "a voluntary departure must advance the certified roster"
    );
    gate.f.runtime.block_on(media.remove_guest())?;
    gate.refused(&mut bob)?;
    // A new invitation does not bring an old proof back.
    gate.apply(&host.client, vec![admit(call, &bob.account)])?;
    gate.rejected(
        &bob.client,
        bob_joins.join(call, &bob.account),
        refusal("Kaigi authorization digest differs from authenticated participant standing"),
    )?;
    let returns = prove(&bob.account, 2, KaigiAuthorizationStateV1::Join);
    let old_key = bob.identity.media_key().clone();
    bob.identity = KaigiMediaIdentity::generate(bob.account.clone())?;
    gate.apply(&bob.client, bob.join_with(&returns))?;
    proven_everywhere(gate, &cast.host, call, 3)?;

    for member in [&mut host, &mut bob, &mut carol] {
        gate.refresh(member)?;
    }
    ensure!(
        bob.reader.call()?.epoch > left_epoch && bob.identity.media_key() != &old_key,
        "a returning guest must join a fresh epoch with a new media identity"
    );
    gate.f.runtime.block_on(media.rejoin(Seat::from(&bob)))?;

    // A usage segment is proven once and in order. It moves no money.
    let segment = |member: &Member| -> Result<RecordKaigiUsage> {
        let current = member.reader.call()?;
        let commitment = current
            .host_commitment
            .as_ref()
            .ok_or_else(|| eyre!("a private call without a host commitment"))?;
        Ok(prove_kaigi_release_usage_v1(
            network,
            call,
            &host_id,
            commitment,
            current.authorization_root(),
            current.segments_recorded,
        ))
    };
    let first = segment(&host)?;
    gate.apply(&host.client, vec![first.clone().into()])?;
    gate.rejected(
        &host.client,
        first,
        refusal(KAIGI_STALE_USAGE_CONTEXT_ERROR_V1),
    )?;
    gate.refresh(&mut host)?;
    gate.apply(&host.client, vec![segment(&host)?.into()])?;
    gate.refresh(&mut host)?;
    let recorded = host.reader.call()?;
    ensure!(
        recorded.segments_recorded == 2
            && recorded.total_duration_ms == 2_400
            && recorded.total_billed_gas == 690,
        "certified usage differs from the two proven segments"
    );
    gate.apply(&host.client, vec![ended.end(call).into()])?;
    for member in [&mut host, &mut bob, &mut carol] {
        gate.certified_end(member)?;
    }
    gate.f.runtime.block_on(media.end())
}

#[test]
fn private_usage_matches_the_release_segments() -> Result<()> {
    let call = KaigiId::new(domain()?, "board".parse()?);
    let template = private_call_template(&call, &id(&KeyPair::random()));
    assert_eq!(template.privacy_mode, KaigiPrivacyMode::ZkRosterV1);
    for (duration_ms, billed_gas) in [(1_200, 345), (2_400, 690)] {
        assert_eq!(
            kaigi_cumulative_gas_v1(template.gas_rate_per_minute, duration_ms),
            Some(billed_gas)
        );
    }
    Ok(())
}

#[test]
fn signed_genesis_with_kaigi_keys_fits_the_input_limit() -> Result<()> {
    iroha_test_network::init_instruction_registry();
    let citizens = std::array::from_fn::<_, CITIZENS, _>(|_| KeyPair::random());
    let escrow = id(&KeyPair::random());
    let genesis = super::dkg_genesis_owner()?;
    let builder = super::builder(&citizens, &genesis, &escrow, 8)?;
    let (network, _runtime) = found(builder, &genesis, &Cast::new())?.build_blocking();
    network.native_genesis_provisioning_bundle()?;
    Ok(())
}

#[test]
#[ignore = "requires the isolated Parliament campaign daemon pair, four peers and a real voting window"]
fn four_validators_enact_typed_calls_and_certify_membership_media_and_payment() -> Result<()> {
    let programs = Programs::resolve(Profile::Stream)?;
    let cast = Cast::new();
    let f =
        super::campaign_with::<CITIZENS>(8, CampaignCut::CandidateKeyed, |builder, genesis| {
            found(builder, genesis, &cast)
        })?;
    let shutdown = super::CampaignShutdown(Some(|| {
        f.runtime.block_on(f.network.shutdown());
    }));
    let parliament = bootstrap::activate(&f)?;
    let earlier = SelectedStateSchemaV1::from_selection(
        &selection(&f.network.peers()[0])?,
        &release_catalog()?.definitions,
    )?;
    let policy = policy::upgrade_policy()?;
    policy::commit(&f, &policy)?;
    let change = upgrades::enact(&f, &policy, &parliament, &parliament, SESSIONS, None)?;
    let gate = Gate::new(&f, &change, earlier)?;
    eprintln!(
        "KAIGI_ACTIVATED height={} selection={} schema={}",
        change.effective_height,
        change.successor,
        hex::encode(gate.schema.digest())
    );

    let xor = iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?;
    let source = AssetId::new(xor, iroha_test_samples::ALICE_ID.clone());
    for (_, key) in cast.all() {
        gate.apply(
            &f.network.client(),
            vec![Transfer::asset_quantity(source.clone(), FEES, id(key)).into()],
        )?;
    }

    let mut room = open_room(
        &gate,
        &cast,
        &KaigiId::new(domain()?, "standup".parse()?),
        &programs,
    )?;
    eprintln!("KAIGI_CERTIFIED validators=4 members=3");
    evict_across_a_restart(&gate, &cast, &mut room)?;
    eprintln!("KAIGI_EVICTED restarted_seat={ABSENT}");
    restart_everything(&gate, &cast, &mut room)?;
    settle(&gate, &cast, &mut room)?;
    eprintln!("KAIGI_SETTLED");
    private_room(
        &gate,
        &cast,
        &KaigiId::new(domain()?, "board".parse()?),
        &programs,
    )?;
    eprintln!("KAIGI_PRIVATE segments=2 duration_ms=2400 billed_gas=690");
    close(&gate, &cast, room)?;
    settlement::replay_upgrades(&f)?;
    let ended = decision::certified_cut(&f, tip(&f.network.client())?)?;
    drop(shutdown);
    media::validators(&f.network, ended.height())?;
    eprintln!(
        "KAIGI_SESSIONS_FOUR_VALIDATOR_V1 passed height={} block={} world={}",
        ended.height(),
        ended.header().hash(),
        hex::encode(ended.execution().world_state_root.payload())
    );
    Ok(())
}
