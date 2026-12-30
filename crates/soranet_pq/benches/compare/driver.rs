//! Generate the pinned valid corpus and time two revisions of one-shot ML-DSA verification.

use soranet_pq::{
    HedgedRngSeed, MlDsaSuite, deterministic_chacha20_rng, generate_mldsa_keypair_from_fips_seed,
    sign_mldsa,
};
use std::{
    env,
    ffi::{CString, c_char, c_void},
    fs,
    hint::black_box,
    io,
    path::Path,
};

unsafe extern "C" {
    fn cpu_ns() -> u64;
    fn open_verifier(path: *const c_char) -> *const c_void;
}
type Verify = unsafe extern "C" fn(
    u8,
    *const u8,
    usize,
    *const u8,
    usize,
    *const u8,
    usize,
    *const u8,
    usize,
) -> bool;

const KEYS: usize = 64;
const SUITES: [u8; 3] = [44, 65, 87];
const SIZES: [usize; 3] = [64, 128, 201];
const CONTEXT: &[u8] = b"bench";

fn suite(number: u8) -> MlDsaSuite {
    match number {
        44 => MlDsaSuite::MlDsa44,
        65 => MlDsaSuite::MlDsa65,
        87 => MlDsaSuite::MlDsa87,
        _ => unreachable!("unknown suite {number}"),
    }
}

fn generate(directory: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    for number in SUITES {
        let mut encoded_keys = Vec::new();
        let mut signatures: [Vec<u8>; 3] = Default::default();
        for seed in 1..=u8::try_from(KEYS).unwrap() {
            let pair = generate_mldsa_keypair_from_fips_seed(suite(number), &[seed; 32]).unwrap();
            encoded_keys.extend_from_slice(pair.public_key());
            for (size, output) in SIZES.into_iter().zip(&mut signatures) {
                let mut rng = deterministic_chacha20_rng(
                    HedgedRngSeed::from_entropy([seed; 32]),
                    b"soranet-pq:valid-verification",
                );
                let message = vec![seed; size];
                let signature = sign_mldsa(
                    suite(number),
                    pair.secret_key(),
                    CONTEXT,
                    &message,
                    &mut rng,
                )
                .unwrap();
                output.extend_from_slice(signature.as_bytes());
            }
        }
        fs::write(directory.join(format!("{number}-keys.bin")), encoded_keys)?;
        for (size, bytes) in SIZES.into_iter().zip(signatures) {
            fs::write(directory.join(format!("{number}-{size}.bin")), bytes)?;
        }
    }
    Ok(())
}

struct Case {
    key: Vec<u8>,
    context: Vec<u8>,
    message: Vec<u8>,
    signature: Vec<u8>,
}

fn corpus(directory: &Path, number: u8, size: usize) -> io::Result<Vec<Case>> {
    let keys = fs::read(directory.join(format!("{number}-keys.bin")))?;
    let signatures = fs::read(directory.join(format!("{number}-{size}.bin")))?;
    let key_bytes = suite(number).public_key_len();
    let signature_bytes = suite(number).signature_len();
    assert_eq!(keys.len(), KEYS * key_bytes);
    assert_eq!(signatures.len(), KEYS * signature_bytes);
    Ok(keys
        .chunks_exact(key_bytes)
        .zip(signatures.chunks_exact(signature_bytes))
        .enumerate()
        .map(|(i, (key, signature))| Case {
            key: key.to_vec(),
            context: CONTEXT.to_vec(),
            message: vec![u8::try_from(i + 1).unwrap(); size],
            signature: signature.to_vec(),
        })
        .collect())
}

fn load(path: &str) -> Verify {
    let path = CString::new(path).unwrap();
    // SAFETY: native.c resolves verify_distinct from shim.rs and holds its image until exit.
    unsafe { std::mem::transmute::<*const c_void, Verify>(open_verifier(path.as_ptr())) }
}

fn sample(verify: Verify, number: u8, cases: &[Case], count: usize) -> f64 {
    // SAFETY: the benchmark clock takes no arguments and returns a thread CPU timestamp.
    let start = unsafe { cpu_ns() };
    for i in 0..count {
        let case = &cases[black_box(i % KEYS)];
        // SAFETY: all slices remain live and readable through the synchronous verifier call.
        assert!(unsafe {
            verify(
                number,
                case.key.as_ptr(),
                case.key.len(),
                case.context.as_ptr(),
                case.context.len(),
                case.message.as_ptr(),
                case.message.len(),
                case.signature.as_ptr(),
                case.signature.len(),
            )
        });
    }
    // SAFETY: as above.
    (unsafe { cpu_ns() } - start) as f64 / (1_000.0 * count as f64)
}

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().collect();
    let directory = Path::new(&args[2]);
    if args[1] == "generate" {
        return generate(directory);
    }
    let (a, b) = (load(&args[3]), load(&args[4]));
    assert_ne!(
        a as usize, b as usize,
        "the loader returned the same verifier"
    );
    let run: usize = args[5].parse().unwrap();
    let size: usize = args[6].parse().unwrap();
    let mut suites = SUITES;
    suites.rotate_left((run - 1) % SUITES.len());
    for number in suites {
        let cases = corpus(directory, number, size)?;
        match args[1].as_str() {
            "quartets" => {
                sample(a, number, &cases, 512);
                sample(b, number, &cases, 512);
                for quartet in 0..5 {
                    let (order, windows) = if (quartet + run) % 2 == 1 {
                        ("ABBA", [a, b, b, a])
                    } else {
                        ("BAAB", [b, a, a, b])
                    };
                    let [w0, w1, w2, w3] = windows.map(|f| sample(f, number, &cases, 512));
                    println!(
                        "512,{run},{number},{quartet},{order},{w0:.8},{w1:.8},{w2:.8},{w3:.8},{size}"
                    );
                }
            }
            "paired" => {
                sample(a, number, &cases, KEYS);
                sample(b, number, &cases, KEYS);
                for pass in 0..9 {
                    let (order, before, after) = if (pass + run) % 2 == 1 {
                        (
                            "AB",
                            sample(a, number, &cases, KEYS),
                            sample(b, number, &cases, KEYS),
                        )
                    } else {
                        let after = sample(b, number, &cases, KEYS);
                        ("BA", sample(a, number, &cases, KEYS), after)
                    };
                    println!("{KEYS},{run},{number},{pass},{order},{before:.8},{after:.8}");
                }
            }
            other => panic!("unknown timing mode {other}"),
        }
    }
    Ok(())
}
