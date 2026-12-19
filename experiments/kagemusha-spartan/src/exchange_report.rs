//! Offline exchange reports: authenticated DATA, never payout or replay authority.
//!
//! A phone reports a finished offline exchange with the exact originals it already holds:
//! the receiver's signed open Request (IPM1 kind 2), the payer's Payment (kind 3) and,
//! when it has one, the receiver's CreditStatus (kind 4). This verifier authenticates, under
//! one installed generation's scheme root, certified key table and Send transport profile:
//!
//! - the receiver credential, its Enrollment issuer and the optional fee schedule;
//! - the receiver's hardware signature over every non-payer Request word, and the canonical
//!   destination account whose digest that signature covers;
//! - the payer credential and issuer carried in the Payment, and that the completed Request
//!   names exactly that payer wallet and account;
//! - the payer's hardware signature over its Send receipt, whose statement digest binds the
//!   credit identifier, amount, fee and Request digest;
//! - the receiver's hardware signature over a Receive receipt for this exact Payment digest
//!   and credit, when a Receive-form CreditStatus is reported.
//!
//! It verifies no proof. It does not establish that the Send was a valid debit of an
//! existing balance, or whether the receiver credited or burned the Payment: only the linked
//! proofs bind those, and their verdict bit is not authenticated here. A result therefore
//! confers no payout, refund, replay, balance or ledger authority. It describes an exchange
//! that two enrolled devices signed, for records and staff views only.
use super::*;
use crate::fee_schedule::{self, SignedFeeSchedule};
use iroha_data_model::{account::AccountId, kagemusha::KagemushaWalletSchemeV1};

/// Largest open Request peer original: IPM1 header, wrapper, Request, credential, two
/// certificates, a fee schedule and a 4,096-byte account companion (wallet wire v1 §6).
pub const MAX_EXCHANGE_REPORT_REQUEST_BYTES: usize =
    payment_wire::HEADER_BYTES + 16 + 482 + 596 + 2 * 172 + fee_schedule::BODY_BYTES + 64 + 4096;
/// Largest Payment peer original (wallet wire v1 §6).
pub const MAX_EXCHANGE_REPORT_PAYMENT_BYTES: usize = 12_182;
/// Largest CreditStatus peer original (wallet wire v1 §§2, 6).
pub const MAX_EXCHANGE_REPORT_CREDIT_STATUS_BYTES: usize =
    crate::native::MAX_CREDIT_STATUS_ORIGINAL_BYTES;

/// Public verifier inputs of one installed generation. It holds no key, custody, replay
/// store or proof-verification capability. Construct once at service startup and share.
#[derive(Clone)]
pub struct ExchangeReportVerifier {
    scheme: [u8; 32],
    relation: [u8; 32],
    root: p256::Point,
    table: Arc<Gens<Eq>>,
    send: carrier::TrustedProfile,
}

/// Delivery evidence the reported CreditStatus original carries without its proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExchangeReportDelivery {
    /// No CreditStatus original was reported.
    NotReported,
    /// The receiver's enrolled payment key signed a Receive receipt for this exact Payment
    /// digest and credit. Credited versus Burned is not established without the proof.
    ReceiverSignedReceive,
    /// A well-framed later-Send CreditStatus. Without its proof nothing signed in it names
    /// this credit, so it is no delivery evidence here.
    LaterSendUnverified,
}

/// Facts signed by the two enrolled devices of one offline exchange. DATA only: no payout,
/// refund, replay or balance authority, and no statement that a proof was verified.
#[derive(Clone, Debug)]
pub struct AuthenticatedExchangeReport {
    scheme: [u8; 32],
    asset: [u8; 32],
    credit_id: [u8; 32],
    request_digest: [u8; 32],
    payment_digest: [u8; 32],
    amount: u128,
    fee: u128,
    send_ordinal: u128,
    payer_wallet: [u8; 32],
    payer_account_digest: [u8; 32],
    receiver_wallet: [u8; 32],
    receiver_account_digest: [u8; 32],
    receiver_account: AccountId,
    accepted_time_ms: u64,
    delivery: ExchangeReportDelivery,
}

impl AuthenticatedExchangeReport {
    pub fn scheme(&self) -> &[u8; 32] {
        &self.scheme
    }
    pub fn asset(&self) -> &[u8; 32] {
        &self.asset
    }
    /// Credit identifier: the commitment to every word of the completed Request.
    pub fn credit_id(&self) -> &[u8; 32] {
        &self.credit_id
    }
    /// Commitment to the receiver-signed Request terms and signature.
    pub fn request_digest(&self) -> &[u8; 32] {
        &self.request_digest
    }
    /// Wallet wire Payment digest of the exact reported Payment original.
    pub fn payment_digest(&self) -> &[u8; 32] {
        &self.payment_digest
    }
    pub fn amount(&self) -> u128 {
        self.amount
    }
    pub fn fee(&self) -> u128 {
        self.fee
    }
    pub fn send_ordinal(&self) -> u128 {
        self.send_ordinal
    }
    pub fn payer_wallet(&self) -> &[u8; 32] {
        &self.payer_wallet
    }
    pub fn payer_account_digest(&self) -> &[u8; 32] {
        &self.payer_account_digest
    }
    pub fn receiver_wallet(&self) -> &[u8; 32] {
        &self.receiver_wallet
    }
    pub fn receiver_account_digest(&self) -> &[u8; 32] {
        &self.receiver_account_digest
    }
    /// Canonical destination account whose digest the receiver signed.
    pub fn receiver_account(&self) -> &AccountId {
        &self.receiver_account
    }
    /// Receiver-signed time at which it accepted the Request terms.
    pub fn accepted_time_ms(&self) -> u64 {
        self.accepted_time_ms
    }
    pub fn delivery(&self) -> ExchangeReportDelivery {
        self.delivery
    }
}

fn u128_at(body: &[u8], at: usize) -> u128 {
    u128::from_le_bytes(body[at..at + 16].try_into().expect("fixed Request field"))
}
fn bytes32(body: &[u8], at: usize) -> [u8; 32] {
    body[at..at + 32].try_into().expect("fixed Request field")
}

impl ExchangeReportVerifier {
    /// Service startup constructor for the release-selected five-kind generation.
    ///
    /// `issuer` must be the credential issuer this service built from the same authenticated
    /// pack, and `header` that pack's authenticated manifest header. `program_original` is the
    /// generation's published program bundle; every program is compared with this build's
    /// own five-kind compiler pins before the Send transport layout is measured. Decoding
    /// the bundle is expensive: never call this per request.
    pub fn from_five_programs(
        issuer: &CredentialIssuerParameters,
        header: &crate::native::AuthenticatedManifestHeaderV5,
        scheme: &KagemushaWalletSchemeV1,
        program_original: &[u8],
    ) -> Result<Self> {
        let source = crate::native::FIVE_KIND_PRODUCER
            .as_ref()
            .ok_or(Error::Unavailable("qualified five-kind compiler profile"))?;
        scheme
            .validate()
            .map_err(|e| Error::Rejected(e.to_string()))?;
        if header.programs != source.programs
            || header.scheme != scheme.scheme_id()
            || header.relation != scheme.relation_id
            || issuer.root != point(scheme.scheme_root_key.as_ref())?
        {
            return Err(Error::AuthorityMismatch(
                "exchange report program generation",
            ));
        }
        Self::from_selected_programs(issuer, header, &source.programs, program_original)
    }

    fn from_selected_programs(
        issuer: &CredentialIssuerParameters,
        header: &crate::native::AuthenticatedManifestHeaderV5,
        programs: &crate::native::ProgramProfileV2,
        program_original: &[u8],
    ) -> Result<Self> {
        if program_original.len() > crate::native::MAX_PROGRAM_BUNDLE_BYTES {
            return Err(Error::ResourceLimit);
        }
        if header.programs != *programs
            || header.scheme != issuer.scheme
            || header.scheme == [0; 32]
            || header.relation == [0; 32]
        {
            return Err(Error::AuthorityMismatch(
                "exchange report program generation",
            ));
        }
        let (_, installed) =
            crate::native::ProgramBundleV2::import_retail_programs(program_original, programs)?;
        let send = installed
            .get(full::SEND)
            .ok_or(Error::Malformed("wallet kind"))?;
        // Exactly the installed engine's Send transport profile (`ParameterSet::profile`).
        let profile = carrier::TrustedProfile::from_parameters(
            header.relation,
            send.primary.shape,
            send.primary.as_ref(),
            send.secondary.shape,
            send.secondary.as_ref(),
            true,
        )
        .map_err(Error::Rejected)?;
        payment_wire::admit_send_profile(&profile).map_err(Error::Rejected)?;
        Ok(Self {
            scheme: issuer.scheme,
            relation: header.relation,
            root: issuer.root.clone(),
            table: Arc::clone(&issuer.table),
            send: profile,
        })
    }

    fn authenticate(
        &self,
        credential: &Credential,
        signer: &certificate::Certificate,
    ) -> Result<()> {
        authenticate_credential_under(&self.scheme, &self.root, &self.table, credential, signer)?;
        credential.enrollment_fields().map(drop)
    }

    /// Authenticate the exact originals of one reported exchange for `asset`.
    ///
    /// Every input is bounded before decoding. Any changed byte, another scheme, relation or
    /// asset, an unissued credential, or a Payment for another Request is refused. The
    /// result is DATA for records and staff views only; it never authorizes a payout,
    /// refund, replay or balance change, and no proof has been verified.
    pub fn verify(
        &self,
        asset: &[u8; 32],
        open_request: &[u8],
        payment: &[u8],
        credit_status: Option<&[u8]>,
    ) -> Result<AuthenticatedExchangeReport> {
        if open_request.len() > MAX_EXCHANGE_REPORT_REQUEST_BYTES
            || payment.len() > MAX_EXCHANGE_REPORT_PAYMENT_BYTES
            || credit_status.is_some_and(|b| b.len() > MAX_EXCHANGE_REPORT_CREDIT_STATUS_BYTES)
        {
            return Err(Error::ResourceLimit);
        }
        if *asset == [0; 32] {
            return Err(Error::Malformed("exchange report asset"));
        }
        // Receiver: signed open Request, credential chain, fee policy and account.
        let open = decode_open_request_peer(open_request)?;
        if open.request[2..34] != self.scheme || open.request[34..66] != asset[..] {
            return Err(Error::AuthorityMismatch("exchange report scheme or asset"));
        }
        let signer = |role: certificate::Role| {
            open.certificates
                .chunks_exact(172)
                .find(|c| c[34] == role as u8)
                .ok_or(Error::AuthorityMismatch(
                    "exchange report Request signer role",
                ))
                .and_then(read_certificate)
        };
        let receiver = read_credential(open.receiver_credential)?;
        self.authenticate(&receiver, &signer(certificate::Role::Enrollment)?)?;
        if !open.fee_schedule.is_empty() {
            let schedule = SignedFeeSchedule {
                body: open.fee_schedule[..fee_schedule::BODY_BYTES]
                    .try_into()
                    .map_err(|_| Error::Malformed("exchange report fee schedule"))?,
                signature: open.fee_schedule[fee_schedule::BODY_BYTES..]
                    .try_into()
                    .map_err(|_| Error::Malformed("exchange report fee schedule"))?,
            };
            fee_schedule::authenticate(
                &schedule,
                &signer(certificate::Role::RegulatoryPolicy)?,
                &self.scheme,
                asset,
                &self.root,
            )
            .map_err(Error::AuthorityMismatch)?;
        }
        let receiver_account: AccountId = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(4096, 4096, 16384, 32768, 16),
            || norito::decode_canonical(open.destination_account),
        )
        .map_err(|_| Error::Malformed("exchange report receiver account"))?;

        // Payer: exact Payment originals and the payer's hardware-signed Send receipt.
        let candidate = payment_wire::decode_candidate(
            &payment_wire::Profile {
                pair: &self.send,
                scheme: self.scheme,
                relation: self.relation,
            },
            payment,
        )
        .map_err(|_| Error::Malformed("exchange report Payment original"))?;
        let o = &candidate.originals;
        self.authenticate(&o.payer, &o.certificate)?;
        if o.payer.body[34..66] != asset[..] || o.request.body[66..130] != o.payer.body[66..130] {
            return Err(Error::AuthorityMismatch("exchange report payer identity"));
        }
        certificate::verify_native(
            &point(&o.payer.body[130..195])?,
            crate::receipt::message(&o.receipt),
            &o.receipt.signature,
        )
        .map_err(|_| Error::AuthorityMismatch("exchange report payer Send receipt"))?;
        // The receiver signed every non-payer word once; the payer filled only its own words.
        let quoted = open.request;
        if quoted[..66] != o.request.body[..66]
            || quoted[130..194] != o.request.body[130..194]
            || quoted[210..418] != o.request.body[210..]
            || quoted[418..] != o.request.signature
        {
            return Err(Error::AuthorityMismatch(
                "exchange report Request and Payment",
            ));
        }
        let terms = request::commitments(&o.request).map_err(Error::Malformed)?;
        let delivery = match credit_status {
            None => ExchangeReportDelivery::NotReported,
            Some(wire) => {
                Self::delivery(wire, &receiver, o, terms.credit, candidate.digests.payment)?
            }
        };
        let body = &o.request.body;
        Ok(AuthenticatedExchangeReport {
            scheme: self.scheme,
            asset: *asset,
            credit_id: terms.credit.to_repr(),
            request_digest: terms.digest.to_repr(),
            payment_digest: candidate.digests.payment.to_repr(),
            amount: u128_at(body, 242),
            fee: u128_at(body, 290),
            send_ordinal: u128_at(body, 194),
            payer_wallet: bytes32(body, 66),
            payer_account_digest: bytes32(body, 98),
            receiver_wallet: bytes32(body, 130),
            receiver_account_digest: bytes32(body, 162),
            receiver_account,
            accepted_time_ms: u64::from_le_bytes(body[346..354].try_into().unwrap()),
            delivery,
        })
    }

    /// Restore the receiver's Receive receipt exactly as `verify_credit_status_evidence`
    /// does and check its hardware signature. The verdict bit and lineage are read only to
    /// keep the frame canonical: without the proof they authenticate nothing.
    fn delivery(
        wire: &[u8],
        receiver: &Credential,
        o: &payment_wire::Originals,
        credit: Fp,
        payment: Fp,
    ) -> Result<ExchangeReportDelivery> {
        let mut bytes = payment_wire::decode_peer_payload(4, wire, MAX_PAYLOAD)
            .map_err(|_| Error::Malformed("exchange report CreditStatus frame"))?;
        if later_send::recognizes(bytes) {
            return Ok(ExchangeReportDelivery::LaterSendUnverified);
        }
        if take(&mut bytes, 8)? != MAGIC {
            return Err(Error::Malformed("credit status magic"));
        }
        if take(&mut bytes, 1)?[0] > 1 {
            return Err(Error::Malformed("credit status verdict"));
        }
        let mut s = [Fp::ZERO; 26];
        s[..7].copy_from_slice(&o.statement[..7]);
        s[16] = Fp::from(4);
        s[17] = credit;
        s[18..20].copy_from_slice(&limbs(&o.request.body[66..98]));
        s[20] = certificate::fp(&BigUint::from_bytes_le(&o.request.body[242..258]));
        for i in DYNAMIC {
            s[i] = get_field(&mut bytes)?;
        }
        let receipt = restore_receipt(receiver, &s, payment, take(&mut bytes, 160)?)?;
        certificate::verify_native(
            &point(&receiver.body[130..195])?,
            crate::receipt::message(&receipt),
            &receipt.signature,
        )
        .map_err(|_| Error::AuthorityMismatch("exchange report receiver Receive receipt"))?;
        for _ in 0..5 {
            get_field(&mut bytes)?;
        }
        Opening::read(&mut bytes)?;
        if bytes.is_empty() {
            return Err(Error::Malformed("credit status proof"));
        }
        Ok(ExchangeReportDelivery::ReceiverSignedReceive)
    }
}

#[cfg(test)]
#[path = "exchange_report_tests.rs"]
mod tests;
