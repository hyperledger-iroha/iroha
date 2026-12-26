//! Recent canonical-text digests of account and asset-definition identifiers.
//!
//! Native state keys embed `Hash::new(id.to_string())` of an account or asset
//! definition. One native transfer derives the same few digests many times
//! (balance settlement, retail fee state, UID binding, enrollment and retail DAY
//! keys in its prepare, check and apply phases), and consecutive transfers share
//! their fee asset and accounts. Each digest is a pure function of its inputs, so
//! every thread keeps its most recent results. Cache misses hash bounded text
//! directly, including the exact I105 sentinel for the calling thread's chain.
//! Single-key entries store the fixed account commitment inline. Multisignature
//! and protocol accounts use the same streaming conversion without caching.

use std::{cell::RefCell, io::Write as _};

use iroha_crypto::Hash;
use iroha_data_model::{
    account::{AccountId, address::chain_discriminant},
    asset::AssetDefinitionId,
};
use iroha_model_base::state_path::StatePath;

/// Results kept per thread and table; replaced round-robin.
const RECENT: usize = 8;

/// Fixed-capacity table of recent results of one pure function.
struct Recent<K, V> {
    entries: [Option<(K, V)>; RECENT],
    next: usize,
}

impl<K, V: Clone> Recent<K, V> {
    const fn new() -> Self {
        Self {
            entries: [const { None }; RECENT],
            next: 0,
        }
    }

    fn lookup(&self, matches: impl Fn(&K) -> bool) -> Option<V> {
        self.entries
            .iter()
            .flatten()
            .find(|(entry, _)| matches(entry))
            .map(|(_, value)| value.clone())
    }

    fn remember(&mut self, key: K, value: V) {
        self.entries[self.next] = Some((key, value));
        self.next = (self.next + 1) % RECENT;
    }
}

/// Digest of an asset definition's canonical text and that text's byte length.
#[derive(Clone, Copy)]
struct DefinitionText {
    digest: Hash,
    len: usize,
}

thread_local! {
    static ACCOUNTS: RefCell<Recent<(u16, AccountId), Hash>> =
        const { RefCell::new(Recent::new()) };
    static DEFINITIONS: RefCell<Recent<AssetDefinitionId, DefinitionText>> =
        const { RefCell::new(Recent::new()) };
    static RETAIL_ACTIVATION_PATHS: RefCell<Recent<AssetDefinitionId, arrayvec::ArrayString<128>>> =
        const { RefCell::new(Recent::new()) };
}

/// `Hash::new(account.to_string().as_bytes())` with no intermediate String.
pub(crate) fn account(account: &AccountId) -> Hash {
    let discriminant = chain_discriminant();
    let cache = account.class() == iroha_data_model::account::AccountClass::SingleKey;
    if cache
        && let Some(digest) = ACCOUNTS.with(|recent| {
            recent.borrow().lookup(|(entry_discriminant, entry)| {
                *entry_discriminant == discriminant && entry == account
            })
        })
    {
        return digest;
    }
    let digest = Hash::new_from_writer(|writer| {
        account
            .id_bytes()
            .visit_i105(discriminant, |piece| writer.write_all(piece.as_bytes()))
    })
    .expect("the hash writer accepts every I105 symbol");
    if cache {
        ACCOUNTS.with(|recent| {
            recent
                .borrow_mut()
                .remember((discriminant, account.clone()), digest);
        });
    }
    digest
}

/// `Hash::new(definition.to_string().as_bytes())`.
pub(crate) fn definition(definition: &AssetDefinitionId) -> Hash {
    definition_within::<64>(definition).expect("the canonical 20-byte definition address fits")
}

/// The digest of `definition`'s canonical text when that text fits `N` bytes.
///
/// Equal to writing the text into a fixed `[u8; N]` cursor and hashing what was
/// written: `None` exactly when that write fails (formatting error or overflow).
pub(crate) fn definition_within<const N: usize>(definition: &AssetDefinitionId) -> Option<Hash> {
    if let Some(text) =
        DEFINITIONS.with(|recent| recent.borrow().lookup(|entry| entry == definition))
    {
        return (text.len <= N).then_some(text.digest);
    }
    let mut cursor = std::io::Cursor::new([0_u8; N]);
    write!(&mut cursor, "{definition}").ok()?;
    let len = usize::try_from(cursor.position()).expect("fixed stack cursor position fits usize");
    let digest = Hash::new(&cursor.get_ref()[..len]);
    DEFINITIONS.with(|recent| {
        recent
            .borrow_mut()
            .remember(definition.clone(), DefinitionText { digest, len });
    });
    Some(digest)
}

/// Check the current overlay, including uncommitted writes and deletions.
/// StatePath orders its borrowed strings lexicographically. Live extrema
/// often settle the query without constructing a bidirectional range.
pub(super) fn has_prefix(
    state: &impl mv::storage::StorageReadOnly<StatePath, Vec<u8>>,
    prefix: &str,
) -> bool {
    use std::ops::Bound::{Included, Unbounded};

    let Some((first, _)) = state.first_key_value() else {
        return false;
    };
    if first.as_ref() >= prefix {
        return first.as_ref().starts_with(prefix);
    }
    if let Some((last, _)) = state.last_key_value() {
        if last.as_ref() < prefix {
            return false;
        }
        if last.as_ref().starts_with(prefix) {
            return true;
        }
    }
    // Both extrema can lie outside a nonempty matching interval.
    state
        .range::<str>((Included(prefix), Unbounded))
        .next()
        .is_some_and(|(first, _)| first.as_ref().starts_with(prefix))
}

/// Look up a digest-keyed row in the current overlay. Every key produced by
/// `key` must begin with `prefix`.
/// A hit still requires the exact canonical key, including for malformed rows.
pub(crate) fn lookup<'a, K: AsRef<str>>(
    state: &'a impl mv::storage::StorageReadOnly<StatePath, Vec<u8>>,
    prefix: &str,
    key: impl FnOnce() -> K,
) -> Option<(K, &'a [u8])> {
    if !has_prefix(state, prefix) {
        return None;
    }
    let key = key();
    debug_assert!(key.as_ref().starts_with(prefix));
    state.get(key.as_ref()).map(|bytes| (key, bytes.as_slice()))
}

/// Fixed-capacity spelling of the physical activation key. Retain only the
/// canonical lookup text, never a policy row, verdict or absence. Every read
/// still accesses the current overlay and charges its own decoder.
pub(super) fn retail_activation_lookup(
    definition: &AssetDefinitionId,
) -> arrayvec::ArrayString<128> {
    if let Some(path) =
        RETAIL_ACTIVATION_PATHS.with(|recent| recent.borrow().lookup(|entry| entry == definition))
    {
        return path;
    }
    let spelling =
        iroha_data_model::asset::retail_daily_limit::retail_state_lookup_v1(definition, None);
    let path = arrayvec::ArrayString::from(spelling.as_ref())
        .expect("canonical activation lookup fits the fixed retail path buffer");
    RETAIL_ACTIVATION_PATHS.with(|recent| recent.borrow_mut().remember(definition.clone(), path));
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::KeyPair;

    #[test]
    fn prefix_matches_a_live_scan_across_edge_changes_and_rollback() {
        use mv::storage::StorageReadOnly;

        fn compare(rows: &impl StorageReadOnly<StatePath, Vec<u8>>) {
            for prefix in ["", "a", "b", "b/", "b/1", "b/2", "b/9", "b0", "z", "zz"] {
                assert_eq!(
                    has_prefix(rows, prefix),
                    rows.iter().any(|(k, _)| k.as_ref().starts_with(prefix)),
                    "{prefix:?}"
                );
            }
        }
        let storage = mv::storage::Storage::<StatePath, Vec<u8>>::new();
        let mut block = storage.block();
        compare(&block);
        for key in ["b/1", "b/3", "a", "z"] {
            block.insert(key.parse().unwrap(), vec![]);
            compare(&block);
        }
        for commit in [false, true] {
            let mut tx = block.transaction();
            for key in ["a", "b/1", "b/3", "z"] {
                tx.remove(key.parse().unwrap());
                compare(&tx);
            }
            if commit {
                tx.apply();
            } else {
                drop(tx);
            }
            compare(&block);
            assert_eq!(has_prefix(&block, "b/"), !commit);
        }
    }

    #[test]
    fn lookup_requires_the_exact_row_and_observes_live_overlay_changes() {
        let storage = mv::storage::Storage::<StatePath, Vec<u8>>::new();
        let mut block = storage.block();
        let prefix = "wallet/";
        let path = |key: &str| key.parse::<StatePath>().unwrap();
        let target = || path("wallet/b");
        let absent = || -> StatePath { panic!("did not need an account digest") };
        assert_eq!(lookup(&block, prefix, absent), None);
        for other in ["wallet", "wallet.", "wallet0/x", "z"] {
            block.insert(path(other), vec![1]);
        }
        assert_eq!(lookup(&block, prefix, absent), None);
        let mut tx = block.transaction();
        tx.insert(path(prefix), vec![2]);
        tx.insert(path("wallet/c"), vec![3]);
        assert_eq!(lookup(&tx, prefix, target), None);
        tx.insert(target(), vec![4]);
        assert_eq!(lookup(&tx, prefix, target), Some((target(), &[4][..])));
        assert_eq!(
            lookup(&tx, prefix, || "wallet/b"),
            Some(("wallet/b", &[4][..]))
        );
        drop(tx);
        assert_eq!(lookup(&block, prefix, absent), None);
        let mut tx = block.transaction();
        tx.insert(target(), vec![]);
        tx.apply();
        assert_eq!(lookup(&block, prefix, target), Some((target(), &[][..])));
        block.remove(target());
        assert_eq!(lookup(&block, prefix, absent), None);
    }

    fn keys(count: usize) -> Vec<KeyPair> {
        (0..count)
            .map(|index| {
                let seed = vec![u8::try_from(index + 1).expect("small fixture index"); 32];
                KeyPair::from_seed(seed, iroha_crypto::Algorithm::Ed25519)
            })
            .collect()
    }

    fn accounts(count: usize) -> Vec<AccountId> {
        keys(count)
            .iter()
            .map(|key| AccountId::new(key.public_key().clone()))
            .collect()
    }

    fn definitions(count: usize) -> Vec<AssetDefinitionId> {
        (0..count)
            .map(|index| {
                let mut bytes = [0x40_u8; 16];
                bytes[0] = u8::try_from(index).expect("small fixture index");
                // UUIDv4 version and variant bits keep the identifier canonical.
                bytes[6] = (bytes[6] & 0x0f) | 0x40;
                bytes[8] = (bytes[8] & 0x3f) | 0x80;
                AssetDefinitionId::from_uuid_bytes(bytes).expect("canonical fixture definition")
            })
            .collect()
    }

    fn remembered_account(account: &AccountId) -> bool {
        let discriminant = chain_discriminant();
        ACCOUNTS.with(|recent| {
            recent
                .borrow()
                .lookup(|(entry_discriminant, entry)| {
                    *entry_discriminant == discriminant && entry == account
                })
                .is_some()
        })
    }

    fn remembered_definition(definition: &AssetDefinitionId) -> bool {
        DEFINITIONS.with(|recent| {
            recent
                .borrow()
                .lookup(|entry| entry == definition)
                .is_some()
        })
    }

    #[test]
    fn sccp_account_and_definition_cache_misses_need_no_heap() {
        use iroha_data_model::account::{MultisigMember, MultisigPolicy};
        let members = keys(2)
            .iter()
            .map(|key| MultisigMember::new(key.public_key().clone(), 1).unwrap())
            .collect();
        let ids = [
            accounts(1).remove(0),
            AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap()),
            iroha_data_model::sccp::escrow::sccp_route_escrow_account_id_v1(
                &iroha_data_model::NetworkId::from_genesis_hash(
                    iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"sccp")),
                ),
                "test",
                "xor",
            ),
        ];
        let def = definitions(1).remove(0);
        let expected_definition = Hash::new(def.to_string());
        let _guard = iroha_data_model::account::address::ChainDiscriminantGuard::enter(u16::MAX);
        let expected = ids.each_ref().map(|id| Hash::new(id.to_string()));
        let allocations = crate::test_allocations::allocations_during(|| {
            for _ in 0..2 {
                for (id, digest) in ids.iter().zip(&expected) {
                    assert_eq!(account(id), *digest);
                }
                assert_eq!(definition(&def), expected_definition);
            }
        });
        assert_eq!(allocations, 0);
    }

    #[test]
    fn account_digest_matches_the_original_text_hash_across_hits_and_eviction() {
        let ids = accounts(RECENT * 2 + 3);
        for _round in 0..3 {
            for id in &ids {
                assert_eq!(account(id), Hash::new(id.to_string().as_bytes()));
                assert!(remembered_account(id));
                assert_eq!(account(id), Hash::new(id.to_string().as_bytes()));
            }
        }
        // The table holds only the last RECENT identifiers; the first was evicted
        // and its next call is a miss that still yields the original bytes.
        assert!(!remembered_account(&ids[0]));
        assert!(ids[ids.len() - RECENT..].iter().all(remembered_account));
        assert_eq!(account(&ids[0]), Hash::new(ids[0].to_string().as_bytes()));
        assert!(remembered_account(&ids[0]));
    }

    #[test]
    fn account_digest_follows_the_thread_chain_discriminant() {
        let id = accounts(1).remove(0);
        let base = account(&id);
        assert_eq!(base, Hash::new(id.to_string().as_bytes()));
        let other = if chain_discriminant() == 0x02F1 {
            0x0171
        } else {
            0x02F1
        };
        {
            let _guard = iroha_data_model::account::address::ChainDiscriminantGuard::enter(other);
            assert!(!remembered_account(&id));
            let shifted = account(&id);
            assert_eq!(shifted, Hash::new(id.to_string().as_bytes()));
            assert_ne!(shifted, base);
            assert_eq!(account(&id), shifted);
        }
        assert_eq!(account(&id), base);
    }

    #[test]
    fn multisignature_accounts_are_formatted_afresh_and_never_remembered() {
        let members = keys(3)
            .iter()
            .map(|key| {
                iroha_data_model::account::MultisigMember::new(key.public_key().clone(), 1)
                    .expect("member")
            })
            .collect();
        let id = AccountId::new_multisig(
            iroha_data_model::account::MultisigPolicy::new(2, members).expect("policy"),
        );
        for _repeat in 0..2 {
            assert_eq!(account(&id), Hash::new(id.to_string().as_bytes()));
            assert!(!remembered_account(&id));
        }
    }

    #[test]
    fn other_threads_start_empty_and_return_the_original_bytes_and_refusal() {
        let ids = accounts(3);
        let defs = definitions(3);
        for (id, def) in ids.iter().zip(&defs) {
            let _ = account(id);
            let _ = definition(def);
        }
        let (ids_for_thread, defs_for_thread) = (ids.clone(), defs.clone());
        let results = std::thread::spawn(move || {
            ids_for_thread
                .iter()
                .zip(&defs_for_thread)
                .map(|(id, def)| {
                    let fresh = !remembered_account(id) && !remembered_definition(def);
                    (
                        fresh,
                        account(id),
                        definition(def),
                        definition_within::<64>(def),
                        definition_within::<1>(def),
                    )
                })
                .collect::<Vec<_>>()
        })
        .join()
        .expect("digest thread");
        for ((id, def), (fresh, account_digest, definition_digest, within, refused)) in
            ids.iter().zip(&defs).zip(results)
        {
            let definition_text = Hash::new(def.to_string().as_bytes());
            assert!(fresh);
            assert_eq!(account_digest, Hash::new(id.to_string().as_bytes()));
            assert_eq!(account_digest, account(id));
            assert_eq!(definition_digest, definition_text);
            assert_eq!(within, Some(definition_text));
            assert_eq!(refused, None);
            assert_eq!(definition_within::<1>(def), None);
        }
    }

    #[test]
    fn definition_digest_matches_the_original_text_hash_across_hits_and_eviction() {
        let ids = definitions(RECENT * 2 + 3);
        for _round in 0..3 {
            for id in &ids {
                assert_eq!(definition(id), Hash::new(id.to_string().as_bytes()));
                assert_eq!(definition(id), Hash::new(id.to_string().as_bytes()));
            }
        }
    }

    #[test]
    fn bounded_definition_digest_refuses_exactly_when_the_text_overflows() {
        let id = definitions(1).remove(0);
        let text = id.to_string();
        // Miss, then hit, on both sides of the bound, in both population orders.
        assert_eq!(
            definition_within::<64>(&id),
            Some(Hash::new(text.as_bytes()))
        );
        assert_eq!(
            definition_within::<64>(&id),
            Some(Hash::new(text.as_bytes()))
        );
        assert!(text.len() > 1 && text.len() <= 64);
        let fresh = definitions(RECENT + 1);
        for other in &fresh[1..] {
            let _ = definition(other);
        }
        // `id` was evicted: the bounded miss path refuses and remembers nothing.
        assert_eq!(definition_within::<1>(&id), None);
        assert_eq!(definition(&id), Hash::new(text.as_bytes()));
        // Now a hit: the remembered length still decides the bound.
        assert_eq!(definition_within::<1>(&id), None);
        assert_eq!(
            definition_within::<64>(&id),
            Some(Hash::new(text.as_bytes()))
        );
    }

    #[test]
    fn retail_activation_path_is_computed_once_per_recent_definition() {
        let ids = definitions(RECENT + 2);
        RETAIL_ACTIVATION_PATHS.with(|recent| *recent.borrow_mut() = Recent::new());
        let cursor = || RETAIL_ACTIVATION_PATHS.with(|recent| recent.borrow().next);
        for (index, id) in ids.iter().enumerate() {
            let canonical =
                iroha_data_model::asset::retail_daily_limit::retail_activation_state_path_v1(id);
            for _ in 0..2 {
                assert_eq!(retail_activation_lookup(id).as_str(), canonical.as_ref());
                assert_eq!(cursor(), (index + 1) % RECENT);
            }
        }
        // The earliest definition was evicted. A new miss uses the same spelling.
        assert_eq!(
            retail_activation_lookup(&ids[0]).as_str(),
            iroha_data_model::asset::retail_daily_limit::retail_state_lookup_v1(&ids[0], None)
                .as_ref()
        );
        assert_eq!(cursor(), (ids.len() + 1) % RECENT);
    }
}
