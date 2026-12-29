//! Sign one reviewed Taira commissioning request with the key of one validator seat.
//!
//! This is the only commissioning tool that touches a private key, and it does nothing
//! else. `seat-sign.py` of the private controller shows the reviewed summary, asks the
//! operator and starts this program.
//!
//! What it signs: the complete request file, once. The file must have the reviewed digest,
//! start with the signing domain of the named purpose and hold one complete object of the
//! type that belongs to it. Consensus votes use another BLS suite, which this program does
//! not call. Blocks and transactions are signed as bare 32-byte hashes, and a request file is
//! always longer. The digest of `snapshot` below is also 32 bytes long. It is no hash of a
//! block or transaction, because this program hashes it itself behind a domain of its own.
//!
//! It reads every object completely and names each signed value in plain words, before it opens
//! the key. The first line names the object, network, last old block and digest. `show` prints
//! exactly the same text to standard output and ends. It needs no key. The controller shows
//! this text to the operator and asks only then for a signature.
//!
//! `release` is operation 2, the choices before the run. `migration` is operation 4, the facts
//! after it. It also needs the signed choices and the facts of this seat's own run: a statement
//! that repeats another choice, or that names another run, is refused. `runtime` is operation 1
//! and `successor` the approval of a later release. Each one is signed only for a validator
//! that it names.
//!
//! `snapshot` signs the finished snapshot at A+1, as `snapshot.rs` describes. This is the only
//! message that is no file. This program computes it from the files that it has compared.
//!
//! Where the key is: only in the memory of this process. The node's own configuration
//! reader opens the seat's file, exactly as the validator does. The key is never an
//! argument, an environment variable or an output, and the only file this program writes is
//! the new signature. Every refusal is a constant text (`&'static str`), so none can repeat
//! a part of a file.
//!
//! `check` loads the key in the same way, compares it with the expected validator and
//! prints `OK`. It signs nothing and writes no file.
use std::{
    io::{Read as _, Write},
    path::Path,
    process::ExitCode,
};

use iroha_adoption_import::taira_cut::{
    Choices, RunFacts, SignedChoices,
    requests::{RuntimeRequest, SuccessorRelease},
    statement_lines,
};
use iroha_config::node_config::{NodeConfigOptions, NodeFile, open_node_config};
use iroha_config_base::{ReadConfig, toml::TomlSource};
use iroha_crypto::{Algorithm, KeyPair, PrivateKey, PublicKey, Signature};
use iroha_data_model::sumeragi_finality::{
    pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
    taira_history::migration::TairaMigrationPlanV1,
};
use sha2::{Digest, Sha256};

#[path = "taira-seat-sign/snapshot.rs"]
mod snapshot;

type Result<T> = std::result::Result<T, &'static str>;
const USAGE: &str = "usage: taira-seat-sign (runtime|release|successor) \
    REQUEST REQUEST_SHA256 PUBLIC_KEY SEAT_CONFIG NEW_SIGNATURE, \
    or: taira-seat-sign migration REQUEST REQUEST_SHA256 PUBLIC_KEY SEAT_CONFIG NEW_SIGNATURE \
    SIGNED_CHOICES RUN_FACTS, \
    or: taira-seat-sign snapshot GENERATION SIGNING_DIGEST STATEMENT CERTIFICATE \
    PUBLIC_KEY SEAT_CONFIG, \
    or: taira-seat-sign show followed by one of the forms above without SEAT_CONFIG and \
    NEW_SIGNATURE, \
    or: taira-seat-sign check PUBLIC_KEY SEAT_CONFIG";
const LIMIT: u64 = 16 << 20;
const HEADER: usize = 40;
const SIGNATURE: usize = 96;
const NO_OBJECT: &str = "the request is not one complete object of its purpose";
const NO_CONFIG: &str = "the node's reader cannot open the seat configuration";
const OPEN_CONFIG: &str = "other users can access the seat configuration";
const NO_KEY: &str = "the node's reader finds no valid key fields in the seat configuration";
const NO_INLINE_KEY: &str = "the seat configuration holds no private key";
const OTHER_SEAT: &str = "the seat configuration belongs to another validator";
const OTHER_KEY: &str = "the private key does not belong to the public key";
const NO_FILE: &str = "cannot write the new signature file";
const NO_CHOICES: &str = "operation 4 needs the signed choices of operation 2";
const NO_FACTS: &str = "operation 4 needs the facts of this seat's own run";
const OTHER_FACTS: &str = "the statement names another run than the facts of this seat";
const OTHER_VALIDATOR: &str = "the object does not name this validator";
const NOT_SHOWN: &str = "cannot show what would be signed";

/// Settings with which a node can take its key from another place than this file. The seats
/// of the original network use none of them.
const ELSEWHERE: [(&str, &str); 4] = [
    (
        "private_key_file",
        "the seat configuration names a separate key file (private_key_file)",
    ),
    (
        "extends",
        "the seat configuration includes other files (extends)",
    ),
    ("profile", "the seat configuration uses a profile (profile)"),
    (
        "data_dir",
        "the seat configuration sets a data folder that can hold the key (data_dir)",
    ),
];

/// What one purpose signs.
struct Purpose {
    domain: &'static [u8],
    /// Text between the domain and the object.
    chain: &'static str,
    /// Type name of the object.
    object: &'static str,
    /// Position of the last old block in the first field of the object. Its hash follows.
    /// A later release has none: there the last field is the block after which it applies.
    cut: Option<usize>,
}

fn purpose(name: &str) -> Option<Purpose> {
    Some(match name {
        "runtime" => Purpose {
            domain: b"iroha:taira:runtime-migration-authorization:v1\0",
            chain: "",
            object: "iroha_core::runtime::TairaRuntimeMigrationRequestV1",
            cut: Some(1),
        },
        "release" => Purpose {
            domain: b"iroha:taira:commission-release-and-transition:v1\0",
            chain: "",
            object: "iroha_adoption_import::TairaCommissionChoicesV1",
            cut: Some(3),
        },
        "migration" => Purpose {
            domain: b"iroha:taira:monetary-migration:attest:v1\0",
            chain: TAIRA_CHAIN_ID_V1,
            object: "iroha_data_model::sumeragi_finality::TairaCutStatementV1",
            cut: Some(3),
        },
        "successor" => Purpose {
            domain: b"iroha:taira:commission-successor-release:v1\0",
            chain: "",
            object: "iroha_adoption_import::TairaSuccessorReleaseReviewV1",
            cut: None,
        },
        _ => return None,
    })
}

/// The start of the canonical frame of one object type with a payload of this length.
fn header(object: &str, payload: usize) -> Result<[u8; HEADER - 9]> {
    let schema = Sha256::digest([b"norito:v1:type-name\0", object.as_bytes()].concat());
    let length = u64::try_from(payload).map_err(|_| NO_OBJECT)?;
    let mut header = [0; HEADER - 9];
    header[..4].copy_from_slice(b"NRT0");
    header[6..22].copy_from_slice(&schema[..16]);
    header[23..].copy_from_slice(&length.to_le_bytes());
    Ok(header)
}

/// Split a canonical record into its fields. Each one follows its length.
fn fields(mut bytes: &[u8]) -> Result<Vec<&[u8]>> {
    let mut fields = Vec::new();
    while !bytes.is_empty() {
        let mut length = 0;
        for shift in 0.. {
            let (&byte, rest) = bytes.split_first().ok_or(NO_OBJECT)?;
            bytes = rest;
            // Four groups of seven bits cover more than the longest request.
            if shift == 4 {
                return Err(NO_OBJECT);
            }
            length |= usize::from(byte & 0x7f) << (7 * shift);
            if byte < 0x80 {
                break;
            }
        }
        let (field, rest) = bytes.split_at_checked(length).ok_or(NO_OBJECT)?;
        fields.push(field);
        bytes = rest;
    }
    Ok(fields)
}

fn number(field: Option<&&[u8]>) -> Result<u64> {
    let bytes = field.and_then(|field| <[u8; 8]>::try_from(*field).ok());
    bytes.map(u64::from_le_bytes).ok_or(NO_OBJECT)
}

/// Check that the request has the named digest, purpose, object type and network. Return
/// the line that names what is about to be signed.
fn check(name: &str, message: &[u8], pin: &str) -> Result<String> {
    let purpose = purpose(name).ok_or(USAGE)?;
    if hex::encode(Sha256::digest(message)) != pin {
        return Err("the request differs from its reviewed digest");
    }
    let (head, payload) = message
        .strip_prefix(purpose.domain)
        .and_then(|rest| rest.strip_prefix(purpose.chain.as_bytes()))
        .ok_or("the request has another purpose")?
        .split_at_checked(HEADER)
        .ok_or(NO_OBJECT)?;
    // Eight bytes of checksum follow. The digest above covers them.
    if head[..HEADER - 9] != header(purpose.object, payload.len())? || head[HEADER - 1] != 2 {
        return Err(NO_OBJECT);
    }
    let all = fields(payload)?;
    let first = all.first().ok_or(NO_OBJECT)?;
    let (network, place) = if let Some(at) = purpose.cut {
        let cut = fields(first)?;
        let block = cut
            .get(at + 1)
            .filter(|block| block.len() == 32)
            .ok_or(NO_OBJECT)?;
        let height = number(cut.get(at))?;
        let place = format!("last_old_block={height} hash={}", hex::encode(block));
        (*cut.first().ok_or(NO_OBJECT)?, place)
    } else {
        (*first, format!("after_block={}", number(all.last())?))
    };
    if network != TAIRA_NETWORK_ID_V1 {
        return Err("the request does not name the original Taira network");
    }
    Ok(format!(
        "to sign: object={} network={} {place} sha256={pin}",
        purpose.object,
        hex::encode(network)
    ))
}

/// Read the object completely and return every value that it signs, in plain words.
///
/// [`check`] has found the reviewed digest, the purpose and the network. This also refuses a
/// request that breaks a rule, that names other validators, that repeats other choices or that
/// names another run. `own` are the files of this seat that operation 4 needs.
fn values(name: &str, message: &[u8], public: &PublicKey, own: &[String]) -> Result<Vec<String>> {
    let named = |committee: &[PublicKey; 4]| {
        if committee.contains(public) {
            Ok(())
        } else {
            Err(OTHER_VALIDATOR)
        }
    };
    match (name, own) {
        ("runtime", []) => {
            let request =
                RuntimeRequest::from_signing_bytes(message).map_err(|refused| refused.reason())?;
            named(request.committee())?;
            Ok(request.lines())
        }
        ("release", []) => {
            let choices =
                Choices::from_signing_bytes(message).map_err(|refused| refused.reason())?;
            named(&choices.source.committee)?;
            Ok(choices.lines())
        }
        ("successor", []) => {
            let review = SuccessorRelease::from_signing_bytes(message)
                .map_err(|refused| refused.reason())?;
            named(&review.committee)?;
            Ok(review.lines())
        }
        ("migration", []) => Err(NO_CHOICES),
        ("migration", [_]) => Err(NO_FACTS),
        ("migration", [choices, facts]) => {
            let signed = file(choices, "cannot read the signed choices")?;
            let signed = SignedChoices::open(&signed).map_err(|refused| refused.reason())?;
            // The file names its own four keys. This validator's key among them pins it: nobody
            // else can have made that signature.
            named(&signed.choices().source.committee)?;
            let plan = TairaMigrationPlanV1::from_signing_bytes(message).map_err(|_| NO_OBJECT)?;
            signed
                .check_statement(&plan)
                .map_err(|refused| refused.reason())?;
            let made = file(facts, "cannot read the facts of this seat's own run")?;
            if RunFacts::open(&made).map_err(|refused| refused.reason())? != RunFacts::of(&plan) {
                return Err(OTHER_FACTS);
            }
            Ok(statement_lines(&plan))
        }
        _ => Err(USAGE),
    }
}

/// One request that this program has read completely.
struct Reviewed {
    message: Vec<u8>,
    public: PublicKey,
    /// The line that names the request, and below it every signed value.
    text: String,
}

/// Read and check one request without the key. `show` and the signature both use this.
fn review(name: &str, request: &str, pin: &str, public: &str, own: &[String]) -> Result<Reviewed> {
    let public = validator(public)?;
    let message = file(request, "cannot read the request")?;
    let line = check(name, &message, pin)?;
    let values = values(name, &message, &public, own)?;
    Ok(Reviewed {
        text: page(&line, &public, &values),
        message,
        public,
    })
}

/// The complete text about one signature.
fn page(line: &str, public: &PublicKey, values: &[String]) -> String {
    let mut text = format!("{line} validator={public}");
    for value in values {
        text.push_str("\n  ");
        text.push_str(value);
    }
    text
}

/// Keep the memory of this process out of core files, debuggers and swap space.
///
/// A process that is not dumpable leaves no core file and starts no crash program. The
/// limit of 1 says the same to Linux a second time. A limit of 0 would not stop a crash
/// program.
#[cfg(target_os = "linux")]
fn protect() -> Result<()> {
    use rustix::{
        mm::{MlockAllFlags, mlockall},
        process::{
            DumpableBehavior, Resource, Rlimit, dumpable_behavior, getrlimit,
            set_dumpable_behavior, setrlimit,
        },
    };
    let one = Rlimit {
        current: Some(1),
        maximum: Some(1),
    };
    setrlimit(Resource::Core, one)
        .and_then(|()| set_dumpable_behavior(DumpableBehavior::NotDumpable))
        .map_err(|_| "cannot turn off core files")?;
    if getrlimit(Resource::Core) != one || dumpable_behavior() != Ok(DumpableBehavior::NotDumpable)
    {
        return Err("cannot turn off core files");
    }
    mlockall(MlockAllFlags::CURRENT | MlockAllFlags::FUTURE)
        .map_err(|_| "cannot keep the memory out of swap space")
}

/// Other systems only run tests and rehearsals with throwaway keys.
#[cfg(not(target_os = "linux"))]
#[allow(clippy::unnecessary_wraps)]
const fn protect() -> Result<()> {
    Ok(())
}

/// The key fields of a node, with the names and types of the node's own configuration.
#[derive(Debug, ReadConfig)]
struct SeatKeys {
    public_key: PublicKey,
    private_key: Option<PrivateKey>,
}

/// Load the key of the seat with the node's own reader.
///
/// The validator opens its file with the same function, which ignores the environment. A
/// file that can send the node to another place for its key is refused. The other settings
/// are dropped unread, because the old file need not suit a newer release.
fn load(config: &Path, expected: &PublicKey) -> Result<KeyPair> {
    if expected.try_algorithm().ok() != Some(Algorithm::BlsNormal) {
        return Err("expected a BLS-normal validator key");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let file = std::fs::symlink_metadata(config).map_err(|_| NO_CONFIG)?;
        if file.mode() & 0o077 != 0 && !file.is_symlink() {
            return Err(OPEN_CONFIG);
        }
    }
    // The node also reads the file once before it opens it.
    let source = TomlSource::from_file(config).map_err(|_| NO_CONFIG)?;
    for (name, refusal) in ELSEWHERE {
        if source.table().contains_key(name) {
            return Err(refusal);
        }
    }
    drop(source);
    let options = NodeConfigOptions { sora: true };
    let (mut reader, _) = open_node_config(NodeFile::Path(config.to_owned()), options)
        .map_err(|_| NO_CONFIG)?
        .into_parts();
    for source in reader.toml_sources_mut() {
        source
            .table_mut()
            .retain(|name, _| matches!(name, "public_key" | "private_key"));
    }
    let keys: SeatKeys = reader.read_and_complete().map_err(|_| NO_KEY)?;
    let private = keys.private_key.ok_or(NO_INLINE_KEY)?;
    if keys.public_key != *expected {
        return Err(OTHER_SEAT);
    }
    let pair = KeyPair::from_private_key(private).map_err(|_| OTHER_KEY)?;
    if pair.public_key() != expected {
        return Err(OTHER_KEY);
    }
    Ok(pair)
}

/// Sign the message and verify the result.
fn sign(message: &[u8], pair: &KeyPair) -> Result<Vec<u8>> {
    let signature =
        Signature::try_new(pair.private_key(), message).map_err(|_| "signing failed")?;
    if signature.verify(pair.public_key(), message).is_err()
        || signature.payload().len() != SIGNATURE
    {
        return Err("the new signature is not valid");
    }
    Ok(signature.payload().to_vec())
}

fn publish(path: &Path, signature: &[u8]) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|_| NO_FILE)?;
    file.write_all(signature).map_err(|_| NO_FILE)?;
    file.sync_all().map_err(|_| NO_FILE)
}

fn validator(public: &str) -> Result<PublicKey> {
    public.parse().map_err(|_| "invalid validator key")
}

/// Read one public file, up to the length of the longest request.
fn file(path: impl AsRef<Path>, refusal: &'static str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| refusal)?;
    if u64::try_from(bytes.len()).map_err(|_| NO_OBJECT)? > LIMIT {
        return Err("the request is too long");
    }
    Ok(bytes)
}

fn write_line(output: &mut impl Write, text: &str) -> std::io::Result<()> {
    writeln!(output, "{text}")?;
    output.flush()
}

/// Write the text about one signature. Without it nothing is signed.
fn tell(notice: &mut impl Write, text: &str) -> Result<()> {
    write_line(notice, text).map_err(|_| NOT_SHOWN)
}

/// Everything before the signature goes to `notice`. The result is the last line, or the text
/// that `show` prints.
fn run(args: &[String], notice: &mut impl Write) -> Result<String> {
    match args {
        [show, action, rest @ ..] if show == "show" && action == "snapshot" => {
            return snapshot::review(rest).map(|reviewed| reviewed.text);
        }
        [show, name, request, pin, public, own @ ..] if show == "show" => {
            return review(name, request, pin, public, own).map(|reviewed| reviewed.text);
        }
        [action, rest @ .., config] if action == "snapshot" => {
            return snapshot::run(rest, Path::new(config), notice);
        }
        [action, public, config] if action == "check" => {
            let public = validator(public)?;
            protect()?;
            load(Path::new(config), &public)?;
            return Ok("OK".to_owned());
        }
        _ => {}
    }
    let [name, request, pin, public, config, output, own @ ..] = args else {
        return Err(USAGE);
    };
    let Reviewed {
        message,
        public,
        text,
    } = review(name, request, pin, public, own)?;
    // Everything above is checked before the file with the key is opened.
    tell(notice, &text)?;
    protect()?;
    let signature = sign(&message, &load(Path::new(config), &public)?)?;
    publish(Path::new(output), &signature)?;
    Ok(format!(
        "signed purpose={name} validator={public} request_sha256={pin} verified=true"
    ))
}

fn main() -> ExitCode {
    // The default hook prints the panic text, which a library could build from its input.
    // A closed diagnostic pipe must not cause a second panic in the hook.
    std::panic::set_hook(Box::new(|_| {
        let _ = writeln!(std::io::stderr().lock(), "refused: internal error");
    }));
    let args: Vec<_> = std::env::args().skip(1).collect();
    match run(&args, &mut std::io::stderr()) {
        Ok(line) => {
            // The signature may already have been published. Do not report a refusal.
            if write_line(&mut std::io::stdout().lock(), &line).is_err() {
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "command completed but could not display its result"
                );
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(reason) => {
            let _ = writeln!(std::io::stderr().lock(), "refused: {reason}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "taira-seat-sign/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "taira-seat-sign/cut_tests.rs"]
mod cut_tests;
