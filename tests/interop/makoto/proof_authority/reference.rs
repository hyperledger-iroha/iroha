//! Compare the registered signer and Initial executor for one externally signed stock VerifyProof.
use iroha_crypto::Hash;
use iroha_data_model::{
    sumeragi_finality::{WorldStateSnapshotV1 as World, world_state_value_hash_v1 as hash},
    transaction::SignedTransaction,
};
use std::{env, fs, path::PathBuf};

fn main() {
    let mut args = env::args_os().skip(1).map(PathBuf::from);
    let tx: SignedTransaction =
        norito::decode_canonical(&fs::read(args.next().unwrap()).unwrap()).unwrap();
    let world: World = norito::decode_canonical(&fs::read(args.next().unwrap()).unwrap()).unwrap();
    let output = args.next().unwrap();
    let key = hash(tx.authority()).unwrap();
    fs::write(output.join("account"), key.as_ref()).unwrap();
    let tag = b"iroha:world-net-delta:executor:v1\0\0";
    let expected_executor = Hash::new(tag);
    for name in [
        "original",
        "unknown-account",
        "foreign-executor",
        "other-account-details",
    ] {
        let mut cut = world.clone();
        match name {
            "unknown-account" => cut
                .entries
                .retain(|row| !(row.field_id == "world.accounts" && row.key_hash == Some(key))),
            "foreign-executor" => {
                cut.entries
                    .iter_mut()
                    .find(|row| row.field_id == "world.executor")
                    .unwrap()
                    .value_hash = Hash::new(b"a different executor")
            }
            "other-account-details" => {
                cut.entries
                    .iter_mut()
                    .find(|row| row.field_id == "world.accounts" && row.key_hash == Some(key))
                    .unwrap()
                    .value_hash = Hash::new(b"different details")
            }
            _ => {}
        }
        cut.entries.sort_by(|a, b| {
            (&a.field_id, a.kind, a.key_hash).cmp(&(&b.field_id, b.kind, b.key_hash))
        });
        let member = cut
            .entries
            .iter()
            .any(|r| r.field_id == "world.accounts" && r.key_hash == Some(key));
        let native = cut
            .entries
            .iter()
            .any(|r| r.field_id == "world.executor" && r.value_hash == expected_executor);
        let accepted = member && native;
        assert_eq!(
            accepted,
            name == "original" || name == "other-account-details"
        );
        fs::write(
            output.join(format!("{name}.world")),
            norito::to_bytes(&cut).unwrap(),
        )
        .unwrap();
        fs::write(
            output.join(format!("{name}.root")),
            cut.root().unwrap().as_ref(),
        )
        .unwrap();
        println!("{name} {accepted}");
    }
}
