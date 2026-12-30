//! Private test enrollment. Each process publishes only its two public keys.
use super::*;
use iroha_crypto::PublicKey;
use iroha_fs::PublishMode;
use rand::TryRng as _;
use zeroize::Zeroizing;

const CUSTODY: &str = ".stock-test-custody";
const INTENT: &str = "signer";
const PIN_LIMIT: usize = 8192;

pub(super) struct Enrollment {
    pub(super) signer: PqFinalitySignerV1,
    pub(super) finality: PublicKey,
    pub(super) witness: KeyPair,
}

fn load_key(directory: &PrivateDirectory, name: &str) -> io::Result<KeyPair> {
    let seed = directory.read(name, 32)?;
    if seed.len() != 32 {
        return Err(refused("incomplete Stock validator seed"));
    }
    KeyPair::try_from_seed(seed.to_vec(), Algorithm::MlDsa)
        .map_err(|_| refused("Stock validator key unavailable"))
}

/// Create both seeds and the initial durable signing record before publishing
/// any pin. An interrupted or incomplete commissioning fails closed. After
/// launch the original enrollment and signing intent must both survive.
pub(super) fn provision(
    cwd: &OwnerDirectory,
    root: &PrivateDirectory,
    network: NetworkId,
    identity: &NodeIdentity,
) -> io::Result<Enrollment> {
    // Only the path component is shortened. Commissioning still checks
    // the complete validator key against the signed genesis and slot.
    let key = identity.node_id.public_key();
    if key.try_algorithm().ok() != Some(Algorithm::MlDsa) {
        return Err(refused("Stock requires an ML-DSA validator"));
    }
    let node = key.to_bytes().1;
    let digest = iroha_crypto::Hash::new(node);
    let name = format!("keys-{}.norito", hex::encode(digest.as_ref()));
    let published = root.read_optional(&name, PIN_LIMIT)?;
    if published.is_none() && root.read_optional("start.norito", START_LIMIT)?.is_some() {
        return Err(refused("missing original Stock validator enrollment"));
    }
    let (custody, fresh) = match cwd.open_private_child_optional(CUSTODY)? {
        Some(directory) => (directory, false),
        None if published.is_some() => {
            return Err(refused("missing original Stock validator custody"));
        }
        None => {
            let mut seeds = Zeroizing::new([0_u8; 64]);
            rand::rngs::SysRng
                .try_fill_bytes(seeds.as_mut())
                .map_err(|_| refused("Stock validator entropy unavailable"))?;
            let directory = cwd.publish_private_child(
                CUSTODY,
                &[
                    ("node.bin", node),
                    ("network.bin", network.as_bytes()),
                    ("finality.bin", &seeds[..32]),
                    ("witness.bin", &seeds[32..]),
                ],
            )?;
            (directory, true)
        }
    };
    if custody.read("node.bin", node.len())?.as_slice() != node
        || custody.read("network.bin", 32)?.as_slice() != network.as_bytes()
    {
        return Err(refused("wrong Stock validator custody"));
    }
    let key = load_key(&custody, "finality.bin")?;
    let witness = load_key(&custody, "witness.bin")?;
    let finality = key.public_key().clone();
    if &finality == witness.public_key() {
        return Err(refused("Stock validator keys must be independent"));
    }
    let frame = norito::encode_canonical(&(finality.clone(), witness.public_key().clone()))
        .map_err(|_| refused("cannot encode Stock validator enrollment"))?;
    if frame.len() > PIN_LIMIT
        || published
            .as_ref()
            .is_some_and(|pin| pin.as_slice() != frame.as_slice())
    {
        return Err(refused("Stock validator enrollment changed"));
    }
    let intent = if fresh {
        custody.create_child(INTENT)?
    } else {
        custody.open_child(INTENT)?
    };
    let signer = if fresh {
        PqFinalitySignerV1::create(intent.path(), network, identity, key)
    } else {
        PqFinalitySignerV1::open(intent.path(), identity, key)
    }
    .map_err(|_| refused("missing or inconsistent Stock signing record"))?;
    intent.revalidate()?;
    custody.revalidate()?;
    if published.is_none() {
        root.write_atomic(name, &frame, PublishMode::CreateNew)?;
    }
    Ok(Enrollment {
        signer,
        finality,
        witness,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, HashOf};
    use iroha_model_base::peer::PeerId;

    #[test]
    fn restart_keeps_both_keys_and_never_replaces_missing_state() -> io::Result<()> {
        let temporary = tempfile::tempdir()?;
        let cwd = OwnerDirectory::open(temporary.path())?;
        let root = cwd.create_private_child("public")?;
        let identity = NodeIdentity {
            node_id: PeerId::new(
                KeyPair::random_with_algorithm(Algorithm::MlDsa)
                    .public_key()
                    .clone(),
            ),
            config_fingerprint: Hash::new(b"Stock test enrollment"),
        };
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"genesis")));
        let initial = provision(&cwd, &root, network, &identity)?;
        let pins = (
            initial.finality.clone(),
            initial.witness.public_key().clone(),
        );
        assert_ne!(pins.0, pins.1);
        assert!(provision(&cwd, &root, network, &identity).is_err());
        drop(initial);
        root.write_atomic("start.norito", b"started", PublishMode::CreateNew)?;
        let recovered = provision(&cwd, &root, network, &identity)?;
        assert_eq!(pins.0, recovered.finality);
        assert_eq!(&pins.1, recovered.witness.public_key());
        drop(recovered);
        let other =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"reset")));
        assert!(provision(&cwd, &root, other, &identity).is_err());
        let vault = temporary.path().join(CUSTODY);
        for name in [INTENT, "finality.bin", "witness.bin"] {
            let file = vault.join(name);
            let parked = vault.join("parked");
            std::fs::rename(&file, &parked)?;
            assert!(provision(&cwd, &root, network, &identity).is_err());
            assert!(!file.exists());
            std::fs::rename(&parked, &file)?;
        }
        std::fs::rename(&vault, temporary.path().join("parked"))?;
        assert!(provision(&cwd, &root, network, &identity).is_err());
        assert!(!vault.exists());
        Ok(())
    }
}
