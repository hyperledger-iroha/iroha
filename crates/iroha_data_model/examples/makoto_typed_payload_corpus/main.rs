//! Typed signed-transaction evidence for the independent Makoto node.
//!
//! `schema <out-dir>` writes the structural schema closure of every built-in
//! instruction payload (`schema.tsv`) and the instruction inventory with each
//! payload's frame identity (`instructions.tsv`).
//! `bench <candidates> <rounds>` checks each candidate once, then reports
//! the number of successful wire decodes and the elapsed nanoseconds.
//! Signing and authentication are outside the timed interval.

use std::{collections::BTreeMap, fmt::Write as _, fs, path::Path};

use iroha_schema::{FloatMode, IntMode, IntoSchema, MetaMap, Metadata};

include!("instructions.rs");

#[derive(Default)]
struct Inventory {
    /// Stable type identifier -> (type name, shape).
    types: BTreeMap<String, (String, String)>,
    /// (wire id, tolerant, root type id, frame name, frame hash, registry label).
    instructions: Vec<(String, bool, String, String, [u8; 16], String)>,
    /// (label, root type id) of transaction-level roots.
    roots: Vec<(String, String)>,
}

fn shape_of(schema: &MetaMap, metadata: &Metadata) -> String {
    let ids: BTreeMap<core::any::TypeId, &str> = schema
        .iter()
        .map(|(rust, entry)| (*rust, entry.type_id.as_str()))
        .collect();
    let id = |ty: &core::any::TypeId| -> String {
        ids.get(ty)
            .map(|s| (*s).to_owned())
            .unwrap_or_else(|| "<missing>".to_owned())
    };
    let list = |items: Vec<String>| items.join("|");
    match metadata {
        Metadata::Struct(fields) => format!(
            "struct{{{}}}",
            list(
                fields
                    .declarations
                    .iter()
                    .map(|f| format!("{}:{}", f.name, id(&f.ty)))
                    .collect()
            )
        ),
        Metadata::Tuple(fields) => {
            format!("tuple({})", list(fields.types.iter().map(id).collect()))
        }
        Metadata::Enum(variants) => format!(
            "enum{{{}}}",
            list(
                variants
                    .variants
                    .iter()
                    .map(|v| match &v.ty {
                        Some(ty) => format!("{}#{}({})", v.tag, v.discriminant, id(ty)),
                        None => format!("{}#{}", v.tag, v.discriminant),
                    })
                    .collect()
            )
        ),
        Metadata::Int(IntMode::FixedWidth) => "int".to_owned(),
        Metadata::Int(IntMode::Compact) => "compact-int".to_owned(),
        Metadata::Float(FloatMode::Binary32) => "binary32".to_owned(),
        Metadata::Float(FloatMode::Binary64) => "binary64".to_owned(),
        Metadata::String => "string".to_owned(),
        Metadata::Bool => "bool".to_owned(),
        Metadata::FixedPoint(fixed) => {
            format!("fixed({};{})", id(&fixed.base), fixed.decimal_places)
        }
        Metadata::Array(array) => format!("array[{};{}]", id(&array.ty), array.len),
        Metadata::Vec(vector) => format!("vec<{}>", id(&vector.ty)),
        Metadata::Map(map) => format!("map<{},{}>", id(&map.key), id(&map.value)),
        Metadata::Option(ty) => format!("option<{}>", id(ty)),
        Metadata::Result(result) => format!("result<{},{}>", id(&result.ok), id(&result.err)),
        Metadata::Bitmap(bitmap) => format!(
            "bitmap<{}>{{{}}}",
            id(&bitmap.repr),
            list(
                bitmap
                    .masks
                    .iter()
                    .map(|m| format!("{}={}", m.name, m.mask))
                    .collect()
            )
        ),
    }
}

impl Inventory {
    fn add_root<T: IntoSchema>(&mut self, label: &str) {
        let root = self.merge::<T>();
        self.roots.push((label.to_owned(), root));
    }

    fn merge<T: IntoSchema>(&mut self) -> String {
        let schema = T::schema();
        let root = core::any::TypeId::of::<T>();
        let mut root_id = String::new();
        for (rust, entry) in schema.iter() {
            let shape = shape_of(&schema, &entry.metadata);
            if *rust == root {
                root_id.clone_from(&entry.type_id);
            }
            match self.types.get(&entry.type_id) {
                Some((_, existing)) if *existing != shape => {
                    self.types.insert(
                        format!("{}@{}", entry.type_id, entry.type_name),
                        (entry.type_name.clone(), shape),
                    );
                }
                Some(_) => {}
                None => {
                    self.types
                        .insert(entry.type_id.clone(), (entry.type_name.clone(), shape));
                }
            }
        }
        root_id
    }

    fn add<T>(&mut self, wire_id: &str, tolerant: bool, label: &str)
    where
        T: IntoSchema + norito::NoritoSchema,
    {
        let schema = T::schema();
        let root = core::any::TypeId::of::<T>();
        let mut root_id = String::new();
        for (rust, entry) in schema.iter() {
            let shape = shape_of(&schema, &entry.metadata);
            if *rust == root {
                root_id.clone_from(&entry.type_id);
            }
            match self.types.get(&entry.type_id) {
                Some((_, existing)) if *existing != shape => {
                    // Two Rust types share one stable identifier with different shapes.
                    self.types.insert(
                        format!("{}@{}", entry.type_id, entry.type_name),
                        (entry.type_name.clone(), shape),
                    );
                }
                Some(_) => {}
                None => {
                    self.types
                        .insert(entry.type_id.clone(), (entry.type_name.clone(), shape));
                }
            }
        }
        let frame_name = <T as norito::NoritoSchema>::frame_name();
        let hash = norito::schema::identity::frame_hash::<T>();
        let align = norito::core::archived_payload_align::<T>();
        self.instructions.push((
            wire_id.to_owned(),
            tolerant,
            root_id,
            frame_name,
            hash,
            format!("{label}\t{align}"),
        ));
    }
}

fn schema(out: &Path) {
    let mut inventory = Inventory::default();
    macro_rules! add {
        ($ty:ty, $wire:literal, $tolerant:literal, $label:literal) => {
            inventory.add::<$ty>($wire, $tolerant, $label);
        };
    }
    makoto_typed_payload_instructions!(add);
    {
        use iroha_data_model::transaction::{
            Executable, FeePaymentIntent, TransactionPayload,
            signed_attachments::SignedAttachmentsV1,
        };
        inventory.add_root::<TransactionPayload>("payload");
        inventory.add_root::<Executable>("executable");
        inventory.add_root::<FeePaymentIntent>("fee_payment");
        inventory.add_root::<iroha_model_base::metadata::Metadata>("metadata");
        inventory.add_root::<Option<SignedAttachmentsV1>>("attachments");
    }
    let mut roots = String::new();
    for (label, id) in &inventory.roots {
        writeln!(roots, "{label}\t{id}").unwrap();
    }
    let mut types = String::new();
    for (id, (name, shape)) in &inventory.types {
        writeln!(types, "{id}\t{name}\t{shape}").unwrap();
    }
    let mut instructions = String::new();
    for (wire, tolerant, root, frame, hash, label) in &inventory.instructions {
        writeln!(
            instructions,
            "{wire}\t{}\t{root}\t{frame}\t{}\t{label}",
            if *tolerant { "tolerant" } else { "strict" },
            hex::encode(hash)
        )
        .unwrap();
    }
    fs::create_dir_all(out).unwrap();
    fs::write(out.join("schema.tsv"), types).unwrap();
    fs::write(out.join("instructions.tsv"), instructions).unwrap();
    fs::write(out.join("roots.tsv"), roots).unwrap();
    println!(
        "{} instructions, {} types",
        inventory.instructions.len(),
        inventory.types.len()
    );
}

/// Fixed signer of every corpus transaction.
fn signer() -> iroha_crypto::KeyPair {
    iroha_crypto::KeyPair::try_from_seed(vec![0x4d; 32], iroha_crypto::Algorithm::Ed25519)
        .expect("corpus key")
}

fn network() -> iroha_data_model::NetworkId {
    use iroha_crypto::{Hash, HashOf};
    iroha_data_model::NetworkId::from_genesis_hash(
        HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(Hash::new(
            b"makoto-typed-payload-network",
        )),
    )
}

/// Shared transaction template with the corpus signer's authority.
fn template_builder(
    key: &iroha_crypto::KeyPair,
) -> iroha_data_model::transaction::signed::TransactionBuilder {
    use iroha_data_model::{
        account::AccountId,
        isi::{InstructionBox, Log},
        transaction::{FeePaymentIntent, signed::TransactionBuilder},
    };
    let authority = AccountId::new(key.public_key().clone());
    let mut builder = TransactionBuilder::new(
        network(),
        authority,
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([InstructionBox::from(Log::new(
        iroha_data_model::Level::INFO,
        "makoto".to_owned(),
    ))]);
    builder.set_creation_time(std::time::Duration::from_millis(1_700_000_000_000));
    builder.set_ttl(std::time::Duration::from_millis(100_000));
    builder
}

/// One canonical payload built by the Rust builder: the field template of every candidate.
fn template(out: &Path) {
    let payload = template_builder(&signer())
        .into_payload()
        .expect("valid template payload");
    let bytes = norito::codec::encode_adaptive(&payload);
    fs::create_dir_all(out).unwrap();
    fs::write(out.join("template.payload"), &bytes).unwrap();
    let (status, message, wire) = decide_one(&bytes);
    assert_eq!(status, 1, "template must be admitted: {message}");
    fs::write(out.join("template.wire"), &wire).unwrap();
    let network_bytes = norito::codec::encode_adaptive(&network());
    fs::write(out.join("network.bare"), network_bytes).unwrap();
    println!(
        "template payload {} bytes, wire {} bytes",
        bytes.len(),
        wire.len()
    );
}

fn compact_len(out: &mut Vec<u8>, mut value: usize) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn field(out: &mut Vec<u8>, bytes: &[u8]) {
    compact_len(out, bytes.len());
    out.extend_from_slice(bytes);
}

/// Sign the candidate payload bytes exactly as given, assemble the bare compact
/// SignedTransaction with no multisig bundle and the corpus signer's witness,
/// and decode its V1 wire. Status 0 means refused, 1 authenticated,
/// 2 decoded with an invalid signature, and 3 a decoder panic.
fn decide_one(payload: &[u8]) -> (u8, String, Vec<u8>) {
    use iroha_crypto::{Hash, HashOf, SignatureOf};
    use iroha_data_model::transaction::{SignedTransaction, TransactionPayload};
    use iroha_version::codec::DecodeVersioned as _;
    let key = signer();
    let hash = HashOf::<TransactionPayload>::from_untyped_unchecked(Hash::new(payload));
    let signature = SignatureOf::from_hash(key.private_key(), hash);
    // Only use the builder for the typed authorization fields. Candidates can
    // be malformed, so decoding or re-encoding the supplied payload here would
    // change what the decoder under test sees.
    let authorization = template_builder(&key)
        .try_build_with_signature(signature.into(), key.public_key())
        .expect("the corpus key controls the template authority");
    let mut bare = Vec::new();
    field(
        &mut bare,
        &norito::codec::encode_adaptive(authorization.signature()),
    );
    field(&mut bare, payload);
    field(&mut bare, &[0]);
    field(
        &mut bare,
        &authorization.carried_authority_witness().encode(),
    );
    let mut wire = vec![1u8];
    wire.extend_from_slice(&bare);
    let outcome = std::panic::catch_unwind(|| SignedTransaction::decode_all_versioned(&wire));
    match outcome {
        Err(_) => (3, "panic".to_owned(), bare),
        Ok(Err(error)) => (0, format!("{error:?}"), bare),
        Ok(Ok(tx)) => match tx.verify_signature() {
            Ok(()) => (1, String::new(), bare),
            Err(error) => (2, format!("{error:?}"), bare),
        },
    }
}

#[test]
fn corpus_preserves_candidate_bytes_and_matches_the_canonical_signed_wire() {
    let key = signer();
    let signed = template_builder(&key)
        .try_sign(key.private_key())
        .expect("sign template");
    let mut bytes = norito::codec::encode_adaptive(signed.payload());
    let (status, message, bare) = decide_one(&bytes);
    assert_eq!(status, 1, "{message}");
    assert_eq!(
        bare,
        signed.encode_wire_v1().expect("canonical signed wire")[1..]
    );

    bytes.push(0);
    let (status, _, bare) = decide_one(&bytes);
    assert_eq!(status, 0, "trailing payload bytes must reach the decoder");
    assert!(bare.windows(bytes.len()).any(|window| window == bytes));
}

/// The benchmark and verdict stream consume the same length-prefixed payloads.
fn candidates(mut data: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let (size, rest) = data.split_first_chunk::<4>().expect("candidate length");
        let (payload, tail) = rest
            .split_at_checked(u32::from_le_bytes(*size) as usize)
            .expect("complete candidate payload");
        data = tail;
        Some(payload)
    })
}

/// Candidates: repeated `[u32 len][payload]`. Verdicts: repeated
/// `[u8 status][u32 len][bare signed transaction][u32 len][message]`.
fn decide(input: &Path, output: &Path) {
    let data = fs::read(input).unwrap();
    let mut out = Vec::new();
    let mut counts = [0usize; 4];
    std::panic::set_hook(Box::new(|_| {}));
    for payload in candidates(&data) {
        let (status, message, bare) = decide_one(payload);
        counts[status as usize] += 1;
        out.push(status);
        out.extend_from_slice(&(bare.len() as u32).to_le_bytes());
        out.extend_from_slice(&bare);
        let message = message.as_bytes();
        let message = &message[..message.len().min(400)];
        out.extend_from_slice(&(message.len() as u32).to_le_bytes());
        out.extend_from_slice(message);
    }
    fs::write(output, out).unwrap();
    println!(
        "refused {} admitted {} unauthenticated {} panicked {}",
        counts[0], counts[1], counts[2], counts[3]
    );
}

/// Measure the same V1 wire decode as `decide_one` for admitted candidates.
fn bench(data: &[u8], rounds: usize) -> (usize, std::time::Duration) {
    use iroha_data_model::transaction::SignedTransaction;
    use iroha_version::codec::DecodeVersioned as _;

    let wires: Vec<_> = candidates(data)
        .map(|payload| {
            let (status, message, bare) = decide_one(payload);
            assert_eq!(status, 1, "benchmark candidate refused: {message}");
            let mut wire = Vec::with_capacity(1 + bare.len());
            wire.push(1);
            wire.extend_from_slice(&bare);
            wire
        })
        .collect();
    let started = std::time::Instant::now();
    let mut decoded = 0usize;
    for wire in &wires {
        for _ in 0..rounds {
            let input = std::hint::black_box(wire.as_slice());
            SignedTransaction::decode_all_versioned(input).expect("admitted candidate");
            decoded += 1;
        }
    }
    (decoded, started.elapsed())
}

#[test]
fn benchmark_counts_each_admitted_candidate_for_every_round() {
    let payload = template_builder(&signer()).encode_payload();
    let mut frame = u32::try_from(payload.len()).unwrap().to_le_bytes().to_vec();
    frame.extend_from_slice(&payload);
    assert_eq!(bench(&frame.repeat(2), 3).0, 6);
    assert_eq!(bench(&frame, 0).0, 0);
}

#[test]
#[should_panic(expected = "complete candidate payload")]
fn truncated_frame_is_rejected_before_timing() {
    bench(&[2, 0, 0, 0, 1], 1);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("schema") => schema(Path::new(&args[2])),
        Some("template") => template(Path::new(&args[2])),
        Some("decide") => decide(Path::new(&args[2]), Path::new(&args[3])),
        Some("bench") => {
            let data = fs::read(&args[2]).expect("candidate file");
            let (decoded, elapsed) = bench(&data, args[3].parse().expect("round count"));
            println!("{decoded} {}", elapsed.as_nanos());
        }
        _ => {
            eprintln!(
                "usage: makoto_typed_payload_corpus schema <out-dir> | template <out-dir> | decide <candidates> <verdicts> | bench <candidates> <rounds>"
            );
            std::process::exit(2);
        }
    }
}

#[test]
fn raw_candidate_matches_the_signed_v1_template_and_rejects_truncation() {
    let key = signer();
    let builder = template_builder(&key);
    let payload = builder.encode_payload();
    let signed = builder.try_sign(key.private_key()).unwrap();
    let (status, message, bare) = decide_one(&payload);
    assert_eq!(status, 1, "{message}");
    assert_eq!(bare, signed.encode_wire_v1().unwrap()[1..]);
    assert_eq!(decide_one(&payload[..payload.len() - 1]).0, 0);

    let dir = tempfile::tempdir().unwrap();
    template(dir.path());
    assert_eq!(
        fs::read(dir.path().join("template.payload")).unwrap(),
        payload
    );
    assert_eq!(fs::read(dir.path().join("template.wire")).unwrap(), bare);
}
