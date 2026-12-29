//! The registry of the multisig accounts, derived a second time.
//!
//! The converter moves every registered multisig account and the index of its signers to the
//! new account IDs. This file does the same from the old rows alone. It splits the records by
//! their lengths, with the readers of its parent, and shares no code with the converter. Both
//! results must be equal byte for byte before the four validators sign.
//!
//! Both sides get the new account IDs from the same function of the data model. The program
//! `registry.py` in the notes of the cut derives them without it, on the captured States.
use super::{DAMAGED, HEADER, Result, Rows, exactly, list, new_account, payload, record, split};
use iroha_crypto::{Algorithm, Hash};
use iroha_data_model::account::commitment::AccountIdBytes;
use std::collections::{BTreeMap, BTreeSet};

const ACCOUNT: &str = "multisig/account/";
const SIGNER: &str = "multisig/signatory/";
/// Magic, schema and compression of a frame. Both lines use the same record types.
const TYPE: usize = 23;
const MERGED: &str = "two old multisig names give one new name";

/// One signer: its new ID, and its accounts as the old and the new index name them.
struct Signer {
    id: AccountIdBytes,
    old: BTreeSet<Vec<u8>>,
    new: BTreeSet<Vec<u8>>,
}

/// A record of the same type as `old` with another payload.
fn again(old: &[u8], payload: &[u8]) -> Result<Vec<u8>> {
    let mut row = old.get(..TYPE).ok_or(DAMAGED)?.to_vec();
    row.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    row.extend_from_slice(&norito::crc64_fallback(payload).to_le_bytes());
    row.push(2);
    row.extend_from_slice(payload);
    Ok(row)
}

/// A new account ID as a field: its length in eight bytes, then its bytes.
fn field(id: &AccountIdBytes) -> Vec<u8> {
    let bytes = id.as_bytes();
    let mut field = (bytes.len() as u64).to_le_bytes().to_vec();
    field.extend_from_slice(bytes);
    field
}

/// A set: the number of its entries, then each entry after its length.
fn set(entries: &BTreeSet<Vec<u8>>) -> Vec<u8> {
    let parts: Vec<_> = entries.iter().map(Vec::as_slice).collect();
    let mut bytes = (parts.len() as u64).to_le_bytes().to_vec();
    bytes.extend_from_slice(&record(&parts));
    bytes
}

/// The policy inside the bytes of an old account.
struct Policy<'a> {
    threshold: &'a [u8],
    signers: Vec<Member<'a>>,
}

/// One signer of an old account: its old bytes, its new ID and its weight.
struct Member<'a> {
    old: Vec<u8>,
    id: AccountIdBytes,
    weight: &'a [u8],
}

fn policy(owner: &[u8]) -> Result<Policy<'_>> {
    let policy = owner.strip_prefix(&1_u32.to_le_bytes()).ok_or(DAMAGED)?;
    let [policy] = exactly(policy)?;
    let [_, threshold, members] = exactly(policy)?;
    let mut signers = Vec::new();
    for member in list(members)? {
        let [key, weight] = exactly(member)?;
        let mut wire = Vec::new();
        for byte in list(key)? {
            let [byte] = byte else {
                return Err(DAMAGED.into());
            };
            wire.push(*byte);
        }
        let (&tag, bytes) = wire.split_first().ok_or(DAMAGED)?;
        let algorithm = Algorithm::try_from(tag).map_err(|()| DAMAGED)?;
        let id = AccountIdBytes::single_key(algorithm, bytes)
            .map_err(|_| "a signer of an old multisig account has no valid key")?;
        // The old release wrote a signer as variant 0 with the key.
        let mut old = 0_u32.to_le_bytes().to_vec();
        old.extend_from_slice(&record(&[key]));
        signers.push(Member { old, id, weight });
    }
    Ok(Policy { threshold, signers })
}

/// The new record drops the stored copy of the policy, so the copy must say what the account
/// itself says: the same quorum, and the same weight for the same signers.
fn repeats(policy: &Policy<'_>, quorum: &[u8], signatories: &[u8]) -> Result<bool> {
    let (count, entries) = signatories.split_first_chunk::<8>().ok_or(DAMAGED)?;
    // A map writes each key and each value as a part of its own.
    let entries = split(entries)?;
    let (pairs, rest) = entries.as_chunks::<2>();
    let stored: BTreeMap<_, _> = pairs
        .iter()
        .map(|[signer, weight]| (*signer, u16::from(weight.first().copied().unwrap_or(0))))
        .collect();
    let mut own = BTreeMap::new();
    for signer in &policy.signers {
        let weight: [u8; 2] = signer.weight.try_into().map_err(|_| DAMAGED)?;
        own.insert(signer.old.as_slice(), u16::from_le_bytes(weight));
    }
    Ok(rest.is_empty()
        && pairs.len() as u64 == u64::from_le_bytes(*count)
        && pairs.iter().all(|[_, weight]| weight.len() == 1)
        && quorum == policy.threshold
        && stored == own)
}

/// The registry rows that the converted State must hold.
fn derive(source: &Rows) -> Result<Rows> {
    let mut rows = Rows::new();
    let mut index = BTreeMap::<String, Signer>::new();
    for (path, raw) in source {
        if !path.starts_with(ACCOUNT) {
            continue;
        }
        let [owner, home, stored] = exactly(payload("MultisigAccountState", raw)?)?;
        let [signatories, quorum, limit] = exactly(stored)?;
        let own = policy(owner)?;
        if !repeats(&own, quorum, signatories)? {
            return Err(
                "an old multisig registration names another policy than its account".into(),
            );
        }
        if *path != format!("{ACCOUNT}{}", Hash::new(owner)) {
            return Err("an old multisig account is registered under another name".into());
        }
        let account = field(&new_account(owner)?);
        let row = again(raw, &record(&[&account, home, limit]))?;
        if rows
            .insert(format!("{ACCOUNT}{}", Hash::new(&account)), row)
            .is_some()
        {
            return Err(MERGED.into());
        }
        for member in own.signers {
            let signer = index
                .entry(format!("{SIGNER}{}", Hash::new(&member.old)))
                .or_insert_with(|| Signer {
                    id: member.id,
                    old: BTreeSet::new(),
                    new: BTreeSet::new(),
                });
            signer.old.insert(owner.to_vec());
            signer.new.insert(account.clone());
        }
    }
    let found = source.keys().filter(|path| path.starts_with(SIGNER));
    if !found.eq(index.keys()) {
        return Err("the old signer index does not name exactly the registered signers".into());
    }
    for (path, signer) in index {
        let raw = source.get(&path).ok_or(DAMAGED)?;
        let body = raw.get(HEADER..).ok_or(DAMAGED)?;
        let accounts: BTreeSet<_> = list(body)?.into_iter().map(<[u8]>::to_vec).collect();
        if again(raw, body)? != *raw || accounts != signer.old {
            return Err(format!("the old signer index names other accounts: {path}").into());
        }
        let row = again(raw, &set(&signer.new))?;
        if rows
            .insert(format!("{SIGNER}{}", Hash::new(field(&signer.id))), row)
            .is_some()
        {
            return Err(MERGED.into());
        }
    }
    Ok(rows)
}

/// Require that the converted State registers exactly the accounts and signers of the old one.
pub(in crate::migration::commission) fn verify(source: &Rows, converted: &Rows) -> Result<()> {
    let found: Rows = converted
        .iter()
        .filter(|(path, _)| path.starts_with(ACCOUNT) || path.starts_with(SIGNER))
        .map(|(path, row)| (path.clone(), row.clone()))
        .collect();
    if found != derive(source)? {
        return Err(
            "the converter and the migration verifier derive different multisig registrations"
                .into(),
        );
    }
    Ok(())
}

/// Synthetic registrations. The rows of both lines come from typed records.
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{HashOf, KeyPair};
    use iroha_data_model::account::{AccountController, AccountId, MultisigMember, MultisigPolicy};
    use iroha_model_base::domain::DomainId;
    use std::num::{NonZeroU16, NonZeroU64};

    #[derive(norito::Encode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigSpec")]
    struct OldSpec {
        signatories: BTreeMap<AccountController, u8>,
        quorum: NonZeroU16,
        transaction_ttl_ms: NonZeroU64,
    }

    #[derive(norito::Encode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigAccountState")]
    struct OldAccount {
        account_id: AccountController,
        home_domain: Option<DomainId>,
        spec: OldSpec,
    }

    #[derive(norito::Encode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigAccountState")]
    struct NewAccount {
        account_id: AccountId,
        home_domain: Option<DomainId>,
        transaction_ttl_ms: NonZeroU64,
    }

    fn put<K, V>(rows: &mut Rows, root: &str, key: &K, value: &V)
    where
        K: norito::codec::Encode,
        V: norito::NoritoSerialize,
    {
        let key = HashOf::try_new(key).unwrap();
        rows.insert(format!("{root}{key}"), norito::to_bytes(value).unwrap());
    }

    /// One account for each pair of seeds, in the rows of both lines. A signer may repeat.
    fn both(accounts: &[[u8; 2]]) -> [Rows; 2] {
        let [mut old, mut new] = [Rows::new(), Rows::new()];
        let mut old_index = BTreeMap::<AccountController, BTreeSet<AccountController>>::new();
        let mut new_index = BTreeMap::<AccountId, BTreeSet<AccountId>>::new();
        for (at, seeds) in accounts.iter().enumerate() {
            let keys = seeds.map(|seed| {
                let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
                pair.public_key().clone()
            });
            let members = keys
                .iter()
                .map(|key| MultisigMember::new(key.clone(), 1).unwrap())
                .collect();
            let owner = AccountController::multisig(MultisigPolicy::new(2, members).unwrap());
            let id = owner.account_id().unwrap();
            let home = (at == 0).then(|| DomainId::try_new("registry", "universal").unwrap());
            let limit = NonZeroU64::new(850 + at as u64).unwrap();
            let signatories: BTreeMap<_, _> = keys
                .into_iter()
                .map(|key| (AccountController::single(key), 1))
                .collect();
            for signer in signatories.keys() {
                old_index
                    .entry(signer.clone())
                    .or_default()
                    .insert(owner.clone());
                new_index
                    .entry(signer.account_id().unwrap())
                    .or_default()
                    .insert(id.clone());
            }
            let spec = OldSpec {
                signatories,
                quorum: NonZeroU16::new(2).unwrap(),
                transaction_ttl_ms: limit,
            };
            let record = OldAccount {
                account_id: owner.clone(),
                home_domain: home.clone(),
                spec,
            };
            put(&mut old, ACCOUNT, &owner, &record);
            let record = NewAccount {
                account_id: id.clone(),
                home_domain: home,
                transaction_ttl_ms: limit,
            };
            put(&mut new, ACCOUNT, &id, &record);
        }
        for (signer, accounts) in &old_index {
            // Only the bytes of the entries count here, not the name of their set.
            let accounts: BTreeSet<_> = accounts
                .iter()
                .map(norito::codec::encode_adaptive)
                .collect();
            let header = norito::to_bytes(&BTreeSet::<AccountId>::new()).unwrap();
            let row = again(&header, &set(&accounts)).unwrap();
            old.insert(format!("{SIGNER}{}", HashOf::try_new(signer).unwrap()), row);
        }
        for (signer, accounts) in &new_index {
            put(&mut new, SIGNER, signer, accounts);
        }
        [old, new]
    }

    #[test]
    fn the_second_reader_derives_the_registry_of_the_typed_records() {
        // Two accounts share a signer, so one index row names two accounts.
        let [old, new] = both(&[[1, 2], [2, 3]]);
        assert_eq!((old.len(), new.len()), (5, 5));
        assert_eq!(derive(&old).unwrap(), new);
        let mut whole = new;
        whole.insert("multisig/reservation/a".to_owned(), vec![1]);
        verify(&old, &whole).unwrap();
    }

    #[test]
    fn any_other_registration_in_the_converted_state_is_refused() {
        let [old, new] = both(&[[1, 2], [2, 3]]);
        let [_, more] = both(&[[1, 2], [2, 3], [4, 5]]);
        assert!(verify(&old, &more).is_err());
        for path in new.keys() {
            let mut rows = new.clone();
            rows.remove(path);
            assert!(verify(&old, &rows).is_err(), "{path}");
            // The last byte lies in the time limit of an account and in the ID of a signer's
            // account. A valid checksum does not help.
            let mut rows = new.clone();
            let row = rows.get_mut(path).unwrap();
            let mut body = row[HEADER..].to_vec();
            *body.last_mut().unwrap() ^= 1;
            *row = again(row, &body).unwrap();
            assert!(verify(&old, &rows).is_err(), "{path}");
        }
    }

    /// The new record of one account with another home domain or another time limit. All other
    /// bytes stay, the frame is valid, and the other values are real ones of another account.
    #[test]
    fn a_wrong_home_domain_or_time_limit_in_the_converted_state_is_refused() {
        let [old, new] = both(&[[1, 2], [2, 3]]);
        let paths: Vec<_> = new
            .keys()
            .filter(|path| path.starts_with(ACCOUNT))
            .collect();
        let part = |path: &String| -> [Vec<u8>; 3] {
            exactly::<3>(payload("MultisigAccountState", &new[path]).unwrap())
                .unwrap()
                .map(<[u8]>::to_vec)
        };
        let [first, second] = [paths[0], paths[1]];
        let (own, other) = (part(first), part(second));
        assert!(own[1] != other[1] && own[2] != other[2]);
        let with = |home: &[u8], limit: &[u8]| {
            let mut rows = new.clone();
            let row = rows.get_mut(first).unwrap();
            *row = again(row, &record(&[&own[0], home, limit])).unwrap();
            verify(&old, &rows)
        };
        with(&own[1], &own[2]).unwrap();
        assert!(with(&other[1], &own[2]).is_err());
        assert!(with(&own[1], &other[2]).is_err());
    }

    /// The converted record does not repeat quorum and weights, so a difference must stop here.
    #[test]
    fn an_old_registration_with_another_policy_than_its_account_is_refused() {
        let [old, _] = both(&[[1, 2], [2, 3]]);
        derive(&old).unwrap();
        let path = old.keys().find(|path| path.starts_with(ACCOUNT)).unwrap();
        let raw = &old[path];
        let [owner, home, stored] = exactly(payload("MultisigAccountState", raw).unwrap()).unwrap();
        let [signatories, quorum, limit] = exactly(stored).unwrap();
        let with = |signatories: &[u8], quorum: &[u8]| {
            let mut rows = old.clone();
            let stored = record(&[signatories, quorum, limit]);
            let row = again(raw, &record(&[owner, home, &stored])).unwrap();
            rows.insert(path.clone(), row);
            derive(&rows)
        };
        with(signatories, quorum).unwrap();
        let refused = |signatories: &[u8], quorum: &[u8]| {
            let text = with(signatories, quorum).unwrap_err().to_string();
            assert!(text.contains("another policy"), "{text}");
        };
        refused(signatories, &1_u16.to_le_bytes());
        // The last byte is the weight of the last signer.
        let mut heavier = signatories.to_vec();
        *heavier.last_mut().unwrap() += 1;
        refused(&heavier, quorum);
        let entries = split(&signatories[8..]).unwrap();
        let one = [&1_u64.to_le_bytes()[..], &record(&entries[..2])].concat();
        refused(&one, quorum);
    }

    #[test]
    fn an_old_index_that_does_not_fit_the_accounts_is_refused() {
        let [old, _] = both(&[[1, 2], [2, 3]]);
        for path in old.keys() {
            let mut rows = old.clone();
            rows.remove(path);
            assert!(derive(&rows).is_err(), "{path}");
            // Length, checksum, flags and content. A wrong type in an index row is carried over,
            // and then the comparison with the converter's typed row refuses it.
            for at in [23, 31, 39, HEADER + 9] {
                let mut rows = old.clone();
                rows.get_mut(path).unwrap()[at] ^= 1;
                assert!(derive(&rows).is_err(), "{path} {at}");
            }
        }
    }

    /// `TAIRA_REAL_STATE` is the folder with one file for each member of the State.
    #[test]
    #[ignore = "needs TAIRA_REAL_STATE"]
    fn the_captured_state_registers_the_known_accounts_and_signers() {
        use super::super::{Digest, Sha256, current};
        let folder = std::env::var("TAIRA_REAL_STATE").expect("set TAIRA_REAL_STATE");
        let path = std::path::Path::new(&folder).join("world.smart_contract_state.json");
        let rows = derive(&current(&std::fs::read_to_string(path).unwrap()).unwrap()).unwrap();
        let count = |root| rows.keys().filter(|path| path.starts_with(root)).count();
        assert_eq!((count(ACCOUNT), count(SIGNER)), (41, 68));
        let listed: Vec<_> = rows
            .iter()
            .map(|(path, row)| format!(r#"["{path}","{}"]"#, hex::encode(row)))
            .collect();
        assert_eq!(
            hex::encode(Sha256::digest(format!("[{}]", listed.join(",")))),
            "5fc77e8fffc9bab5fb00e3f193e6da85c41cce8de80054d56538179fa43e0472"
        );
    }
}
