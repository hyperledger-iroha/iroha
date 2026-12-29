use hex::decode;

use super::*;

const PRIVATE_KEY: &str = "e4f21b38e005d4f895a29e84948d7cc83eac79041aeb644ee4fab8d9da42f713";
const PUBLIC_KEY: &str = "0242c1e1f775237a26da4fd51b8d75ee2709711f6e90303e511169a324ef0789c0";
const SIGNATURE: &str = "0aab347be3530a3fd7d91c354956561101e6f273b8a1ea3d414f82fbd5939db34b99c54c16c45bf4cde8193b58d718e7efa8c055e7add7d9c9cbe8935e849200";
const MESSAGE: &[u8] = b"This is a dummy message for use with tests";

#[test]
fn secp256k1_signs_and_verifies() {
    let private = decode(PRIVATE_KEY).expect("valid private key hex");
    let expected_public = decode(PUBLIC_KEY).expect("valid public key hex");
    let expected_signature = decode(SIGNATURE).expect("valid signature hex");
    let mut public_out = [0u8; 33];
    let mut signature_out = [0u8; 64];

    let public_status = unsafe {
        connect_norito_secp256k1_public_key(
            private.as_ptr(),
            private.len() as c_ulong,
            public_out.as_mut_ptr(),
            public_out.len() as c_ulong,
        )
    };
    assert_eq!(public_status, 0, "public key derivation failed");
    assert_eq!(public_out.as_slice(), expected_public.as_slice());

    let sign_status = unsafe {
        connect_norito_secp256k1_sign(
            private.as_ptr(),
            private.len() as c_ulong,
            MESSAGE.as_ptr(),
            MESSAGE.len() as c_ulong,
            signature_out.as_mut_ptr(),
            signature_out.len() as c_ulong,
        )
    };
    assert_eq!(sign_status, 0, "signing failed");
    assert_eq!(signature_out.as_slice(), expected_signature.as_slice());

    let verify_status = unsafe {
        connect_norito_secp256k1_verify(
            public_out.as_ptr(),
            public_out.len() as c_ulong,
            MESSAGE.as_ptr(),
            MESSAGE.len() as c_ulong,
            signature_out.as_ptr(),
            signature_out.len() as c_ulong,
        )
    };
    assert_eq!(verify_status, 1, "signature did not verify");
}
