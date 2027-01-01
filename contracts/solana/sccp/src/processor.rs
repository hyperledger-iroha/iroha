//! The instructions of the program: account checks around the state machine of [`crate::route`].
//!
//! An instruction is one tag byte and its big-endian fields. Fields up to the end of the data have
//! no length. A signature or key list that does not fit one transaction goes through a buffer
//! account ([`tag::WRITE_BUFFER`], then [`tag::RUN_BUFFER`]).

use crate::{
    account::{require, Account, Input},
    constants::{ASSOCIATED_TOKEN_PROGRAM, METADATA_PROGRAM, TOKEN_PROGRAM, UPGRADEABLE_LOADER},
    record::checkpoint_id,
    route::{params_hash, Certificate, Route, PARAMS_LEN, STATE_LEN},
    sys,
    token::{self, Recipient, SYSTEM_PROGRAM},
    wire::{Control, LeafProof, Reader, HEADER_LEN},
    Error,
};

/// The first byte of each instruction.
pub mod tag {
    /// Creates a route and its token. Data: parameters, committee keys. Accounts: payer (signer,
    /// writable), route (writable), mint (writable), metadata of the mint (writable), program data,
    /// token program, metadata program, system program.
    pub const INIT: u8 = 0;
    /// Applies a certificate. Data: `QC_FIXED`, header, signature, hints, successor keys or
    /// nothing. Accounts: payer (signer, writable), route (writable), checkpoint of the header's
    /// height (writable), system program. Refused as a call from another program, so that every
    /// certificate stays readable in the ledger.
    pub const SUBMIT: u8 = 1;
    /// Mints a proven transfer. Data: header, proof, payload. Accounts: payer (signer, writable),
    /// route (writable), checkpoint, record (writable), mint (writable), token account
    /// (writable), wallet, token program, associated token program, system program.
    pub const FINALIZE: u8 = 2;
    /// Voids an expired transfer. Data as [`FINALIZE`]. Accounts: payer (signer, writable), route
    /// (writable), checkpoint, record (writable), system program.
    pub const VOID_EXPIRED: u8 = 3;
    /// Voids a nonce of a stopped route. Data: nonce. Accounts: payer (signer, writable), route
    /// (writable), record (writable), system program.
    pub const VOID_FROZEN: u8 = 4;
    /// Applies a pause control. Data: header, control, proof. Accounts: route (writable),
    /// checkpoint.
    pub const APPLY_CONTROL: u8 = 5;
    /// Burns tokens for Taira. Data: amount, a nonce that the owner has not used, Taira account.
    /// The record's address follows from the owner and the nonce. Accounts: payer (signer,
    /// writable), owner of the tokens (signer), route (writable), mint (writable), token account
    /// (writable), record (writable), token program, system program.
    pub const TRANSFER_TO_TAIRA: u8 = 6;
    /// Writes a buffer. Data: buffer number `u8`, total length `u16`, offset `u16`, bytes. The
    /// first write creates it. Accounts: authority (signer, writable), buffer (writable), system
    /// program.
    pub const WRITE_BUFFER: u8 = 7;
    /// Deletes a buffer and returns its lamports. Data: buffer number. Accounts: authority (signer,
    /// writable), buffer (writable).
    pub const CLOSE_BUFFER: u8 = 8;
    /// Runs the instruction that a buffer holds. Data: buffer number. Accounts: authority (signer),
    /// buffer, then the accounts of that instruction. Nobody else may sign for them: a signature
    /// does not cover the buffer's bytes, which the authority can still change.
    pub const RUN_BUFFER: u8 = 9;
}

/// First bytes of a buffer, so that no buffer can pass for another account of the program.
const BUFFER_MAGIC: &[u8; 8] = b"SCCPBUF1";

/// Runs one instruction from the loader's parameters.
///
/// # Errors
///
/// The first failing check.
///
/// # Safety
///
/// As [`Input::read`].
pub unsafe fn run(input: *mut u8) -> Result<(), Error> {
    // SAFETY: the caller's contract.
    let input = unsafe { Input::read(input) };
    process(input.program, &input.accounts, input.data)
}

fn accounts<const N: usize>(all: &[Account]) -> Result<&[Account; N], Error> {
    all.try_into().map_err(|_| Error::BadAccount)
}

/// Runs one instruction.
///
/// # Errors
///
/// The first failing check.
pub fn process(program: &[u8; 32], all: &[Account], data: &[u8]) -> Result<(), Error> {
    let (tag, body) = data.split_first().ok_or(Error::BadInstruction)?;
    match *tag {
        tag::WRITE_BUFFER => write_buffer(program, accounts(all)?, body),
        tag::CLOSE_BUFFER => close_buffer(program, accounts(all)?, body),
        tag::RUN_BUFFER => {
            let [authority, buffer, rest @ ..] = all else {
                return Err(Error::BadAccount);
            };
            let [number] = body else {
                return Err(Error::BadInstruction);
            };
            require(authority.is_signer())?;
            find(program, buffer, &[b"buffer", authority.key(), &[*number]])?;
            require(buffer.owner() == *program)?;
            let allowed = |account: &Account| {
                account.key() != buffer.key()
                    && (!account.is_signer() || account.key() == authority.key())
            };
            require(rest.iter().all(allowed))?;
            // SAFETY: the instruction does not see the buffer account, so this is its only use.
            let stored = unsafe { buffer.data() };
            let (tag, body) = stored[BUFFER_MAGIC.len()..]
                .split_first()
                .ok_or(Error::BadInstruction)?;
            route_action(program, *tag, rest, body)
        }
        tag => route_action(program, tag, all, body),
    }
}

fn route_action(program: &[u8; 32], tag: u8, all: &[Account], body: &[u8]) -> Result<(), Error> {
    match tag {
        tag::INIT => init(program, accounts(all)?, body),
        tag::SUBMIT => submit(program, accounts(all)?, body),
        tag::FINALIZE => finalize(program, accounts(all)?, body),
        tag::VOID_EXPIRED => void_expired(program, accounts(all)?, body),
        tag::VOID_FROZEN => void_frozen(program, accounts(all)?, body),
        tag::APPLY_CONTROL => apply_control(program, accounts(all)?, body),
        tag::TRANSFER_TO_TAIRA => transfer_to_taira(program, accounts(all)?, body),
        _ => Err(Error::BadInstruction),
    }
}

fn now_ms() -> Result<u64, Error> {
    sys::now_ms().ok_or(Error::BadAccount)
}

/// Fails unless `account` has the program address of `seeds`; returns the bump seed.
///
/// The address is always searched for: another valid bump would name a second account.
fn find(program: &[u8; 32], account: &Account, seeds: &[&[u8]]) -> Result<u8, Error> {
    let (address, bump) = sys::find_address(seeds, program).ok_or(Error::BadAccount)?;
    account.require_key(&address)?;
    Ok(bump)
}

/// Opens the route account. Only [`init`] creates an account of this program with its first bytes.
fn open<'a>(program: &[u8; 32], account: &'a Account) -> Result<Route<'a>, Error> {
    require(account.is_writable())?;
    if account.owner() != *program {
        return Err(Error::NotInitialized);
    }
    // SAFETY: each instruction opens the route once and drops it before a cross-program call.
    Route::open(unsafe { account.data() })
}

#[inline(never)]
fn init(program: &[u8; 32], accounts: &[Account; 8], body: &[u8]) -> Result<(), Error> {
    let [payer, route, mint, described, program_data, token_program, metadata_program, system] =
        accounts;
    let mut reader = Reader::new(body, Error::BadInstruction);
    let params: &[u8; PARAMS_LEN] = reader.array()?;
    let keys = &body[PARAMS_LEN..];
    token_program.require_key(&TOKEN_PROGRAM)?;
    metadata_program.require_key(&METADATA_PROGRAM)?;
    system.require_key(&SYSTEM_PROGRAM)?;

    // The program must be final: whoever could replace its code could mint without a certificate.
    find(&UPGRADEABLE_LOADER, program_data, &[program])?;
    require(program_data.owner() == UPGRADEABLE_LOADER)?;
    // SAFETY: the reference ends with this block.
    let authority = unsafe { program_data.data() }.get(12).copied();
    if authority != Some(0) {
        return Err(Error::Upgradeable);
    }

    let hash = params_hash(params);
    let bump = [find(program, route, &[b"route", &hash])?];
    let mint_bump = [find(program, mint, &[b"mint", route.key()])?];
    if route.owner() == *program {
        return Err(Error::AlreadyInitialized);
    }
    let seeds: [&[u8]; 3] = [b"route", &hash, &bump];
    token::create(payer, route, program, STATE_LEN, &seeds)?;
    let taira = {
        // SAFETY: the only reference to the new account; it ends with this block.
        let data = unsafe { route.data() };
        let own = (route.key(), bump[0]);
        *Route::init(
            data,
            params,
            keys,
            own,
            (mint.key(), mint_bump[0]),
            now_ms()?,
        )?
        .network_id()
    };
    token::create_mint(
        payer,
        route,
        [mint, described],
        &taira,
        &[b"mint", route.key(), &mint_bump],
        &seeds,
    )
}

/// The checkpoint that an account holds for the height of a header, and the bump of its address.
fn checkpoint(
    program: &[u8; 32],
    route: &Account,
    account: &Account,
    header: &[u8; HEADER_LEN],
) -> Result<(Option<[u8; 32]>, u8), Error> {
    let bump = find(
        program,
        account,
        &[b"checkpoint", route.key(), &header[48..56]],
    )?;
    if account.owner() != *program {
        return Ok((None, bump));
    }
    // SAFETY: the reference ends with this function.
    let id = checkpoint_id(unsafe { account.data() }).ok_or(Error::BadAccount)?;
    Ok((Some(*id), bump))
}

/// Creates a record at the program address of `seeds`.
fn store(
    program: &[u8; 32],
    payer: &Account,
    record: &Account,
    seeds: &[&[u8]],
    data: &[u8],
) -> Result<(), Error> {
    token::create(payer, record, program, data.len(), seeds)?;
    // SAFETY: the only reference to the new account.
    unsafe { record.data() }.copy_from_slice(data);
    Ok(())
}

#[inline(never)]
fn submit(program: &[u8; 32], accounts: &[Account; 4], body: &[u8]) -> Result<(), Error> {
    let [payer, route, account, system] = accounts;
    system.require_key(&SYSTEM_PROGRAM)?;
    if !sys::is_top_level() {
        return Err(Error::NotTopLevel);
    }
    let mut reader = Reader::new(body, Error::BadInstruction);
    let certificate = Certificate::read(&mut reader)?;
    let mut state = open(program, route)?;
    let (stored, bump) = checkpoint(program, route, account, certificate.header)?;
    let new = state.submit(&certificate, reader.rest(), stored.as_ref(), now_ms()?)?;
    let Some(new) = new else {
        return Ok(());
    };
    let height = &certificate.header[48..56];
    let seeds: [&[u8]; 4] = [b"checkpoint", route.key(), height, &[bump]];
    store(program, payer, account, &seeds, &new)
}

/// Header, proof and payload of a message instruction.
fn message(body: &[u8]) -> Result<(&[u8; HEADER_LEN], LeafProof<'_>, &[u8]), Error> {
    let mut reader = Reader::new(body, Error::BadInstruction);
    let header = reader.array()?;
    let proof = LeafProof::read(&mut reader)?;
    Ok((header, proof, reader.rest()))
}

/// Nonce of a transfer payload, which selects its record. The state machine checks everything else.
fn payload_nonce(payload: &[u8]) -> Result<[u8; 8], Error> {
    let mut reader = Reader::new(payload, Error::BadPayload);
    reader.take(10)?;
    reader.array().copied()
}

/// Whether the record of a nonce from Taira exists, and the bump of its address.
///
/// A mint and a void have the same address, so a nonce ends in one of them. This is the consumed
/// set of §5.1.1.
fn inbound(
    program: &[u8; 32],
    route: &Account,
    record: &Account,
    nonce: &[u8; 8],
) -> Result<(bool, u8), Error> {
    let bump = find(program, record, &[b"inbound", route.key(), nonce])?;
    Ok((record.owner() == *program, bump))
}

#[inline(never)]
fn finalize(program: &[u8; 32], accounts: &[Account; 10], body: &[u8]) -> Result<(), Error> {
    let [payer, route, stored, record, mint, tokens, wallet, token_program, associated, system] =
        accounts;
    token_program.require_key(&TOKEN_PROGRAM)?;
    associated.require_key(&ASSOCIATED_TOKEN_PROGRAM)?;
    system.require_key(&SYSTEM_PROGRAM)?;
    let (header, proof, payload) = message(body)?;
    let nonce = payload_nonce(payload)?;
    let (used, record_bump) = inbound(program, route, record, &nonce)?;
    let mut state = open(program, route)?;
    let (stored, _) = checkpoint(program, route, stored, header)?;
    mint.require_key(state.mint())?;
    let (transfer, data) = state.finalize(
        (header, stored.as_ref()),
        payload,
        &proof,
        used,
        token::supply(mint)?,
        now_ms()?,
    )?;
    wallet.require_key(&transfer.recipient)?;
    let (hash, bump) = (params_hash(state.params()), [state.bump()]);
    token::mint_to(
        payer,
        route,
        mint,
        &Recipient { wallet, tokens },
        transfer.amount,
        &[b"route", &hash, &bump],
    )?;
    let seeds: [&[u8]; 4] = [b"inbound", route.key(), &nonce, &[record_bump]];
    store(program, payer, record, &seeds, &data)
}

#[inline(never)]
fn void_expired(program: &[u8; 32], accounts: &[Account; 5], body: &[u8]) -> Result<(), Error> {
    let [payer, route, stored, record, system] = accounts;
    system.require_key(&SYSTEM_PROGRAM)?;
    let (header, proof, payload) = message(body)?;
    let nonce = payload_nonce(payload)?;
    let (used, record_bump) = inbound(program, route, record, &nonce)?;
    let mut state = open(program, route)?;
    let (stored, _) = checkpoint(program, route, stored, header)?;
    let data = state.void_expired((header, stored.as_ref()), payload, &proof, used, now_ms()?)?;
    let seeds: [&[u8]; 4] = [b"inbound", route.key(), &nonce, &[record_bump]];
    store(program, payer, record, &seeds, &data)
}

#[inline(never)]
fn void_frozen(program: &[u8; 32], accounts: &[Account; 4], body: &[u8]) -> Result<(), Error> {
    let [payer, route, record, system] = accounts;
    system.require_key(&SYSTEM_PROGRAM)?;
    let nonce: &[u8; 8] = body.try_into().map_err(|_| Error::BadInstruction)?;
    let (used, bump) = inbound(program, route, record, nonce)?;
    let data = open(program, route)?.void_frozen(u64::from_be_bytes(*nonce), used, now_ms()?)?;
    let seeds: [&[u8]; 4] = [b"inbound", route.key(), nonce, &[bump]];
    store(program, payer, record, &seeds, &data)
}

#[inline(never)]
fn apply_control(
    program: &[u8; 32],
    [route, stored]: &[Account; 2],
    body: &[u8],
) -> Result<(), Error> {
    let mut reader = Reader::new(body, Error::BadInstruction);
    let header = reader.array()?;
    let control = Control::read(&mut reader)?;
    let proof = LeafProof::read(&mut reader)?;
    reader.end()?;
    let mut state = open(program, route)?;
    let (stored, _) = checkpoint(program, route, stored, header)?;
    state.apply_control((header, stored.as_ref()), &control, &proof, now_ms()?)
}

#[inline(never)]
fn transfer_to_taira(
    program: &[u8; 32],
    accounts: &[Account; 8],
    body: &[u8],
) -> Result<(), Error> {
    let [payer, owner, route, mint, tokens, record, token_program, system] = accounts;
    require(owner.is_signer())?;
    // The token program also accepts a delegate, and anyone for tokens of the incinerator. Taira would
    // send a bounced transfer to the sender, so the sender must be the holder.
    require(token::holder(tokens)? == *owner.key())?;
    token_program.require_key(&TOKEN_PROGRAM)?;
    system.require_key(&SYSTEM_PROGRAM)?;
    let mut reader = Reader::new(body, Error::BadInstruction);
    let (amount, nonce) = (reader.u64()?, reader.u64()?);
    let number = nonce.to_be_bytes();
    let bump = find(
        program,
        record,
        &[b"burn", route.key(), owner.key(), &number],
    )?;
    let used = record.owner() == *program;
    let data = {
        let mut state = open(program, route)?;
        mint.require_key(state.mint())?;
        state.burn(owner.key(), amount, (nonce, used), reader.rest(), now_ms()?)?
    };
    token::burn(owner, tokens, mint, amount)?;
    let seeds: [&[u8]; 5] = [b"burn", route.key(), owner.key(), &number, &[bump]];
    store(program, payer, record, &seeds, &data)
}

#[inline(never)]
fn write_buffer(program: &[u8; 32], accounts: &[Account; 3], body: &[u8]) -> Result<(), Error> {
    let [authority, buffer, system] = accounts;
    // As for a certificate, which may come through a buffer.
    if !sys::is_top_level() {
        return Err(Error::NotTopLevel);
    }
    authority.require_payer()?;
    system.require_key(&SYSTEM_PROGRAM)?;
    let mut reader = Reader::new(body, Error::BadInstruction);
    let number = [reader.u8()?];
    let len = BUFFER_MAGIC.len() + usize::from(reader.u16()?);
    let start = BUFFER_MAGIC.len() + usize::from(reader.u16()?);
    let bytes = reader.rest();
    let bump = [find(
        program,
        buffer,
        &[b"buffer", authority.key(), &number],
    )?];
    if buffer.owner() != *program {
        token::create(
            authority,
            buffer,
            program,
            len,
            &[b"buffer", authority.key(), &number, &bump],
        )?;
    }
    require(buffer.is_writable() && buffer.data_len() == len)?;
    // SAFETY: the only reference to the buffer in this instruction.
    let data = unsafe { buffer.data() };
    data[..BUFFER_MAGIC.len()].copy_from_slice(BUFFER_MAGIC);
    data.get_mut(start..start + bytes.len())
        .ok_or(Error::BadInstruction)?
        .copy_from_slice(bytes);
    Ok(())
}

fn close_buffer(
    program: &[u8; 32],
    [authority, buffer]: &[Account; 2],
    body: &[u8],
) -> Result<(), Error> {
    let [number] = body else {
        return Err(Error::BadInstruction);
    };
    authority.require_payer()?;
    find(program, buffer, &[b"buffer", authority.key(), &[*number]])?;
    require(buffer.owner() == *program && buffer.is_writable())?;
    let total = authority
        .lamports()
        .checked_add(buffer.lamports())
        .ok_or(Error::BadAccount)?;
    // SAFETY: two different accounts, as the buffer is a program address and the authority signed.
    unsafe {
        *authority.lamports_ptr() = total;
        *buffer.lamports_ptr() = 0;
    }
    Ok(())
}
