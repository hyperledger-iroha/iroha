//! Citizenship, public referenda and the escrow court on four real validators.
//!
//! The network is founded with `iroha.governance.referenda.v1` active and with TAIRA's identity
//! metadata, citizenship bond and voting policy (`support/civic_network.rs`). The first scenario
//! runs the whole civic life through signed transactions and checks every step in the signed
//! account reads of all four validators. The second one keeps the same network up for the wallet's
//! end-to-end script (`support/civic_localnet.rs`).
//!
//! Needs no optional feature. `TEST_NETWORK_BIN_IROHAD` selects a daemon of the same source.

#[path = "support/civic_localnet.rs"]
mod civic_localnet;
#[path = "support/civic_network.rs"]
mod civic_network;

use std::{collections::BTreeMap, time::Duration};

use civic_network::{
    CITIZENSHIP_BOND, CivicNetwork, MINIMUM_BALLOT, NETWORK_PREFIX, Pace, Person, Treasury,
    VALIDATORS, address, number, xor,
};
use eyre::{Result, ensure, eyre};
use iroha::data_model::prelude::*;
use iroha_core::smartcontracts::isi::escrow::escrow_custody_account_id;
use iroha_crypto::Hash;
use iroha_data_model::{
    asset::AssetBalancePolicy,
    isi::{
        citizen_referendum::CreateCitizenReferendumV1,
        escrow::{
            AcceptAssetEscrow, CancelAssetEscrow, MarkEscrowPaymentSent, OpenAssetEscrow,
            OpenEscrowDispute, ReleaseAssetEscrow, ResolveEscrowDispute,
        },
        governance::{CastPlainBallot, RegisterCitizen, UnregisterCitizen, UpdatePlainConviction},
    },
};
use iroha_model_base::domain::DomainId;
use iroha_test_network::NetworkBuilder;
use norito::{json, json::Value};

const CAPABILITIES: &str = "/v1/gov/capabilities";
const REFERENDA: &str = "/v1/gov/referenda";
const ATTEMPTS: &str = "/v1/gov/parliament/attempts";
const RELEASE: &str = "/v1/gov/citizenship/release";
const ESCROWS: &str = "/v1/gov/escrows";
const DISPUTES: &str = "/v1/gov/court/disputes";

/// Only a transaction makes a block here, so these counts do not depend on the host's speed.
const PACE: Pace = Pace {
    block_cadence: Duration::from_secs(1),
    notice_blocks: 5,
    window_blocks: 60,
    conviction_step_blocks: 10,
};
/// Voting heights of the referendum, both ends counted. All ballots and sales fit in it.
const VOTING_BLOCKS: u64 = 48;
/// The shortest lock that gives a ballot its full conviction of six.
const FULL_LOCK: u64 = 50;

const REFERENDUM: &str = "park-lights-2026";
const TITLE: &str = "Keep the park lights on";
const QUESTION: &str =
    "Should the park lights stay on until midnight?\nThe city pays for the power.";

/// Why the release read says that a bond stays.
const OWN_QUESTION: &str = "OPEN_REFERENDUM_PROPOSAL";
const OWN_BALLOT: &str = "OPEN_REFERENDUM_BALLOT";

const AYE: u8 = 0;
const NAY: u8 = 1;

/// Vouchers that the seller owns, and puts in escrow for each sale.
const VOUCHERS: u64 = 1_000;
const IN_ESCROW: u64 = 100;
/// How the court splits them.
const FOR_BUYER: u64 = 30;
const FOR_SELLER: u64 = 70;

fn text(value: &Value) -> String {
    norito::json::to_string(value).unwrap_or_else(|error| format!("unprintable JSON: {error}"))
}

fn same(what: &str, actual: &Value, expected: &Value) -> Result<()> {
    ensure!(
        actual == expected,
        "{what}\n  expected {}\n  got      {}",
        text(expected),
        text(actual)
    );
    Ok(())
}

/// Check the envelope that every read shares, and return the height it answers for.
fn height_of(answer: &Value) -> Result<u64> {
    let clock = &answer["clock"];
    let height = number(&clock["current_height"])?;
    let time = number(&clock["current_block_timestamp_ms"])?;
    ensure!(time > 1_700_000_000_000, "the clock is not in milliseconds");
    same("version", &answer["version"], &json!(1))?;
    same(
        "clock",
        clock,
        &json!({
            "current_height": (height.to_string()),
            "current_block_timestamp_ms": (time.to_string()),
            "target_block_time_ms": (PACE.block_cadence.as_millis().to_string()),
        }),
    )?;
    Ok(height)
}

/// A retained ballot as the rules say it must be.
#[derive(Clone, Debug)]
struct Ballot {
    direction: u8,
    amount: u64,
    slashed: u64,
    duration: u64,
    expiry: u64,
}

impl Ballot {
    /// `floor(sqrt(smallest units)) * min(1 + lock / step, 6)`. XOR has nine decimals.
    fn weight(&self) -> u128 {
        let units = u128::from(self.amount) * 1_000_000_000;
        let step = u64::from(PACE.conviction_step_blocks);
        units.isqrt() * u128::from((1 + self.duration / step).min(6))
    }
}

/// The sale that ends in court.
const DISPUTED_GOODS: &str = "a bicycle for vouchers";

/// A sale of Ann's vouchers, and every status that it has had.
struct Sale {
    escrow_id: EscrowId,
    course: Vec<&'static str>,
}

impl Sale {
    fn of(goods: &str) -> Self {
        Self {
            escrow_id: EscrowId::new(Hash::new(goods)),
            course: Vec::new(),
        }
    }

    fn target(&self) -> String {
        format!(
            "{ESCROWS}/{}",
            hex::encode(self.escrow_id.as_hash().as_ref())
        )
    }

    fn was(&self, status: &str) -> bool {
        self.course.contains(&status)
    }

    fn is_over(&self) -> bool {
        ["RELEASED", "CANCELLED", "RESOLVED"]
            .iter()
            .any(|end| self.was(end))
    }
}

/// The referendum as the rules say every validator must report it.
struct Question {
    proposer: AccountId,
    created: u64,
    start: u64,
    end: u64,
    ballots: BTreeMap<AccountId, Ballot>,
}

impl Question {
    fn details() -> Hash {
        Hash::new("plan of the park")
    }

    /// Weights for, against and in abstention.
    fn weights(&self) -> [u128; 3] {
        let mut weights = [0; 3];
        for ballot in self.ballots.values() {
            weights[usize::from(ballot.direction)] += ballot.weight();
        }
        weights
    }

    /// The whole row that `reader` must see at `height`.
    fn row(&self, height: u64, reader: &AccountId, citizen: bool) -> Result<Value> {
        let next = height + 1;
        let closed = height > self.end;
        let [approve, reject, abstain] = self.weights();
        let tally = json!({
            "approve": (approve.to_string()),
            "reject": (reject.to_string()),
            "abstain": (abstain.to_string()),
        });
        let with = |name: &str, value: Value| {
            let mut tally = tally.clone();
            if let Value::Object(fields) = &mut tally {
                fields.insert(name.to_owned(), value);
            }
            tally
        };
        // A lock goes back to its owner in the first block after its expiry.
        let retained = |ballot: &&Ballot| ballot.expiry >= height;
        let own = self.ballots.get(reader).filter(retained);
        let refusal = if next > self.end {
            Some("CLOSED")
        } else if next < self.start {
            Some("NOT_OPEN_YET")
        } else if !citizen {
            Some("CITIZENSHIP_REQUIRED")
        } else if own.is_some_and(|ballot| ballot.slashed > 0) {
            Some("BALLOT_SLASHED")
        } else {
            None
        };
        let action = if own.is_some() {
            "UPDATE_PLAIN_CONVICTION"
        } else {
            "CAST_PLAIN_BALLOT"
        };
        let mut minimum_duration =
            u64::from(PACE.conviction_step_blocks).max(self.end.saturating_sub(next));
        if let Some(ballot) = own {
            minimum_duration = minimum_duration
                .max(ballot.duration)
                .max(ballot.expiry.saturating_sub(next));
        }
        let treasury = Treasury::new()?;
        Ok(json!({
            "referendum_id": REFERENDUM,
            "origin": "CITIZEN",
            "mode": "PLAIN",
            "status": (if closed {
                "CLOSED"
            } else if height >= self.start {
                "OPEN"
            } else {
                "PROPOSED"
            }),
            "start_height": (self.start.to_string()),
            "end_height": (self.end.to_string()),
            "proposal": {
                "proposer": (address(&self.proposer)?),
                "title": TITLE,
                "question": QUESTION,
                "details_digest": (Self::details()),
                "created_at_height": (self.created.to_string()),
            },
            "policy": {
                "asset_definition_id": (xor()?.to_string()),
                "asset_scale": 9,
                "conviction_step_blocks": (PACE.conviction_step_blocks.to_string()),
                "max_conviction": "6",
                "approval_threshold_numerator": "1",
                "approval_threshold_denominator": "2",
                "minimum_turnout": "1",
                "minimum_bond": (MINIMUM_BALLOT.to_string()),
                "bond_escrow_account": (address(&treasury.ballots)?),
                "slash_receiver_account": (address(&treasury.slashed)?),
            },
            "tally": (with(
                "ballots",
                json!((self.ballots.values().filter(retained).count().to_string())),
            )),
            "decision": (if closed {
                // One half of the decisive weight carries it.
                with("approved", json!((approve + reject > 0 && 2 * approve >= approve + reject)))
            } else {
                Value::Null
            }),
            "own_ballot": (own.map_or(Value::Null, |ballot| json!({
                "direction": (["AYE", "NAY", "ABSTAIN"][usize::from(ballot.direction)]),
                "amount": (ballot.amount.to_string()),
                "slashed": (ballot.slashed.to_string()),
                "duration_blocks": (ballot.duration.to_string()),
                "expiry_height": (ballot.expiry.to_string()),
                "weight": (ballot.weight().to_string()),
            }))),
            "ballot": {
                "action": (refusal.is_none().then_some(action)),
                "refusal": (refusal),
                "minimum_amount": (own
                    .map_or(MINIMUM_BALLOT, |ballot| ballot.amount.max(MINIMUM_BALLOT))
                    .to_string()),
                "minimum_duration_blocks": (minimum_duration.to_string()),
            },
        }))
    }
}

struct Town {
    network: CivicNetwork,
    treasury: Treasury,
    voucher: AssetDefinitionId,
    /// Asks the question, and sells.
    ann: Person,
    /// Votes against it, and buys.
    ben: Person,
    /// Votes against it, then tries to change sides.
    cy: Person,
    /// Never becomes a citizen.
    olga: Person,
    /// Sits in court.
    judge: Person,
    /// Has a key, and no account on this ledger.
    newcomer: Person,
}

impl Town {
    fn found(name: &str) -> Result<Option<Self>> {
        let [ann, ben, cy, olga, judge] = [
            Person::new("ann")?,
            Person::new("ben")?,
            Person::new("cy")?,
            Person::new("olga")?,
            Person::new("judge")?,
        ];
        let market = DomainId::try_new("market", "universal")?;
        let voucher = AssetDefinitionId::derive_from_components(market.clone(), "voucher".parse()?);
        let builder: NetworkBuilder = civic_network::builder(
            PACE,
            &[&ann, &ben, &cy, &olga, &judge].map(|person| person.account.clone()),
            &judge.account,
        )?
        .with_genesis_instruction(Register::domain(Domain::new(market)))
        .with_genesis_instruction(Register::asset_definition(AssetDefinition::numeric(
            voucher.clone(),
            "Voucher".to_owned(),
            AssetBalancePolicy::Global,
            None,
        )))
        .with_genesis_instruction(Mint::asset_quantity(
            VOUCHERS,
            AssetId::new(voucher.clone(), ann.account.clone()),
        ));
        Ok(CivicNetwork::start(builder, name)?.map(|network| Self {
            network,
            treasury: Treasury::new().expect("the same keys as in genesis"),
            voucher,
            ann,
            ben,
            cy,
            olga,
            judge,
            newcomer: Person::new("newcomer").expect("a name gives a key"),
        }))
    }

    /// The balance of `account` must be `expected` on every validator.
    fn balances(
        &self,
        asset: &AssetDefinitionId,
        account: &AccountId,
        expected: u64,
    ) -> Result<()> {
        for peer in 0..VALIDATORS {
            let balance = self.network.balance(peer, asset, account)?;
            ensure!(
                balance == Quantity::from(expected),
                "validator {peer} holds {balance} for {account}, not {expected}"
            );
        }
        Ok(())
    }

    /// Whether, and why not, `person` can ask a question in the next block.
    fn can_create(
        &self,
        height: u64,
        person: &Person,
        refusal: Option<&str>,
        active: Option<&str>,
    ) -> Result<()> {
        self.network
            .read_everywhere(height, REFERENDA, person, |answer| {
                let next = height_of(answer)? + 1;
                same(
                    "creation",
                    &answer["creation"],
                    &json!({
                        "available": (refusal.is_none()),
                        "refusal": (refusal),
                        "active_referendum_id": (active),
                        "earliest_start_height":
                            ((next + u64::from(PACE.notice_blocks)).to_string()),
                        "latest_start_height":
                            ((next + u64::from(PACE.window_blocks)).to_string()),
                        "minimum_window_blocks": (PACE.notice_blocks.to_string()),
                        "maximum_window_blocks": (PACE.window_blocks.to_string()),
                        "title_max_bytes": 160,
                        "question_max_bytes": 2000,
                    }),
                )
            })
    }

    /// Every validator must report the referendum to `person` exactly as the rules say.
    fn sees(&self, height: u64, person: &Person, citizen: bool, question: &Question) -> Result<()> {
        self.network
            .read_everywhere(height, REFERENDA, person, |answer| {
                let height = height_of(answer)?;
                same("next_cursor", &answer["next_cursor"], &Value::Null)?;
                same(
                    "referenda",
                    &answer["referenda"],
                    &json!([(question.row(height, &person.account, citizen)?)]),
                )
            })
    }

    /// Whether `person` can take the bond back in the next block, and why the referendum holds it.
    fn can_leave(
        &self,
        height: u64,
        person: &Person,
        citizen: bool,
        held_by: &[&str],
    ) -> Result<()> {
        self.network
            .read_everywhere(height, RELEASE, person, |answer| {
                height_of(answer)?;
                let blockers = held_by
                    .iter()
                    .map(|code| {
                        json!({
                            "code": (code),
                            "referendum_id": REFERENDUM,
                            "governance_attempt_id": null,
                            "pending_pulse_slots": [],
                            "pulse_remedy": null,
                        })
                    })
                    .collect::<Vec<_>>();
                same(
                    "release",
                    answer,
                    &json!({
                        "version": 1,
                        "clock": (answer["clock"]),
                        "account_id": (person.address()?),
                        "is_citizen": (citizen),
                        "bonded_amount": (citizen.then(|| CITIZENSHIP_BOND.to_string())),
                        "releasable": (citizen && held_by.is_empty()),
                        "blockers": (blockers),
                        "blockers_truncated": false,
                    }),
                )
            })
    }

    /// The reads and routes that a wallet looks for before it does anything.
    fn announces_itself(&self) -> Result<()> {
        ensure!(
            self.ann.address()?.starts_with("test"),
            "prefix {NETWORK_PREFIX} renders test addresses"
        );
        let mine = [
            REFERENDA,
            ATTEMPTS,
            RELEASE,
            ESCROWS,
            "/v1/gov/escrows/{escrow_id}",
            DISPUTES,
        ];
        for peer in 0..VALIDATORS {
            let (status, answer) = self.network.get(peer, CAPABILITIES, Some(&self.ann))?;
            ensure!(status == 200, "{CAPABILITIES} answered {status}");
            let routes = answer["supported_routes"]
                .as_array()
                .ok_or_else(|| eyre!("no supported routes"))?
                .iter()
                .filter_map(Value::as_str)
                .filter(|route| mine.contains(route))
                .collect::<Vec<_>>();
            ensure!(routes == mine, "validator {peer} announces {routes:?}");
            for target in [
                REFERENDA,
                ATTEMPTS,
                RELEASE,
                ESCROWS,
                &Sale::of(DISPUTED_GOODS).target(),
                DISPUTES,
            ] {
                let (status, _) = self.network.get(peer, target, None)?;
                ensure!(status == 401, "an unsigned {target} answered {status}");
            }
        }
        self.network
            .read_everywhere(1, ATTEMPTS, &self.ann, |answer| {
                height_of(answer)?;
                same("attempts", &answer["attempts"], &json!([]))?;
                same("next_cursor", &answer["next_cursor"], &Value::Null)
            })
    }

    /// A key without an account gets the same answer on every read, before anything else.
    fn turns_away_a_newcomer(&self) -> Result<()> {
        let mistaken = format!("{DISPUTES}?limit=0");
        for target in [
            REFERENDA,
            ATTEMPTS,
            RELEASE,
            ESCROWS,
            &Sale::of(DISPUTED_GOODS).target(),
            DISPUTES,
            &mistaken,
        ] {
            self.denies(
                &self.newcomer,
                target,
                403,
                "canonical_account_not_registered",
            )?;
        }
        Ok(())
    }

    /// Three people bond a million XOR each and become citizens.
    fn join(&self) -> Result<u64> {
        let bond = |person: &Person, amount: u64| RegisterCitizen {
            owner: person.account.clone(),
            amount: amount.into(),
        };
        self.can_create(1, &self.ann, Some("CITIZENSHIP_REQUIRED"), None)?;
        self.can_leave(1, &self.ann, false, &[])?;
        self.network
            .refuse(0, &self.ann, leave(&self.ann), "citizen not found")?;
        self.network.refuse(
            0,
            &self.ann,
            bond(&self.ann, CITIZENSHIP_BOND - 1),
            "citizenship bond below minimum",
        )?;
        for (peer, person) in [&self.ann, &self.ben, &self.cy].into_iter().enumerate() {
            let height = self
                .network
                .send(peer, person, bond(person, CITIZENSHIP_BOND))?;
            self.can_leave(height, person, true, &[])?;
            self.can_create(height, person, None, None)?;
        }
        self.balances(&xor()?, &self.treasury.citizenship, 3 * CITIZENSHIP_BOND)?;
        // Nothing holds the bond yet, so Cy can take it back, and join again.
        let left = self.network.send(2, &self.cy, leave(&self.cy))?;
        self.can_leave(left, &self.cy, false, &[])?;
        self.balances(&xor()?, &self.treasury.citizenship, 2 * CITIZENSHIP_BOND)?;
        let height = self
            .network
            .send(2, &self.cy, bond(&self.cy, CITIZENSHIP_BOND))?;
        self.can_leave(height, &self.cy, true, &[])?;
        self.can_create(height, &self.olga, Some("CITIZENSHIP_REQUIRED"), None)?;
        Ok(height)
    }

    fn create(id: &str, start_height: u64, end_height: u64) -> CreateCitizenReferendumV1 {
        CreateCitizenReferendumV1 {
            referendum_id: id.to_owned(),
            title: TITLE.to_owned(),
            question: QUESTION.to_owned(),
            details_digest: Some(Question::details()),
            start_height,
            end_height,
        }
    }

    /// Ann asks the question. Nobody else can yet answer, and she cannot ask another.
    fn propose(&self, height: u64) -> Result<Question> {
        // The refusals below take a block each, so leave them room before the first vote.
        let start = height + u64::from(PACE.notice_blocks) + 8;
        let end = start + VOTING_BLOCKS - 1;
        self.network.refuse(
            3,
            &self.olga,
            Self::create(REFERENDUM, start, end),
            "only a citizen at the configured bond can create a referendum",
        )?;
        self.network.refuse(
            0,
            &self.ann,
            Self::create(REFERENDUM, height + 2, end),
            "start_height must be from",
        )?;
        self.network.refuse(
            0,
            &self.ann,
            Self::create(REFERENDUM, start, start + u64::from(PACE.window_blocks)),
            "the voting window must have from 5 to 60 blocks",
        )?;
        let created = self
            .network
            .send(0, &self.ann, Self::create(REFERENDUM, start, end))?;
        let question = Question {
            proposer: self.ann.account.clone(),
            created,
            start,
            end,
            ballots: BTreeMap::new(),
        };
        self.sees(created, &self.ann, true, &question)?;
        self.sees(created, &self.olga, false, &question)?;
        self.can_create(
            created,
            &self.ann,
            Some("ACTIVE_REFERENDUM_EXISTS"),
            Some(REFERENDUM),
        )?;
        self.can_create(created, &self.ben, None, None)?;
        // One bond backs one open question, so it stays until the vote is over.
        self.can_leave(created, &self.ann, true, &[OWN_QUESTION])?;
        self.can_leave(created, &self.ben, true, &[])?;
        self.network.refuse(
            0,
            &self.ann,
            leave(&self.ann),
            "citizenship bond cannot be released while the citizen's referendum \
             `park-lights-2026` has not closed",
        )?;
        self.network.refuse(
            1,
            &self.ann,
            Self::create("park-benches-2026", start, end),
            "has not closed",
        )?;
        self.network.refuse(
            1,
            &self.ben,
            Self::create(REFERENDUM, start, end),
            "referendum_id is already used",
        )?;
        self.network.refuse(
            1,
            &self.ben,
            cast(&self.ben, 360, FULL_LOCK, NAY),
            "referendum not active",
        )?;
        Ok(question)
    }

    /// The least lock that `person` can choose now.
    fn shortest_lock(&self, person: &Person) -> Result<u64> {
        let height = self.network.height()?;
        let answer = self.network.read_at(0, height, REFERENDA, person)?;
        number(&answer["referenda"][0]["ballot"]["minimum_duration_blocks"])
    }

    /// Cast or raise a ballot, and enter what the rules make of it.
    fn vote(
        &self,
        peer: usize,
        person: &Person,
        direction: u8,
        amount: u64,
        duration: u64,
        question: &mut Question,
    ) -> Result<u64> {
        let height = if question.ballots.contains_key(&person.account) {
            self.network
                .send(peer, person, raise(person, amount, duration))?
        } else {
            self.network
                .send(peer, person, cast(person, amount, duration, direction))?
        };
        question.ballots.insert(
            person.account.clone(),
            Ballot {
                direction,
                amount,
                slashed: 0,
                duration,
                expiry: height + duration,
            },
        );
        self.sees(height, person, true, question)?;
        Ok(height)
    }

    /// Everybody votes by the rules, or is refused.
    fn decide(&self, question: &mut Question) -> Result<()> {
        self.network.pass_blocks_to(question.start - 1)?;
        for (person, citizen) in [(&self.ben, true), (&self.olga, false)] {
            self.sees(question.start - 1, person, citizen, question)?;
        }
        self.network.refuse(
            2,
            &self.olga,
            cast(&self.olga, 150, FULL_LOCK, AYE),
            "citizenship bond required",
        )?;

        // A lock beyond full conviction adds no weight, and would only hold a place.
        let too_long = "duration_blocks must be at most 50: a longer lock adds no weight";
        self.network.refuse(
            0,
            &self.ann,
            cast(&self.ann, 250, FULL_LOCK + 1, AYE),
            too_long,
        )?;
        let shortest = self.shortest_lock(&self.ann)?;
        self.vote(0, &self.ann, AYE, 250, shortest, question)?;
        self.network.refuse(
            0,
            &self.ann,
            raise(&self.ann, 4_000, FULL_LOCK + 1),
            too_long,
        )?;
        self.network.refuse(
            0,
            &self.ann,
            raise(&self.ann, 200, shortest),
            "conviction update cannot reduce existing lock amount, duration or expiry",
        )?;
        let height = self.vote(3, &self.ann, AYE, 4_000, FULL_LOCK, question)?;
        self.can_leave(height, &self.ann, true, &[OWN_QUESTION, OWN_BALLOT])?;
        self.network.refuse(
            0,
            &self.ann,
            leave(&self.ann),
            "citizenship bond cannot be released while a governance ballot is active",
        )?;

        let shortest = self.shortest_lock(&self.ben)?;
        let height = self.vote(1, &self.ben, NAY, 360, shortest, question)?;
        self.can_leave(height, &self.ben, true, &[OWN_BALLOT])?;
        self.network.refuse(
            1,
            &self.ben,
            leave(&self.ben),
            "citizenship bond cannot be released while a governance ballot is active",
        )?;
        self.network.refuse(
            1,
            &self.ben,
            cast(&self.ben, 720, FULL_LOCK, NAY),
            "plain ballot already cast; use UpdatePlainConviction to increase conviction",
        )?;

        // Changing sides is refused and costs a quarter of the bond.
        self.vote(2, &self.cy, NAY, 480, FULL_LOCK, question)?;
        let height = self.network.refuse(
            2,
            &self.cy,
            cast(&self.cy, 480, FULL_LOCK, AYE),
            "second plain ballot cannot change direction",
        )?;
        let ballot = question
            .ballots
            .get_mut(&self.cy.account)
            .ok_or_else(|| eyre!("Cy has voted"))?;
        ballot.amount = 360;
        ballot.slashed = 120;
        self.sees(height, &self.cy, true, question)?;
        self.sees(height, &self.ben, true, question)?;
        self.balances(&xor()?, &self.treasury.ballots, 4_000 + 360 + 360)?;
        self.balances(&xor()?, &self.treasury.slashed, 120)?;

        // Nobody learns how somebody else voted.
        let voters = [self.ben.address()?, self.cy.address()?];
        self.network
            .read_everywhere(height, REFERENDA, &self.olga, |answer| {
                let answer = text(answer);
                ensure!(
                    voters.iter().all(|voter| !answer.contains(voter.as_str())),
                    "a voter is named"
                );
                Ok(())
            })?;
        self.sees(height, &self.olga, false, question)
    }

    /// The referendum closes for the park lights, and gives everything back.
    fn close(&self, question: &Question) -> Result<()> {
        ensure!(
            self.network.height()? <= question.end,
            "the votes took more blocks than the window has"
        );
        self.network.pass_blocks_to(question.end)?;
        self.sees(question.end, &self.ben, true, question)?;
        // The next block closes the referendum before it runs its transactions, so the read already
        // releases everybody, and Ben leaves in that very block.
        self.can_leave(question.end, &self.ann, true, &[])?;
        self.can_leave(question.end, &self.ben, true, &[])?;
        let closed = self.network.send(1, &self.ben, leave(&self.ben))?;
        ensure!(
            closed == question.end + 1,
            "Ben left at height {closed}, not in the closing block"
        );
        self.can_leave(closed, &self.ben, false, &[])?;
        let [approve, reject, _] = question.weights();
        ensure!(approve >= reject, "the scenario must end in an approval");
        for (person, citizen) in [(&self.ann, true), (&self.ben, false), (&self.olga, false)] {
            self.sees(closed, person, citizen, question)?;
        }
        self.network
            .read_everywhere(closed, REFERENDA, &self.ann, |answer| {
                let row = &answer["referenda"][0];
                same("status", &row["status"], &json!("CLOSED"))?;
                same("approved", &row["decision"]["approved"], &json!(true))
            })?;
        self.network.refuse(
            1,
            &self.ann,
            raise(&self.ann, 5_000, FULL_LOCK),
            "referendum not active",
        )?;
        self.can_create(closed, &self.ann, None, None)
    }

    /// Ann takes her citizenship bond back, and every ballot bond returns when its lock ends.
    fn leave(&self, question: &Question) -> Result<()> {
        let xor = xor()?;
        self.can_leave(question.end + 1, &self.ann, true, &[])?;
        let before = self.network.balance(0, &xor, &self.ann.account)?;
        let height = self.network.send(0, &self.ann, leave(&self.ann))?;
        self.can_leave(height, &self.ann, false, &[])?;
        self.can_leave(height, &self.cy, true, &[])?;
        self.can_create(height, &self.ann, Some("CITIZENSHIP_REQUIRED"), None)?;
        self.balances(&xor, &self.treasury.citizenship, CITIZENSHIP_BOND)?;
        self.network
            .refuse(1, &self.ann, leave(&self.ann), "citizen not found")?;

        let last = question
            .ballots
            .values()
            .map(|ballot| ballot.expiry)
            .max()
            .ok_or_else(|| eyre!("nobody voted"))?;
        self.network.pass_blocks_to(last + 1)?;
        // The decision outlives the ballots.
        for (person, citizen) in [(&self.ann, false), (&self.cy, true)] {
            self.sees(last + 1, person, citizen, question)?;
        }
        self.balances(&xor, &self.treasury.ballots, 0)?;
        self.balances(&xor, &self.treasury.slashed, 120)?;
        // Cy was fined, and still gets the whole citizenship bond back.
        let height = self.network.send(3, &self.cy, leave(&self.cy))?;
        self.can_leave(height, &self.cy, false, &[])?;
        self.balances(&xor, &self.treasury.citizenship, 0)?;
        // Ann has the bond and her ballot back, less the fees of two transactions.
        let after = self.network.balance(0, &xor, &self.ann.account)?;
        let returned = after
            .try_sub(&before)
            .map_err(|error| eyre!("Ann lost XOR by leaving: {error}"))?;
        ensure!(
            returned <= Quantity::from(CITIZENSHIP_BOND + 4_000)
                && returned > Quantity::from(CITIZENSHIP_BOND + 4_000 - 10),
            "Ann got {returned} XOR back"
        );
        Ok(())
    }

    /// One escrow row must be exactly what the contract says for the course of the sale.
    fn escrow_row(
        &self,
        row: &Value,
        sale: &Sale,
        role: Option<&str>,
        actions: &[&str],
    ) -> Result<()> {
        // How far the escrow has come decides which times exist.
        let mut times = Vec::new();
        let mut last = 0;
        for (happened, field) in [
            (true, "created_at_ms"),
            (sale.was("ACCEPTED"), "accepted_at_ms"),
            (sale.was("PAYMENT_SENT"), "payment_sent_at_ms"),
            (sale.was("DISPUTED"), "disputed_at_ms"),
            (sale.is_over(), "closed_at_ms"),
        ] {
            if !happened {
                times.push(Value::Null);
                continue;
            }
            let time = number(&row[field])?;
            ensure!(last < time, "{field} does not follow the step before it");
            last = time;
            times.push(json!((time.to_string())));
        }
        let [offer, complaint, judgment] = evidence();
        let mut hashes = vec![offer];
        if sale.was("DISPUTED") {
            hashes.push(complaint);
        }
        let custody =
            escrow_custody_account_id(&self.network.network_id(), &sale.escrow_id, &self.voucher);
        same(
            "escrow",
            row,
            &json!({
                "escrow_id": (*sale.escrow_id.as_hash()),
                "kind": "MARKETPLACE",
                "status": (sale.course.last().copied()),
                "seller": (self.ann.address()?),
                "buyer": (if sale.was("ACCEPTED") {
                    Some(self.ben.address()?)
                } else {
                    None
                }),
                "asset_definition_id": (self.voucher.to_string()),
                "amount": (IN_ESCROW.to_string()),
                "remaining_amount": (if sale.is_over() { 0 } else { IN_ESCROW }.to_string()),
                "custody": (address(&custody)?),
                "release_authority": null,
                "expires_at_ms": null,
                "condition_count": 0,
                "evidence_hashes": (hashes),
                "created_at_ms": (times[0]),
                "accepted_at_ms": (times[1]),
                "payment_sent_at_ms": (times[2]),
                "disputed_at_ms": (times[3]),
                "closed_at_ms": (times[4]),
                "resolution": (if sale.was("RESOLVED") {
                    json!({
                        "resolver": (self.judge.address()?),
                        "buyer_amount": (FOR_BUYER.to_string()),
                        "seller_amount": (FOR_SELLER.to_string()),
                        "evidence_hashes": [(judgment)],
                        "resolved_at_ms": (times[4]),
                    })
                } else {
                    Value::Null
                }),
                "caller_role": (role),
                "actions": (actions.to_vec()),
            }),
        )
    }

    /// The sale as `person` must see it, by its ID and in the list of the person's own escrows.
    fn sees_sale(
        &self,
        height: u64,
        person: &Person,
        sale: &Sale,
        role: Option<&str>,
        actions: &[&str],
    ) -> Result<()> {
        self.network
            .read_everywhere(height, &sale.target(), person, |answer| {
                height_of(answer)?;
                self.escrow_row(&answer["escrow"], sale, role, actions)
            })?;
        let id = json!((*sale.escrow_id.as_hash()));
        self.network
            .read_everywhere(height, ESCROWS, person, |answer| {
                height_of(answer)?;
                same("next_cursor", &answer["next_cursor"], &Value::Null)?;
                let rows = answer["escrows"]
                    .as_array()
                    .ok_or_else(|| eyre!("no escrows"))?
                    .iter()
                    .filter(|row| row["escrow_id"] == id)
                    .collect::<Vec<_>>();
                ensure!(
                    rows.len() == usize::from(role.is_some()),
                    "only the parties have the escrow in their lists, and once"
                );
                rows.into_iter()
                    .try_for_each(|row| self.escrow_row(row, sale, role, actions))
            })
    }

    /// Every validator must answer `person` with this error.
    fn denies(&self, person: &Person, target: &str, status: u16, code: &str) -> Result<()> {
        for peer in 0..VALIDATORS {
            let (actual, answer) = self.network.get(peer, target, Some(person))?;
            ensure!(
                actual == status && answer["code"].as_str() == Some(code),
                "{target} on validator {peer} answered {actual} {}",
                text(&answer)
            );
        }
        Ok(())
    }

    /// The docket must hold the sale in the list of its status, and nothing else.
    fn docket(&self, height: u64, sale: &Sale, actions: &[&str]) -> Result<()> {
        for listed in ["DISPUTED", "RESOLVED"] {
            let target = format!("{DISPUTES}?status={listed}");
            self.network
                .read_everywhere(height, &target, &self.judge, |answer| {
                    height_of(answer)?;
                    same("status", &answer["status"], &json!((listed)))?;
                    same("next_cursor", &answer["next_cursor"], &Value::Null)?;
                    if sale.course.last() != Some(&listed) {
                        return same("docket", &answer["disputes"], &json!([]));
                    }
                    ensure!(
                        answer["disputes"].as_array().map(Vec::len) == Some(1),
                        "the docket has one case"
                    );
                    self.escrow_row(&answer["disputes"][0], sale, None, actions)
                })?;
        }
        Ok(())
    }

    /// Ann puts vouchers in escrow for whoever takes them.
    fn offer(&self, goods: &str) -> Result<Sale> {
        let mut sale = Sale::of(goods);
        let [offer, ..] = evidence();
        self.denies(&self.ann, &sale.target(), 404, "escrow_not_found")?;
        let height = self.network.send(
            0,
            &self.ann,
            OpenAssetEscrow {
                escrow_id: sale.escrow_id,
                asset_definition: self.voucher.clone(),
                amount: IN_ESCROW.into(),
                evidence_hashes: vec![offer],
            },
        )?;
        sale.course.push("OPEN");
        self.sees_sale(
            height,
            &self.ann,
            &sale,
            Some("SELLER"),
            &["CANCEL_ASSET_ESCROW"],
        )?;
        for stranger in [&self.ben, &self.olga, &self.judge] {
            self.sees_sale(height, stranger, &sale, None, &["ACCEPT_ASSET_ESCROW"])?;
        }
        Ok(sale)
    }

    /// Ben takes an offer.
    fn accept(&self, sale: &mut Sale) -> Result<u64> {
        let escrow_id = sale.escrow_id;
        let height = self
            .network
            .send(1, &self.ben, AcceptAssetEscrow { escrow_id })?;
        sale.course.push("ACCEPTED");
        self.sees_sale(
            height,
            &self.ann,
            sale,
            Some("SELLER"),
            &["CANCEL_ASSET_ESCROW", "OPEN_ESCROW_DISPUTE"],
        )?;
        self.sees_sale(
            height,
            &self.ben,
            sale,
            Some("BUYER"),
            &["MARK_ESCROW_PAYMENT_SENT", "OPEN_ESCROW_DISPUTE"],
        )?;
        self.is_private(sale)?;
        Ok(height)
    }

    /// Ben says that he has paid.
    fn pay(&self, sale: &mut Sale) -> Result<u64> {
        let escrow_id = sale.escrow_id;
        let height = self
            .network
            .send(2, &self.ben, MarkEscrowPaymentSent { escrow_id })?;
        sale.course.push("PAYMENT_SENT");
        self.sees_sale(
            height,
            &self.ann,
            sale,
            Some("SELLER"),
            &["RELEASE_ASSET_ESCROW", "OPEN_ESCROW_DISPUTE"],
        )?;
        self.sees_sale(
            height,
            &self.ben,
            sale,
            Some("BUYER"),
            &["OPEN_ESCROW_DISPUTE"],
        )?;
        self.is_private(sale)?;
        Ok(height)
    }

    /// A sale without a dispute is no business of a stranger, nor of the court.
    fn is_private(&self, sale: &Sale) -> Result<()> {
        for person in [&self.olga, &self.judge] {
            self.denies(person, &sale.target(), 404, "escrow_not_found")?;
        }
        Ok(())
    }

    /// What Ann and Ben own, and that the finished sale holds nothing any more.
    fn holds(&self, ann: u64, ben: u64, sale: &Sale) -> Result<()> {
        let custody =
            escrow_custody_account_id(&self.network.network_id(), &sale.escrow_id, &self.voucher);
        self.balances(&self.voucher, &self.ann.account, ann)?;
        self.balances(&self.voucher, &self.ben.account, ben)?;
        self.balances(&self.voucher, &custody, 0)
    }

    /// Three sales: one goes well, one is called off, and one ends in court.
    fn trade(&self) -> Result<()> {
        let released = self.sell_and_release()?;
        let cancelled = self.call_a_sale_off()?;
        let resolved = self.settle_a_dispute()?;

        // The list has them in the order of their IDs, page after page.
        let mut ids = [&released, &cancelled, &resolved].map(|sale| *sale.escrow_id.as_hash());
        ids.sort_unstable();
        let height = self.network.height()?;
        for (person, own) in [
            (&self.ann, ids.to_vec()),
            (
                &self.ben,
                ids.iter()
                    .filter(|id| *id != cancelled.escrow_id.as_hash())
                    .copied()
                    .collect(),
            ),
        ] {
            let mut target = format!("{ESCROWS}?limit=1");
            for (page, id) in own.iter().enumerate() {
                let answer = self.network.read_at(page, height, &target, person)?;
                let rows = answer["escrows"]
                    .as_array()
                    .ok_or_else(|| eyre!("no escrows"))?;
                ensure!(
                    rows.len() == 1 && rows[0]["escrow_id"] == json!((*id)),
                    "page {page} is {}",
                    text(&answer)
                );
                match answer["next_cursor"].as_str() {
                    Some(cursor) if page + 1 < own.len() => {
                        target = format!("{ESCROWS}?limit=1&cursor={cursor}");
                    }
                    None if page + 1 == own.len() => {}
                    cursor => return Err(eyre!("page {page} goes on with {cursor:?}")),
                }
            }
        }
        Ok(())
    }

    /// Ben pays, and Ann gives him the vouchers.
    fn sell_and_release(&self) -> Result<Sale> {
        let mut sale = self.offer("a lamp for vouchers")?;
        let escrow_id = sale.escrow_id;
        self.balances(&self.voucher, &self.ann.account, VOUCHERS - IN_ESCROW)?;
        self.accept(&mut sale)?;
        self.network.refuse(
            0,
            &self.ann,
            ReleaseAssetEscrow { escrow_id },
            "only paid escrows can be released",
        )?;
        self.pay(&mut sale)?;
        self.network.refuse(
            1,
            &self.ben,
            ReleaseAssetEscrow { escrow_id },
            "only seller may release escrow",
        )?;
        self.network.refuse(
            0,
            &self.ann,
            CancelAssetEscrow { escrow_id },
            "escrow can only be cancelled before payment is marked",
        )?;
        let height = self
            .network
            .send(3, &self.ann, ReleaseAssetEscrow { escrow_id })?;
        sale.course.push("RELEASED");
        self.sees_sale(height, &self.ann, &sale, Some("SELLER"), &[])?;
        self.sees_sale(height, &self.ben, &sale, Some("BUYER"), &[])?;
        self.is_private(&sale)?;
        self.holds(VOUCHERS - IN_ESCROW, IN_ESCROW, &sale)?;
        Ok(sale)
    }

    /// Ann changes her mind before anybody takes the offer.
    fn call_a_sale_off(&self) -> Result<Sale> {
        let mut sale = self.offer("a chair for vouchers")?;
        let escrow_id = sale.escrow_id;
        self.network.refuse(
            2,
            &self.olga,
            CancelAssetEscrow { escrow_id },
            "only seller may cancel escrow",
        )?;
        let height = self
            .network
            .send(0, &self.ann, CancelAssetEscrow { escrow_id })?;
        sale.course.push("CANCELLED");
        self.sees_sale(height, &self.ann, &sale, Some("SELLER"), &[])?;
        self.is_private(&sale)?;
        self.denies(&self.ben, &sale.target(), 404, "escrow_not_found")?;
        self.network.refuse(
            1,
            &self.ben,
            AcceptAssetEscrow { escrow_id },
            "only open escrows can be accepted",
        )?;
        self.holds(VOUCHERS - IN_ESCROW, IN_ESCROW, &sale)?;
        Ok(sale)
    }

    /// A sale goes wrong, and the court splits what is in escrow.
    fn settle_a_dispute(&self) -> Result<Sale> {
        let mut sale = self.offer(DISPUTED_GOODS)?;
        let escrow_id = sale.escrow_id;
        let target = sale.target();
        let [_, complaint, judgment] = evidence();
        self.network.refuse(
            0,
            &self.ann,
            AcceptAssetEscrow { escrow_id },
            "seller cannot accept own escrow",
        )?;
        let height = self.accept(&mut sale)?;
        self.docket(height, &sale, &[])?;
        self.pay(&mut sale)?;

        let height = self.network.send(
            3,
            &self.ann,
            OpenEscrowDispute {
                escrow_id,
                evidence_hashes: vec![complaint],
            },
        )?;
        sale.course.push("DISPUTED");
        self.sees_sale(height, &self.ann, &sale, Some("SELLER"), &[])?;
        self.sees_sale(height, &self.ben, &sale, Some("BUYER"), &[])?;
        let resolve = ["RESOLVE_ESCROW_DISPUTE"];
        self.sees_sale(height, &self.judge, &sale, None, &resolve)?;
        self.docket(height, &sale, &resolve)?;
        self.denies(&self.olga, &target, 404, "escrow_not_found")?;
        for person in [&self.ann, &self.ben, &self.olga] {
            self.denies(person, DISPUTES, 403, "court_permission_required")?;
        }

        let rule = |buyer: u64, seller: u64| ResolveEscrowDispute {
            escrow_id,
            buyer_amount: buyer.into(),
            seller_amount: seller.into(),
            evidence_hashes: vec![judgment],
        };
        self.network.refuse(
            0,
            &self.ann,
            rule(0, IN_ESCROW),
            "not permitted: CanResolveEscrowDispute",
        )?;
        self.network.refuse(
            0,
            &self.judge,
            rule(FOR_BUYER, FOR_SELLER + 1),
            "court split must equal escrow amount",
        )?;
        let height = self
            .network
            .send(2, &self.judge, rule(FOR_BUYER, FOR_SELLER))?;
        sale.course.push("RESOLVED");
        self.sees_sale(height, &self.ann, &sale, Some("SELLER"), &[])?;
        self.sees_sale(height, &self.ben, &sale, Some("BUYER"), &[])?;
        self.sees_sale(height, &self.judge, &sale, None, &[])?;
        self.docket(height, &sale, &[])?;
        self.denies(&self.olga, &target, 404, "escrow_not_found")?;
        self.network.refuse(
            3,
            &self.judge,
            rule(IN_ESCROW, 0),
            "only disputed escrows can be resolved",
        )?;
        self.holds(
            VOUCHERS - 2 * IN_ESCROW + FOR_SELLER,
            IN_ESCROW + FOR_BUYER,
            &sale,
        )?;
        Ok(sale)
    }
}

/// Digests of the offer, the complaint and the judgment.
fn evidence() -> [Hash; 3] {
    ["offer", "complaint", "judgment"].map(Hash::new)
}

fn leave(person: &Person) -> UnregisterCitizen {
    UnregisterCitizen {
        owner: person.account.clone(),
    }
}

fn cast(person: &Person, amount: u64, duration_blocks: u64, direction: u8) -> CastPlainBallot {
    CastPlainBallot {
        referendum_id: REFERENDUM.to_owned(),
        owner: person.account.clone(),
        amount: amount.into(),
        duration_blocks,
        direction,
    }
}

fn raise(person: &Person, amount: u64, duration_blocks: u64) -> UpdatePlainConviction {
    UpdatePlainConviction {
        referendum_id: REFERENDUM.to_owned(),
        owner: person.account.clone(),
        amount: amount.into(),
        duration_blocks,
    }
}

#[test]
fn citizens_decide_and_a_court_rules_on_four_validators() -> Result<()> {
    let Some(town) = Town::found("civic_lifecycle")? else {
        return Ok(());
    };
    let passed = |step: &str| -> Result<()> {
        eprintln!("civic lifecycle: height {}: {step}", town.network.height()?);
        Ok(())
    };
    town.announces_itself()?;
    town.turns_away_a_newcomer()?;
    passed("the reads are announced and signed")?;
    let joined = town.join()?;
    passed("three citizens have joined")?;
    let mut question = town.propose(joined)?;
    passed("one of them asks a question")?;
    town.decide(&mut question)?;
    passed("everybody has voted, and one ballot was raised")?;
    // The court sits while the citizens can still vote.
    town.trade()?;
    passed("one sale is done, one is called off, and the court has ruled on one")?;
    town.close(&question)?;
    passed("the referendum is decided")?;
    town.leave(&question)?;
    passed("the citizens have left with their bonds")?;
    town.network.shutdown();
    Ok(())
}

/// Serve the wallet's end-to-end script when `IROHA_CIVIC_LOCALNET_DIR` names its directory.
///
/// Without that variable, play the script's part: found the network from a list of accounts, check
/// what the wallet checks before it signs, and ask for the shutdown.
#[test]
fn wallet_localnet() -> Result<()> {
    match std::env::var_os(civic_localnet::DIRECTORY_ENV) {
        Some(directory) => civic_localnet::serve(std::path::Path::new(&directory)),
        None => civic_localnet::check_itself(),
    }
}
