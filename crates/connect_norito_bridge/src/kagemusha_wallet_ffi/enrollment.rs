//! Native enrollment custody followed by complete source-qualified runtime installation.
use super::*;
use iroha_core_zk::kagemusha_wallet_enrollment_v1 as native;

/// Enrollment actions contain originals only; no policy, time, liveness or hardware verdict.
pub(crate) enum Action<'a> {
    Start([&'a [u8]; 3]),
    RenewSession([&'a [u8]; 3]),
    /// Request identity, account and asset originals, then the account's 32-byte key.
    Begin([&'a [u8]; 3], &'a [u8; 32]),
    /// The account's 32-byte key, then its signature.
    Authorize(&'a [u8; 32], &'a [u8]),
    AcceptPermit(&'a [u8]),
    Progress,
    Prepare(native::PlatformEvidenceV1),
    /// The account's 32-byte key, then its E5 signature.
    RetainRequest(&'a [u8; 32], &'a [u8]),
    AcceptResult(&'a [u8]),
    Load,
    /// Open from the retained E5/E6 with the account's 32-byte key.
    BeginOpen(&'a [u8; 32]),
    /// A persisted E6 and the account original, then the account's 32-byte key.
    BeginResult([&'a [u8]; 2], &'a [u8; 32]),
    AppleOriginals,
    BeginAppleEffect(u8),
    RetainAppleEffect(u8, &'a [u8]),
    RetainedRequest,
    RetainedResult,
    CompleteAppleCollection,
    Abandon,
    AbandonExpired(&'a [u8]),
    AbandonLedgerInstruction,
}
impl From<native::Error> for Failure {
    fn from(error: native::Error) -> Self {
        match error {
            native::Error::Provider(error) => error.into(),
            native::Error::Original(_) => Self::code(INVALID),
            native::Error::Phase => Self::code(CONFLICT),
        }
    }
}
fn response(kind: i32, bytes: Vec<u8>) -> Response {
    Response {
        kind,
        bytes,
        ..Response::default()
    }
}
fn progress(value: native::EnrollmentProgressV1) -> Response {
    match value {
        native::EnrollmentProgressV1::Evidence {
            slot,
            marker,
            challenge_digest,
        } => {
            // Fixed FFI projection, not a wire carrier or an authority verdict.
            let mut bytes = Vec::with_capacity(161);
            bytes.extend_from_slice(&slot);
            bytes.extend_from_slice(marker.payment_key.as_sec1_bytes());
            bytes.extend_from_slice(&challenge_digest);
            bytes.extend_from_slice(&kagemusha_wallet_enrollment_key_binding_v1(
                &challenge_digest,
                &marker.payment_key,
            ));
            response(19, bytes)
        }
        native::EnrollmentProgressV1::Pending => response(20, Vec::new()),
        native::EnrollmentProgressV1::Abandoned => response(21, Vec::new()),
        native::EnrollmentProgressV1::BootstrapSelected => response(22, Vec::new()),
    }
}
/// Design §3.2 abandonment result. The no-marker form is local, has nothing to submit and
/// returns kind 58 with no bytes; the marker form returns kind 28 with the exact retained
/// signed frame, byte for byte on every retry. An empty marker frame is never projected as
/// either form: no outcome may be inferred from it.
pub(super) fn abandonment(value: native::EnrollmentAbandonmentV1) -> Result<Response> {
    match value {
        native::EnrollmentAbandonmentV1::LocalAbandoned => Ok(response(58, Vec::new())),
        native::EnrollmentAbandonmentV1::Abandonment(bytes) if bytes.is_empty() => {
            Err(Failure::code(INTERNAL))
        }
        native::EnrollmentAbandonmentV1::Abandonment(bytes) => Ok(response(28, bytes)),
    }
}
/// Execute against the enrollment phase of the SAME installed runtime.
pub(super) fn perform<F: advance::KagemushaWalletFsV1, P: advance::KagemushaWalletPlatformV1>(
    owner: &mut native::EnrollmentOwnerV1<F, P>,
    action: Action<'_>,
) -> Result<Response> {
    Ok(match action {
        Action::Begin([request_id, account, asset], account_public_key) => response(
            27,
            owner.begin(request_id, account, account_public_key, asset)?,
        ),
        Action::AcceptPermit(bytes) => response(18, owner.accept_permit(bytes)?.to_vec()),
        Action::Authorize(account_public_key, signature) => {
            progress(owner.authorize(account_public_key, signature)?)
        }
        Action::Progress => progress(owner.progress()?),
        Action::Prepare(evidence) => {
            let bytes = norito::encode_canonical(&evidence).map_err(|_| Failure::code(INVALID))?;
            match owner.prepare_request(&bytes)? {
                native::RequestPreparationV1::Retained(bytes) => response(24, bytes),
                native::RequestPreparationV1::AccountChallenge(message) => {
                    response(23, message.to_vec())
                }
            }
        }
        Action::RetainRequest(account_public_key, signature) => {
            response(24, owner.retain_request(account_public_key, signature)?)
        }
        Action::AcceptResult(bytes) => response(25, owner.accept_credential(bytes)?),
        Action::RetainedResult => match owner.retained_result()? {
            Some(bytes) => response(25, bytes),
            None => response(20, Vec::new()),
        },
        Action::Abandon => abandonment(owner.abandon()?)?,
        Action::AbandonExpired(proof) => abandonment(owner.abandon_expired(proof)?)?,
        Action::AbandonLedgerInstruction => match owner.abandonment_ledger_instruction()? {
            Some(bytes) => response(59, bytes),
            None => response(58, Vec::new()),
        },
        Action::AppleOriginals => {
            let originals = owner.apple_collection_originals()?;
            let mut bytes = Vec::new();
            for original in originals {
                bytes.extend_from_slice(&(original.len() as u32).to_be_bytes());
                bytes.extend_from_slice(&original);
            }
            response(38, bytes)
        }
        Action::BeginAppleEffect(stage) => {
            owner.begin_apple_effect(stage)?;
            response(39, Vec::new())
        }
        Action::RetainAppleEffect(stage, bytes) => {
            owner.retain_apple_effect(stage, bytes)?;
            response(39, Vec::new())
        }
        Action::CompleteAppleCollection => {
            owner.complete_apple_collection()?;
            response(39, Vec::new())
        }
        Action::RetainedRequest => match owner.retained_request()? {
            Some(bytes) => response(24, bytes),
            None => response(20, Vec::new()),
        },
        Action::Start(_)
        | Action::RenewSession(_)
        | Action::Load
        | Action::BeginOpen(_)
        | Action::BeginResult(..) => {
            return Err(Failure::code(CONFLICT));
        }
    })
}
pub(crate) fn call(id: u64, action: Action<'_>) -> Result<Response> {
    open::enroll(id, action)
}

/// Holder class of one relayed closed E1 refusal code (design §2.4) for evidence of the given
/// platform: 1 Phone, 2 App, 3 Attempt, 4 Account. Native owns the table; Core and the SDKs
/// relay the issuer's `u16` unchanged. Zero, unknown and platform-inapplicable codes are
/// protocol errors, never admission and never a phone verdict.
pub(crate) fn refusal_class(code: u16, android: bool) -> Result<i32> {
    use KagemushaWalletEnrollmentRefusalClassV1 as Class;
    let reason = KagemushaWalletEnrollmentRefusalV1::from_code(code)
        .filter(|reason| reason.applies_to(android))
        .ok_or(Failure::code(INVALID))?;
    Ok(match reason.class() {
        Class::Phone => 1,
        Class::App => 2,
        Class::Attempt => 3,
        Class::Account => 4,
    })
}

pub(crate) fn bounds(selector: u32) -> Result<[usize; 3]> {
    Ok(match selector {
        0 => [32, 4096, 1024],
        1 | 5 => [64, 0, 0],
        2 | 3 | 7 | 8 | 10 => [0; 3],
        4 => [32, 65_536, 4096],
        6 => [native::RESULT_MAX_BYTES, 0, 0],
        9 => [2048, 0, 0],
        11 | 19 => [16_384, 4096, 16_384],
        12 => [native::RESULT_MAX_BYTES, 4096, 0],
        13 | 16 | 17 | 18 | 20 => [0; 3],
        14 => [1, 0, 0],
        15 => [1, 65_536, 0],
        21 => [4_096, 0, 0],
        _ => return Err(Failure::code(INVALID)),
    })
}
/// Whether `selector` reaches account authorization and so takes the account's 32-byte key
/// (`specs/account_id_commitment.md` sections 6.5 and 6.7): 0 begin, 1 authorize, 5 retain
/// E5, 8 open from the retained E5/E6 and 12 open from a persisted E6.
pub(crate) fn takes_account_key(selector: u32) -> bool {
    matches!(selector, 0 | 1 | 5 | 8 | 12)
}
pub(crate) fn request<'a>(
    selector: u32,
    originals: [&'a [u8]; 3],
    account_public_key: &'a [u8],
    chain: &[&[u8]],
) -> Result<Action<'a>> {
    let limits = bounds(selector)?;
    // The key is exactly 32 bytes where the selector takes one and absent everywhere else;
    // the native owner runs the section 6.5 checks on it before any use.
    let key: Option<&'a [u8; 32]> = if takes_account_key(selector) {
        Some(
            account_public_key
                .try_into()
                .map_err(|_| Failure::code(INVALID))?,
        )
    } else if account_public_key.is_empty() {
        None
    } else {
        return Err(Failure::code(INVALID));
    };
    if originals
        .iter()
        .zip(limits)
        .any(|(bytes, bound)| bytes.len() > bound)
        || (selector != 3 && !chain.is_empty())
        || chain.len() > native::ANDROID_CHAIN_MAX
        || chain
            .iter()
            .any(|item| item.is_empty() || item.len() > native::ANDROID_CERTIFICATE_MAX_BYTES)
        || chain.iter().map(|item| item.len()).sum::<usize>() > native::ANDROID_CHAIN_MAX_BYTES
    {
        return Err(Failure::code(INVALID));
    }
    let [first, second, third] = originals;
    Ok(match (selector, key) {
        (0, Some(key)) if first.len() == 32 && !second.is_empty() && !third.is_empty() => {
            Action::Begin(originals, key)
        }
        // The authenticated product selection requires either genuine DPoP (CBSI)
        // or an empty proof frame (BPNG), and the exact selected Apple root DER on Apple or
        // an empty root on Android, whose KeyMint chain carries its own root. This boundary
        // only checks frame bounds.
        (11, _) if !first.is_empty() => Action::Start(originals),
        (19, _) if !first.is_empty() => Action::RenewSession(originals),
        (12, Some(key)) if !first.is_empty() && !second.is_empty() => {
            Action::BeginResult([first, second], key)
        }
        (13, _) => Action::AppleOriginals,
        (14, _) if first.len() == 1 && (1..=3).contains(&first[0]) => {
            Action::BeginAppleEffect(first[0])
        }
        (15, _) if first.len() == 1 && (1..=3).contains(&first[0]) && !second.is_empty() => {
            Action::RetainAppleEffect(first[0], second)
        }
        (16, _) => Action::RetainedRequest,
        (18, _) => Action::RetainedResult,
        (17, _) => Action::CompleteAppleCollection,
        (1, Some(key)) => Action::Authorize(key, first),
        (2, _) => Action::Progress,
        // The leaf-first KeyMint chain is the whole Android evidence: no token or verdict.
        (3, _) if chain.len() >= native::ANDROID_CHAIN_MIN => {
            Action::Prepare(native::PlatformEvidenceV1::Android {
                certificates: chain.iter().map(|item| item.to_vec()).collect(),
            })
        }
        (4, _) if first.len() == 32 && !second.is_empty() && !third.is_empty() => {
            Action::Prepare(native::PlatformEvidenceV1::Apple {
                key_id: first.try_into().map_err(|_| Failure::code(INVALID))?,
                attestation: second.to_vec(),
                key_binding_assertion: third.to_vec(),
            })
        }
        (5, Some(key)) => Action::RetainRequest(key, first),
        (6, _) if !first.is_empty() => Action::AcceptResult(first),
        (7, _) => Action::Load,
        (8, Some(key)) => Action::BeginOpen(key),
        (10, _) => Action::Abandon,
        (20, _) => Action::AbandonLedgerInstruction,
        (21, _) if !first.is_empty() => Action::AbandonExpired(first),
        (9, _) if !first.is_empty() => Action::AcceptPermit(first),
        _ => return Err(Failure::code(INVALID)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A key of the right length; whether it binds an account is the native owner's check.
    const KEY: [u8; 32] = [7; 32];
    #[test]
    fn account_key_is_exactly_32_bytes_for_the_authorizing_selectors_and_absent_otherwise() {
        let short = [7_u8; 31];
        let long = [7_u8; 33];
        let signature = [1_u8; 64];
        let cases: [(u32, [&[u8]; 3]); 5] = [
            (0, [&[11; 32], b"account", b"asset"]),
            (1, [&signature, &[], &[]]),
            (5, [&signature, &[], &[]]),
            (8, [&[], &[], &[]]),
            (12, [b"result", b"account", &[]]),
        ];
        for (selector, originals) in cases {
            assert!(takes_account_key(selector));
            for key in [&[][..], &short[..], &long[..]] {
                assert_eq!(
                    request(selector, originals, key, &[]).err(),
                    Some(Failure::code(INVALID)),
                    "selector {selector}"
                );
            }
        }
        assert!(matches!(
            request(0, cases[0].1, &KEY, &[]).unwrap(),
            Action::Begin([_, b"account", b"asset"], key) if *key == KEY
        ));
        assert!(matches!(
            request(1, cases[1].1, &KEY, &[]).unwrap(),
            Action::Authorize(key, held) if *key == KEY && held == signature
        ));
        assert!(matches!(
            request(5, cases[2].1, &KEY, &[]).unwrap(),
            Action::RetainRequest(key, held) if *key == KEY && held == signature
        ));
        assert!(matches!(
            request(8, cases[3].1, &KEY, &[]).unwrap(),
            Action::BeginOpen(key) if *key == KEY
        ));
        assert!(matches!(
            request(12, cases[4].1, &KEY, &[]).unwrap(),
            Action::BeginResult([b"result", b"account"], key) if *key == KEY
        ));
        // Every other selector refuses a key it does not take.
        for selector in (0..=21).filter(|selector| !takes_account_key(*selector)) {
            assert_eq!(
                request(selector, [&[]; 3], &KEY, &[]).err(),
                Some(Failure::code(INVALID)),
                "selector {selector}"
            );
        }
    }
    #[test]
    fn abandonment_ledger_instruction_accepts_no_foreign_original_or_chain() {
        assert!(matches!(
            request(20, [&[], &[], &[]], &[], &[]).unwrap(),
            Action::AbandonLedgerInstruction
        ));
        for originals in [
            [&[1][..], &[][..], &[][..]],
            [&[][..], &[1][..], &[][..]],
            [&[][..], &[][..], &[1][..]],
        ] {
            assert!(request(20, originals, &[], &[]).is_err());
        }
        assert!(request(20, [&[], &[], &[]], &[], &[&[1]]).is_err());
    }
    #[test]
    fn abandonment_results_are_explicit_and_exact_through_the_c_result() {
        use native::EnrollmentAbandonmentV1 as A;
        let frame = vec![0x5a, 0, 0xff, 7, 0];
        // Marker form: kind 28 with the exact retained frame on every retry.
        for _ in 0..3 {
            let mut out = WalletResult::default();
            let status = unsafe {
                super::super::exports::output(&mut out, || {
                    abandonment(A::Abandonment(frame.clone()))
                })
            };
            assert_eq!((status, out.status, out.reason, out.detail), (0, 28, -1, 0));
            assert_eq!(
                unsafe { std::slice::from_raw_parts(out.bytes, out.length) },
                frame.as_slice()
            );
            crate::connect_norito_free(out.bytes);
        }
        // No-marker form: kind 58, null bytes, length 0; nothing to submit.
        for _ in 0..2 {
            let mut out = WalletResult::default();
            let status = unsafe {
                super::super::exports::output(&mut out, || abandonment(A::LocalAbandoned))
            };
            assert_eq!((status, out.status, out.length), (0, 58, 0));
            assert!(out.bytes.is_null());
        }
        // Kind 58 is distinct from every earlier result kind, including EpochProgress 57.
        assert_eq!(abandonment(A::LocalAbandoned).unwrap().kind, 58);
        assert!(abandonment(A::LocalAbandoned).unwrap().bytes.is_empty());
        assert_eq!(
            abandonment(A::Abandonment(Vec::new())).unwrap_err(),
            Failure::code(INTERNAL)
        );
    }
    #[test]
    fn original_enrollment_bounds_are_per_role_and_unused_fields_are_rejected() {
        for selector in 0..=20 {
            let limits = bounds(selector).unwrap();
            for slot in 0..3 {
                let long = vec![0; limits[slot] + 1];
                let mut originals = [&[][..]; 3];
                originals[slot] = &long;
                assert!(request(selector, originals, &[], &[]).is_err());
            }
        }
        assert!(request(21, [b"expiry-proof", &[], &[]], &[], &[]).is_ok());
        assert!(request(21, [&[]; 3], &[], &[]).is_err());
        assert!(request(19, [&[]; 3], &[], &[]).is_err());
        assert!(matches!(
            request(19, [b"JWT", b"DPoP", b"root"], &[], &[]).unwrap(),
            Action::RenewSession(_)
        ));
        assert!(matches!(
            request(19, [b"JWT", &[], b"root"], &[], &[]).unwrap(),
            Action::RenewSession(_)
        ));
        assert!(matches!(
            request(16, [&[]; 3], &[], &[]).unwrap(),
            Action::RetainedRequest
        ));
        assert!(matches!(
            request(18, [&[]; 3], &[], &[]).unwrap(),
            Action::RetainedResult
        ));
        for selector in [16, 18] {
            assert_eq!(bounds(selector).unwrap(), [0; 3]);
            assert!(request(selector, [&[]; 3], &[], &[b"foreign chain"]).is_err());
        }
        assert!(request(12, [b"result", b"account", &[]], &KEY, &[]).is_ok());
        assert!(request(12, [b"result", &[], &[]], &KEY, &[]).is_err());
        assert!(request(2, [&[]; 3], &[], &[b"foreign chain"]).is_err());
        // Android evidence is the KeyMint chain only: no token or other original rides along.
        assert_eq!(bounds(3).unwrap(), [0; 3]);
        assert!(request(3, [&[]; 3], &[], &[b"leaf"]).is_err());
        assert!(request(3, [b"token", &[], &[]], &[], &[b"leaf", b"ca"]).is_err());
        assert!(matches!(
            request(3, [&[]; 3], &[], &[b"leaf", b"ca"]).unwrap(),
            Action::Prepare(native::PlatformEvidenceV1::Android { certificates })
                if certificates == [b"leaf".to_vec(), b"ca".to_vec()]
        ));
        let item = vec![7; native::ANDROID_CERTIFICATE_MAX_BYTES];
        let full: Vec<&[u8]> = vec![&item[..]; native::ANDROID_CHAIN_MAX];
        // Eight maximal items exceed the total chain bound before any native decode.
        assert!(request(3, [&[]; 3], &[], &full).is_err());
        let fitting: Vec<&[u8]> = vec![
            &item[..];
            native::ANDROID_CHAIN_MAX_BYTES
                / native::ANDROID_CERTIFICATE_MAX_BYTES
        ];
        assert!(request(3, [&[]; 3], &[], &fitting).is_ok());
        let nine: Vec<&[u8]> = vec![b"c"; native::ANDROID_CHAIN_MAX + 1];
        assert!(request(3, [&[]; 3], &[], &nine).is_err());
        let oversized = vec![7; native::ANDROID_CERTIFICATE_MAX_BYTES + 1];
        assert!(request(3, [&[]; 3], &[], &[b"leaf", &oversized]).is_err());
        assert!(request(3, [&[]; 3], &[], &[b"leaf", b""]).is_err());
        // Session originals: Android supplies no root (its chain carries one); the product
        // selection, not this frame boundary, decides which roots are required.
        for selector in [11, 19] {
            assert!(request(selector, [b"JWT", &[], &[]], &[], &[]).is_ok());
            assert!(request(selector, [&[], &[], b"root"], &[], &[]).is_err());
        }
        assert!(request(4, [&[1; 32], b"attestation", b"assertion"], &[], &[]).is_ok());
        assert!(request(4, [&[1; 32], b"attestation", &vec![0; 4097]], &[], &[]).is_err());
    }
    #[test]
    fn refusal_codes_are_the_closed_native_table_per_platform() {
        let expected = [
            (1, Some(1), None),
            (2, Some(1), None),
            (3, Some(1), None),
            (4, Some(1), None),
            (5, Some(1), Some(1)),
            (6, Some(1), None),
            (7, Some(2), Some(2)),
            (8, Some(2), None),
            (9, Some(3), Some(3)),
            (10, Some(3), Some(3)),
            (11, Some(4), Some(4)),
            (12, Some(4), Some(4)),
        ];
        for (code, android, apple) in expected {
            assert_eq!(refusal_class(code, true).ok(), android, "android {code}");
            assert_eq!(refusal_class(code, false).ok(), apple, "apple {code}");
        }
        for code in [0, 13, 255, u16::MAX] {
            for android in [true, false] {
                assert_eq!(refusal_class(code, android).unwrap_err().status, INVALID);
            }
        }
        // Platform-inapplicable codes are protocol errors, never a softer class.
        assert_eq!(refusal_class(1, false).unwrap_err().status, INVALID);
        assert_eq!(
            connect_norito_kagemusha_wallet_enrollment_refusal_v1(5, 0),
            1
        );
        assert_eq!(
            connect_norito_kagemusha_wallet_enrollment_refusal_v1(8, 1),
            2
        );
        assert_eq!(
            connect_norito_kagemusha_wallet_enrollment_refusal_v1(8, 0),
            INVALID
        );
        assert_eq!(
            connect_norito_kagemusha_wallet_enrollment_refusal_v1(0, 1),
            INVALID
        );
        // The platform flag is exactly 0 (Apple) or 1 (Android).
        assert_eq!(
            connect_norito_kagemusha_wallet_enrollment_refusal_v1(9, 2),
            INVALID
        );
    }
    #[test]
    fn enrollment_ffi_layout_has_no_hidden_original_or_authority_fields() {
        use std::mem::{align_of, offset_of, size_of};
        let pointer = size_of::<usize>();
        let first = (size_of::<u32>() + pointer - 1) & !(pointer - 1);
        assert_eq!(
            offset_of!(WalletEnrollmentRequestWithAccountKey, selector),
            0
        );
        assert_eq!(
            offset_of!(WalletEnrollmentRequestWithAccountKey, first),
            first
        );
        assert_eq!(
            offset_of!(WalletEnrollmentRequestWithAccountKey, first_length),
            first + pointer
        );
        assert_eq!(
            offset_of!(WalletEnrollmentRequestWithAccountKey, second),
            first + 2 * pointer
        );
        assert_eq!(
            offset_of!(WalletEnrollmentRequestWithAccountKey, second_length),
            first + 3 * pointer
        );
        assert_eq!(
            offset_of!(WalletEnrollmentRequestWithAccountKey, account_public_key),
            first + 4 * pointer
        );
        assert_eq!(
            offset_of!(
                WalletEnrollmentRequestWithAccountKey,
                account_public_key_length
            ),
            first + 5 * pointer
        );
        assert_eq!(
            offset_of!(WalletEnrollmentRequestWithAccountKey, third),
            first + 6 * pointer
        );
        assert_eq!(
            offset_of!(WalletEnrollmentRequestWithAccountKey, third_length),
            first + 7 * pointer
        );
        assert_eq!(
            offset_of!(WalletEnrollmentRequestWithAccountKey, certificates),
            first + 8 * pointer
        );
        assert_eq!(
            offset_of!(WalletEnrollmentRequestWithAccountKey, certificate_count),
            first + 9 * pointer
        );
        assert_eq!(
            size_of::<WalletEnrollmentRequestWithAccountKey>(),
            first + 10 * pointer
        );
        assert_eq!(align_of::<WalletEnrollmentRequestWithAccountKey>(), pointer);
        assert_eq!(offset_of!(WalletEnrollmentItem, bytes), 0);
        assert_eq!(offset_of!(WalletEnrollmentItem, length), pointer);
        assert_eq!(size_of::<WalletEnrollmentItem>(), 2 * pointer);
    }
    #[test]
    fn c_enrollment_rejects_lengths_before_dereferencing_and_initializes_outputs() {
        let mut input = WalletEnrollmentRequestWithAccountKey {
            selector: 3,
            first: std::ptr::null(),
            first_length: 1,
            second: std::ptr::null(),
            second_length: 0,
            account_public_key: std::ptr::null(),
            account_public_key_length: 0,
            third: std::ptr::null(),
            third_length: 0,
            certificates: std::ptr::null(),
            certificate_count: 9,
        };
        let mut output = WalletResult::default();
        assert_eq!(
            unsafe {
                connect_norito_kagemusha_wallet_enrollment_with_account_key_v1(
                    u64::MAX,
                    &input,
                    &mut output,
                )
            },
            INVALID
        );
        assert_eq!(output.status, INVALID);
        assert!(output.bytes.is_null());
        assert_eq!(output.length, 0);
        input.selector = 2;
        input.first_length = 0;
        input.certificate_count = 0;
        assert_eq!(
            unsafe {
                connect_norito_kagemusha_wallet_enrollment_with_account_key_v1(
                    u64::MAX,
                    &input,
                    &mut output,
                )
            },
            ARTIFACTS_UNAVAILABLE
        );
        assert_eq!(output.status, ARTIFACTS_UNAVAILABLE);
        // An oversized key length is refused before its pointer is read; a selector that
        // takes the key refuses a null one; a well-formed key passes to the owner lookup.
        input.account_public_key_length = 33;
        assert_eq!(
            unsafe {
                connect_norito_kagemusha_wallet_enrollment_with_account_key_v1(
                    u64::MAX,
                    &input,
                    &mut output,
                )
            },
            INVALID
        );
        let key = [7_u8; 32];
        let signature = [1_u8; 64];
        input.selector = 1;
        input.first = signature.as_ptr();
        input.first_length = 64;
        input.account_public_key_length = 32;
        assert_eq!(
            unsafe {
                connect_norito_kagemusha_wallet_enrollment_with_account_key_v1(
                    u64::MAX,
                    &input,
                    &mut output,
                )
            },
            INVALID
        );
        input.account_public_key = key.as_ptr();
        assert_eq!(
            unsafe {
                connect_norito_kagemusha_wallet_enrollment_with_account_key_v1(
                    u64::MAX,
                    &input,
                    &mut output,
                )
            },
            ARTIFACTS_UNAVAILABLE
        );
        // A status selector carries no key.
        input.selector = 2;
        input.first = std::ptr::null();
        input.first_length = 0;
        assert_eq!(
            unsafe {
                connect_norito_kagemusha_wallet_enrollment_with_account_key_v1(
                    u64::MAX,
                    &input,
                    &mut output,
                )
            },
            INVALID
        );
        // The absent key is null with zero length: a non-null pointer with zero length is
        // refused, for a selector without a key as for one that takes it.
        input.account_public_key_length = 0;
        for selector in [2, 1] {
            input.selector = selector;
            input.first = if selector == 1 {
                signature.as_ptr()
            } else {
                std::ptr::null()
            };
            input.first_length = if selector == 1 { 64 } else { 0 };
            assert_eq!(
                unsafe {
                    connect_norito_kagemusha_wallet_enrollment_with_account_key_v1(
                        u64::MAX,
                        &input,
                        &mut output,
                    )
                },
                INVALID,
                "selector {selector}"
            );
        }
        // The positive control: null with zero length reaches the owner lookup.
        input.selector = 2;
        input.first = std::ptr::null();
        input.first_length = 0;
        input.account_public_key = std::ptr::null();
        assert_eq!(
            unsafe {
                connect_norito_kagemusha_wallet_enrollment_with_account_key_v1(
                    u64::MAX,
                    &input,
                    &mut output,
                )
            },
            ARTIFACTS_UNAVAILABLE
        );
    }
}
