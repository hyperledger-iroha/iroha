//! Externally signed wallet-self selective query for one committed transaction.

use std::{num::NonZeroU64, ptr, slice};

use iroha_crypto::{Algorithm, Hash, HashOf, Signature, SignatureOf};
use iroha_data_model::{
    NetworkId,
    account::{AccountAlgorithmError, AccountId, AuthorityWitness},
    query::{
        CommittedTransaction, CommittedTxFilters, QueryItemKind, QueryRequest,
        QueryRequestWithAuthority, QuerySignature, QueryWithParams, SignedQuery,
        dsl::{CompoundPredicate, SelectorTuple},
        parameters::QueryParams,
        transaction::prelude::FindTransactions,
    },
    transaction::TransactionEntrypoint,
};
use iroha_version::codec::EncodeVersioned as _;
use libc::{c_int, c_uchar, c_ulong};
use norito::codec::Encode as _;

const ERR_COMMITTED_QUERY: c_int = -509;
const QUERY_TIME_TO_LIVE_MS: u64 = 100_000;
const MAX_AUTHORITY_BYTES: usize = 1024;
const MAX_SIGNED_QUERY_BYTES: usize = 16 * 1024;

pub(crate) fn exact_query_payload(
    network_id: NetworkId,
    authority: AccountId,
    transaction_hash: HashOf<TransactionEntrypoint>,
    creation_time_ms: u64,
    nonce: [u8; 32],
) -> Result<QueryRequestWithAuthority, String> {
    if creation_time_ms == 0 || nonce == [0; 32] {
        return Err("query creation time and nonce must be nonzero".into());
    }
    // The signer's algorithm is read from the authority's curve, not from a
    // key in the ID (`specs/account_id_commitment.md` section 6.2).
    match authority.single_key_algorithm() {
        Err(AccountAlgorithmError::NotSingleKey) => {
            return Err("query authority must have one signer".into());
        }
        Ok(Algorithm::Ed25519) => {}
        Ok(_) | Err(AccountAlgorithmError::UnassignedCurve(_)) => {
            return Err("query signer must be Ed25519".into());
        }
    }
    let predicate = CompoundPredicate::<CommittedTransaction>::from_filters(CommittedTxFilters {
        authority_eq: Some(authority.clone()),
        entry_eq: Some(transaction_hash),
        ..CommittedTxFilters::default()
    });
    let request = QueryRequest::Start(QueryWithParams {
        query: (),
        query_payload: FindTransactions::new().encode(),
        item: QueryItemKind::CommittedTransaction,
        predicate_bytes: predicate.encode(),
        selector_bytes: SelectorTuple::<CommittedTransaction>::default().encode(),
        params: QueryParams::default(),
    });
    if let QueryRequest::Start(ref query) = request {
        let scoped = query
            .exact_transaction_read_authority_with_limits(norito::canonical_decode_limits(
                query.predicate_bytes.len(),
            ))
            .map_err(|error| format!("exact query scope rejected: {error}"))?;
        if scoped.as_ref() != Some(&authority) {
            return Err("query is not an exact self transaction read".into());
        }
    }
    Ok(request.with_authority(
        network_id,
        authority,
        creation_time_ms,
        NonZeroU64::new(QUERY_TIME_TO_LIVE_MS).expect("fixed nonzero query TTL"),
        nonce,
    ))
}

pub(crate) fn query_payload_hash(payload: &QueryRequestWithAuthority) -> [u8; 32] {
    *HashOf::new(payload).as_ref()
}

/// Sign `payload` with an external wallet's Ed25519 signature made with
/// `authority_public_key`, the 32-byte key of the query's authority.
///
/// The key travels as the query's single-key witness `authority_key`, outside
/// the signed bytes, and must bind the authority before the signature is
/// checked (`specs/account_id_commitment.md` sections 5.5 and 6.7).
pub(crate) fn finalize_query(
    payload: QueryRequestWithAuthority,
    authority_public_key: &[u8],
    signature_bytes: &[u8],
) -> Result<Vec<u8>, String> {
    if authority_public_key.len() != 32 {
        return Err("query authority public key must be exactly 32 bytes".into());
    }
    if signature_bytes.len() != 64 {
        return Err("query signature must be exactly 64 bytes".into());
    }
    iroha_crypto::ed25519_parse_signature(signature_bytes)
        .map_err(|_| "query signature is not canonical Ed25519")?;
    // `exact_query_payload` admits only a single-key Ed25519 authority.
    let signed = SignedQuery::new(
        QuerySignature(SignatureOf::from_signature(Signature::from_bytes(
            signature_bytes,
        ))),
        payload,
        AuthorityWitness::single(Algorithm::Ed25519, authority_public_key.to_vec()),
    );
    signed
        .authority_key()
        .map_err(|_| "query authority public key does not control the authority")?;
    signed
        .verify_signature()
        .map_err(|error| format!("wallet query signature failed: {error}"))?;
    let wire = signed.encode_versioned();
    if wire.is_empty() || wire.len() > MAX_SIGNED_QUERY_BYTES {
        return Err("signed query exceeds its native bound".into());
    }
    Ok(wire)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Mirrors the bounded C pointer/length argument pairs."
)]
unsafe fn read_query_args(
    network_id_ptr: *const c_uchar,
    network_id_len: c_ulong,
    authority_ptr: *const c_uchar,
    authority_len: c_ulong,
    transaction_hash_ptr: *const c_uchar,
    transaction_hash_len: c_ulong,
    creation_time_ms: u64,
    nonce_ptr: *const c_uchar,
    nonce_len: c_ulong,
) -> Result<QueryRequestWithAuthority, String> {
    if network_id_ptr.is_null()
        || authority_ptr.is_null()
        || transaction_hash_ptr.is_null()
        || nonce_ptr.is_null()
        || network_id_len != 32
        || transaction_hash_len != 32
        || nonce_len != 32
        || authority_len == 0
        || authority_len as usize > MAX_AUTHORITY_BYTES
    {
        return Err("invalid selective query argument".into());
    }
    let network_bytes: [u8; 32] = unsafe { slice::from_raw_parts(network_id_ptr, 32) }
        .try_into()
        .map_err(|_| "invalid network byte length")?;
    let transaction_bytes: [u8; 32] = unsafe { slice::from_raw_parts(transaction_hash_ptr, 32) }
        .try_into()
        .map_err(|_| "invalid transaction hash length")?;
    let nonce: [u8; 32] = unsafe { slice::from_raw_parts(nonce_ptr, 32) }
        .try_into()
        .map_err(|_| "invalid nonce length")?;
    if network_bytes[31] & 1 == 0 || transaction_bytes[31] & 1 == 0 {
        return Err("network and transaction hashes must be marked".into());
    }
    let account = std::str::from_utf8(unsafe {
        slice::from_raw_parts(authority_ptr, authority_len as usize)
    })
    .map_err(|_| "query authority must be UTF-8")?;
    if account.trim() != account {
        return Err("query authority is not canonical".into());
    }
    let authority = AccountId::parse_encoded(account)
        .map_err(|_| "query authority is not a canonical encoded account")?;
    let network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
        network_bytes,
    )));
    let transaction_hash = HashOf::from_untyped_unchecked(Hash::prehashed(transaction_bytes));
    exact_query_payload(
        network_id,
        authority,
        transaction_hash,
        creation_time_ms,
        nonce,
    )
}

/// Exact current wallet-self query prehash for an external Ed25519 signer.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn connect_norito_committed_transaction_query_payload_hash_v1(
    network_id_ptr: *const c_uchar,
    network_id_len: c_ulong,
    authority_ptr: *const c_uchar,
    authority_len: c_ulong,
    transaction_hash_ptr: *const c_uchar,
    transaction_hash_len: c_ulong,
    creation_time_ms: u64,
    nonce_ptr: *const c_uchar,
    nonce_len: c_ulong,
    out_hash_32: *mut c_uchar,
) -> c_int {
    if !out_hash_32.is_null() {
        unsafe { ptr::write_bytes(out_hash_32, 0, 32) };
    }
    let result = std::panic::catch_unwind(|| unsafe {
        if out_hash_32.is_null() {
            return Err("null output hash".to_owned());
        }
        let payload = read_query_args(
            network_id_ptr,
            network_id_len,
            authority_ptr,
            authority_len,
            transaction_hash_ptr,
            transaction_hash_len,
            creation_time_ms,
            nonce_ptr,
            nonce_len,
        )?;
        Ok::<_, String>(query_payload_hash(&payload))
    });
    let Ok(Ok(hash)) = result else {
        return ERR_COMMITTED_QUERY;
    };
    unsafe { ptr::copy_nonoverlapping(hash.as_ptr(), out_hash_32, 32) };
    0
}

/// Finalize the same single-use signed query from the wallet's external
/// Ed25519 signature and the authority's 32-byte public key, which the query
/// carries as its single-key witness. The key's binding to the authority, the
/// signature and the exact query prehash are verified. The name states the key
/// argument, so a library without it fails at symbol resolution rather than
/// reading the wrong arguments (`specs/account_id_commitment.md` section 6.7).
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn connect_norito_committed_transaction_query_finalize_with_authority_key_v1(
    network_id_ptr: *const c_uchar,
    network_id_len: c_ulong,
    authority_ptr: *const c_uchar,
    authority_len: c_ulong,
    transaction_hash_ptr: *const c_uchar,
    transaction_hash_len: c_ulong,
    creation_time_ms: u64,
    nonce_ptr: *const c_uchar,
    nonce_len: c_ulong,
    authority_public_key_ptr: *const c_uchar,
    authority_public_key_len: c_ulong,
    signature_ptr: *const c_uchar,
    signature_len: c_ulong,
    out_signed_query_ptr: *mut *mut c_uchar,
    out_signed_query_len: *mut c_ulong,
) -> c_int {
    super::clear_bridge_output(out_signed_query_ptr, out_signed_query_len);
    let result = std::panic::catch_unwind(|| unsafe {
        if authority_public_key_ptr.is_null()
            || authority_public_key_len != 32
            || signature_ptr.is_null()
            || signature_len != 64
            || out_signed_query_ptr.is_null()
            || out_signed_query_len.is_null()
        {
            return Err("invalid signed query output, public key or signature".to_owned());
        }
        let payload = read_query_args(
            network_id_ptr,
            network_id_len,
            authority_ptr,
            authority_len,
            transaction_hash_ptr,
            transaction_hash_len,
            creation_time_ms,
            nonce_ptr,
            nonce_len,
        )?;
        finalize_query(
            payload,
            slice::from_raw_parts(authority_public_key_ptr, 32),
            slice::from_raw_parts(signature_ptr, 64),
        )
    });
    let Ok(Ok(wire)) = result else {
        return ERR_COMMITTED_QUERY;
    };
    if unsafe { super::write_bytes(out_signed_query_ptr, out_signed_query_len, &wire) }.is_err() {
        return ERR_COMMITTED_QUERY;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::KeyPair;
    use iroha_data_model::{account::AuthorityWitnessRef, block::BlockHeader};
    use iroha_version::codec::DecodeVersioned as _;

    fn fixture() -> (KeyPair, NetworkId, AccountId, HashOf<TransactionEntrypoint>) {
        let key = KeyPair::try_from_seed(vec![0x42; 32], Algorithm::Ed25519).unwrap();
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::new(b"current query network"),
        ));
        let account = AccountId::new(key.public_key().clone());
        let transaction_hash = HashOf::from_untyped_unchecked(Hash::new(b"committed query target"));
        (key, network, account, transaction_hash)
    }

    #[test]
    fn exact_wallet_query_requires_matching_external_signature_and_current_scope() {
        let (key, network, account, transaction_hash) = fixture();
        let nonce = [0x79; 32];
        let payload =
            exact_query_payload(network, account.clone(), transaction_hash, 1_234_567, nonce)
                .unwrap();
        let hash = query_payload_hash(&payload);
        let signature = Signature::try_new(key.private_key(), &hash).unwrap();
        let (_, public_key) = key.public_key().to_bytes();
        let wire = finalize_query(payload, public_key, signature.payload()).unwrap();
        let signed = SignedQuery::decode_all_versioned(&wire).unwrap();
        signed.verify_signature().unwrap();
        // The authority's key is the query's single-key witness (section 5.5).
        assert_eq!(
            signed.authority_key(),
            Ok(AuthorityWitnessRef::Single {
                algorithm: Algorithm::Ed25519,
                key: public_key,
            })
        );
        assert_eq!(signed.authority(), &account);
        assert_eq!(signed.payload.network_id(), network);
        let QueryRequest::Start(query) = signed.request() else {
            panic!("expected exact current iterable query");
        };
        assert_eq!(query.item, QueryItemKind::CommittedTransaction);
        assert_eq!(query.params, QueryParams::default());
        assert_eq!(
            query
                .exact_transaction_read_authority_with_limits(norito::canonical_decode_limits(
                    query.predicate_bytes.len(),
                ))
                .unwrap(),
            Some(account.clone()),
        );

        let other_key = KeyPair::try_from_seed(vec![0x43; 32], Algorithm::Ed25519).unwrap();
        let wrong_signer = Signature::try_new(other_key.private_key(), &hash).unwrap();
        let (_, other_public_key) = other_key.public_key().to_bytes();
        let fresh = || {
            exact_query_payload(network, account.clone(), transaction_hash, 1_234_567, nonce)
                .unwrap()
        };
        // The authority's key with a foreign signature fails at the signature.
        assert!(
            finalize_query(fresh(), public_key, wrong_signer.payload())
                .unwrap_err()
                .starts_with("wallet query signature failed")
        );
        // A key that does not control the authority is refused before the
        // signature, whoever signed.
        for signature in [&wrong_signer, &signature] {
            assert_eq!(
                finalize_query(fresh(), other_public_key, signature.payload()),
                Err("query authority public key does not control the authority".to_owned())
            );
        }
        assert_eq!(
            finalize_query(fresh(), &public_key[..31], signature.payload()),
            Err("query authority public key must be exactly 32 bytes".to_owned())
        );
        let other_network = NetworkId::from_genesis_hash(
            HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"wrong query network")),
        );
        let altered_network = exact_query_payload(
            other_network,
            account.clone(),
            transaction_hash,
            1_234_567,
            nonce,
        )
        .unwrap();
        assert_ne!(query_payload_hash(&altered_network), hash);
        assert!(finalize_query(altered_network, public_key, signature.payload()).is_err());
        let other_transaction = HashOf::from_untyped_unchecked(Hash::new(b"wrong transaction"));
        let altered_transaction = exact_query_payload(
            network,
            account.clone(),
            other_transaction,
            1_234_567,
            nonce,
        )
        .unwrap();
        assert_ne!(query_payload_hash(&altered_transaction), hash);
        assert!(finalize_query(altered_transaction, public_key, signature.payload()).is_err());
        assert!(
            exact_query_payload(network, account, transaction_hash, 1_234_567, [0; 32]).is_err()
        );
    }

    /// Valid C arguments for one exact query of [`fixture`]'s account; only the
    /// key and the signature vary between the export calls below.
    struct ExportQuery {
        network: [u8; 32],
        authority: String,
        transaction: [u8; 32],
        nonce: [u8; 32],
    }

    const EXPORT_CREATION_TIME_MS: u64 = 1_234_567;

    impl ExportQuery {
        fn new(account: &AccountId) -> Self {
            let network = Hash::new(b"current query network");
            let transaction = Hash::new(b"committed query target");
            Self {
                network: *AsRef::<[u8; Hash::LENGTH]>::as_ref(&network),
                authority: account.canonical_i105().unwrap(),
                transaction: *AsRef::<[u8; Hash::LENGTH]>::as_ref(&transaction),
                nonce: [0x79; 32],
            }
        }

        fn payload_hash(&self) -> [u8; 32] {
            let mut hash = [0_u8; 32];
            let status = unsafe {
                connect_norito_committed_transaction_query_payload_hash_v1(
                    self.network.as_ptr(),
                    32,
                    self.authority.as_ptr(),
                    self.authority.len() as c_ulong,
                    self.transaction.as_ptr(),
                    32,
                    EXPORT_CREATION_TIME_MS,
                    self.nonce.as_ptr(),
                    32,
                    hash.as_mut_ptr(),
                )
            };
            assert_eq!(status, 0);
            hash
        }

        /// The export's status and the signed query it returned, if any.
        fn finalize(
            &self,
            key_ptr: *const c_uchar,
            key_len: c_ulong,
            signature: &[u8],
        ) -> (c_int, Option<Vec<u8>>) {
            let mut out_ptr = ptr::dangling_mut::<c_uchar>();
            let mut out_len = c_ulong::MAX;
            let status = unsafe {
                connect_norito_committed_transaction_query_finalize_with_authority_key_v1(
                    self.network.as_ptr(),
                    32,
                    self.authority.as_ptr(),
                    self.authority.len() as c_ulong,
                    self.transaction.as_ptr(),
                    32,
                    EXPORT_CREATION_TIME_MS,
                    self.nonce.as_ptr(),
                    32,
                    key_ptr,
                    key_len,
                    signature.as_ptr(),
                    signature.len() as c_ulong,
                    &mut out_ptr,
                    &mut out_len,
                )
            };
            if out_ptr.is_null() {
                assert_eq!(out_len, 0, "an empty output has length zero");
                return (status, None);
            }
            let wire = unsafe { slice::from_raw_parts(out_ptr, out_len as usize) }.to_vec();
            crate::connect_norito_free(out_ptr);
            (status, Some(wire))
        }
    }

    #[test]
    fn finalize_export_admits_only_the_authority_public_key() {
        let (key, _, account, _) = fixture();
        let query = ExportQuery::new(&account);
        let hash = query.payload_hash();
        let signature = Signature::try_new(key.private_key(), &hash).unwrap();
        let (_, public_key) = key.public_key().to_bytes();

        // Positive control: every argument is valid, so the refusals below
        // come from the key alone.
        let (status, wire) = query.finalize(public_key.as_ptr(), 32, signature.payload());
        assert_eq!(status, 0);
        let signed = SignedQuery::decode_all_versioned(&wire.expect("signed query")).unwrap();
        assert_eq!(signed.authority(), &account);
        assert_eq!(
            signed.authority_key(),
            Ok(AuthorityWitnessRef::Single {
                algorithm: Algorithm::Ed25519,
                key: public_key,
            })
        );

        // A key that does not bind the authority is refused with the export's
        // status, even with that key's own valid signature over this prehash.
        let other = KeyPair::try_from_seed(vec![0x43; 32], Algorithm::Ed25519).unwrap();
        let (_, other_public_key) = other.public_key().to_bytes();
        let other_signature = Signature::try_new(other.private_key(), &hash).unwrap();
        for signature in [&other_signature, &signature] {
            assert_eq!(
                query.finalize(other_public_key.as_ptr(), 32, signature.payload()),
                (ERR_COMMITTED_QUERY, None)
            );
        }

        // The key must be present and exactly 32 bytes long. The 31- and
        // 33-byte arguments both start with the binding key, so only the
        // export's own pointer and length check refuses them.
        let mut longer = public_key.to_vec();
        longer.push(0);
        for (key_ptr, key_len) in [
            (ptr::null(), 32),
            (public_key.as_ptr(), 31),
            (longer.as_ptr(), 33),
        ] {
            assert_eq!(
                query.finalize(key_ptr, key_len, signature.payload()),
                (ERR_COMMITTED_QUERY, None)
            );
        }

        let header = include_str!("../include/connect_norito_bridge.h");
        let start = header
            .find("int32_t connect_norito_committed_transaction_query_finalize_with_authority_key_v1(")
            .expect("finalize declaration");
        let declaration = &header[start..start + header[start..].find(");").unwrap()];
        assert!(declaration.contains("authority_public_key_32"));
    }

    #[test]
    fn exact_wallet_query_requires_one_ed25519_signer() {
        use iroha_data_model::account::{MultisigMember, MultisigPolicy};
        let (key, network, _, transaction_hash) = fixture();
        let member = MultisigMember::new(key.public_key().clone(), 1).unwrap();
        let multisig = AccountId::new_multisig(MultisigPolicy::new(1, vec![member]).unwrap());
        assert_eq!(
            exact_query_payload(network, multisig, transaction_hash, 1_234_567, [0x79; 32])
                .err()
                .as_deref(),
            Some("query authority must have one signer")
        );
        let secp256k1 = KeyPair::try_from_seed(vec![0x44; 32], Algorithm::Secp256k1).unwrap();
        assert_eq!(
            exact_query_payload(
                network,
                AccountId::new(secp256k1.public_key().clone()),
                transaction_hash,
                1_234_567,
                [0x79; 32],
            )
            .err()
            .as_deref(),
            Some("query signer must be Ed25519")
        );
    }
}
