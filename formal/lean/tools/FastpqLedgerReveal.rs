//! Emit the exact network and signed frames, commitments and signed replay identity.
use std::{env, fmt::Write, fs};

use iroha_crypto::Hash;
use iroha_data_model::transaction::{
    SignedTransaction, signed::try_compute_sealed_transaction_commitment,
};
use iroha_version::codec::DecodeVersioned;

fn main() {
    let input = fs::read(env::args_os().nth(1).unwrap()).unwrap();
    let tx = SignedTransaction::decode_all_versioned(&input).unwrap();
    assert_eq!(tx.encode_wire_v1().unwrap(), input);
    tx.verify_signature().unwrap();
    let id = tx.network_id().unwrap();
    let emit = |bs: &[u8]| {
        let mut out = String::new();
        for b in bs {
            write!(out, "{b:02x}").unwrap();
        }
        println!("{out}");
    };
    emit(&norito::encode_canonical(id).unwrap());
    emit(&norito::encode_canonical(&tx).unwrap());
    emit(Hash::from(tx.try_hash_as_entrypoint().unwrap()).as_ref());
    for salt in [0, 127, 255] {
        for deadline in [0, 1, 0x1020_3040_5060_7080, u64::MAX] {
            let value =
                try_compute_sealed_transaction_commitment(id, &tx, [salt; 32], deadline).unwrap();
            emit(value.as_ref());
        }
    }
}
