//! Public execution-key pins for a fresh four-seat Taira root. No witness,
//! private key or height-one execution proof is supplied at this stage.

use super::*;
use iroha_data_model::{
    parameter::system::ConsensusMode,
    sumeragi::epoch::BeaconEpochBindingV1,
    sumeragi_finality::{
        MAX_SIGNED_GENESIS_BYTES_V1, SignedGenesisPinsV1, authenticate_signed_genesis_v1,
    },
};
use iroha_model_base::peer::PeerId;

const SEATS: usize = 4;
const OUTPUT: &str = "pins.norito";

fn digest(value: &str) -> Result<[u8; 32], &'static str> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes).map_err(|_| "expected SHA-256 as 64 hex digits")?;
    Ok(bytes)
}

#[derive(Parser)]
#[command(
    name = "pins",
    about = "Install authenticated four-seat execution pins for the enrolled PQ validator"
)]
pub(super) struct Request {
    /// Original framed, signed genesis.
    #[arg(long)]
    genesis: PathBuf,
    /// Independently verified SHA-256 of the exact signed file.
    #[arg(long, value_parser = digest)]
    genesis_sha256: [u8; 32],
    /// Network identifier from the approved genesis.
    #[arg(long)]
    network_id: NetworkId,
    /// Exact chain label.
    #[arg(long)]
    chain: String,
    /// Public enrollment.norito from each of the four seats. Repeat four times.
    #[arg(long, required = true)]
    enrollment: Vec<PathBuf>,
}

impl Request {
    /// The exchange order does not confer authority. The signed native
    /// committee alone determines the ordering of the execution keys.
    fn prepare(self, local: &Enrollment, execution: &PublicKey) -> io::Result<Vec<u8>> {
        if self.network_id != local.network_id
            || self.enrollment.len() != SEATS
            || usize::from(local.replicas) != SEATS - 1
            || !local.retain_public_stock
        {
            return Err(refused(
                "expected this network and four Stock enrollments with three replicas",
            ));
        }
        let mut assignments = BTreeMap::new();
        for path in self.enrollment {
            let (seat, key): (PublicKey, PublicKey) = decode(&iroha_fs::read_regular(path, 8192)?)?;
            if !is_mldsa(&seat)
                || !is_mldsa(&key)
                || seat == local.genesis_authority
                || key == local.genesis_authority
                || assignments.insert(PeerId::new(seat), key).is_some()
            {
                return Err(refused(
                    "invalid, repeated or conflicting validator enrollment",
                ));
            }
        }
        if assignments.get(&PeerId::new(local.validator.clone())) != Some(execution)
            || assignments
                .values()
                .any(|key| assignments.contains_key(&PeerId::new(key.clone())))
        {
            return Err(refused(
                "wrong local execution assignment or shared consensus key",
            ));
        }
        let block = iroha_fs::read_regular(
            &self.genesis,
            MAX_SIGNED_GENESIS_BYTES_V1.min(MAX_FINALITY_BLOCK_BYTES),
        )?;
        let pins = SignedGenesisPinsV1 {
            chain_id: self.chain.clone(),
            network_id: self.network_id,
            genesis_hash: self.network_id.into_genesis_hash(),
            signed_genesis_sha256: self.genesis_sha256,
            genesis_public_key: local.genesis_authority.clone(),
            roster: assignments.keys().cloned().collect(),
            mode: ConsensusMode::Npos,
        };
        let authenticated = authenticate_signed_genesis_v1(&block, &pins)
            .map_err(|_| refused("signed genesis does not match the independent pins"))?;
        if authenticated.epoch().authorization.beacon != BeaconEpochBindingV1::PqV1 {
            return Err(refused("Taira Stock requires the signed PQ beacon"));
        }
        let keys = assignments.into_values().collect::<Vec<_>>();
        // Reuse the publisher's verifier for the complete ordered key set,
        // including distinct execution keys. Startup still verifies execution.
        let verifier = SumeragiPqVerifierV1::new(
            authenticated.block(),
            self.network_id,
            &self.chain,
            authenticated.validators().to_vec(),
            keys.clone(),
        )
        .map_err(|_| refused("invalid native or execution roster"))?;
        verifier
            .require_native_mldsa_without_bls_beacon()
            .map_err(|_| refused("Taira Stock requires ML-DSA voting and the PQ beacon"))?;
        let payload: Pins = (block.to_vec(), self.network_id, self.chain, keys);
        encode(&payload, PIN_LIMIT)
    }

    pub(super) fn install(self, cwd: &Path) -> io::Result<()> {
        let owner = OwnerDirectory::open(cwd)?;
        let root = owner.open_private_child(ROOT)?;
        let custody = root.open_child(CUSTODY)?;
        let (local, predecessor) = load(&root, &custody)?;
        if predecessor.is_some() {
            return Err(refused("ordinary pins cannot authorize a migration"));
        }
        let execution = complete_execution_key(&root, &custody, &local)?;
        let bytes = self.prepare(&local, &execution)?;
        custody.revalidate()?;
        root.revalidate()?;
        if let Some(previous) = root.read_optional(OUTPUT, PIN_LIMIT)? {
            if previous.as_slice() != bytes.as_slice() {
                return Err(refused("refusing to replace different PQ pins"));
            }
        } else {
            root.write_atomic(OUTPUT, &bytes, PublishMode::CreateNew)?;
        }
        root.revalidate()?;
        root.sync()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;
    use sha2::{Digest as _, Sha256};

    #[test]
    fn pins_refuse_a_matching_mldsa_genesis_with_the_threshold_beacon() -> io::Result<()> {
        let fixture = NativeFinalityFixture::start_mldsa_npos("strict-test");
        let home = tempfile::tempdir()?;
        let wire = fixture.genesis().encode_wire().unwrap();
        let genesis = home.path().join("genesis.signed.nrt");
        std::fs::write(&genesis, &wire)?;
        let mut enrollment = Vec::new();
        let mut keys = Vec::new();
        for (i, member) in fixture.genesis_proof().committee.iter().enumerate() {
            let path = home.path().join(format!("public-{i}.norito"));
            let key =
                KeyPair::try_from_seed(vec![100 + u8::try_from(i).unwrap(); 32], Algorithm::MlDsa)
                    .unwrap()
                    .public_key()
                    .clone();
            std::fs::write(
                &path,
                encode(&(member.public_key.clone(), key.clone()), 8192)?,
            )?;
            enrollment.push(path);
            keys.push(key);
        }
        let authority = fixture
            .genesis()
            .external_transactions()
            .next()
            .unwrap()
            .bound_authority_witness()
            .unwrap()
            .view()
            .single_public_key()
            .unwrap();
        let local = Enrollment {
            network_id: fixture.network_id(),
            genesis_authority: authority,
            validator: fixture.genesis_proof().committee[0].public_key.clone(),
            replicas: 3,
            retain_public_stock: true,
        };
        let request = Request {
            genesis,
            genesis_sha256: Sha256::digest(&wire).into(),
            network_id: fixture.network_id(),
            chain: fixture.chain_id().to_owned(),
            enrollment,
        };
        let error = request.prepare(&local, &keys[0]).unwrap_err();
        assert!(error.to_string().contains("signed PQ beacon"), "{error}");
        Ok(())
    }
}
