use super::{StatelessValidationCache, StatelessValidationContext};
use iroha_crypto::{Algorithm, Hash, HashOf};
use iroha_data_model::{ChainId, parameter::TransactionParameters, transaction::SignedTransaction};

fn dummy_hash(seed: u8) -> HashOf<SignedTransaction> {
    HashOf::from_untyped_unchecked(Hash::new([seed]))
}

#[test]
fn cache_tracks_inserted_hashes_and_capacity() {
    let mut cache = StatelessValidationCache::new(1);
    let key = dummy_hash(7);
    let other_key = dummy_hash(8);

    cache.insert_ok(key, Some(200), 50);
    assert!(!cache.get_ok(&key, 49));
    assert!(cache.get_ok(&key, 100));
    assert!(!cache.get_ok(&key, 200));

    cache.insert_ok(other_key, None, 0);
    assert!(!cache.get_ok(&key, 100));
    assert!(cache.get_ok(&other_key, 100));
}

#[test]
fn cache_refresh_updates_lru_order() {
    let mut cache = StatelessValidationCache::new(2);
    let first = dummy_hash(1);
    let second = dummy_hash(2);
    let third = dummy_hash(3);

    cache.insert_ok(first, None, 0);
    cache.insert_ok(second, None, 0);
    cache.insert_ok(first, None, 0);
    cache.insert_ok(third, None, 0);

    assert!(cache.get_ok(&first, 100));
    assert!(!cache.get_ok(&second, 100));
    assert!(cache.get_ok(&third, 100));
}

#[test]
fn cache_context_change_invalidates_entries() {
    let mut cache = StatelessValidationCache::new(4);
    let key = dummy_hash(9);

    cache.ensure_context(context("cache-a"));
    cache.insert_ok(key, None, 0);
    assert!(cache.get_ok(&key, 100));

    cache.ensure_context(context("cache-a"));
    assert!(cache.get_ok(&key, 100));

    cache.ensure_context(context("cache-b"));
    assert!(!cache.get_ok(&key, 100));
    assert!(!cache.contains_key(&key));
}

fn context(chain_id: &str) -> StatelessValidationContext {
    StatelessValidationContext::new(
        chain_id.parse::<ChainId>().expect("valid chain id"),
        0,
        TransactionParameters::default(),
        vec![Algorithm::Ed25519],
    )
}
