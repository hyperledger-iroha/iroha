//! Cross-check the GM/T 0003.5 Annex A SM2 signature with Iroha and OpenSSL.
#![cfg(feature = "sm")]

use std::{fs, io::ErrorKind, process::Command};

use iroha_crypto::{Sm2PublicKey, Sm2Signature};

// GM/T 0003.5-2012, Annex A. Both coordinates use the standardized SM2 curve.
const PUBLIC_KEY_HEX: &str = concat!(
    "04",
    "09F9DF311E5421A150DD7D161E4BC5C672179FAD1833FC076BB08FF356F35020",
    "CCEA490CE26775A52DC6EA718CC1AA600AED05FBF35E084A6632F6072DA9AD13",
);
const SIGNATURE_DER_HEX: &str = concat!(
    "3046022100",
    "F5A03B0648D2C4630EEAC513E1BB81A15944DA3827D5B74143AC7EACEEE720B3",
    "022100",
    "B1B6AA29DF212FD8763182BC0D421CA1BB9038FD1F7F42D4840B69C485BBC1AA",
);
const MESSAGE: &[u8] = b"message digest";
const DISTID: &str = "1234567812345678";

#[test]
fn openssl_cli_verifies_annex_example_signature() -> Result<(), Box<dyn std::error::Error>> {
    let public = Sm2PublicKey::from_hex(DISTID, PUBLIC_KEY_HEX)?;
    let signature = hex::decode(SIGNATURE_DER_HEX)?;
    public.verify(MESSAGE, &Sm2Signature::from_der(&signature)?)?;

    let algorithms = match Command::new("openssl")
        .args(["list", "-signature-algorithms"])
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            eprintln!("skipping SM2 OpenSSL parity test: openssl CLI unavailable");
            return Ok(());
        }
        Err(err) => return Err(err.into()),
    };
    let has_sm2 = String::from_utf8_lossy(&algorithms.stdout)
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
        .any(|name| name.eq_ignore_ascii_case("SM2") || name == "1.2.156.10197.1.301");
    if !algorithms.status.success() || !has_sm2 {
        eprintln!("skipping SM2 OpenSSL parity test: CLI does not advertise SM2 signatures");
        return Ok(());
    }

    let dir = tempfile::tempdir()?;
    let pub_path = dir.path().join("public.pem");
    let msg_path = dir.path().join("message.bin");
    let sig_path = dir.path().join("signature.der");
    fs::write(&pub_path, public.to_public_key_pem()?)?;
    fs::write(&msg_path, MESSAGE)?;
    fs::write(&sig_path, signature)?;
    let output = Command::new("openssl")
        .args(["pkeyutl", "-verify", "-pubin", "-inkey"])
        .arg(pub_path)
        .arg("-in")
        .arg(msg_path)
        .arg("-sigfile")
        .arg(sig_path)
        .args(["-digest", "sm3", "-rawin", "-pkeyopt"])
        .arg(format!("distid:{DISTID}"))
        .output()?;
    assert!(
        output.status.success(),
        "OpenSSL failed to verify the Annex A signature: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    dir.close()?;
    Ok(())
}
