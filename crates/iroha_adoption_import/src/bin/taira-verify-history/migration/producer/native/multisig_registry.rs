//! Offline projection of registered multisig policies and their reverse
//! indices. The caller authenticates both original store images and excludes
//! touched rows. Proposal occurrences, decisions and approvals remain separate.
use std::{
    collections::{BTreeMap, BTreeSet},
    num::{NonZeroU16, NonZeroU64},
};

use super::TAIRA_DISCRIMINANT;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::HashOf;
use iroha_data_model::account::{AccountController, AccountId, address::ChainDiscriminantGuard};
use iroha_model_base::{domain::DomainId, state_path::StatePath};

type Records = BTreeMap<StatePath, Vec<u8>>;
type Addresses = BTreeMap<String, String>;
type Checked<T> = Result<T, u32>;

const ACCOUNT: &str = "multisig/account/";
const SIGNATORY: &str = "multisig/signatory/";

// At a7a1655746f7 the predecessor's AccountId encoded and sorted exactly
// like its controller. In an outer BTreeSet its schema name also matters.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::model::AccountId")]
struct Embedded(AccountController);

impl norito::SerializePayload for Embedded {
    fn serialize(&self, w: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::SerializePayload::serialize(&self.0, w)
    }
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigSpec")]
struct RetiredSpec {
    signatories: BTreeMap<AccountController, u8>,
    quorum: NonZeroU16,
    transaction_ttl_ms: NonZeroU64,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigAccountState")]
struct RetiredRegistration {
    account_id: AccountController,
    home_domain: Option<DomainId>,
    spec: RetiredSpec,
}

// Mirror iroha_executor_data_model::isi::multisig::MultisigAccountState.
// The native policy lives only in the authenticated controller table.
#[derive(PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigAccountState")]
struct Registration {
    account_id: AccountId,
    home_domain: Option<DomainId>,
    transaction_ttl_ms: NonZeroU64,
}

fn mapped(c: &AccountController, addresses: &Addresses) -> Checked<AccountId> {
    let original = predecessor_id_bytes(c).map_err(|_| 1131u32)?;
    let literal = retired_literal(&original, TAIRA_DISCRIMINANT).map_err(|_| 1131u32)?;
    let id = c.account_id().map_err(|_| 1132u32)?;
    let native = id.canonical_i105().map_err(|_| 1132u32)?;
    if addresses.get(&literal) != Some(&native) {
        return Err(1133);
    }
    Ok(id)
}

fn path(prefix: &str, value: &impl norito::codec::Encode) -> Checked<StatePath> {
    let key = HashOf::try_new(value).map_err(|_| 1134u32)?;
    format!("{prefix}{key}").parse().map_err(|_| 1134)
}

fn stage(
    original: &Records,
    replacements: &mut Records,
    key: StatePath,
    bytes: Vec<u8>,
) -> Checked<()> {
    if original.contains_key(&key) || replacements.insert(key, bytes).is_some() {
        return Err(1135);
    }
    Ok(())
}

/// Convert every registered policy and its reverse index. The source rows give the number of
/// both: each account row must decode, and each signer must have exactly one index row.
pub(super) fn convert(records: &mut Records, addresses: &Addresses) -> Checked<()> {
    let count = |prefix| {
        records
            .keys()
            .filter(|key| key.as_ref().starts_with(prefix))
            .count()
    };
    let (accounts, members) = (count(ACCOUNT), count(SIGNATORY));
    project(records, addresses, accounts, members)
}

fn project(
    records: &mut Records,
    addresses: &Addresses,
    accounts: usize,
    members: usize,
) -> Checked<()> {
    let _scope = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut staged = Records::new();
    let mut reverse = BTreeMap::<AccountController, BTreeSet<Embedded>>::new();
    let mut native = BTreeMap::<AccountId, BTreeSet<AccountId>>::new();
    let mut found = 0;
    for (key, bytes) in records.iter() {
        if key.as_ref().starts_with(SIGNATORY) {
            found += 1;
            continue;
        }
        if !key.as_ref().starts_with(ACCOUNT) {
            continue;
        }
        if staged.len() >= accounts || bytes.len() > (1 << 20) {
            return Err(1136);
        }
        let old: RetiredRegistration = norito::decode_from_bytes(bytes).map_err(|_| 1137u32)?;
        if norito::to_bytes(&old).map_err(|_| 1137u32)? != *bytes
            || path(ACCOUNT, &old.account_id)? != *key
        {
            return Err(1138);
        }
        let policy = old.account_id.multisig_policy().ok_or(1139u32)?;
        if policy.threshold() != old.spec.quorum.get()
            || policy.members().len() != old.spec.signatories.len()
        {
            return Err(1140);
        }
        let id = mapped(&old.account_id, addresses)?;
        for member in policy.members() {
            let c = AccountController::single(member.public_key().clone());
            if old.spec.signatories.get(&c).copied().map(u16::from) != Some(member.weight()) {
                return Err(1141);
            }
            let signatory = mapped(&c, addresses)?;
            if !reverse
                .entry(c)
                .or_default()
                .insert(Embedded(old.account_id.clone()))
                || !native
                    .entry(signatory.subject_id())
                    .or_default()
                    .insert(id.clone())
            {
                return Err(1142);
            }
        }
        let new_key = path(ACCOUNT, &id)?;
        let new = Registration {
            account_id: id,
            home_domain: old.home_domain,
            transaction_ttl_ms: old.spec.transaction_ttl_ms,
        };
        let bytes = norito::to_bytes(&new).map_err(|_| 1143u32)?;
        if norito::decode_from_bytes::<Registration>(&bytes).map_err(|_| 1143u32)? != new {
            return Err(1143);
        }
        stage(records, &mut staged, new_key, bytes)?;
    }
    if staged.len() != accounts
        || found != members
        || reverse.len() != members
        || native.len() != members
    {
        return Err(1144);
    }
    // Rebuild the *complete* old index. Comparing its canonical frames
    // authenticates the exact reverse edges without trusting input order.
    for (member, memberships) in reverse {
        let old_key = path(SIGNATORY, &member)?;
        let expected = norito::to_bytes(&memberships).map_err(|_| 1145u32)?;
        if records.get(&old_key) != Some(&expected) {
            return Err(1146);
        }
    }
    for (member, memberships) in native {
        let bytes = norito::to_bytes(&memberships).map_err(|_| 1147u32)?;
        if norito::decode_from_bytes::<BTreeSet<AccountId>>(&bytes).map_err(|_| 1147u32)?
            != memberships
        {
            return Err(1147);
        }
        stage(records, &mut staged, path(SIGNATORY, &member)?, bytes)?;
    }
    // No mutation until all source rows, bindings and readbacks agree.
    records.retain(|k, _| !k.as_ref().starts_with(ACCOUNT) && !k.as_ref().starts_with(SIGNATORY));
    records.append(&mut staged);
    Ok(())
}

/// The accounts, in their old text, that a registration names and the address table does not
/// hold. This is only for the text of a refusal.
pub(super) fn unlisted(records: &Records, addresses: &Addresses) -> BTreeSet<String> {
    let mut missing = BTreeSet::new();
    for (key, bytes) in records {
        if !key.as_ref().starts_with(ACCOUNT) {
            continue;
        }
        let Ok(old) = norito::decode_from_bytes::<RetiredRegistration>(bytes) else {
            continue;
        };
        for controller in old.spec.signatories.keys().chain([&old.account_id]) {
            let literal = predecessor_id_bytes(controller)
                .ok()
                .and_then(|id| retired_literal(&id, TAIRA_DISCRIMINANT).ok());
            missing.extend(literal.filter(|literal| !addresses.contains_key(literal)));
        }
    }
    missing
}

/// One registered account with two signers as the old release stored it, the addresses of all
/// three, and the controller of the account.
#[cfg(test)]
pub(super) fn sample() -> (Records, Addresses, AccountController) {
    let _scope = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (records, addresses, old) = tests::fixture();
    (records, addresses, old.account_id)
}

/// The same for an account with other signers or another quorum. Each signer has a seed and a
/// weight. [`sample`] has the signers `(3, 2)` and `(7, 1)` and the quorum 3.
#[cfg(test)]
pub(super) fn sample_of(
    signers: &[(u8, u8)],
    quorum: u16,
) -> (Records, Addresses, AccountController) {
    let _scope = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (records, addresses, old) = tests::registration(signers, quorum);
    (records, addresses, old.account_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::account::{MultisigMember, MultisigPolicy};

    pub(super) fn fixture() -> (Records, Addresses, RetiredRegistration) {
        registration(&[(3, 2), (7, 1)], 3)
    }

    /// The seed and the weight of each signer, and the quorum.
    pub(super) fn registration(
        signers: &[(u8, u8)],
        quorum: u16,
    ) -> (Records, Addresses, RetiredRegistration) {
        let mut addresses = Addresses::new();
        let mut records = Records::new();
        let entries: Vec<_> = signers
            .iter()
            .map(|&(n, weight)| {
                let key = KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519);
                (key.public_key().clone(), weight)
            })
            .collect();
        let policy = MultisigPolicy::new(
            quorum,
            entries
                .iter()
                .map(|(key, weight)| MultisigMember::new(key.clone(), u16::from(*weight)).unwrap())
                .collect(),
        )
        .unwrap();
        let account_id = AccountController::multisig(policy);
        let old = RetiredRegistration {
            account_id: account_id.clone(),
            home_domain: Some(DomainId::try_new("registry", "universal").unwrap()),
            spec: RetiredSpec {
                signatories: entries
                    .into_iter()
                    .map(|(key, w)| (AccountController::single(key), w))
                    .collect(),
                quorum: NonZeroU16::new(quorum).unwrap(),
                transaction_ttl_ms: NonZeroU64::new(850).unwrap(),
            },
        };
        for controller in old.spec.signatories.keys().chain([&account_id]) {
            let original = predecessor_id_bytes(controller).unwrap();
            let literal = retired_literal(&original, TAIRA_DISCRIMINANT).unwrap();
            addresses.insert(
                literal,
                controller.account_id().unwrap().canonical_i105().unwrap(),
            );
        }
        records.insert(
            path(ACCOUNT, &account_id).unwrap(),
            norito::to_bytes(&old).unwrap(),
        );
        for member in old.spec.signatories.keys() {
            records.insert(
                path(SIGNATORY, member).unwrap(),
                norito::to_bytes(&BTreeSet::from([Embedded(account_id.clone())])).unwrap(),
            );
        }
        (records, addresses, old)
    }

    #[test]
    fn registration_keeps_domain_ttl_and_all_reverse_memberships_without_touching_occurrences() {
        let _scope = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let (mut records, addresses, old) = fixture();
        let opaque: Records = [
            "proposal",
            "proposal-terminal",
            "proposal-terminal-execution",
            "approval-outcome",
        ]
        .map(|family| {
            (
                format!("multisig/{family}/unchanged").parse().unwrap(),
                vec![255, 42],
            )
        })
        .into();
        records.extend(opaque.clone());
        let mut expected = opaque;
        let id = old.account_id.account_id().unwrap();
        let new = Registration {
            account_id: id.clone(),
            home_domain: old.home_domain,
            transaction_ttl_ms: old.spec.transaction_ttl_ms,
        };
        expected.insert(path(ACCOUNT, &id).unwrap(), norito::to_bytes(&new).unwrap());
        for member in old.spec.signatories.keys() {
            expected.insert(
                path(SIGNATORY, &member.account_id().unwrap()).unwrap(),
                norito::to_bytes(&BTreeSet::from([id.clone()])).unwrap(),
            );
        }
        assert_eq!(project(&mut records, &addresses, 1, 2), Ok(()));
        assert_eq!(records, expected);
    }

    fn reject(mut records: Records, addresses: &Addresses, code: u32) {
        let before = records.clone();
        assert_eq!(project(&mut records, addresses, 1, 2), Err(code));
        assert_eq!(records, before);
    }

    #[test]
    fn registration_refuses_rebound_members_changed_threshold_and_malformed_paths() {
        let _scope = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let (records, addresses, mut old) = fixture();
        for name in addresses.keys() {
            let mut bad = addresses.clone();
            bad.insert(name.clone(), String::new());
            reject(records.clone(), &bad, 1133);
        }
        let key = path(ACCOUNT, &old.account_id).unwrap();
        let mut broken = records.clone();
        let bytes = broken.remove(&key).unwrap();
        broken.insert("multisig/account/wrong".parse().unwrap(), bytes);
        reject(broken, &addresses, 1138);
        old.spec.quorum = NonZeroU16::new(2).unwrap();
        let mut changed = records.clone();
        changed.insert(key.clone(), norito::to_bytes(&old).unwrap());
        reject(changed, &addresses, 1140);
        old.spec.quorum = NonZeroU16::new(3).unwrap();
        *old.spec.signatories.values_mut().next().unwrap() = 5;
        let mut changed = records.clone();
        changed.insert(key, norito::to_bytes(&old).unwrap());
        reject(changed, &addresses, 1141);
        // `convert` takes the counts from the rows. Here they are one account and two signers.
        let [mut counted, mut fixed] = [records.clone(), records];
        assert_eq!(convert(&mut counted, &addresses), Ok(()));
        assert_eq!(project(&mut fixed, &addresses, 1, 2), Ok(()));
        assert_eq!(counted, fixed);
    }

    #[test]
    fn counts_from_the_source_still_refuse_a_missing_or_additional_index_row() {
        let _scope = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let (records, addresses, old) = fixture();
        let member = path(SIGNATORY, old.spec.signatories.keys().next().unwrap()).unwrap();
        let mut missing = records.clone();
        let index = missing.remove(&member).unwrap();
        let mut additional = records.clone();
        additional.insert("multisig/signatory/additional".parse().unwrap(), index);
        let mut unregistered = records;
        unregistered.remove(&path(ACCOUNT, &old.account_id).unwrap());
        for mut rows in [missing, additional, unregistered] {
            let before = rows.clone();
            assert_eq!(convert(&mut rows, &addresses), Err(1144));
            assert_eq!(rows, before);
        }
    }

    #[test]
    fn reverse_membership_coverage_and_canonical_frames_are_mandatory() {
        let _scope = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let (records, addresses, old) = fixture();
        let key = path(SIGNATORY, old.spec.signatories.keys().next().unwrap()).unwrap();
        let mut missing = records.clone();
        missing.remove(&key);
        reject(missing, &addresses, 1144);
        let mut empty = records.clone();
        empty.insert(
            key.clone(),
            norito::to_bytes(&BTreeSet::<Embedded>::new()).unwrap(),
        );
        reject(empty, &addresses, 1146);
        let mut trailing = records.clone();
        trailing.get_mut(&key).unwrap().push(0);
        reject(trailing, &addresses, 1146);
        let mut damaged = records;
        damaged
            .get_mut(&path(ACCOUNT, &old.account_id).unwrap())
            .unwrap()
            .push(0);
        reject(damaged, &addresses, 1137);
    }
}
