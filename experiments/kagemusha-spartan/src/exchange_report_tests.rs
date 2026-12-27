use super::*;
use crate::{
    chain_fixture,
    native::program_bundle::tests::original,
    r1cs::{Shape, ToyCircuit},
};
use iroha_data_model::kagemusha::kagemusha_wallet_account_digest_v1;

/// Issuer fixture key of `bootstrap::fixture_with_certificate`.
fn issuer_key() -> BigUint {
    BigUint::from_bytes_be(&[0x26; 32])
}

/// Genuine signed originals of one exchange from the research chain: the receiver credential
/// is reissued for a canonical destination account, the receiver signs the Request, the
/// payer's Send statement and receipt are re-derived for it and signed by the payer key.
/// The Payment pair is a framed proof template: this verifier never reads proof words.
struct Fixture {
    chain: chain_fixture::Chain,
    verifier: ExchangeReportVerifier,
    asset: [u8; 32],
    account: AccountId,
    account_original: Vec<u8>,
    receiver: Credential,
    request: CompletedRequest,
    originals: payment_wire::Originals,
    raw_pair: Vec<u8>,
    open_request: Vec<u8>,
    payment: Vec<u8>,
    credit_status: Vec<u8>,
}

fn toy_profile(relation: [u8; 32]) -> carrier::TrustedProfile {
    let p = Shape {
        label: "exchange-report-test-p",
        sx: 10,
        row_bits: 2,
        col_bits: 8,
        k: 1,
    };
    let s = Shape {
        label: "exchange-report-test-s",
        ..p
    };
    carrier::TrustedProfile::from_parameters(
        relation,
        p,
        &ToyCircuit,
        s,
        &ToyCircuit,
        crate::fs::lean_schedule(),
    )
    .unwrap()
}

/// A framed pair of zero proof words with exactly the lengths `profile` admits.
fn template(profile: &carrier::TrustedProfile) -> Vec<u8> {
    let ranges = carrier::projected_ranges(profile).unwrap();
    carrier::canonical_projected_template(
        profile,
        &vec![0; ranges.primary.len()],
        &vec![0; ranges.secondary.len()],
        [0; 32],
    )
    .unwrap()
    .0
}

fn open_tape(request: &CompletedRequest) -> Vec<u8> {
    let mut body = request.body;
    body[66..130].fill(0);
    body[194..210].fill(0);
    [body.as_slice(), &request.signature].concat()
}

fn sign_request(chain: &chain_fixture::Chain, request: &mut CompletedRequest) {
    request.signature = bootstrap::sign(
        request::commitments(request).unwrap().message,
        &chain.receiver_key.d,
        "exchange report receiver Request",
    );
}

/// Re-derive the payer's Send statement words and hardware receipt for `request`.
fn payer_originals(
    chain: &chain_fixture::Chain,
    request: &CompletedRequest,
) -> payment_wire::Originals {
    let mut originals = chain.payment_originals();
    originals.request = request.clone();
    let terms = request::commitments(request).unwrap();
    let word = |at: usize| certificate::fp(&BigUint::from_bytes_le(&request.body[at..at + 16]));
    originals.statement[17] = terms.credit;
    originals.statement[18..20].copy_from_slice(&limbs(&request.body[130..162]));
    originals.statement[20] = word(194);
    originals.statement[21] = word(242);
    originals.statement[22] = word(290);
    originals.statement[23] = terms.digest;
    originals.receipt = chain_fixture::own_receipt(
        &chain.sender_key,
        &originals.payer,
        &originals.statement,
        Fp::ZERO,
    );
    originals
}

/// Receive-form CreditStatus: the receiver's hardware receipt over `payment`, then a
/// canonical lineage and opening, then opaque proof bytes this verifier does not read.
fn credit_status(
    receiver_key: &BigUint,
    receiver: &Credential,
    originals: &payment_wire::Originals,
    payment: Fp,
    burned: bool,
) -> Vec<u8> {
    let credit = request::commitments(&originals.request).unwrap().credit;
    let mut s = [Fp::ZERO; 26];
    s[..7].copy_from_slice(&originals.statement[..7]);
    s[16] = Fp::from(4);
    s[17] = credit;
    s[18..20].copy_from_slice(&limbs(&originals.request.body[66..98]));
    s[20] = certificate::fp(&BigUint::from_bytes_le(&originals.request.body[242..258]));
    s[7] = credential::digest(receiver);
    s[8] = Fp::ONE;
    s[9] = Fp::from(2);
    s[10] = Fp::from(10);
    s[11] = Fp::ONE;
    s[14] = Fp::from(77);
    s[15] = Fp::from(78);
    let mut extra = [0x11; 160];
    extra[..32].copy_from_slice(&receiver.body[259..291]);
    let unsigned = restore_receipt(receiver, &s, payment, &extra).unwrap();
    extra[96..].copy_from_slice(&bootstrap::sign(
        crate::receipt::message(&unsigned),
        receiver_key,
        "exchange report receiver Receive receipt",
    ));
    let mut payload = MAGIC.to_vec();
    payload.push(u8::from(burned));
    for i in DYNAMIC {
        put_field(&mut payload, s[i]);
    }
    payload.extend_from_slice(&extra);
    for value in [1u64, 110, 1, 10, 99] {
        put_field(&mut payload, Fp::from(value));
    }
    Opening {
        next: Fp::from(9),
        path: Path {
            index: 3,
            siblings: *EMPTY,
        },
    }
    .write(&mut payload);
    payload.extend_from_slice(&[0xab; 64]);
    payment_wire::encode_peer_payload(4, &payload)
}

impl Fixture {
    fn new() -> Self {
        let gens = Gens::<Eq>::new(1 << 12);
        let chain = chain_fixture::new(&gens);
        let account = AccountId::new(
            "ed01203D4017C3E843895A92B70AA74D1B7EBC9C982CCF2EC4968CC0CD55F12AF4660C"
                .parse()
                .unwrap(),
        );
        let account_original = norito::encode_canonical(&account).unwrap();
        let digest = kagemusha_wallet_account_digest_v1(&account).unwrap();
        let mut receiver = chain.receiver_bootstrap.credential.clone();
        receiver.body[98..130].copy_from_slice(&digest);
        receiver.signature = bootstrap::sign(
            credential::message(&receiver),
            &issuer_key(),
            "exchange report receiver credential",
        );
        let mut request = chain.send.request.clone();
        request.body[162..194].copy_from_slice(&digest);
        request.body[210..242].copy_from_slice(&credential::digest(&receiver).to_repr());
        sign_request(&chain, &mut request);
        let open_request = encode_open_request_peer(
            &open_tape(&request),
            &credential_bytes(&receiver),
            &certificate_bytes(&chain.receiver_bootstrap.certificate),
            &[],
            &account_original,
        )
        .unwrap();
        let relation = chain.sender_context.relation;
        let scheme = chain.sender_context.root.scheme;
        let send = toy_profile(relation);
        let raw_pair = template(&send);
        let originals = payer_originals(&chain, &request);
        let profile = payment_wire::Profile {
            pair: &send,
            scheme,
            relation,
        };
        let payment =
            payment_wire::test_reframe_originals(&profile, &originals, raw_pair.clone()).unwrap();
        let digest = payment_wire::decode_candidate(&profile, &payment)
            .unwrap()
            .digests
            .payment;
        let credit_status =
            credit_status(&chain.receiver_key.d, &receiver, &originals, digest, false);
        let verifier = ExchangeReportVerifier {
            scheme,
            relation,
            root: chain.sender_context.root.root.clone(),
            table: Arc::new(gens.prefix(full_table_bases())),
            send,
        };
        Self {
            asset: chain.send.request.body[34..66].try_into().unwrap(),
            chain,
            verifier,
            account,
            account_original,
            receiver,
            request,
            originals,
            raw_pair,
            open_request,
            payment,
            credit_status,
        }
    }

    fn profile(&self) -> payment_wire::Profile<'_> {
        payment_wire::Profile {
            pair: &self.verifier.send,
            scheme: self.verifier.scheme,
            relation: self.verifier.relation,
        }
    }

    fn reframe(&self, originals: &payment_wire::Originals) -> Vec<u8> {
        payment_wire::test_reframe_originals(&self.profile(), originals, self.raw_pair.clone())
            .unwrap()
    }

    fn payment_digest(&self, payment: &[u8]) -> Fp {
        payment_wire::decode_candidate(&self.profile(), payment)
            .unwrap()
            .digests
            .payment
    }

    fn verify(
        &self,
        open_request: &[u8],
        payment: &[u8],
        status: Option<&[u8]>,
    ) -> Result<AuthenticatedExchangeReport> {
        self.verifier
            .verify(&self.asset, open_request, payment, status)
    }
}

fn refused(result: Result<AuthenticatedExchangeReport>, why: &str) {
    assert!(result.is_err(), "accepted: {why}");
}

#[test]
fn verifier_is_shareable_across_service_workers() {
    fn shared<T: Send + Sync + Clone>() {}
    shared::<ExchangeReportVerifier>();
    shared::<AuthenticatedExchangeReport>();
}

#[test]
fn genuine_originals_return_the_signed_exchange_facts() {
    let f = Fixture::new();
    let report = f.verify(&f.open_request, &f.payment, None).unwrap();
    let terms = request::commitments(&f.request).unwrap();
    let body = &f.request.body;
    assert_eq!(report.scheme(), &f.verifier.scheme);
    assert_eq!(report.asset(), &f.asset);
    assert_eq!(report.credit_id(), &terms.credit.to_repr());
    assert_eq!(report.request_digest(), &terms.digest.to_repr());
    assert_eq!(
        report.payment_digest(),
        &f.payment_digest(&f.payment).to_repr()
    );
    assert_eq!((report.amount(), report.fee()), (10, 0));
    assert_eq!(report.send_ordinal(), u128_at(body, 194));
    assert_eq!(report.accepted_time_ms(), 110);
    assert_eq!(report.payer_wallet(), &f.originals.payer.body[66..98]);
    assert_eq!(
        report.payer_account_digest(),
        &f.originals.payer.body[98..130]
    );
    assert_eq!(report.receiver_wallet(), &f.receiver.body[66..98]);
    assert_eq!(report.receiver_account_digest(), &f.receiver.body[98..130]);
    assert_eq!(
        report.receiver_account_digest(),
        &kagemusha_wallet_account_digest_v1(&f.account).unwrap()
    );
    assert_eq!(report.receiver_account(), &f.account);
    assert_ne!(report.payer_wallet(), report.receiver_wallet());
    assert_eq!(report.delivery(), ExchangeReportDelivery::NotReported);

    let delivered = f
        .verify(&f.open_request, &f.payment, Some(&f.credit_status))
        .unwrap();
    assert_eq!(
        delivered.delivery(),
        ExchangeReportDelivery::ReceiverSignedReceive
    );
    assert_eq!(delivered.credit_id(), report.credit_id());
    // The verdict bit is not authenticated without the proof: it never changes the result.
    let burned = credit_status(
        &f.chain.receiver_key.d,
        &f.receiver,
        &f.originals,
        f.payment_digest(&f.payment),
        true,
    );
    assert_eq!(
        f.verify(&f.open_request, &f.payment, Some(&burned))
            .unwrap()
            .delivery(),
        ExchangeReportDelivery::ReceiverSignedReceive
    );
    // A later-Send CreditStatus names no credit outside its proof.
    let later = payment_wire::encode_peer_payload(4, &[0xa0; 64]);
    assert_eq!(
        f.verify(&f.open_request, &f.payment, Some(&later))
            .unwrap()
            .delivery(),
        ExchangeReportDelivery::LaterSendUnverified
    );
}

#[test]
fn each_tampered_receiver_binding_is_refused() {
    let f = Fixture::new();
    // Any changed original byte inside the Request envelope.
    let (envelope, account) = payment_wire::PeerOriginals::OpenRequest
        .decode(&f.open_request)
        .unwrap();
    for at in [
        0,
        2,
        34,
        130,
        162,
        210,
        242,
        290,
        346,
        386,
        418,
        482 + 98,
        482 + 532,
    ] {
        let mut altered = envelope.to_vec();
        altered[at] ^= 1;
        let wire = payment_wire::PeerOriginals::OpenRequest
            .encode(&altered, account)
            .unwrap();
        refused(
            f.verify(&wire, &f.payment, None),
            &format!("Request byte {at}"),
        );
    }
    // Another canonical destination account than the one the receiver signed.
    let other = AccountId::new(
        "ed0120B23E14F659B91736AAB980B6ADDCE4B1DB8A138AB0267E049C082A744471714E"
            .parse()
            .unwrap(),
    );
    let wire = payment_wire::PeerOriginals::OpenRequest
        .encode(envelope, &norito::encode_canonical(&other).unwrap())
        .unwrap();
    refused(f.verify(&wire, &f.payment, None), "another account");

    // A receiver credential the scheme issuer never signed, with a consistent Request.
    let mut forged = f.receiver.clone();
    forged.signature = bootstrap::sign(
        credential::message(&forged),
        &BigUint::from_bytes_be(&[0x27; 32]),
        "not the issuer",
    );
    let mut request = f.request.clone();
    request.body[210..242].copy_from_slice(&credential::digest(&forged).to_repr());
    sign_request(&f.chain, &mut request);
    let wire = encode_open_request_peer(
        &open_tape(&request),
        &credential_bytes(&forged),
        &certificate_bytes(&f.chain.receiver_bootstrap.certificate),
        &[],
        &f.account_original,
    )
    .unwrap();
    let payment = f.reframe(&payer_originals(&f.chain, &request));
    refused(
        f.verify(&wire, &payment, None),
        "unissued receiver credential",
    );

    // A different receiver-signed Request than the one the Payment completes.
    let mut request = f.request.clone();
    request.body[242..258].copy_from_slice(&11u128.to_le_bytes());
    sign_request(&f.chain, &mut request);
    let wire = encode_open_request_peer(
        &open_tape(&request),
        &credential_bytes(&f.receiver),
        &certificate_bytes(&f.chain.receiver_bootstrap.certificate),
        &[],
        &f.account_original,
    )
    .unwrap();
    f.verifier
        .verify(
            &f.asset,
            &wire,
            &f.reframe(&payer_originals(&f.chain, &request)),
            None,
        )
        .unwrap();
    refused(
        f.verify(&wire, &f.payment, None),
        "Payment for another Request",
    );
}

#[test]
fn each_tampered_payer_binding_is_refused() {
    let f = Fixture::new();
    // Any changed Payment original byte is refused by the IPM1 hashes or restoration.
    for at in [12, 30, 60, 84, 100, 200, f.payment.len() - 1] {
        let mut altered = f.payment.clone();
        altered[at] ^= 1;
        refused(
            f.verify(&f.open_request, &altered, None),
            &format!("Payment byte {at}"),
        );
    }
    // A payer credential the scheme issuer never signed.
    let mut originals = f.originals.clone();
    originals.payer.signature = bootstrap::sign(
        credential::message(&originals.payer),
        &BigUint::from_bytes_be(&[0x27; 32]),
        "not the issuer",
    );
    originals.statement[7] = credential::digest(&originals.payer);
    originals.receipt = chain_fixture::own_receipt(
        &f.chain.sender_key,
        &originals.payer,
        &originals.statement,
        Fp::ZERO,
    );
    refused(
        f.verify(&f.open_request, &f.reframe(&originals), None),
        "unissued payer credential",
    );
    // A completed Request naming another payer account than the payer credential.
    let mut request = f.request.clone();
    request.body[98] ^= 1;
    refused(
        f.verify(
            &f.open_request,
            &f.reframe(&payer_originals(&f.chain, &request)),
            None,
        ),
        "Request payer account differs from payer credential",
    );
    // A Send receipt the payer's hardware key did not sign.
    let mut originals = f.originals.clone();
    originals.receipt = chain_fixture::own_receipt(
        &f.chain.receiver_key,
        &originals.payer,
        &originals.statement,
        Fp::ZERO,
    );
    refused(
        f.verify(&f.open_request, &f.reframe(&originals), None),
        "Send receipt signed by another key",
    );
    // The genuine payer receipt survives reframing.
    f.verify(&f.open_request, &f.reframe(&f.originals), None)
        .unwrap();
}

#[test]
fn each_tampered_delivery_binding_is_refused() {
    let f = Fixture::new();
    let status = f.credit_status.clone();
    let payload_start = payment_wire::HEADER_BYTES;
    // Magic, verdict and every signed statement word and receipt byte.
    for at in [0, 8, 9, 12, 60, 100, 160] {
        let mut payload = status[payload_start..].to_vec();
        payload[at] ^= if at == 8 { 2 } else { 1 };
        let wire = payment_wire::encode_peer_payload(4, &payload);
        refused(
            f.verify(&f.open_request, &f.payment, Some(&wire)),
            &format!("CreditStatus byte {at}"),
        );
    }
    // Signed by the payer instead of the receiver.
    let digest = f.payment_digest(&f.payment);
    refused(
        f.verify(
            &f.open_request,
            &f.payment,
            Some(&credit_status(
                &f.chain.sender_key.d,
                &f.receiver,
                &f.originals,
                digest,
                false,
            )),
        ),
        "Receive receipt signed by another key",
    );
    // A receiver receipt for another Payment digest of the same credit.
    refused(
        f.verify(
            &f.open_request,
            &f.payment,
            Some(&credit_status(
                &f.chain.receiver_key.d,
                &f.receiver,
                &f.originals,
                digest + Fp::ONE,
                false,
            )),
        ),
        "Receive receipt for another Payment",
    );
    // Wrong IPM1 kind, truncated proof section and a broken frame hash.
    let payload = &status[payload_start..];
    let wire = payment_wire::encode_peer_payload(3, payload);
    refused(f.verify(&f.open_request, &f.payment, Some(&wire)), "kind 3");
    let wire = payment_wire::encode_peer_payload(4, &payload[..payload.len() - 64]);
    refused(
        f.verify(&f.open_request, &f.payment, Some(&wire)),
        "no proof",
    );
    let mut wire = status.clone();
    wire[30] ^= 1;
    refused(
        f.verify(&f.open_request, &f.payment, Some(&wire)),
        "frame hash",
    );
}

#[test]
fn another_scheme_relation_or_asset_is_refused() {
    let f = Fixture::new();
    let mut asset = f.asset;
    asset[0] ^= 1;
    refused(
        f.verifier.verify(&asset, &f.open_request, &f.payment, None),
        "another asset",
    );
    refused(
        f.verifier
            .verify(&[0; 32], &f.open_request, &f.payment, None),
        "zero asset",
    );
    let mut other = f.verifier.clone();
    other.scheme[0] ^= 1;
    refused(
        other.verify(&f.asset, &f.open_request, &f.payment, None),
        "another scheme",
    );
    let mut other = f.verifier.clone();
    other.relation[0] ^= 1;
    other.send = toy_profile(other.relation);
    refused(
        other.verify(&f.asset, &f.open_request, &f.payment, None),
        "another relation",
    );
    let mut other = f.verifier.clone();
    other.root = p256::mul(&p256::generator(), &BigUint::from_bytes_be(&[0x12; 32])).unwrap();
    refused(
        other.verify(&f.asset, &f.open_request, &f.payment, None),
        "another scheme root",
    );
    let mut other = f.verifier.clone();
    other.table = Arc::new(Gens::<Eq>::new(1 << 12).prefix(full_table_bases() - 1));
    refused(
        other.verify(&f.asset, &f.open_request, &f.payment, None),
        "another key table",
    );
}

#[test]
fn input_sizes_are_bounded_before_decoding() {
    let f = Fixture::new();
    assert_eq!(MAX_EXCHANGE_REPORT_REQUEST_BYTES, 5_873);
    assert_eq!(MAX_EXCHANGE_REPORT_CREDIT_STATUS_BYTES, 10_084);
    assert!(f.open_request.len() <= MAX_EXCHANGE_REPORT_REQUEST_BYTES);
    assert!(f.payment.len() <= MAX_EXCHANGE_REPORT_PAYMENT_BYTES);
    assert!(f.credit_status.len() <= MAX_EXCHANGE_REPORT_CREDIT_STATUS_BYTES);
    let over = |n: usize| vec![0u8; n + 1];
    for (request, payment, status) in [
        (
            over(MAX_EXCHANGE_REPORT_REQUEST_BYTES),
            f.payment.clone(),
            None,
        ),
        (
            f.open_request.clone(),
            over(MAX_EXCHANGE_REPORT_PAYMENT_BYTES),
            None,
        ),
        (
            f.open_request.clone(),
            f.payment.clone(),
            Some(over(MAX_EXCHANGE_REPORT_CREDIT_STATUS_BYTES)),
        ),
    ] {
        assert!(matches!(
            f.verify(&request, &payment, status.as_deref()),
            Err(Error::ResourceLimit)
        ));
    }
    for (request, payment) in [
        (Vec::new(), f.payment.clone()),
        (f.open_request.clone(), Vec::new()),
        (f.payment.clone(), f.open_request.clone()),
    ] {
        refused(
            f.verify(&request, &payment, None),
            "empty or swapped originals",
        );
    }
    refused(
        f.verify(&f.open_request, &f.payment, Some(&[])),
        "empty CreditStatus",
    );
}

#[test]
fn signed_program_bundle_selects_the_installed_send_transport() {
    let f = Fixture::new();
    let p = std::array::from_fn::<_, 5, _>(|i| original::<Fp>(true, i, 55, 13, true));
    let s = std::array::from_fn::<_, 5, _>(|i| original::<Fq>(false, i, 54, 10, false));
    let programs = crate::native::ProgramProfileV2 {
        primary: p.each_ref().map(|o| o.1),
        secondary: s.each_ref().map(|o| o.1),
        dimensions: [[24, 25], [24, 24]],
    };
    let bundle = crate::native::ProgramBundleV2 {
        version: 2,
        primary: p.map(|o| o.0),
        secondary: s.map(|o| o.0),
    }
    .encode()
    .unwrap();
    let header =
        |scheme: [u8; 32], relation: [u8; 32], programs: &crate::native::ProgramProfileV2| {
            crate::native::AuthenticatedManifestHeaderV5 {
                scheme,
                relation,
                programs: programs.clone(),
                manifest_digest: [0x44; 32],
                finality_network: String::new(),
                finality_chain: String::new(),
                signer_certificate: Vec::new(),
                generator_capacity_bits: [13, 10],
                generator_digests: [[0; 32]; 2],
                table_vector: [[0; 32]; 2],
            }
        };
    let issuer = CredentialIssuerParameters {
        scheme: f.verifier.scheme,
        root: f.verifier.root.clone(),
        table: Arc::clone(&f.verifier.table),
    };
    let selected = header(f.verifier.scheme, f.verifier.relation, &programs);
    let verifier =
        ExchangeReportVerifier::from_selected_programs(&issuer, &selected, &programs, &bundle)
            .unwrap();
    assert_eq!(verifier.send.id(), &f.verifier.relation);
    assert!(Arc::ptr_eq(&verifier.table, &issuer.table));
    // Independent derivation: the signed transport qualification of the same originals.
    let (_, sizes) = crate::native::ProgramBundleV2::inspect_retail_originals(
        &bundle,
        &programs.primary,
        &programs.secondary,
        programs.dimensions,
    )
    .unwrap();
    let admitted = payment_wire::admit_send_profile(&verifier.send).unwrap();
    assert_eq!(
        (admitted.pair, admitted.envelope, admitted.peer),
        (
            sizes.payment_pair,
            sizes.payment_envelope,
            sizes.payment_peer
        )
    );
    // A Payment framed for this exact Send layout verifies end to end.
    let raw = template(&verifier.send);
    let profile = payment_wire::Profile {
        pair: &verifier.send,
        scheme: verifier.scheme,
        relation: verifier.relation,
    };
    let payment = payment_wire::test_reframe_originals(&profile, &f.originals, raw).unwrap();
    let report = verifier
        .verify(&f.asset, &f.open_request, &payment, None)
        .unwrap();
    assert_eq!(report.amount(), 10);
    refused(
        verifier.verify(&f.asset, &f.open_request, &f.payment, None),
        "Payment framed for another Send layout",
    );

    // Refusals: changed pins, truncated bundle, another issuer scheme, another header.
    let mut swapped = programs.clone();
    swapped.secondary.swap(1, 2);
    assert!(
        ExchangeReportVerifier::from_selected_programs(
            &issuer,
            &header(f.verifier.scheme, f.verifier.relation, &swapped),
            &swapped,
            &bundle
        )
        .is_err()
    );
    assert!(
        ExchangeReportVerifier::from_selected_programs(
            &issuer,
            &selected,
            &programs,
            &bundle[..bundle.len() - 1]
        )
        .is_err()
    );
    let mut scheme = f.verifier.scheme;
    scheme[0] ^= 1;
    assert!(
        ExchangeReportVerifier::from_selected_programs(
            &issuer,
            &header(scheme, f.verifier.relation, &programs),
            &programs,
            &bundle
        )
        .is_err()
    );
    assert!(
        ExchangeReportVerifier::from_selected_programs(&issuer, &selected, &swapped, &bundle)
            .is_err()
    );
    assert!(matches!(
        ExchangeReportVerifier::from_selected_programs(
            &issuer,
            &selected,
            &programs,
            &vec![0; crate::native::MAX_PROGRAM_BUNDLE_BYTES + 1]
        ),
        Err(Error::ResourceLimit)
    ));

    // The service constructor accepts only this build's own five-kind compiler pins.
    let registered = crate::native::device_fixture::scheme();
    let issuer = CredentialIssuerParameters {
        scheme: registered.scheme_id(),
        root: point(registered.scheme_root_key.as_ref()).unwrap(),
        table: Arc::clone(&f.verifier.table),
    };
    let fixture_pins = header(registered.scheme_id(), registered.relation_id, &programs);
    assert!(matches!(
        ExchangeReportVerifier::from_five_programs(&issuer, &fixture_pins, &registered, &bundle),
        Err(Error::AuthorityMismatch(
            "exchange report program generation"
        ))
    ));
    let built_in = crate::native::built_in_five_programs().unwrap();
    let pinned = header(registered.scheme_id(), registered.relation_id, &built_in);
    // Built-in pins select the production readers; the fixture originals fail them.
    assert!(
        ExchangeReportVerifier::from_five_programs(&issuer, &pinned, &registered, &bundle).is_err()
    );
}
