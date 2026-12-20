//! Explicit second commissioning profile for Taira's original NPoS root.
//! The offline enrollment selects the mode. Public proofs cannot switch it.

use super::*;
use iroha_data_model::sumeragi_finality::{
    SumeragiFinalityProof,
    pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
    taira_history::{TairaEncodingBoundaryV1, TairaOriginV1},
};

const LOCAL_TAIRA: &str = "taira-local.norito";
pub(super) const PINS: &str = "taira-pins.norito";
type Seats = Vec<(PublicKey, PublicKey)>;

// The first field is the canonical original H1 SumeragiFinalityProof.
// H is the final BLS height. Execution keys and (native, witness) pairs
// are both in H+1 seat order.
pub(super) type TairaPins = (
    Vec<u8>,
    NetworkId,
    String,
    u64,
    [u8; 32],
    Vec<PublicKey>,
    Seats,
);

fn validate(local: &Enrollment) -> io::Result<()> {
    if local.network_id.as_bytes() != &TAIRA_NETWORK_ID_V1
        || !is_mldsa(&local.validator)
        || local.validator == local.genesis_authority
        || !(2..=PqFinalityArchiveV1::MAX_MIRRORS).contains(&usize::from(local.replicas))
    {
        return Err(refused("invalid Taira validator enrollment"));
    }
    Ok(())
}

pub(super) fn enroll(cwd: &Path, local: Enrollment) -> io::Result<()> {
    validate(&local)?;
    let encoded = encode(&(TAIRA_CHAIN_ID_V1.to_owned(), local.clone()), 8192)?;
    initialize(cwd, &local, LOCAL_TAIRA, &encoded)
}

pub(super) fn load_enrollment(
    root: &PrivateDirectory,
    custody: &PrivateDirectory,
) -> io::Result<(Enrollment, bool)> {
    match (
        custody.read_optional(LOCAL, 8192)?,
        custody.read_optional(LOCAL_TAIRA, 8192)?,
    ) {
        (Some(bytes), None) if root.read_optional(PINS, 1)?.is_none() => {
            let local = decode(&bytes)?;
            validate_local(&local)?;
            Ok((local, false))
        }
        (None, Some(bytes)) if root.read_optional("pins.norito", 1)?.is_none() => {
            let (chain, local): (String, Enrollment) = decode(&bytes)?;
            if chain != TAIRA_CHAIN_ID_V1 {
                return Err(refused("unexpected Taira enrollment chain"));
            }
            validate(&local)?;
            Ok((local, true))
        }
        _ => Err(refused("missing or conflicting PQ commissioning profiles")),
    }
}

// Only an explicit offline profile can select the staged, read-only archive.
// The service calls this after successful authenticated startup on Taira.
pub(super) fn history(cwd: &Path) -> io::Result<Option<PrivateDirectory>> {
    let root = OwnerDirectory::open(cwd)?.open_private_child(ROOT)?;
    let (_, migration) = load_enrollment(&root, &root.open_child("custody")?)?;
    migration
        .then(|| root.open_child("taira-history"))
        .transpose()
}

pub(super) fn verify(
    recovered: &RecoveredGenesisV1,
    local: &Enrollment,
    pins: TairaPins,
    encoding: TairaEncodingBoundaryV1,
) -> io::Result<(SumeragiPqVerifierV1, Seats)> {
    validate(local)?;
    let (wire, network, chain, height, result, keys, seats) = pins;
    if local.network_id != recovered.network
        || network != recovered.network
        || chain != recovered.chain
        || chain != TAIRA_CHAIN_ID_V1
        || wire.len() > PqArchivedDecisionV1::MAX_NATIVE_BYTES
        || keys.len() > MAX_VALIDATORS_PER_HEIGHT
        || seats.len() != keys.len()
    {
        return Err(refused("wrong Taira network, chain or assignment"));
    }
    let proof: SumeragiFinalityProof = decode(&wire)?;
    if proof != recovered.proof {
        return Err(refused("staged Taira origin differs from the pinned proof"));
    }
    let genesis =
        TairaOriginV1::authenticate(&proof).map_err(|_| refused("invalid Taira genesis proof"))?;
    if genesis.authority() != &local.genesis_authority
        || genesis
            .validators()
            .iter()
            .any(|v| v.public_key == local.genesis_authority)
    {
        return Err(refused("wrong or reused Taira genesis authority"));
    }
    let mut verifier = SumeragiPqVerifierV1::new_taira_archive(
        &proof,
        network,
        &chain,
        genesis.validators().to_vec(),
        encoding,
        (height, result),
        keys,
    )
    .map_err(|_| refused("invalid Taira voting migration pins"))?;
    verifier
        .verify_genesis(&recovered.proof)
        .map_err(|_| refused("local Taira genesis failed verification"))?;
    Ok((verifier, seats))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn public(seed: u8, algorithm: Algorithm) -> PublicKey {
        KeyPair::try_from_seed(vec![seed; 32], algorithm)
            .unwrap()
            .public_key()
            .clone()
    }

    #[test]
    fn commissioning_accepts_only_the_exact_staged_original_genesis() {
        let wire = include_bytes!("../../../../fixtures/sumeragi/taira-adoption/1.norito");
        let proof: SumeragiFinalityProof = decode(wire).unwrap();
        let origin = TairaOriginV1::authenticate(&proof).unwrap();
        let network = origin.initial_epoch().network_id;
        let mut recovered = RecoveredGenesisV1 {
            network,
            chain: TAIRA_CHAIN_ID_V1.to_owned(),
            proof,
        };
        let local = Enrollment {
            network_id: network,
            genesis_authority: origin.authority().clone(),
            validator: public(11, Algorithm::MlDsa),
            replicas: 3,
            retain_public_stock: false,
        };
        let pins: TairaPins = (
            wire.to_vec(),
            network,
            TAIRA_CHAIN_ID_V1.to_owned(),
            28800,
            [1; 32],
            (1..=4).map(|n| public(n, Algorithm::MlDsa)).collect(),
            (11..=14)
                .map(|n| {
                    (
                        public(n, Algorithm::MlDsa),
                        public(n + 10, Algorithm::MlDsa),
                    )
                })
                .collect(),
        );
        let second: SumeragiFinalityProof = decode(include_bytes!(
            "../../../../fixtures/sumeragi/taira-adoption/2.norito"
        ))
        .unwrap();
        let third: SumeragiFinalityProof = decode(include_bytes!(
            "../../../../fixtures/sumeragi/taira-adoption/3.norito"
        ))
        .unwrap();
        let later: SumeragiFinalityProof = decode(include_bytes!(
            "../../../../fixtures/sumeragi/taira-adoption/31.norito"
        ))
        .unwrap();
        let encoding = TairaEncodingBoundaryV1 {
            network,
            foundation_height: 2,
            foundation_block: second.block_header.hash(),
            last_archived: 3,
            archived_block: third.block_header.hash(),
            archived_result: [3; 32],
            current_block: later.block_header.hash(),
            current_result: [4; 32],
        };
        let (mut reader, _) = verify(&recovered, &local, pins.clone(), encoding).unwrap();
        assert!(reader.uses_taira_archive(3));
        assert!(!reader.uses_taira_archive(4));
        reader.verify_taira_archive_step(&second).unwrap();
        assert_eq!(reader.authenticated_height(), Some(2));
        assert!(reader.tip_digest().is_none());
        let mut wrong = pins.clone();
        wrong.0 = origin.proposal().to_vec();
        assert!(verify(&recovered, &local, wrong, encoding).is_err());
        recovered.proof.committee.swap(0, 1);
        assert!(verify(&recovered, &local, pins, encoding).is_err());
    }

    #[test]
    fn enrollment_is_local_to_original_taira_and_refuses_mode_confusion() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        let mut local = Enrollment {
            network_id:
                "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774"
                    .parse()
                    .unwrap(),
            genesis_authority: public(13, Algorithm::Ed25519),
            validator: public(19, Algorithm::MlDsa),
            replicas: 3,
            retain_public_stock: false,
        };
        assert!(super::super::enroll(home.path(), local.clone()).is_err());
        let mut wrong = local.clone();
        wrong.network_id = NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"other chain")),
        );
        assert!(enroll(home.path(), wrong).is_err());
        let mut wrong = local.clone();
        wrong.validator = local.genesis_authority.clone();
        assert!(enroll(home.path(), wrong).is_err());
        enroll(home.path(), local.clone())?;
        assert!(enroll(home.path(), local.clone()).is_err());
        let root = OwnerDirectory::open(home.path())?.open_private_child(ROOT)?;
        let custody = root.open_child("custody")?;
        let (recovered, migration) = load_enrollment(&root, &custody)?;
        assert!(migration);
        assert_eq!(recovered.validator, local.validator);
        assert!(history(home.path()).is_err());
        let staged = root.create_child("taira-history")?;
        assert_eq!(
            history(home.path())?.unwrap().identity()?,
            staged.identity()?
        );
        let (validator, execution): (PublicKey, PublicKey) =
            decode(&root.open_child("export")?.read(ENROLLMENT, 8192)?)?;
        assert_eq!(validator, local.validator);
        assert_ne!(validator, execution);
        assert!(is_mldsa(&execution));
        root.write_atomic("pins.norito", &[1], PublishMode::CreateNew)?;
        assert!(load_enrollment(&root, &custody).is_err());
        local.genesis_authority = public(12, Algorithm::MlDsa);
        assert!(validate_local(&local).is_ok());
        custody.write_atomic(LOCAL, &encode(&local, 8192)?, PublishMode::CreateNew)?;
        assert!(load_enrollment(&root, &custody).is_err());
        Ok(())
    }
}
