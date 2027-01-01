//! Solana instructions and transactions (`specs/sccp.md` §5.6).
//!
//! The program accepts a proof only against a stored checkpoint. So a wallet first submits the
//! certificate ([`SolanaDeploymentV1::submit`]), verifies its bundle again with
//! [`CertificateUseV1::Checkpoint`](super::bundle::CertificateUseV1::Checkpoint), and then mints,
//! voids or applies the control. A certificate that brings a new committee does not fit one
//! transaction and goes through a [`SolanaBufferV1`].

use iroha_sccp::{
    solana::{address, member::SolanaAccountV1, route::PARAMS_LEN},
    v1::{
        constants::{MAX_BLOCK_PATH, MAX_HISTORY_PATH, MAX_TAIRA_ACCOUNT_BYTES},
        destination::{BlockRefV1, ControlProofV1, MessageProofV1, TairaCertificateV1},
        finality::{
            QcFixedV1, SccpFinalityHeaderV1, commit_message, commit_preimage, outer_result,
        },
    },
};
use iroha_sccp_rpc::solana::addresses::{
    self, ASSOCIATED_TOKEN_PROGRAM, METADATA_PROGRAM, SYSTEM_PROGRAM, TOKEN_PROGRAM,
};

use super::{
    bundle::{
        BundlePurposeV1, VerifiedCertificateSourceV1, VerifiedCertificateV1,
        VerifiedMessageBundleV1,
    },
    control::VerifiedControlBundleV1,
    evm::KeyFileError,
    rotation::VerifiedRotationV1,
};

pub mod claim;
pub mod hints;
pub mod transaction;

use transaction::{AccountUseV1, InstructionV1};

/// First byte of each instruction.
mod tag {
    pub(super) const INIT: u8 = 0;
    pub(super) const SUBMIT: u8 = 1;
    pub(super) const FINALIZE: u8 = 2;
    pub(super) const VOID_EXPIRED: u8 = 3;
    pub(super) const VOID_FROZEN: u8 = 4;
    pub(super) const APPLY_CONTROL: u8 = 5;
    pub(super) const TRANSFER_TO_TAIRA: u8 = 6;
    pub(super) const WRITE_BUFFER: u8 = 7;
    pub(super) const CLOSE_BUFFER: u8 = 8;
    pub(super) const RUN_BUFFER: u8 = 9;
}

/// Bytes that one transaction writes into a buffer.
const BUFFER_PART: usize = 800;
/// The part of the supply cap that Taira releases within a day of Solana events (§4.13.6).
const DAILY_SHARE: u64 = 10;

/// Why a Solana instruction or transaction could not be built.
#[expect(
    variant_size_differences,
    reason = "a refused amount names the largest one inline"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaError {
    /// The bundle was verified for another purpose.
    WrongPurpose,
    /// A certificate is needed where the bundle names a checkpoint, or the other way round.
    WrongSource,
    /// The certificate installs another committee, whose keys must come with it.
    SuccessorKeysMissing,
    /// The certificate has another layout.
    BadCertificate,
    /// The transfer's recipient is no Solana account.
    BadRecipient,
    /// The Taira account is empty or too long.
    BadTairaAccount,
    /// The amount is zero, or more than Taira would ever release for one transfer.
    BadAmount {
        /// The largest amount that one transfer may have.
        most: u64,
    },
    /// The derived address does not exist. This has a probability of about `2^-256`.
    NoAddress,
    /// Only the buffer's authority may sign an instruction that runs from a buffer.
    ForeignSigner,
    /// The transaction or a field of it is too long.
    TooLarge,
    /// The key of a signer is missing.
    MissingSigner,
    /// The key file was refused.
    KeyFile(KeyFileError),
}

impl core::fmt::Display for SolanaError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            Self::WrongPurpose => "the bundle was verified for another purpose",
            Self::WrongSource => "Solana needs the certificate first and its checkpoint afterwards",
            Self::SuccessorKeysMissing => "the certificate needs the keys of the next committee",
            Self::BadCertificate => "malformed certificate",
            Self::BadRecipient => "the recipient is no Solana account",
            Self::BadTairaAccount => "the Taira account is empty or too long",
            Self::BadAmount { most } => {
                return write!(formatter, "one transfer to Taira carries 1 to {most} units");
            }
            Self::NoAddress => "the program address does not exist",
            Self::ForeignSigner => "a buffered instruction has one signer only",
            Self::TooLarge => "the Solana transaction is too long",
            Self::MissingSigner => "the key of a signer is missing",
            Self::KeyFile(error) => return write!(formatter, "key file: {error}"),
        })
    }
}

impl std::error::Error for SolanaError {}

/// A transfer to Taira.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaBurnV1<'a> {
    /// Who owns the tokens.
    pub owner: [u8; 32],
    /// A number that the owner has not used for this route. It names the burn's record.
    pub nonce: u64,
    /// Units to burn.
    pub amount: u64,
    /// Encoded Taira account that receives them.
    pub taira_account: &'a [u8],
}

/// One deployed route on Solana.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaDeploymentV1 {
    program: [u8; 32],
    route: [u8; 32],
    mint: [u8; 32],
}

impl SolanaDeploymentV1 {
    /// The deployment of `program` at `route`.
    ///
    /// # Errors
    ///
    /// [`SolanaError::NoAddress`].
    pub fn new(program: [u8; 32], route: [u8; 32]) -> Result<Self, SolanaError> {
        let mint = addresses::mint(&program, &route).ok_or(SolanaError::NoAddress)?;
        Ok(Self {
            program,
            route,
            mint,
        })
    }

    /// The deployment that these parameters create.
    ///
    /// # Errors
    ///
    /// [`SolanaError::NoAddress`].
    pub fn from_params(program: [u8; 32], params: &[u8; PARAMS_LEN]) -> Result<Self, SolanaError> {
        let route = address::route(&program, params).ok_or(SolanaError::NoAddress)?;
        Self::new(program, route)
    }

    /// The route's address, its destination word on Taira.
    #[must_use]
    pub const fn route(&self) -> [u8; 32] {
        self.route
    }

    /// The token mint.
    #[must_use]
    pub const fn mint(&self) -> [u8; 32] {
        self.mint
    }

    fn call(&self, accounts: Vec<AccountUseV1>, data: Vec<u8>) -> InstructionV1 {
        InstructionV1 {
            program: self.program,
            accounts,
            data,
        }
    }

    fn checkpoint(&self, header: &SccpFinalityHeaderV1) -> Result<[u8; 32], SolanaError> {
        addresses::checkpoint_record(&self.program, &self.route, header.height())
            .ok_or(SolanaError::NoAddress)
    }

    fn inbound(&self, nonce: u64) -> Result<[u8; 32], SolanaError> {
        addresses::inbound_record(&self.program, &self.route, nonce).ok_or(SolanaError::NoAddress)
    }

    /// Creates the route and its token. The program must be final before.
    ///
    /// # Errors
    ///
    /// [`SolanaError::NoAddress`].
    pub fn init(
        &self,
        payer: [u8; 32],
        params: &[u8; PARAMS_LEN],
        keys: &[[u8; 48]],
    ) -> Result<InstructionV1, SolanaError> {
        let described = addresses::metadata(&self.mint).ok_or(SolanaError::NoAddress)?;
        let program_data = addresses::program_data(&self.program).ok_or(SolanaError::NoAddress)?;
        Ok(self.call(
            vec![
                AccountUseV1::payer(payer),
                AccountUseV1::writable(self.route),
                AccountUseV1::writable(self.mint),
                AccountUseV1::writable(described),
                AccountUseV1::readonly(program_data),
                AccountUseV1::readonly(TOKEN_PROGRAM),
                AccountUseV1::readonly(METADATA_PROGRAM),
                AccountUseV1::readonly(SYSTEM_PROGRAM),
            ],
            [&[tag::INIT], params.as_slice(), keys.as_flattened()].concat(),
        ))
    }

    /// Stores the checkpoint of a verified certificate, so that proofs can use it.
    ///
    /// # Errors
    ///
    /// [`SolanaError::WrongSource`] for a certificate that is a checkpoint already,
    /// [`SolanaError::SuccessorKeysMissing`] for a new committee, which
    /// [`Self::submit_rotation`] installs.
    pub fn submit(
        &self,
        payer: [u8; 32],
        consensus_instance: &[u8; 32],
        certificate: &VerifiedCertificateV1,
    ) -> Result<InstructionV1, SolanaError> {
        let VerifiedCertificateSourceV1::Inline(wire) = &certificate.source else {
            return Err(SolanaError::WrongSource);
        };
        let header = certificate.header();
        if header.is_rotation() && header.next_committee_root() != header.committee_root() {
            return Err(SolanaError::SuccessorKeysMissing);
        }
        self.submit_wire(payer, consensus_instance, wire, &[])
    }

    /// Stores the checkpoint of a verified rotation and installs the committee it names.
    ///
    /// # Errors
    ///
    /// [`SolanaError::BadCertificate`] or [`SolanaError::NoAddress`].
    pub fn submit_rotation(
        &self,
        payer: [u8; 32],
        consensus_instance: &[u8; 32],
        rotation: &VerifiedRotationV1,
    ) -> Result<InstructionV1, SolanaError> {
        self.submit_wire(
            payer,
            consensus_instance,
            rotation.certificate(),
            rotation.next_keys().unwrap_or_default(),
        )
    }

    fn submit_wire(
        &self,
        payer: [u8; 32],
        consensus_instance: &[u8; 32],
        certificate: &TairaCertificateV1,
        next_keys: &[[u8; 48]],
    ) -> Result<InstructionV1, SolanaError> {
        let qc = QcFixedV1::parse(&certificate.qc).map_err(|_| SolanaError::BadCertificate)?;
        let header = SccpFinalityHeaderV1::parse(&certificate.header)
            .map_err(|_| SolanaError::BadCertificate)?;
        let signature = <&[u8; 96]>::try_from(certificate.ton_signature.as_slice())
            .map_err(|_| SolanaError::BadCertificate)?;
        let result = outer_result(&header, &qc.result_body).0;
        let signed = commit_preimage(consensus_instance, &qc, header.height(), &result);
        let hints =
            hints::for_message(&commit_message(&signed)).ok_or(SolanaError::BadCertificate)?;
        Ok(self.call(
            vec![
                AccountUseV1::payer(payer),
                AccountUseV1::writable(self.route),
                AccountUseV1::writable(self.checkpoint(&header)?),
                AccountUseV1::readonly(SYSTEM_PROGRAM),
            ],
            [
                &[tag::SUBMIT],
                certificate.qc.as_slice(),
                &certificate.header,
                signature,
                &hints,
                next_keys.as_flattened(),
            ]
            .concat(),
        ))
    }

    /// Mints a verified transfer to its recipient's ordinary token account.
    ///
    /// # Errors
    ///
    /// [`SolanaError::WrongPurpose`], [`SolanaError::WrongSource`] before the certificate is
    /// stored, or an error of the encoding.
    pub fn finalize(
        &self,
        payer: [u8; 32],
        bundle: &VerifiedMessageBundleV1,
    ) -> Result<InstructionV1, SolanaError> {
        let header = stored(&bundle.certificate)?;
        if bundle.purpose != BundlePurposeV1::Finalize {
            return Err(SolanaError::WrongPurpose);
        }
        let payload = &bundle.transfer.payload;
        let recipient = payload
            .recipient
            .bytes
            .as_slice()
            .try_into()
            .map_err(|_| SolanaError::BadRecipient)?;
        self.finalize_proof(payer, header, &bundle.proof, payload.nonce, recipient)
    }

    fn finalize_proof(
        &self,
        payer: [u8; 32],
        header: &SccpFinalityHeaderV1,
        proof: &MessageProofV1,
        nonce: u64,
        recipient: [u8; 32],
    ) -> Result<InstructionV1, SolanaError> {
        let tokens =
            addresses::token_account(&recipient, &self.mint).ok_or(SolanaError::NoAddress)?;
        Ok(self.call(
            vec![
                AccountUseV1::payer(payer),
                AccountUseV1::writable(self.route),
                AccountUseV1::readonly(self.checkpoint(header)?),
                AccountUseV1::writable(self.inbound(nonce)?),
                AccountUseV1::writable(self.mint),
                AccountUseV1::writable(tokens),
                AccountUseV1::readonly(recipient),
                AccountUseV1::readonly(TOKEN_PROGRAM),
                AccountUseV1::readonly(ASSOCIATED_TOKEN_PROGRAM),
                AccountUseV1::readonly(SYSTEM_PROGRAM),
            ],
            message_data(tag::FINALIZE, header, proof)?,
        ))
    }

    /// Voids a verified transfer that expired, so that Taira can refund it.
    ///
    /// # Errors
    ///
    /// As [`Self::finalize`].
    pub fn void_expired(
        &self,
        payer: [u8; 32],
        bundle: &VerifiedMessageBundleV1,
    ) -> Result<InstructionV1, SolanaError> {
        let header = stored(&bundle.certificate)?;
        if bundle.purpose != BundlePurposeV1::VoidExpired {
            return Err(SolanaError::WrongPurpose);
        }
        self.void_expired_proof(payer, header, &bundle.proof, bundle.nonce())
    }

    fn void_expired_proof(
        &self,
        payer: [u8; 32],
        header: &SccpFinalityHeaderV1,
        proof: &MessageProofV1,
        nonce: u64,
    ) -> Result<InstructionV1, SolanaError> {
        Ok(self.call(
            vec![
                AccountUseV1::payer(payer),
                AccountUseV1::writable(self.route),
                AccountUseV1::readonly(self.checkpoint(header)?),
                AccountUseV1::writable(self.inbound(nonce)?),
                AccountUseV1::readonly(SYSTEM_PROGRAM),
            ],
            message_data(tag::VOID_EXPIRED, header, proof)?,
        ))
    }

    /// Voids a nonce that a route which stopped for good never minted.
    ///
    /// # Errors
    ///
    /// [`SolanaError::NoAddress`].
    pub fn void_frozen(&self, payer: [u8; 32], nonce: u64) -> Result<InstructionV1, SolanaError> {
        Ok(self.call(
            vec![
                AccountUseV1::payer(payer),
                AccountUseV1::writable(self.route),
                AccountUseV1::writable(self.inbound(nonce)?),
                AccountUseV1::readonly(SYSTEM_PROGRAM),
            ],
            [&[tag::VOID_FROZEN], nonce.to_be_bytes().as_slice()].concat(),
        ))
    }

    /// Applies a verified pause control.
    ///
    /// # Errors
    ///
    /// [`SolanaError::WrongSource`] before the certificate is stored, or an error of the encoding.
    pub fn apply_control(
        &self,
        bundle: &VerifiedControlBundleV1,
    ) -> Result<InstructionV1, SolanaError> {
        self.apply_control_proof(stored(&bundle.certificate)?, &bundle.control)
    }

    fn apply_control_proof(
        &self,
        header: &SccpFinalityHeaderV1,
        control: &ControlProofV1,
    ) -> Result<InstructionV1, SolanaError> {
        let mut data = vec![tag::APPLY_CONTROL];
        data.extend_from_slice(header.as_bytes());
        data.extend_from_slice(&control.control_nonce.to_be_bytes());
        data.extend_from_slice(&[control.track, control.parliament_paused]);
        data.extend_from_slice(&control.fast_pause_until_ms.to_be_bytes());
        data.extend_from_slice(&control.certificate_id);
        data.extend_from_slice(&control.effect_hash);
        put_proof(&mut data, control.leaf_index, &control.path, &control.block)?;
        Ok(self.call(
            vec![
                AccountUseV1::writable(self.route),
                AccountUseV1::readonly(self.checkpoint(header)?),
            ],
            data,
        ))
    }

    /// Burns tokens for a Taira account.
    ///
    /// `supply_cap` is the route's ([`SolanaRouteV1::supply_cap`]). Taira releases at most a tenth
    /// of it within a day of Solana events, so it could never release a larger single burn. The
    /// program does not know that rule, and this refusal is what protects the tokens.
    ///
    /// [`SolanaRouteV1::supply_cap`]: iroha_sccp::solana::route::SolanaRouteV1::supply_cap
    ///
    /// # Errors
    ///
    /// [`SolanaError::BadAmount`], [`SolanaError::BadTairaAccount`] or
    /// [`SolanaError::NoAddress`].
    pub fn transfer_to_taira(
        &self,
        payer: [u8; 32],
        burn: &SolanaBurnV1<'_>,
        supply_cap: u64,
    ) -> Result<InstructionV1, SolanaError> {
        let most = supply_cap / DAILY_SHARE;
        if !(1..=most).contains(&burn.amount) {
            return Err(SolanaError::BadAmount { most });
        }
        if !(1..=MAX_TAIRA_ACCOUNT_BYTES).contains(&burn.taira_account.len()) {
            return Err(SolanaError::BadTairaAccount);
        }
        let tokens =
            addresses::token_account(&burn.owner, &self.mint).ok_or(SolanaError::NoAddress)?;
        let record = addresses::burn_record(&self.program, &self.route, &burn.owner, burn.nonce)
            .ok_or(SolanaError::NoAddress)?;
        Ok(self.call(
            vec![
                AccountUseV1::payer(payer),
                AccountUseV1::signer(burn.owner),
                AccountUseV1::writable(self.route),
                AccountUseV1::writable(self.mint),
                AccountUseV1::writable(tokens),
                AccountUseV1::writable(record),
                AccountUseV1::readonly(TOKEN_PROGRAM),
                AccountUseV1::readonly(SYSTEM_PROGRAM),
            ],
            [
                &[tag::TRANSFER_TO_TAIRA],
                burn.amount.to_be_bytes().as_slice(),
                &burn.nonce.to_be_bytes(),
                burn.taira_account,
            ]
            .concat(),
        ))
    }
}

/// First bytes of a buffer account.
const BUFFER_MAGIC: &[u8; 8] = b"SCCPBUF1";

/// What a buffer's account holds before the wallet writes to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaBufferStateV1 {
    /// Exactly the instruction: nothing is left to write.
    Filled,
    /// Nothing yet, or another content of the same length, which [`SolanaBufferV1::parts`]
    /// overwrites.
    Writable,
    /// Something of another length: [`SolanaBufferV1::close`] it first.
    Occupied,
}

/// An instruction whose data does not fit one transaction, sent in parts and run from an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaBufferV1 {
    authority: [u8; 32],
    number: u8,
    address: [u8; 32],
    len: u16,
    call: InstructionV1,
}

impl SolanaBufferV1 {
    /// Prepares `call` for `authority`'s buffer `number`. The authority pays for the buffer and
    /// gets its deposit back with [`Self::close`].
    ///
    /// # Errors
    ///
    /// [`SolanaError::ForeignSigner`] if somebody else would have to sign, because a signature does
    /// not cover a buffer's bytes; [`SolanaError::TooLarge`] or [`SolanaError::NoAddress`].
    pub fn new(authority: [u8; 32], number: u8, call: InstructionV1) -> Result<Self, SolanaError> {
        if call
            .accounts
            .iter()
            .any(|used| used.signer && used.key != authority)
        {
            return Err(SolanaError::ForeignSigner);
        }
        Ok(Self {
            authority,
            number,
            address: addresses::buffer(&call.program, &authority, number)
                .ok_or(SolanaError::NoAddress)?,
            len: u16::try_from(call.data.len()).map_err(|_| SolanaError::TooLarge)?,
            call,
        })
    }

    fn instruction(&self, accounts: Vec<AccountUseV1>, data: Vec<u8>) -> InstructionV1 {
        InstructionV1 {
            program: self.call.program,
            accounts,
            data,
        }
    }

    /// Address of the buffer's account.
    #[must_use]
    pub const fn address(&self) -> [u8; 32] {
        self.address
    }

    /// What `account`, read at [`Self::address`], holds.
    #[must_use]
    pub fn state(&self, account: Option<&SolanaAccountV1>) -> SolanaBufferStateV1 {
        let Some(account) = account.filter(|account| account.owner == self.call.program) else {
            return SolanaBufferStateV1::Writable;
        };
        match account.data.strip_prefix(BUFFER_MAGIC) {
            Some(held) if held == self.call.data => SolanaBufferStateV1::Filled,
            Some(held) if held.len() == self.call.data.len() => SolanaBufferStateV1::Writable,
            _ => SolanaBufferStateV1::Occupied,
        }
    }

    /// The instructions that fill the buffer, one per transaction and in any order.
    #[must_use]
    pub fn parts(&self) -> Vec<InstructionV1> {
        (0_u16..self.len)
            .step_by(BUFFER_PART)
            .zip(self.call.data.chunks(BUFFER_PART))
            .map(|(offset, bytes)| {
                self.instruction(
                    vec![
                        AccountUseV1::payer(self.authority),
                        AccountUseV1::writable(self.address),
                        AccountUseV1::readonly(SYSTEM_PROGRAM),
                    ],
                    [
                        &[tag::WRITE_BUFFER, self.number],
                        self.len.to_be_bytes().as_slice(),
                        &offset.to_be_bytes(),
                        bytes,
                    ]
                    .concat(),
                )
            })
            .collect()
    }

    /// Runs the instruction from the filled buffer.
    #[must_use]
    pub fn run(&self) -> InstructionV1 {
        let mut accounts = vec![
            AccountUseV1::signer(self.authority),
            AccountUseV1::readonly(self.address),
        ];
        accounts.extend_from_slice(&self.call.accounts);
        self.instruction(accounts, vec![tag::RUN_BUFFER, self.number])
    }

    /// Deletes the buffer, also one that an interrupted wallet left behind.
    #[must_use]
    pub fn close(&self) -> InstructionV1 {
        self.instruction(
            vec![
                AccountUseV1::payer(self.authority),
                AccountUseV1::writable(self.address),
            ],
            vec![tag::CLOSE_BUFFER, self.number],
        )
    }
}

/// The header of a certificate whose checkpoint Solana has stored.
fn stored(certificate: &VerifiedCertificateV1) -> Result<&SccpFinalityHeaderV1, SolanaError> {
    if certificate.is_checkpoint() {
        Ok(certificate.header())
    } else {
        Err(SolanaError::WrongSource)
    }
}

fn message_data(
    tag: u8,
    header: &SccpFinalityHeaderV1,
    proof: &MessageProofV1,
) -> Result<Vec<u8>, SolanaError> {
    let mut data = vec![tag];
    data.extend_from_slice(header.as_bytes());
    put_proof(&mut data, proof.leaf_index, &proof.path, &proof.block)?;
    data.extend_from_slice(&proof.payload);
    Ok(data)
}

fn put_path(out: &mut Vec<u8>, path: &[[u8; 32]], most: usize) -> Result<(), SolanaError> {
    if path.len() > most {
        return Err(SolanaError::TooLarge);
    }
    out.push(u8::try_from(path.len()).map_err(|_| SolanaError::TooLarge)?);
    out.extend_from_slice(path.as_flattened());
    Ok(())
}

fn put_proof(
    out: &mut Vec<u8>,
    leaf_index: u32,
    path: &[[u8; 32]],
    block: &BlockRefV1,
) -> Result<(), SolanaError> {
    out.extend_from_slice(&leaf_index.to_be_bytes());
    put_path(out, path, MAX_BLOCK_PATH)?;
    out.extend_from_slice(&block.height.to_be_bytes());
    out.extend_from_slice(&block.sccp_root);
    out.extend_from_slice(&block.message_count.to_be_bytes());
    out.extend_from_slice(&block.history_index.to_be_bytes());
    put_path(out, &block.history_path, MAX_HISTORY_PATH)
}

#[cfg(test)]
mod tests;
