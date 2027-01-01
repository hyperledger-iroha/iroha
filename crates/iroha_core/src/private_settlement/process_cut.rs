//! One-shot process cuts at the durable private-settlement boundaries.
//!
//! Real-process restart trials need a validator to stop at an exact persistence
//! boundary (`specs/private_settlement.md`, "Real-network fault matrix"). Only unit
//! tests and the non-shipping `test-network-private-settlement-evidence` daemon
//! compile this module; it adds no node configuration and changes no protocol value.
//!
//! The harness writes one command, bound to one public bundle id and one boundary,
//! into the peer's owner-only control directory. The first time that peer passes the
//! boundary it publishes a durable acknowledgement and aborts. The acknowledgement is
//! created exclusively, so the restarted process never repeats the same command.
//! Every call site runs after its own record is durable. An unusable command is logged
//! and stops nothing, so a trial cannot mistake it for a cut: no acknowledgement exists.

use std::{env, io, sync::OnceLock};

use iroha_crypto::{Hash, sha256};
use iroha_data_model::{
    isi::private_settlement::{
        FinalizeAtomicPrivateSettlementV1, RegisterAtomicPrivateSettlementPrepareV1,
    },
    transaction::SignedTransaction,
};
use iroha_fs::{PrivateDirectory, PublishMode};

use crate::json_macros::{JsonDeserialize, JsonSerialize};

const CONTROL_DIR_ENV: &str = "IROHA_TEST_PRIVATE_SETTLEMENT_ROUTE_CONTROL_DIR";
const COMMAND_FILE: &str = "private-settlement-process-cut-command.norito.json";
const FORMAT_VERSION: u64 = 1;
const MAX_COMMAND_BYTES: usize = 1024;

/// A point after which the named evidence is durable, or the named State visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Boundary {
    /// The certified restricted sidecar replaced its provisional record.
    Sidecar,
    /// The verified delta and its local reservations are staged.
    StagedDelta,
    /// The Prepare certificate is retained.
    PrepareQc,
    /// The Commit certificate is retained.
    CommitQc,
    /// Kura holds the certified block that carries Register.
    RegisterKura,
    /// State shows the block that carries Register.
    RegisterWorld,
    /// Kura holds the certified block that carries Finalize.
    FinalizeKura,
    /// State shows the block that carries Finalize.
    FinalizeWorld,
    /// The committee record is reconciled with the committed receipt.
    Receipt,
}

impl Boundary {
    const ALL: [Self; 9] = [
        Self::Sidecar,
        Self::StagedDelta,
        Self::PrepareQc,
        Self::CommitQc,
        Self::RegisterKura,
        Self::RegisterWorld,
        Self::FinalizeKura,
        Self::FinalizeWorld,
        Self::Receipt,
    ];

    const fn as_str(self) -> &'static str {
        match self {
            Self::Sidecar => "sidecar",
            Self::StagedDelta => "staged_delta",
            Self::PrepareQc => "prepare_qc",
            Self::CommitQc => "commit_qc",
            Self::RegisterKura => "register_kura",
            Self::RegisterWorld => "register_world",
            Self::FinalizeKura => "finalize_kura",
            Self::FinalizeWorld => "finalize_world",
            Self::Receipt => "receipt",
        }
    }
}

/// Which side of State publication a certified block has reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CarrierStage {
    /// The block and its certificate are durable in Kura.
    Kura,
    /// The block is the applied State.
    World,
}

// Fields stay in alphabetical order: the derived writer is then the canonical form.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
struct Command {
    boundary: String,
    bundle_id: String,
    format_version: u64,
    revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
struct Acknowledgement {
    boundary: String,
    bundle_id: String,
    command_sha256: String,
    format_version: u64,
    process_id: u64,
    revision: u64,
}

/// One validated command and the digest of its exact bytes.
struct Armed {
    boundary: Boundary,
    command: Command,
    sha256: String,
}

struct Controller {
    root: PrivateDirectory,
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn json<T: norito::json::JsonSerialize>(value: &T) -> io::Result<Vec<u8>> {
    norito::json::to_json(value)
        .map(String::into_bytes)
        .map_err(|_| invalid("process-cut JSON"))
}

fn acknowledgement_file(revision: u64) -> String {
    format!("private-settlement-process-cut-ack-{revision}.norito.json")
}

impl Controller {
    fn armed(&self) -> io::Result<Option<Armed>> {
        let Some(bytes) = self.root.read_optional(COMMAND_FILE, MAX_COMMAND_BYTES)? else {
            return Ok(None);
        };
        let command: Command =
            norito::json::from_slice(&bytes).map_err(|_| invalid("process-cut command"))?;
        if json(&command)? != bytes.as_slice()
            || command.format_version != FORMAT_VERSION
            || command.revision == 0
        {
            return Err(invalid("noncanonical process-cut command"));
        }
        let boundary = Boundary::ALL
            .into_iter()
            .find(|boundary| boundary.as_str() == command.boundary)
            .ok_or_else(|| invalid("unknown process-cut boundary"))?;
        Ok(Some(Armed {
            boundary,
            sha256: hex::encode(sha256(&bytes)),
            command,
        }))
    }

    /// Acknowledge `armed` durably. `false` means that an earlier process already did.
    fn acknowledge(&self, armed: Armed) -> io::Result<bool> {
        let revision = armed.command.revision;
        let acknowledgement = Acknowledgement {
            boundary: armed.command.boundary,
            bundle_id: armed.command.bundle_id,
            command_sha256: armed.sha256,
            format_version: FORMAT_VERSION,
            process_id: std::process::id().into(),
            revision,
        };
        match self.root.write_atomic(
            acknowledgement_file(revision),
            &json(&acknowledgement)?,
            PublishMode::CreateNew,
        ) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Return whether this process must stop after passing `boundary` for `bundle_id`.
    fn reached(&self, boundary: Boundary, bundle_id: &Hash) -> io::Result<bool> {
        match self.armed()? {
            Some(armed)
                if armed.boundary == boundary
                    && armed.command.bundle_id == hex::encode(bundle_id.as_ref()) =>
            {
                self.acknowledge(armed)
            }
            _ => Ok(false),
        }
    }

    /// Return whether this process must stop after `payload` passed `stage`.
    ///
    /// The payload is decoded only for an armed carrier boundary of this stage. Bytes that
    /// are not a block proposal, such as a lane batch, carry no settlement carrier.
    fn carrier_reached(&self, stage: CarrierStage, payload: &[u8]) -> io::Result<bool> {
        let Some(armed) = self.armed()? else {
            return Ok(false);
        };
        let register = match (armed.boundary, stage) {
            (Boundary::RegisterKura, CarrierStage::Kura)
            | (Boundary::RegisterWorld, CarrierStage::World) => true,
            (Boundary::FinalizeKura, CarrierStage::Kura)
            | (Boundary::FinalizeWorld, CarrierStage::World) => false,
            _ => return Ok(false),
        };
        let Ok(block) = crate::sumeragi::payload::decode(payload) else {
            return Ok(false);
        };
        if block
            .external_transactions()
            .filter_map(|transaction| carrier_bundle(transaction, register))
            .any(|bundle_id| hex::encode(bundle_id.as_ref()) == armed.command.bundle_id)
        {
            self.acknowledge(armed)
        } else {
            Ok(false)
        }
    }
}

/// The bundle of a direct Register (`register`) or Finalize carrier in `transaction`.
fn carrier_bundle(transaction: &SignedTransaction, register: bool) -> Option<Hash> {
    transaction
        .instructions()
        .explicit_instructions()
        .find_map(|instruction| {
            let instruction = instruction.as_any();
            if register {
                instruction
                    .downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>()
                    .map(|carrier| carrier.barrier.manifest.bundle_id)
            } else {
                instruction
                    .downcast_ref::<FinalizeAtomicPrivateSettlementV1>()
                    .map(|carrier| carrier.commit_bundle.manifest.bundle_id)
            }
        })
}

fn controller() -> Option<&'static Controller> {
    static CONTROLLER: OnceLock<Option<Controller>> = OnceLock::new();
    CONTROLLER
        .get_or_init(|| {
            let root = env::var_os(CONTROL_DIR_ENV)?;
            match PrivateDirectory::open(root) {
                Ok(root) => Some(Controller { root }),
                Err(error) => {
                    iroha_logger::error!(%error, "process-cut control directory is unusable");
                    None
                }
            }
        })
        .as_ref()
}

fn stop_if(reached: io::Result<bool>) {
    match reached {
        Ok(false) => {}
        // Drop nothing and flush nothing: only what is already durable may survive.
        Ok(true) => std::process::abort(),
        Err(error) => iroha_logger::error!(%error, "process-cut command was not applied"),
    }
}

/// Stop here when the harness armed `boundary` for `bundle_id`.
pub(crate) fn after(boundary: Boundary, bundle_id: &Hash) {
    if let Some(controller) = controller() {
        stop_if(controller.reached(boundary, bundle_id));
    }
}

/// Stop here when the harness armed `stage` for a carrier in this block `payload`.
pub(crate) fn after_carrier(stage: CarrierStage, payload: &[u8]) {
    if let Some(controller) = controller() {
        stop_if(controller.carrier_reached(stage, payload));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use iroha_data_model::transaction::TransactionBuilder;

    use super::*;
    use crate::private_settlement::{
        carrier::tests::original_carrier_instructions,
        coordinator::tests::certified_commit_bundle_fixture,
    };

    fn fixture() -> (tempfile::TempDir, Controller) {
        let tmp = tempfile::tempdir().unwrap();
        let root =
            PrivateDirectory::open_or_create(tmp.path().canonicalize().unwrap().join("control"))
                .unwrap();
        (tmp, Controller { root })
    }

    fn command(boundary: Boundary, bundle_id: &Hash, revision: u64) -> Command {
        Command {
            boundary: boundary.as_str().to_owned(),
            bundle_id: hex::encode(bundle_id.as_ref()),
            format_version: FORMAT_VERSION,
            revision,
        }
    }

    fn install(controller: &Controller, bytes: &[u8]) {
        controller
            .root
            .write_atomic(COMMAND_FILE, bytes, PublishMode::Replace)
            .unwrap();
    }

    /// The environment variable through which a child process receives its control directory.
    pub(crate) const CONTROL_DIR: &str = CONTROL_DIR_ENV;

    /// Arm `boundary` for `bundle_id` in a new control directory, as the harness does.
    pub(crate) fn arm(control: &std::path::Path, boundary: Boundary, bundle_id: &Hash) {
        let root = PrivateDirectory::open_or_create(control).unwrap();
        install(
            &Controller { root },
            &json(&command(boundary, bundle_id, 1)).unwrap(),
        );
    }

    #[test]
    fn armed_returns_the_exact_installed_command() {
        let (_tmp, controller) = fixture();
        assert!(controller.armed().unwrap().is_none());
        let expected = command(Boundary::Receipt, &Hash::new(b"armed bundle"), 3);
        let bytes = json(&expected).unwrap();
        install(&controller, &bytes);
        let armed = controller.armed().unwrap().unwrap();
        assert_eq!(armed.boundary, Boundary::Receipt);
        assert_eq!(armed.command, expected);
        assert_eq!(armed.sha256, hex::encode(sha256(&bytes)));
    }

    #[cfg(unix)]
    #[test]
    fn armed_boundary_aborts_one_process_and_a_restart_continues() {
        use std::{os::unix::process::ExitStatusExt as _, process::Stdio};

        const CHILD: &str = "IROHA_PROCESS_CUT_TEST_CHILD";
        const CONTINUED: &str = "process passed the armed boundary";
        let bundle = Hash::new(b"armed bundle");
        if env::var_os(CHILD).is_some() {
            // Neither an unusable command nor a block without the carrier stops a process.
            stop_if(Ok(false));
            stop_if(Err(invalid("unusable command")));
            after_carrier(CarrierStage::Kura, b"lane batch");
            after(Boundary::Receipt, &bundle);
            println!("{CONTINUED}");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let control = tmp.path().canonicalize().unwrap().join("control");
        arm(&control, Boundary::Receipt, &bundle);
        let (_, module) = module_path!().split_once("::").unwrap();
        let exact = format!("{module}::armed_boundary_aborts_one_process_and_a_restart_continues");
        let run = || {
            crate::unit_test_support::spawn_test_child(|| {
                std::process::Command::new(env::current_exe().unwrap())
                    .args([exact.as_str(), "--exact", "--nocapture", "--test-threads=1"])
                    .env(CHILD, "1")
                    .env(CONTROL_DIR, &control)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
            })
            .unwrap()
            .wait_with_output()
            .unwrap()
        };
        let read_ack = || {
            let root = PrivateDirectory::open(&control).unwrap();
            root.read(acknowledgement_file(1), 1024).unwrap()
        };

        let stopped = run();
        assert_eq!(
            stopped.status.signal(),
            Some(rustix::process::Signal::ABORT.as_raw()),
            "{}",
            String::from_utf8_lossy(&stopped.stderr)
        );
        assert!(!String::from_utf8_lossy(&stopped.stdout).contains(CONTINUED));
        let original = read_ack();
        let ack: Acknowledgement = norito::json::from_slice(&original).unwrap();
        assert_eq!(ack.boundary, Boundary::Receipt.as_str());
        assert_ne!(ack.process_id, u64::from(std::process::id()));

        let restarted = run();
        assert!(
            restarted.status.success(),
            "{}",
            String::from_utf8_lossy(&restarted.stderr)
        );
        assert!(String::from_utf8_lossy(&restarted.stdout).contains(CONTINUED));
        assert_eq!(read_ack(), original);
    }

    #[test]
    fn exact_command_is_acknowledged_once_and_a_new_revision_rearms() {
        let (_tmp, controller) = fixture();
        let bundle = Hash::new(b"armed bundle");
        assert!(!controller.reached(Boundary::Sidecar, &bundle).unwrap());
        for (revision, boundary) in (1..).zip(Boundary::ALL) {
            let armed = json(&command(boundary, &bundle, revision)).unwrap();
            install(&controller, &armed);
            for other in Boundary::ALL {
                if other != boundary {
                    assert!(!controller.reached(other, &bundle).unwrap());
                }
            }
            assert!(
                !controller
                    .reached(boundary, &Hash::new(b"another"))
                    .unwrap()
            );
            let name = acknowledgement_file(revision);
            assert!(
                controller
                    .root
                    .read_optional(&name, 1024)
                    .unwrap()
                    .is_none()
            );
            assert!(controller.reached(boundary, &bundle).unwrap());
            let original = controller.root.read(&name, 1024).unwrap();
            let ack: Acknowledgement = norito::json::from_slice(&original).unwrap();
            assert_eq!(json(&ack).unwrap(), original.as_slice());
            assert_eq!(ack.command_sha256, hex::encode(sha256(&armed)));
            assert_eq!(
                (ack.boundary.as_str(), ack.revision, ack.process_id),
                (boundary.as_str(), revision, std::process::id().into())
            );
            // A restarted process passes the same boundary again and must continue.
            assert!(!controller.reached(boundary, &bundle).unwrap());
            assert_eq!(controller.root.read(&name, 1024).unwrap(), original);
        }
    }

    #[test]
    fn unusable_commands_are_refused_without_an_acknowledgement() {
        let (_tmp, controller) = fixture();
        let bundle = Hash::new(b"armed bundle");
        let valid = command(Boundary::Receipt, &bundle, 1);
        let mut version = valid.clone();
        version.format_version += 1;
        let mut revision = valid.clone();
        revision.revision = 0;
        let mut boundary = valid.clone();
        boundary.boundary = "receipts".to_owned();
        let mut spaced = json(&valid).unwrap();
        spaced.push(b'\n');
        for bytes in [
            b"{}".to_vec(),
            spaced,
            json(&version).unwrap(),
            json(&revision).unwrap(),
            json(&boundary).unwrap(),
            vec![b' '; MAX_COMMAND_BYTES + 1],
        ] {
            install(&controller, &bytes);
            assert!(controller.reached(Boundary::Receipt, &bundle).is_err());
            assert!(controller.carrier_reached(CarrierStage::Kura, b"").is_err());
        }
        assert_eq!(controller.root.entries(8).unwrap(), [COMMAND_FILE]);
        install(&controller, &json(&valid).unwrap());
        assert!(controller.reached(Boundary::Receipt, &bundle).unwrap());
    }

    #[test]
    fn carrier_stages_ignore_foreign_payloads_and_sidecar_commands() {
        let (_tmp, controller) = fixture();
        let bundle = Hash::new(b"armed bundle");
        for (revision, boundary) in (1..).zip(Boundary::ALL) {
            install(
                &controller,
                &json(&command(boundary, &bundle, revision)).unwrap(),
            );
            for stage in [CarrierStage::Kura, CarrierStage::World] {
                assert!(!controller.carrier_reached(stage, b"lane batch").unwrap());
            }
        }
        assert_eq!(controller.root.entries(8).unwrap(), [COMMAND_FILE]);
    }

    #[test]
    fn carrier_bundle_separates_register_finalize_and_abort() {
        let (bundle, sponsor) = certified_commit_bundle_fixture();
        let id = bundle.manifest.bundle_id;
        let expected = [[Some(id), None], [None, Some(id)], [None, None]];
        for (instruction, expected) in original_carrier_instructions(&bundle)
            .into_iter()
            .zip(expected)
        {
            let signed = TransactionBuilder::new(
                bundle.manifest.network_id,
                bundle.manifest.sponsor().clone(),
                bundle.manifest.public_fee_intent.clone(),
            )
            .with_instructions([instruction])
            .sign(sponsor.private_key());
            assert_eq!(
                [true, false].map(|register| carrier_bundle(&signed, register)),
                expected
            );
        }
    }
}
