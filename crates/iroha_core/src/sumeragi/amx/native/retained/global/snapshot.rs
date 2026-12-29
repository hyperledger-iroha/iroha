//! Stream current and undo generations into immutable Global AMX graphs.
//! Fund each array before its first element. The nested buffers and their
//! charges move into the retained graph without a second payload copy.

mod space;

use super::*;
use crate::state::deserialize::StateRestoreError as Failure;
use iroha_allocation::{AllocationCharge, ChargedBuffer};
use iroha_data_model::sumeragi_amx::{MAX_AMX_DATASPACES, MAX_AMX_PARTICIPANTS, MAX_AMX_PENDING};
use norito::json::{JsonDeserialize, JsonObjectKeyOwned as _, Parser};
use space::space;

type Ledger = ChargedBuffer<AllocationCharge>;

fn invalid() -> json::Error {
    json::Error::Message("unknown, repeated or noncanonical Global AMX field".into())
}

fn next_key<'a>(map: &mut json::MapVisitor<'a, '_>) -> Result<Option<&'a str>, json::Error> {
    match map.next_key_with_buffer(|_| -> Result<[u8; 0], json::Error> { Err(invalid()) })? {
        Some(json::KeyRef::Borrowed(key)) => Ok(Some(key)),
        Some(json::KeyRef::Owned(_)) => Err(invalid()),
        None => Ok(None),
    }
}

fn required<T>(value: Option<T>, key: &'static str) -> Result<T, json::Error> {
    value.ok_or_else(|| json::Error::missing_field(key))
}

// Use Norito's string and hex decoders with a fixed destination. The enclosing
// cell's canonical comparison checks the original spelling of each field.
fn digest(parser: &mut Parser<'_>) -> Result<[u8; 32], json::Error> {
    let text =
        parser.parse_string_with_buffer(|n| (n == 64).then_some([0u8; 64]).ok_or_else(invalid))?;
    <[u8; 32]>::from_json_key_text(std::str::from_utf8(&text).map_err(|_| invalid())?)
}

// Closed fields own no backing storage. Bound the model decoders' temporary
// strings and byte sequences before parsing. The longest string is a checked
// NetworkId literal and the largest sequence is a 32-byte authorization digest.
const NETWORK_BYTES: usize = "hash:".len() + 2 * iroha_crypto::Hash::LENGTH + "#".len() + 4;
fn fixed<T: JsonDeserialize + Copy>(parser: &mut Parser<'_>) -> Result<T, json::Error> {
    let mut lookahead = *parser;
    let raw = lookahead.raw_value_slice()?;
    let n = raw.len();
    let limits =
        json::JsonPreflightLimits::new(n, n, NETWORK_BYTES + 2, NETWORK_BYTES, n, 32, n, n, n, n);
    json::preflight_slice(raw.as_bytes(), limits).map_err(|_| invalid())?;
    T::json_deserialize(parser)
}

fn destination<T>(
    count: usize,
    limit: usize,
    budget: &AllocationBudget,
) -> Result<ChargedBuffer<T>, Failure> {
    if count > limit {
        return Err(json::Error::Message("Global AMX array exceeds protocol limit".into()).into());
    }
    let bytes = std::alloc::Layout::array::<T>(count)
        .map_err(|_| Failure::NativeAmx(AllocationRefusal::DemandOverflow.into()))?
        .size();
    // Physical backing cannot replace the codec's inherited logical allowance.
    norito::core::reserve_decode_allocation(bytes).map_err(json::Error::from_decode_resource)?;
    ChargedBuffer::new(count, budget).map_err(|e| Failure::NativeAmx(e.into()))
}

fn array<T>(
    parser: &mut Parser<'_>,
    budget: &AllocationBudget,
    limit: usize,
    parse: impl FnMut(&mut Parser<'_>) -> Result<T, Failure>,
) -> Result<ChargedBuffer<T>, Failure> {
    parser.parse_array_with(
        |count| destination(count, limit, budget),
        parse,
        |values, value| values.push_reserved(value),
    )
}

// Payloads must retire before their corresponding ledgers on every failure.
struct Rows<T> {
    rows: ChargedBuffer<T>,
    ledgers: ChargedBuffer<Ledger>,
}

impl<T> Rows<T> {
    fn parse(
        parser: &mut Parser<'_>,
        budget: &AllocationBudget,
        limit: usize,
        decode: impl Fn(&mut Parser<'_>, &AllocationBudget) -> Result<(T, Ledger), Failure>,
    ) -> Result<Self, Failure> {
        parser.parse_array_with(
            |count| {
                let rows = destination(count, limit, budget)?;
                let ledgers =
                    ChargedBuffer::new(count, budget).map_err(|e| Failure::NativeAmx(e.into()))?;
                Ok(Self { rows, ledgers })
            },
            |parser| decode(parser, budget),
            |out, (row, ledger)| {
                out.rows.push_reserved(row);
                out.ledgers.push_reserved(ledger);
            },
        )
    }

    fn charge_count(&self) -> Result<usize, GraphError> {
        self.ledgers
            .as_slice()
            .iter()
            .try_fold(1usize, |total, ledger| {
                total
                    .checked_add(ledger.as_slice().len())
                    .ok_or_else(|| AllocationRefusal::DemandOverflow.into())
            })
    }

    fn donate(mut self, owner: &mut Construction) -> Result<Vec<T>, GraphError> {
        while let Some(mut ledger) = self.ledgers.pop() {
            while let Some(charge) = ledger.pop() {
                owner.retain(charge)?;
            }
        }
        owner.vector(self.rows)
    }
}

fn begin(
    parser: &mut Parser<'_>,
    budget: &AllocationBudget,
    owner: &mut Construction,
) -> Result<AmxBeginV1, Failure> {
    let mut tx = None;
    let mut participants = None;
    let mut deadline = None;
    let mut expires_at_ms = None;
    let mut map = json::MapVisitor::new(parser)?;
    while let Some(key) = next_key(&mut map)? {
        match key {
            "tx" if tx.is_none() => tx = Some(map.parse_value_with_parser(digest)?),
            "participants" if participants.is_none() => {
                participants = Some(map.parse_value_with_parser_typed(|parser| {
                    array(parser, budget, MAX_AMX_PARTICIPANTS, |parser| {
                        Ok(DataSpaceId::json_deserialize(parser)?)
                    })
                })?);
            }
            "deadline" if deadline.is_none() => deadline = Some(map.parse_value()?),
            "expires_at_ms" if expires_at_ms.is_none() => expires_at_ms = Some(map.parse_value()?),
            _ => return Err(invalid().into()),
        }
    }
    map.finish()?;
    let value = AmxBeginV1 {
        tx: required(tx, "tx")?,
        participants: owner
            .vector(required(participants, "participants")?)
            .map_err(Failure::NativeAmx)?,
        deadline: required(deadline, "deadline")?,
        expires_at_ms: required(expires_at_ms, "expires_at_ms")?,
    };
    value
        .validate()
        .map_err(|error| json::Error::Message(error.to_string()))?;
    Ok(value)
}

fn vote(parser: &mut Parser<'_>) -> Result<AmxYesV1, Failure> {
    let mut participant = None;
    let mut effects_hash = None;
    let mut map = json::MapVisitor::new(parser)?;
    while let Some(key) = next_key(&mut map)? {
        match key {
            "participant" if participant.is_none() => participant = Some(map.parse_value()?),
            "effects_hash" if effects_hash.is_none() => {
                effects_hash = Some(map.parse_value_with_parser(digest)?)
            }
            _ => return Err(invalid().into()),
        }
    }
    map.finish()?;
    Ok(AmxYesV1 {
        participant: required(participant, "participant")?,
        effects_hash: required(effects_hash, "effects_hash")?,
    })
}

fn transaction(
    parser: &mut Parser<'_>,
    budget: &AllocationBudget,
) -> Result<(AmxGlobalEntryV1, Ledger), Failure> {
    // Both arrays contribute one ledger entry, including an empty vote set.
    let mut owner = Construction::new_with_control(
        Demand {
            bytes: 0,
            charges: 2,
        },
        budget,
        0,
    )
    .map_err(Failure::NativeAmx)?;
    let mut request = None;
    let mut begun_at = None;
    let mut begun_time_ms = None;
    let mut original_cadence_ms = None;
    let mut yes = None;
    let mut decided = None;
    let mut map = json::MapVisitor::new(parser)?;
    while let Some(key) = next_key(&mut map)? {
        match key {
            "begin" if request.is_none() => {
                request =
                    Some(map.parse_value_with_parser_typed(|parser| {
                        begin(parser, budget, &mut owner)
                    })?)
            }
            "begun_at" if begun_at.is_none() => begun_at = Some(map.parse_value()?),
            "begun_time_ms" if begun_time_ms.is_none() => begun_time_ms = Some(map.parse_value()?),
            "original_cadence_ms" if original_cadence_ms.is_none() => {
                original_cadence_ms = Some(map.parse_value()?)
            }
            "yes" if yes.is_none() => {
                yes = Some(map.parse_value_with_parser_typed(|parser| {
                    array(parser, budget, MAX_AMX_PARTICIPANTS, vote)
                })?);
            }
            "decided" if decided.is_none() => {
                decided = Some(map.parse_value_with_parser(fixed::<Option<AmxDecidedV1>>)?)
            }
            _ => return Err(invalid().into()),
        }
    }
    map.finish()?;
    let begin = required(request, "begin")?;
    let yes = required(yes, "yes")?;
    if yes.as_slice().len() > begin.participants.len() {
        return Err(json::Error::Message("more AMX votes than participants".into()).into());
    }
    let value = AmxGlobalEntryV1 {
        begin,
        begun_at: required(begun_at, "begun_at")?,
        begun_time_ms: required(begun_time_ms, "begun_time_ms")?,
        original_cadence_ms: required(original_cadence_ms, "original_cadence_ms")?,
        yes: owner.vector(yes).map_err(Failure::NativeAmx)?,
        decided: required(decided, "decided")?,
    };
    Ok((value, owner.charges.take().expect("funded entry ledger")))
}

impl RetainedGlobalAmx {
    /// Decode one current or predecessor generation without a second complete graph.
    pub(crate) fn decode_snapshot(
        parser: &mut Parser<'_>,
        budget: &AllocationBudget,
    ) -> Result<Self, Failure> {
        let mut spaces = None;
        let mut transactions = None;
        let mut map = json::MapVisitor::new(parser)?;
        while let Some(key) = next_key(&mut map)? {
            match key {
                "dataspaces" if spaces.is_none() => {
                    spaces = Some(map.parse_value_with_parser_typed(|parser| {
                        Rows::parse(parser, budget, MAX_AMX_DATASPACES, space)
                    })?);
                }
                "transactions" if transactions.is_none() => {
                    transactions = Some(map.parse_value_with_parser_typed(|parser| {
                        Rows::parse(parser, budget, MAX_AMX_PENDING, transaction)
                    })?);
                }
                _ => return Err(invalid().into()),
            }
        }
        map.finish()?;
        let spaces = required(spaces, "dataspaces")?;
        let transactions = required(transactions, "transactions")?;
        if spaces.rows.as_slice().is_empty() && transactions.rows.as_slice().is_empty() {
            return Ok(Self::default());
        }
        // Fund the final ledger and shared header while the row ledgers are still live.
        // The actual row tables, committees, keys and vote buffers move unchanged.
        let charges = spaces
            .charge_count()
            .map_err(Failure::NativeAmx)?
            .checked_add(transactions.charge_count().map_err(Failure::NativeAmx)?)
            .ok_or_else(|| Failure::NativeAmx(AllocationRefusal::DemandOverflow.into()))?;
        let mut owner = Construction::new_with_control(
            Demand { bytes: 0, charges },
            budget,
            Owner::allocation_layout().size(),
        )
        .map_err(Failure::NativeAmx)?;
        let value = SumeragiAmxState {
            dataspaces: spaces.donate(&mut owner).map_err(Failure::NativeAmx)?,
            transactions: transactions
                .donate(&mut owner)
                .map_err(Failure::NativeAmx)?,
        };
        let retained = Self::finish(value, owner, budget).map_err(Failure::NativeAmx)?;
        retained.validate().map_err(|error| {
            if let Some(original) = crate::sumeragi::amx::classified_decode_refusal(&error) {
                Failure::NativeAmx(GraphError::Codec(original))
            } else {
                Failure::Serialization(json::Error::InvalidField {
                    field: "world.sumeragi_amx".into(),
                    message: error.to_string(),
                })
            }
        })?;
        Ok(retained)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_amx::AmxOutcomeV1;

    #[test]
    fn amx_snapshot_transaction_refuses_before_decode_and_retries_at_exact_cost() {
        let entry = AmxGlobalEntryV1 {
            begin: AmxBeginV1 {
                tx: [0xab; 32],
                participants: vec![DataSpaceId::new(1), DataSpaceId::new(2)],
                deadline: 7,
                expires_at_ms: 10_000,
            },
            begun_at: 1,
            begun_time_ms: 4_000,
            original_cadence_ms: 1_000,
            yes: vec![AmxYesV1 {
                participant: DataSpaceId::new(1),
                effects_hash: [0xcd; 32],
            }],
            decided: Some(AmxDecidedV1 {
                outcome: AmxOutcomeV1::Abort,
                height: 4,
                time_ms: 7_000,
            }),
        };
        let raw = json::to_json(&entry).unwrap();
        let bytes = 2 * size_of::<AllocationCharge>()
            + 2 * size_of::<DataSpaceId>()
            + size_of::<AmxYesV1>();
        let budget = AllocationBudget::new(bytes - 1);
        assert!(matches!(
            transaction(&mut Parser::new(&raw), &budget),
            Err(Failure::NativeAmx(GraphError::Admission(_)))
        ));
        assert_eq!(budget.reserved_bytes(), 0);
        budget.set_limit_bytes(bytes);
        let mut parser = Parser::new(&raw);
        let (restored, ledger) = transaction(&mut parser, &budget).unwrap();
        parser.finish_document().unwrap();
        assert_eq!(entry, restored);
        assert_eq!(budget.reserved_bytes(), bytes);
        drop(restored);
        drop(ledger);
        assert_eq!(budget.reserved_bytes(), 0);

        let mut empty = entry.clone();
        empty.yes.clear();
        empty.decided = None;
        let original = json::to_json(&empty).unwrap();
        let (restored, ledger) = transaction(&mut Parser::new(&original), &budget).unwrap();
        assert_eq!(empty, restored);
        assert_eq!(ledger.as_slice().len(), 2);
        drop(restored);
        drop(ledger);
        let mut excessive = entry.clone();
        excessive.begin.participants = (0..=MAX_AMX_PARTICIPANTS)
            .map(|i| DataSpaceId::new(i as u64))
            .collect();
        for bad in [
            json::to_json(&excessive).unwrap(),
            raw.replace("\"begun_at\":", "\"begun_at\":1,\"begun_at\":"),
            raw.replace("\"effects_hash\":", "\"other\":"),
            raw.replace(&"ab".repeat(32), "12"),
            original.replace(",\"decided\":null", ""),
        ] {
            assert_ne!(bad, raw);
            assert_ne!(bad, original);
            assert!(matches!(
                transaction(&mut Parser::new(&bad), &budget),
                Err(Failure::Serialization(_))
            ));
            assert_eq!(budget.reserved_bytes(), 0);
        }
        let mut visited = false;
        let result = array(&mut Parser::new("[0,1]"), &budget, 1, |_| {
            visited = true;
            Ok(1u8)
        });
        assert!(matches!(result, Err(Failure::Serialization(_))));
        assert!(!visited);
        assert_eq!(budget.reserved_bytes(), 0);
    }
}
