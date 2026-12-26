//! Council-signed single-file objects for tests. No product code uses this module.
use iroha_crypto::{Algorithm, KeyPair, Signature};
use iroha_fs::{PrivateDirectory, PublishMode};
use sorafs_car::{CarBuildPlan, CarWriter};
use sorafs_manifest::{CouncilSignature, DagCodecId, ManifestBuilder, PinPolicy, chunker_registry};
use std::path::Path;

/// A public object with everything that its exit and its readers need.
pub struct PinnedObject {
    /// Manifest digest.
    pub id: [u8; 32],
    /// Canonical manifest.
    pub manifest: Vec<u8>,
    /// Standalone chunk plan, as `single_file_plan` takes it.
    pub plan: Vec<u8>,
    /// Content.
    pub payload: Vec<u8>,
}
impl PinnedObject {
    /// Sign a manifest for `payload` with a fixed test key.
    ///
    /// # Panics
    /// Panics for an empty payload.
    pub fn new(payload: &[u8]) -> Self {
        let plan = CarBuildPlan::single_file(payload).unwrap();
        let car = CarWriter::new(&plan, payload)
            .unwrap()
            .write_to(std::io::sink())
            .unwrap();
        let mut manifest = ManifestBuilder::new()
            .root_cid(car.root_cids[0].clone())
            .dag_codec(DagCodecId(car.dag_codec))
            .chunking_from_registry(chunker_registry::default_descriptor().id)
            .chunk_digest_sha3_256(sorafs_car::compute_chunk_plan_digest_sha3(&plan.chunks))
            .por_root(sorafs_car::compute_por_root(payload, &plan).unwrap())
            .content_length(plan.content_length)
            .car_digest(*car.car_archive_digest.as_bytes())
            .car_size(car.car_size)
            .pin_policy(PinPolicy {
                retention_epoch: 100,
                ..Default::default()
            })
            .build()
            .unwrap();
        // The council signs the manifest without signatures. The pin identity covers them.
        let unsigned = *manifest.digest().unwrap().as_bytes();
        let council = KeyPair::from_seed(vec![0x44; 32], Algorithm::Ed25519);
        manifest
            .governance
            .council_signatures
            .push(CouncilSignature {
                signer: council
                    .public_key()
                    .try_to_bytes()
                    .unwrap()
                    .1
                    .try_into()
                    .unwrap(),
                signature: Signature::new(council.private_key(), &unsigned)
                    .payload()
                    .to_vec(),
            });
        Self {
            id: *manifest.digest().unwrap().as_bytes(),
            manifest: manifest.encode().unwrap(),
            plan: sorafs_car::fetch_plan::chunk_fetch_plan_to_string(&plan)
                .unwrap()
                .into_bytes(),
            payload: payload.to_vec(),
        }
    }

    /// Publish the object in the pin directory of an exit.
    ///
    /// # Panics
    /// Panics if the directory is unusable or already holds the object.
    pub fn store(&self, pins: &Path) {
        let entry = PrivateDirectory::open_or_create(pins)
            .unwrap()
            .create_child(hex::encode(self.id))
            .unwrap();
        for (name, bytes) in [
            ("manifest.norito", &self.manifest),
            ("payload.bin", &self.payload),
        ] {
            entry
                .write_atomic(name, bytes, PublishMode::CreateNew)
                .unwrap();
        }
    }
}

#[test]
fn an_object_opens_at_the_exit_and_at_the_reader() {
    use super::{PublicReadSource, ReadRequest, single_file_plan};
    let object = PinnedObject::new(&[7; 300_000]);
    let plan = single_file_plan(&object.manifest, &object.plan).unwrap();
    assert_eq!(plan.content_length, 300_000);
    let source =
        PublicReadSource::single_file(object.id, object.manifest.clone(), object.payload.clone())
            .unwrap();
    assert!(source.read(ReadRequest::Manifest(object.id)).is_ok());
}
