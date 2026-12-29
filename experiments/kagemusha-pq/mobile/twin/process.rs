//! Independently regenerate the pending tensor queries. The diagnostic
//! transcript travels through a local pipe only. It cannot authorize funds.
use super::*;
use crate::recursive::{MAX_SETUP, Verifier};
use gap::public_reader as reader;
use std::io::{Read, Write};

fn check_key(key: &[F; 8], verifier: &Verifier) -> Result<()> {
    let vk = &verifier.data.verifier_only;
    ensure!(
        vk.constants_sigmas_cap.0.len() == 1
            && key[..4] == vk.circuit_digest.elements
            && key[4..] == vk.constants_sigmas_cap.0[0].elements,
        "different pinned verifier"
    );
    Ok(())
}

/// Read a bounded local setup and then one canonical diagnostic. The
/// approved setup pins and exact installation length must come from the
/// caller's trusted context. Only query coordinates are returned.
pub fn read_twin(pin: [u8; 32], setup_hash: [u8; 48], len: usize) -> Result<()> {
    ensure!((1..=MAX_SETUP).contains(&len), "bad local setup length");
    let mut stdin = std::io::stdin().lock();
    let mut setup = vec![0; len];
    stdin.read_exact(&mut setup)?;
    let verifier = Verifier::from_approved(&setup, setup_hash, pin)?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(reader::MAX_BYTES + 1));
    stdin
        .take((reader::MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    check_key(&reader::key(&bytes)?, &verifier)?;
    let (builder, _) =
        crate::recursive::build_step(&verifier.data.common, Some(&verifier.base_key));
    let plan = Plan::compile(&builder)?;
    drop(builder);
    let query = reader::derive(&plan, &bytes)?;
    std::io::stdout().write_all(&reader::response(&query)?)?;
    Ok(())
}

#[cfg(not(test))]
pub(super) fn compare(
    verifier: &Verifier,
    public: &[F],
    tape: &Tape,
    m: &point::Messages,
    record: &gap::Record,
) -> Result<()> {
    use std::process::{Command, Stdio};
    let setup = verifier.public_setup()?;
    let pin = verifier.key_id().map(|b| format!("{b:02x}")).concat();
    let hash: [u8; 48] = Sha384::digest(&setup).into();
    let checksum = hash.map(|b| format!("{b:02x}")).concat();
    let bytes = Zeroizing::new(reader::request(public, tape, m, &record.boundary)?);
    let expected = reader::response(&record.boundary)?;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["derive-twin", &pin, &checksum, &setup.len().to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let write = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("missing query pipe"))
        .and_then(|mut pipe| {
            pipe.write_all(&setup)?;
            pipe.write_all(&bytes)?;
            Ok(())
        });
    let out = child.wait_with_output()?;
    write?;
    ensure!(
        out.status.success() && out.stdout == expected,
        "separate tensor derivation"
    );
    eprintln!(
        "tensor_process=matched setup={} request={} response={} public={P} axes=23 reads=2 authentication_pending=true",
        setup.len(),
        bytes.len(),
        expected.len()
    );
    Ok(())
}
#[test]
fn input_limits_precede_reads() {
    for len in [0, MAX_SETUP + 1, usize::MAX] {
        assert!(read_twin([0; 32], [0; 48], len).is_err());
    }
}
