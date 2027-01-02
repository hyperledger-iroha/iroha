//! Accounts and instructions around the state machine of `machine`.
//!
//! Nothing here holds a key: every entry point is permissionless except that a burn needs its
//! token owner and a buffer its author.
use crate::{
    bls::HINT_LEN,
    error::SccpError,
    machine::{self, *},
    state::*,
    wire::{self, *},
};
use solana_program::{
    account_info::AccountInfo,
    clock::Clock,
    entrypoint::ProgramResult,
    epoch_stake::{get_epoch_stake_for_vote_account, get_epoch_total_stake},
    instruction::{AccountMeta, Instruction},
    log::sol_log_data,
    program::{invoke, invoke_signed},
    program_error::ProgramError,
    program_pack::Pack,
    pubkey::Pubkey,
    rent::Rent,
    sysvar::Sysvar,
};
use solana_sdk_ids::{
    bpf_loader, bpf_loader_upgradeable, system_program, sysvar, vote as vote_program,
};
use solana_system_interface::instruction as system;
use spl_token::state::{Account as TokenAccount, AccountState, Mint};

const ASSOCIATED_TOKEN: Pubkey =
    solana_program::pubkey!("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
const TOKEN_METADATA: Pubkey =
    solana_program::pubkey!("metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s");
/// Taira XOR has nine decimals and so do its units.
const DECIMALS: u8 = 9;
/// The size of a system nonce account.
const NONCE_ACCOUNT_LEN: usize = 80;
/// The longest proof is a payload of 4,096 bytes with nine leaf and 32 history siblings.
const MAX_BUFFER: usize = 5_632;

type Out<T> = Result<T, ProgramError>;

pub fn process(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let (kind, data) = data.split_first().ok_or(SccpError::BadInstruction)?;
    match kind {
        0 => initialize(program, accounts, data),
        1 => write_buffer(program, accounts, data),
        2 => close_buffer(program, accounts, data),
        3 => register_committee(program, accounts, data),
        4 => submit_checkpoint(program, accounts, data),
        5 => finalize(program, accounts, data),
        6 => apply_control(program, accounts, data),
        7 => void_expired(program, accounts, data),
        8 => void_frozen(program, accounts, data),
        9 => transfer_to_taira(program, accounts, data),
        10 => create_witness(program, accounts, data),
        11 => append_set(program, accounts, data),
        12 => finish_set(program, accounts, data),
        13 => describe(program, accounts, data),
        14 => locate(program, accounts, data),
        _ => Err(SccpError::BadInstruction.into()),
    }
}

// ---------------------------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------------------------

/// The first `N` accounts, and the optional staging buffer after them.
fn split<'a, 'b, const N: usize>(
    accounts: &'a [AccountInfo<'b>],
) -> Out<(&'a [AccountInfo<'b>; N], Option<&'a AccountInfo<'b>>)> {
    let (head, tail) = accounts
        .split_first_chunk::<N>()
        .ok_or(ProgramError::NotEnoughAccountKeys)?;
    match tail {
        [] => Ok((head, None)),
        [buffer] => Ok((head, Some(buffer))),
        _ => Err(SccpError::BadAccount.into()),
    }
}

/// Exactly `N` accounts.
fn exactly<'a, 'b, const N: usize>(
    accounts: &'a [AccountInfo<'b>],
) -> Out<&'a [AccountInfo<'b>; N]> {
    accounts
        .try_into()
        .map_err(|_| SccpError::BadAccount.into())
}

fn expect(condition: bool) -> ProgramResult {
    condition.then_some(()).ok_or(SccpError::BadAccount.into())
}

fn signer(account: &AccountInfo) -> ProgramResult {
    account
        .is_signer
        .then_some(())
        .ok_or(ProgramError::MissingRequiredSignature)
}

/// The bridge address as it appears in leaves and event ids.
fn word<'a>(bridge: &'a AccountInfo) -> Out<&'a Hash> {
    bridge
        .key
        .as_ref()
        .try_into()
        .map_err(|_| SccpError::BadAccount.into())
}

/// The milliseconds of the cluster clock. A clock before 1970 is refused.
fn now_ms() -> Out<u64> {
    let seconds = Clock::get()?.unix_timestamp;
    let seconds = u64::try_from(seconds).map_err(|_| ProgramError::InvalidArgument)?;
    Ok(seconds.saturating_mul(1_000))
}

/// Whether this program owns the account and the account has this tag.
fn is_ours(program: &Pubkey, account: &AccountInfo, tag: &[u8; 8]) -> Out<bool> {
    Ok(account.owner == program && account.try_borrow_data()?.starts_with(tag))
}

fn load_bridge(program: &Pubkey, account: &AccountInfo) -> Out<(Bridge, &'static Profile)> {
    expect(is_ours(program, account, BRIDGE_TAG)?)?;
    let bridge = Bridge::read(&account.try_borrow_data()?)?;
    let own = wire::profile(bridge.config.network_tag).ok_or(SccpError::WrongChain)?;
    Ok((bridge, own))
}

fn save_status(account: &AccountInfo, status: &Status) -> ProgramResult {
    write_status(&mut account.try_borrow_mut_data()?, status);
    Ok(())
}

/// Create an account at a program address, also when someone sent lamports there first.
#[inline(never)]
fn create_account<'a>(
    payer: &AccountInfo<'a>,
    target: &AccountInfo<'a>,
    system_account: &AccountInfo<'a>,
    owner: &Pubkey,
    space: usize,
    seeds: &[&[u8]],
) -> ProgramResult {
    expect(*system_account.key == system_program::ID)?;
    signer(payer)?;
    let (rent, held) = (Rent::get()?.minimum_balance(space), target.lamports());
    let accounts = [payer.clone(), target.clone(), system_account.clone()];
    if held == 0 {
        let ix = system::create_account(payer.key, target.key, rent, space as u64, owner);
        return invoke_signed(&ix, &accounts, &[seeds]);
    }
    if held < rent {
        invoke(
            &system::transfer(payer.key, target.key, rent - held),
            &accounts,
        )?;
    }
    invoke_signed(
        &system::allocate(target.key, space as u64),
        &accounts[1..],
        &[seeds],
    )?;
    if *owner != system_program::ID {
        invoke_signed(&system::assign(target.key, owner), &accounts[1..], &[seeds])?;
    }
    Ok(())
}

/// Check that `account` is the program address of `seeds` and return its bump.
fn at_address(program: &Pubkey, account: &AccountInfo, seeds: &[&[u8]]) -> Out<u8> {
    let (address, bump) = Pubkey::find_program_address(seeds, program);
    expect(address == *account.key)?;
    Ok(bump)
}

/// The proof or key bytes of an instruction: `0 ‖ bytes`, or `1` for the whole staging buffer.
///
/// Whoever wrote the buffer has no influence beyond its bytes, which are verified like inline ones.
fn proof_bytes(program: &Pubkey, data: &[u8], buffer: Option<&AccountInfo>) -> Out<Vec<u8>> {
    match (data.split_first(), buffer) {
        (Some((0, inline)), None) => Ok(inline.to_vec()),
        (Some((1, [])), Some(account)) => {
            expect(is_ours(program, account, BUFFER_TAG)?)?;
            Ok(account.try_borrow_data()?[BUFFER_HEAD..].to_vec())
        }
        _ => Err(SccpError::BadInstruction.into()),
    }
}

// ---------------------------------------------------------------------------------------------
// Initialize
// ---------------------------------------------------------------------------------------------

/// Accounts: payer, bridge, mint, this program, its program data, system, token.
fn initialize(program: &Pubkey, accounts: &[AccountInfo], arguments: &[u8]) -> ProgramResult {
    let [
        payer,
        bridge,
        mint,
        program_account,
        program_data,
        system_account,
        token,
    ] = exactly::<7>(accounts)?;
    let config = Config::decode(arguments).ok_or(SccpError::BadInstruction)?;
    wire::profile(config.network_tag).ok_or(SccpError::WrongChain)?;
    config.check(now_ms()?)?;
    require_immutable(program, program_account, program_data)?;

    let id = config_id(arguments);
    let bump = at_address(program, bridge, &[b"bridge", &id])?;
    if bridge.owner == program {
        return Err(SccpError::AlreadyInitialized.into());
    }
    let bridge_seeds: &[&[u8]] = &[b"bridge", &id, &[bump]];
    create_account(
        payer,
        bridge,
        system_account,
        program,
        BRIDGE_LEN,
        bridge_seeds,
    )?;

    let mint_bump = at_address(program, mint, &[b"mint", bridge.key.as_ref()])?;
    let mint_seeds: &[&[u8]] = &[b"mint", bridge.key.as_ref(), &[mint_bump]];
    expect(spl_token::check_id(token.key))?;
    create_account(
        payer,
        mint,
        system_account,
        token.key,
        Mint::LEN,
        mint_seeds,
    )?;
    // The bridge address is the only mint authority, and there is no freeze authority.
    let ix =
        spl_token::instruction::initialize_mint2(token.key, mint.key, bridge.key, None, DECIMALS)?;
    invoke(&ix, &[mint.clone(), token.clone()])?;

    Bridge::create(
        &mut bridge.try_borrow_mut_data()?,
        arguments,
        bump,
        mint_bump,
        &config.initial(),
    );
    sol_log_data(&[
        b"SccpInitialized",
        bridge.key.as_ref(),
        mint.key.as_ref(),
        arguments,
    ]);
    Ok(())
}

/// Write the token's name and symbol where wallets look for them, once and for good.
/// Accounts: payer, bridge, mint, metadata, token metadata program, system.
///
/// Only the mint authority may do this, which is the bridge address, so the program does it for
/// whoever pays. The other program can be upgraded by its owner. It gets the bridge's signature,
/// but the mint only for reading, so it can neither mint nor hand the authority over. The runtime
/// makes an account writable everywhere if one place names it so, hence the check of the metadata
/// address. The payer signs too: use one that holds no more than the fees.
#[inline(never)]
fn describe(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let [
        payer,
        bridge_account,
        mint,
        metadata,
        metadata_program,
        system_account,
    ] = exactly::<6>(accounts)?;
    signer(payer)?;
    if !data.is_empty() {
        return Err(SccpError::BadInstruction.into());
    }
    let (bridge, own) = load_bridge(program, bridge_account)?;
    expect_mint(program, bridge_account, &bridge, mint)?;
    expect(*metadata_program.key == TOKEN_METADATA && *system_account.key == system_program::ID)?;
    let seeds: [&[u8]; 3] = [b"metadata", TOKEN_METADATA.as_ref(), mint.key.as_ref()];
    at_address(&TOKEN_METADATA, metadata, &seeds)?;
    // CreateMetadataAccountV3 { name, symbol, uri: "", no fee, creators, collection or uses },
    // not mutable, without collection details.
    let mut arguments = vec![33];
    for text in [own.token_name, own.token_symbol, ""] {
        arguments.extend_from_slice(&(text.len() as u32).to_le_bytes());
        arguments.extend_from_slice(text.as_bytes());
    }
    arguments.extend_from_slice(&[0; 7]);
    let ix = Instruction {
        program_id: TOKEN_METADATA,
        accounts: vec![
            AccountMeta::new(*metadata.key, false),
            AccountMeta::new_readonly(*mint.key, false),
            AccountMeta::new_readonly(*bridge_account.key, true),
            AccountMeta::new(*payer.key, true),
            AccountMeta::new_readonly(*bridge_account.key, true),
            AccountMeta::new_readonly(*system_account.key, false),
        ],
        data: arguments,
    };
    let seeds: &[&[u8]] = &[b"bridge", &bridge.config_id, &[bridge.bump]];
    invoke_signed(
        &ix,
        &[
            metadata.clone(),
            mint.clone(),
            bridge_account.clone(),
            payer.clone(),
            system_account.clone(),
            metadata_program.clone(),
        ],
        &[seeds],
    )
}

/// Check that `mint` is the mint of the bridge.
fn expect_mint(
    program: &Pubkey,
    bridge_account: &AccountInfo,
    bridge: &Bridge,
    mint: &AccountInfo,
) -> ProgramResult {
    let seeds: &[&[u8]] = &[b"mint", bridge_account.key.as_ref(), &[bridge.mint_bump]];
    let address =
        Pubkey::create_program_address(seeds, program).map_err(|_| SccpError::BadAccount)?;
    expect(address == *mint.key)
}

/// The destination has no owner, so its code must not have one either.
///
/// This stops a bridge from being created before the upgrade authority is removed. It is no proof
/// to anyone else: reviewers compare the deployed bytes and the authority themselves.
fn require_immutable(program: &Pubkey, account: &AccountInfo, data: &AccountInfo) -> ProgramResult {
    expect(account.key == program)?;
    if *account.owner == bpf_loader::ID {
        return Ok(());
    }
    expect(
        *account.owner == bpf_loader_upgradeable::ID && *data.owner == bpf_loader_upgradeable::ID,
    )?;
    // UpgradeableLoaderState::Program { programdata_address }
    let link = account.try_borrow_data()?;
    expect(link.len() >= 36 && link[..4] == [2, 0, 0, 0] && link[4..36] == *data.key.as_ref())?;
    // UpgradeableLoaderState::ProgramData { slot, upgrade_authority_address }
    let data = data.try_borrow_data()?;
    expect(data.len() >= 13 && data[..4] == [3, 0, 0, 0])?;
    if data[12] != 0 {
        return Err(SccpError::ProgramUpgradeable.into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Staging and committees
// ---------------------------------------------------------------------------------------------

/// `u32 id ‖ u16 length ‖ u16 offset ‖ bytes`. Accounts: author, buffer, system.
///
/// A long history proof does not fit in one transaction, so its author stages it first.
fn write_buffer(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let [author, buffer, system_account] = exactly::<3>(accounts)?;
    signer(author)?;
    let mut r = Reader::new(data);
    let bad = SccpError::BadInstruction;
    let id = r.array::<4>().ok_or(bad)?;
    let length = usize::from(r.u16().ok_or(bad)?);
    let offset = usize::from(r.u16().ok_or(bad)?);
    let bytes = &data[8..];
    if length == 0 || length > MAX_BUFFER || offset + bytes.len() > length {
        return Err(bad.into());
    }
    if buffer.owner != program {
        let bump = at_address(program, buffer, &[b"buffer", author.key.as_ref(), id])?;
        let seeds: &[&[u8]] = &[b"buffer", author.key.as_ref(), id, &[bump]];
        create_account(
            author,
            buffer,
            system_account,
            program,
            BUFFER_HEAD + length,
            seeds,
        )?;
        let mut content = buffer.try_borrow_mut_data()?;
        content[..8].copy_from_slice(BUFFER_TAG);
        content[8..BUFFER_HEAD].copy_from_slice(author.key.as_ref());
    }
    let mut content = buffer.try_borrow_mut_data()?;
    expect(content.starts_with(BUFFER_TAG) && content[8..BUFFER_HEAD] == *author.key.as_ref())?;
    expect(content.len() == BUFFER_HEAD + length)?;
    content[BUFFER_HEAD + offset..BUFFER_HEAD + offset + bytes.len()].copy_from_slice(bytes);
    Ok(())
}

/// Return the rent of a staging buffer to its author. Accounts: author, buffer.
fn close_buffer(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let [author, buffer] = exactly::<2>(accounts)?;
    signer(author)?;
    data.is_empty()
        .then_some(())
        .ok_or(SccpError::BadInstruction)?;
    expect(is_ours(program, buffer, BUFFER_TAG)? && author.key != buffer.key)?;
    expect(buffer.try_borrow_data()?[8..BUFFER_HEAD] == *author.key.as_ref())?;
    close_account(buffer, author)
}

/// Close an account of this program and give its lamports to `receiver`.
fn close_account(account: &AccountInfo, receiver: &AccountInfo) -> ProgramResult {
    let total = receiver
        .lamports()
        .checked_add(account.lamports())
        .ok_or(ProgramError::ArithmeticOverflow)?;
    **receiver.try_borrow_mut_lamports()? = total;
    **account.try_borrow_mut_lamports()? = 0;
    account.resize(0)?;
    account.assign(&system_program::ID);
    Ok(())
}

/// Store the decompressed keys of a committee under its root. Accounts: payer, committee, system.
///
/// The address and the contents are functions of the root, so anyone may register any committee,
/// and a registered one says nothing about being current.
fn register_committee(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let ([payer, committee, system_account], buffer) = split::<3>(accounts)?;
    let compressed = proof_bytes(program, data, buffer)?;
    let root = committee_root(&compressed);
    let keys = expand_committee(&root, &compressed)?;
    let bump = at_address(program, committee, &[b"committee", &root])?;
    if committee.owner == program {
        return Err(SccpError::NothingToDo.into());
    }
    let seeds: &[&[u8]] = &[b"committee", &root, &[bump]];
    let space = COMMITTEE_HEAD + keys.len();
    create_account(payer, committee, system_account, program, space, seeds)?;
    let mut content = committee.try_borrow_mut_data()?;
    content[..8].copy_from_slice(COMMITTEE_TAG);
    content[8..COMMITTEE_HEAD].copy_from_slice(&root);
    content[COMMITTEE_HEAD..].copy_from_slice(&keys);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Checkpoints
// ---------------------------------------------------------------------------------------------

/// `QC_FIXED ‖ X ‖ signature ‖ hint`. Accounts: payer, bridge, committee, checkpoint, system, and
/// the rotation's event record when `X` is a rotation.
fn submit_checkpoint(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let ([payer, bridge_account, committee, checkpoint, system_account], record) =
        split::<5>(accounts)?;
    let mut r = Reader::new(data);
    let certificate = (|| {
        let c = Certificate {
            qc: r.array()?,
            header: r.array()?,
            signature: r.array()?,
            hint: r.array::<HINT_LEN>()?,
        };
        Some(c)
    })()
    .ok_or(SccpError::BadInstruction)?;
    r.finish().ok_or(SccpError::BadInstruction)?;

    let now = now_ms()?;
    let (bridge, _) = load_bridge(program, bridge_account)?;
    let mut status = bridge.status;
    status.require_live(now)?;

    let height = &certificate.header[48..56];
    let bump = at_address(
        program,
        checkpoint,
        &[b"checkpoint", bridge_account.key.as_ref(), height],
    )?;
    let stored = if checkpoint.owner == program {
        Some(checkpoint_id(&stored_header(
            program,
            bridge_account.key,
            checkpoint,
        )?))
    } else {
        None
    };

    expect(is_ours(program, committee, COMMITTEE_TAG)?)?;
    let verified = {
        let content = committee.try_borrow_data()?;
        let root = content[8..COMMITTEE_HEAD]
            .try_into()
            .map_err(|_| SccpError::BadAccount)?;
        let keys = Committee {
            root,
            keys: &content[COMMITTEE_HEAD..],
        };
        verify_certificate(
            &bridge.config,
            &status.cur,
            &keys,
            &certificate,
            stored.as_ref(),
        )?
    };
    if verified.full {
        // §5.1.3 step 12: a certificate that took effect is always public.
        sol_log_data(&[
            b"SccpCertificate",
            certificate.qc,
            certificate.header,
            certificate.signature,
        ]);
    }

    let applied = machine::apply_checkpoint(&mut status, &verified, stored.as_ref(), now)?;
    save_status(bridge_account, &status)?;
    match applied {
        Applied::Latched { reason, a, b } => {
            sol_log_data(&[
                b"SccpLatched",
                &[reason],
                &verified.header.generation.to_be_bytes(),
                height,
                &a,
                &b,
            ]);
        }
        Applied::Accepted {
            new_checkpoint,
            rotated,
        } => {
            if new_checkpoint {
                let key = bridge_account.key.as_ref();
                let seeds: &[&[u8]] = &[b"checkpoint", key, height, &[bump]];
                create_account(
                    payer,
                    checkpoint,
                    system_account,
                    program,
                    CHECKPOINT_LEN,
                    seeds,
                )?;
                let mut content = checkpoint.try_borrow_mut_data()?;
                content[..8].copy_from_slice(CHECKPOINT_TAG);
                content[8..40].copy_from_slice(key);
                content[40..].copy_from_slice(certificate.header);
                sol_log_data(&[b"SccpCheckpointed", height, &verified.id]);
            }
            if rotated {
                let cur = &status.cur;
                let body: [&[u8]; 7] = [
                    height,
                    &verified.id,
                    &cur.generation.to_be_bytes(),
                    &cur.root,
                    &cur.start.to_be_bytes(),
                    &cur.until_ms.to_be_bytes(),
                    &now.to_be_bytes(),
                ];
                let record = record.ok_or(ProgramError::NotEnoughAccountKeys)?;
                record_event(
                    program,
                    payer,
                    word(bridge_account)?,
                    record,
                    system_account,
                    EventKind::Rotation,
                    &body,
                )?;
            }
        }
    }
    Ok(())
}

/// The `X` of a checkpoint account of this bridge.
fn stored_header(program: &Pubkey, bridge: &Pubkey, account: &AccountInfo) -> Out<[u8; X_LEN]> {
    if !is_ours(program, account, CHECKPOINT_TAG)? {
        return Err(SccpError::UnknownCheckpoint.into());
    }
    let content = account.try_borrow_data()?;
    expect(content[8..40] == *bridge.as_ref())?;
    content[40..]
        .try_into()
        .map_err(|_| SccpError::BadAccount.into())
}

// ---------------------------------------------------------------------------------------------
// Messages from Taira
// ---------------------------------------------------------------------------------------------

/// Mark nonces consumed, creating their page on first use.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn consume_nonces<'a>(
    program: &Pubkey,
    payer: &AccountInfo<'a>,
    bridge: &AccountInfo<'a>,
    page: &AccountInfo<'a>,
    system_account: &AccountInfo<'a>,
    first: u64,
    count: u64,
) -> ProgramResult {
    let number = (first / PAGE_NONCES).to_be_bytes();
    let bump = at_address(program, page, &[b"consumed", bridge.key.as_ref(), &number])?;
    if page.owner != program {
        let seeds: &[&[u8]] = &[b"consumed", bridge.key.as_ref(), &number, &[bump]];
        create_account(payer, page, system_account, program, CONSUMED_LEN, seeds)?;
        let mut content = page.try_borrow_mut_data()?;
        content[..8].copy_from_slice(CONSUMED_TAG);
        content[8..40].copy_from_slice(bridge.key.as_ref());
        content[40..48].copy_from_slice(&number);
    }
    let mut content = page.try_borrow_mut_data()?;
    expect(content.starts_with(CONSUMED_TAG))?;
    let bits = (&mut content[48..])
        .try_into()
        .map_err(|_| SccpError::BadAccount)?;
    Ok(machine::consume(bits, first, count)?)
}

/// Accounts: payer, bridge, checkpoint, consumed page, event record, mint, recipient, its
/// associated token account, token, associated token, system, and the buffer if the proof is
/// staged.
///
/// The record lets Taira count the mints of a forged certificate (§4.10), so no mint is without one.
fn finalize(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let (
        [
            payer,
            bridge_account,
            checkpoint,
            page,
            record,
            mint,
            recipient,
            wallet,
            token,
            associated,
            system_account,
        ],
        buffer,
    ) = split::<11>(accounts)?;
    let bytes = proof_bytes(program, data, buffer)?;
    let proof = MessageProof::decode(&bytes).ok_or(SccpError::BadInstruction)?;
    let now = now_ms()?;
    let (bridge, own) = load_bridge(program, bridge_account)?;
    let mut status = bridge.status;
    let x = stored_header(program, bridge_account.key, checkpoint)?;
    let header = use_checkpoint(&status, &x, now)?;
    let word = word(bridge_account)?;
    let (transfer, id) = verify_message(
        &bridge.config,
        own,
        word,
        &status,
        &header,
        &proof,
        Use::Mint,
        now,
    )?;
    expect(transfer.recipient == recipient.key.as_ref())?;
    consume_nonces(
        program,
        payer,
        bridge_account,
        page,
        system_account,
        transfer.nonce,
        1,
    )?;

    expect_mint(program, bridge_account, &bridge, mint)?;
    expect(spl_token::check_id(token.key))?;
    let supply = Mint::unpack(&mint.try_borrow_data()?)?.supply;
    check_cap(&bridge.config, supply.into(), transfer.amount)?;
    // The payload check bounds the amount by the profile's maximum, a u64.
    let amount = u64::try_from(transfer.amount).map_err(|_| SccpError::SupplyCapExceeded)?;

    prepare_wallet(
        payer,
        wallet,
        recipient,
        mint,
        system_account,
        token,
        associated,
    )?;
    let ix = spl_token::instruction::mint_to(
        token.key,
        mint.key,
        wallet.key,
        bridge_account.key,
        &[],
        amount,
    )?;
    let seeds: &[&[u8]] = &[b"bridge", &bridge.config_id, &[bridge.bump]];
    invoke_signed(
        &ix,
        &[
            mint.clone(),
            wallet.clone(),
            bridge_account.clone(),
            token.clone(),
        ],
        &[seeds],
    )?;
    let body: [&[u8]; 3] = [&id, &transfer.nonce.to_be_bytes(), &amount.to_be_bytes()];
    record_event(
        program,
        payer,
        word,
        record,
        system_account,
        EventKind::Finalized,
        &body,
    )?;
    status.count_operation();
    save_status(bridge_account, &status)
}

/// The recipient of a message is a wallet. Its tokens go to its associated token account, which is
/// created if it is missing, and to no other account that a relayer might name.
#[inline(never)]
fn prepare_wallet<'a>(
    payer: &AccountInfo<'a>,
    wallet: &AccountInfo<'a>,
    recipient: &AccountInfo<'a>,
    mint: &AccountInfo<'a>,
    system_account: &AccountInfo<'a>,
    token: &AccountInfo<'a>,
    associated: &AccountInfo<'a>,
) -> ProgramResult {
    expect(*associated.key == ASSOCIATED_TOKEN)?;
    let seeds = [
        recipient.key.as_ref(),
        token.key.as_ref(),
        mint.key.as_ref(),
    ];
    at_address(&ASSOCIATED_TOKEN, wallet, &seeds)?;
    if wallet.owner != token.key {
        let ix = Instruction {
            program_id: ASSOCIATED_TOKEN,
            accounts: vec![
                AccountMeta::new(*payer.key, true),
                AccountMeta::new(*wallet.key, false),
                AccountMeta::new_readonly(*recipient.key, false),
                AccountMeta::new_readonly(*mint.key, false),
                AccountMeta::new_readonly(*system_account.key, false),
                AccountMeta::new_readonly(*token.key, false),
            ],
            data: vec![1], // CreateIdempotent
        };
        invoke(
            &ix,
            &[
                payer.clone(),
                wallet.clone(),
                recipient.clone(),
                mint.clone(),
                system_account.clone(),
                token.clone(),
                associated.clone(),
            ],
        )?;
    }
    // Its owner can hand an associated account to somebody else. Such a transfer is not minted
    // and stays refundable through `VoidExpired`.
    let account = TokenAccount::unpack(&wallet.try_borrow_data()?)?;
    let ok = account.mint == *mint.key
        && account.owner == *recipient.key
        && account.state == AccountState::Initialized;
    ok.then_some(()).ok_or(SccpError::BadRecipient.into())
}

/// Accounts: bridge, checkpoint, and the buffer if the proof is staged.
fn apply_control(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let ([bridge_account, checkpoint], buffer) = split::<2>(accounts)?;
    let bytes = proof_bytes(program, data, buffer)?;
    let control = ControlProof::decode(&bytes).ok_or(SccpError::BadInstruction)?;
    let now = now_ms()?;
    let (bridge, own) = load_bridge(program, bridge_account)?;
    let mut status = bridge.status;
    let x = stored_header(program, bridge_account.key, checkpoint)?;
    let header = use_checkpoint(&status, &x, now)?;
    let word = word(bridge_account)?;
    machine::apply_control(
        &bridge.config,
        own,
        word,
        &mut status,
        &header,
        &control,
        now,
    )?;
    save_status(bridge_account, &status)?;
    sol_log_data(&[
        b"SccpControlApplied",
        &control.control_nonce.to_be_bytes(),
        &[control.track, control.parliament_paused],
        &status.fast_pause_until_ms.to_be_bytes(),
        &control.certificate_id,
    ]);
    Ok(())
}

/// `u64 nonce`, then the proof. Accounts: payer, bridge, checkpoint, consumed page, event record,
/// system, and the buffer if the proof is staged.
fn void_expired(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let (
        [
            payer,
            bridge_account,
            checkpoint,
            page,
            record,
            system_account,
        ],
        buffer,
    ) = split::<6>(accounts)?;
    let (nonce, data) = data
        .split_first_chunk::<8>()
        .ok_or(SccpError::BadInstruction)?;
    let bytes = proof_bytes(program, data, buffer)?;
    let proof = MessageProof::decode(&bytes).ok_or(SccpError::BadInstruction)?;
    let now = now_ms()?;
    let (bridge, own) = load_bridge(program, bridge_account)?;
    let mut status = bridge.status;
    let x = stored_header(program, bridge_account.key, checkpoint)?;
    let header = use_checkpoint(&status, &x, now)?;
    let word = word(bridge_account)?;
    let (transfer, id) = verify_message(
        &bridge.config,
        own,
        word,
        &status,
        &header,
        &proof,
        Use::VoidExpired,
        now,
    )?;
    if u64::from_be_bytes(*nonce) != transfer.nonce {
        return Err(SccpError::BadNonce.into());
    }
    consume_nonces(
        program,
        payer,
        bridge_account,
        page,
        system_account,
        transfer.nonce,
        1,
    )?;
    let body: [&[u8]; 3] = [nonce, &1u64.to_be_bytes(), &id];
    record_event(
        program,
        payer,
        word,
        record,
        system_account,
        EventKind::VoidExpired,
        &body,
    )?;
    status.count_operation();
    save_status(bridge_account, &status)
}

/// `u64 first ‖ u64 count`. Accounts: payer, bridge, consumed page, event record, system.
fn void_frozen(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let [payer, bridge_account, page, record, system_account] = exactly::<5>(accounts)?;
    let mut r = Reader::new(data);
    let range = (|| Some((r.u64()?, r.u64()?)))().ok_or(SccpError::BadInstruction)?;
    r.finish().ok_or(SccpError::BadInstruction)?;
    let (first, count) = range;
    let (bridge, _) = load_bridge(program, bridge_account)?;
    let mut status = bridge.status;
    check_void_frozen(&status, first, count, now_ms()?)?;
    consume_nonces(
        program,
        payer,
        bridge_account,
        page,
        system_account,
        first,
        count,
    )?;
    let body: [&[u8]; 3] = [&first.to_be_bytes(), &count.to_be_bytes(), &ZERO];
    record_event(
        program,
        payer,
        word(bridge_account)?,
        record,
        system_account,
        EventKind::VoidFrozen,
        &body,
    )?;
    status.count_operation();
    save_status(bridge_account, &status)
}

// ---------------------------------------------------------------------------------------------
// Messages to Taira
// ---------------------------------------------------------------------------------------------

/// Store an event for ever at the address of its id. An event that exists is refused.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn record_event<'a>(
    program: &Pubkey,
    payer: &AccountInfo<'a>,
    bridge: &Hash,
    record: &AccountInfo<'a>,
    system_account: &AccountInfo<'a>,
    kind: EventKind,
    body: &[&[u8]],
) -> ProgramResult {
    let content = event_record(bridge, kind, body);
    let id = event_id(&content);
    let bump = at_address(program, record, &[b"event", &id])?;
    if record.owner == program {
        return Err(SccpError::BadNonce.into());
    }
    create_account(
        payer,
        record,
        system_account,
        program,
        content.len(),
        &[b"event", &id, &[bump]],
    )?;
    record.try_borrow_mut_data()?.copy_from_slice(&content);
    sol_log_data(&[b"SccpEvent", &id, &content[40..]]);
    Ok(())
}

/// `u64 nonce ‖ u64 amount ‖ taira account`. Accounts: payer, token owner, its token account,
/// mint, bridge, event record, token, system.
///
/// The sender chooses the nonce. Two equal payloads would share one record, so the second burn is
/// refused, and a sender picks another nonce for it. Different payloads with one nonce are separate
/// messages. A shared counter would make every burn in flight fail when another one lands first.
///
/// Allowed while paused, expired or latched (§5.1.7).
fn transfer_to_taira(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let [
        payer,
        owner,
        source,
        mint,
        bridge_account,
        record,
        token,
        system_account,
    ] = exactly::<8>(accounts)?;
    signer(owner)?;
    let mut r = Reader::new(data);
    let (nonce, amount) = (|| Some((r.u64()?, r.u64()?)))().ok_or(SccpError::BadInstruction)?;
    let recipient = &data[16..];
    if amount == 0 {
        return Err(SccpError::BadAmount.into());
    }
    if recipient.is_empty() || recipient.len() > MAX_TAIRA_ACCOUNT {
        return Err(SccpError::BadRecipient.into());
    }
    if nonce == u64::MAX {
        return Err(SccpError::BadNonce.into());
    }
    let (bridge, own) = load_bridge(program, bridge_account)?;
    let mut status = bridge.status;
    expect_mint(program, bridge_account, &bridge, mint)?;
    expect(spl_token::check_id(token.key))?;
    // A refund goes to the sender in the payload, so the sender must be who loses the tokens and
    // not a delegate.
    expect(TokenAccount::unpack(&source.try_borrow_data()?)?.owner == *owner.key)?;

    let ix = spl_token::instruction::burn(token.key, source.key, mint.key, owner.key, &[], amount)?;
    invoke(
        &ix,
        &[source.clone(), mint.clone(), owner.clone(), token.clone()],
    )?;
    let payload = inbound_payload(
        own,
        bridge.config.route_revision,
        nonce,
        amount.into(),
        owner.key.as_ref(),
        recipient,
    );
    let id = message_id(&lane(&bridge.config.taira_network_id, own, true), &payload);
    let body: [&[u8]; 2] = [&id, &payload];
    record_event(
        program,
        payer,
        word(bridge_account)?,
        record,
        system_account,
        EventKind::Transfer,
        &body,
    )?;
    status.count_operation();
    save_status(bridge_account, &status)
}

/// Create the nonce account that lets Taira check an event (`specs/sccp_solana.md` §5).
/// Accounts: payer, event record, witness, nonce authority, system, recent blockhashes, rent,
/// locator.
///
/// Solana commits a block's transactions but not whether they succeeded. It does refuse a block
/// with a durable-nonce transaction whose nonce account does not exist. Only this program can
/// create an account at the witness address, and it does so only for a recorded event. A block with
/// a transaction that advances this account therefore shows that the event was recorded.
///
/// The authority signs that transaction. It is part of the address, so every relayer has an
/// account of its own, and nobody can close the account that another one uses.
fn create_witness(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let [
        payer,
        record,
        witness,
        authority,
        system_account,
        blockhashes,
        rent,
        locator,
    ] = exactly::<8>(accounts)?;
    data.is_empty()
        .then_some(())
        .ok_or(SccpError::BadInstruction)?;
    expect(is_ours(program, record, EVENT_TAG)?)?;
    let id = event_id(&record.try_borrow_data()?);
    let bump = at_address(program, witness, &[b"witness", &id, authority.key.as_ref()])?;
    let seeds: &[&[u8]] = &[b"witness", &id, authority.key.as_ref(), &[bump]];
    create_account(
        payer,
        witness,
        system_account,
        &system_program::ID,
        NONCE_ACCOUNT_LEN,
        seeds,
    )?;
    // SystemInstruction::InitializeNonceAccount(authority)
    let mut data = vec![6, 0, 0, 0];
    data.extend_from_slice(authority.key.as_ref());
    let ix = Instruction {
        program_id: system_program::ID,
        accounts: vec![
            AccountMeta::new(*witness.key, false),
            AccountMeta::new_readonly(sysvar::recent_blockhashes::ID, false),
            AccountMeta::new_readonly(sysvar::rent::ID, false),
        ],
        data,
    };
    invoke(
        &ix,
        &[
            witness.clone(),
            blockhashes.clone(),
            rent.clone(),
            system_account.clone(),
        ],
    )?;
    let bump = at_address(program, locator, &[b"locator", witness.key.as_ref()])?;
    // An owner can close the witness and leave the locator behind.
    if locator.owner != program {
        let seeds: [&[u8]; 3] = [b"locator", witness.key.as_ref(), &[bump]];
        create_account(payer, locator, system_account, program, LOCATOR_LEN, &seeds)?;
    }
    let created = Locator {
        record: record.key.to_bytes(),
        authority: authority.key.to_bytes(),
        nonce_slot: Clock::get()?.slot,
        spent_slot: 0,
        origin_slot: 0,
    };
    created.write(&mut locator.try_borrow_mut_data()?);
    Ok(())
}

/// Note where the witness was spent, in the transaction that spends it. Accounts: nonce authority,
/// witness, locator.
///
/// A prover needs the block of the spend and the one that set the spent nonce. It could search the
/// transactions that name the witness, but anyone can name an address in any number of transactions.
/// Only the authority writes here. Taira does not trust it: a false place yields no proof.
///
/// After the witness is closed, this closes the locator too and returns both deposits.
fn locate(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let [authority, witness, account] = exactly::<3>(accounts)?;
    signer(authority)?;
    data.is_empty()
        .then_some(())
        .ok_or(SccpError::BadInstruction)?;
    expect(is_ours(program, account, LOCATOR_TAG)?)?;
    at_address(program, account, &[b"locator", witness.key.as_ref()])?;
    let mut locator = Locator::read(&account.try_borrow_data()?)?;
    expect(locator.authority == authority.key.to_bytes())?;
    if witness.lamports() == 0 {
        return close_account(account, authority);
    }
    let slot = Clock::get()?.slot;
    locator.origin_slot = locator.nonce_slot;
    locator.nonce_slot = slot;
    locator.spent_slot = slot;
    locator.write(&mut account.try_borrow_mut_data()?);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Validator sets
// ---------------------------------------------------------------------------------------------

/// `u8 restart`. Accounts: author, its set account, system, then vote accounts in ascending order.
///
/// During an epoch the runtime answers `sol_get_epoch_stake` with the stakes of the next one. The
/// set therefore can be proven to Taira under the validators whom it replaces.
///
/// A vote account without stake there is passed over. The RPC lists more accounts with stake than
/// Solana admits to an epoch, and nobody can tell them apart before asking the runtime. The set
/// account keeps the records, because no node serves these stakes or the keys of this moment.
///
/// An author has one set account for even and one for odd epochs, so a recorded set stays readable
/// until its epoch has ended.
fn append_set(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let ([author, account, system_account], votes) = accounts
        .split_first_chunk::<3>()
        .ok_or(ProgramError::NotEnoughAccountKeys)?;
    signer(author)?;
    let restart = match data {
        [0] => false,
        [1] => true,
        _ => return Err(SccpError::BadInstruction.into()),
    };
    let epoch = next_epoch()?;
    let seeds: [&[u8]; 3] = [b"set", author.key.as_ref(), &[u8::from(epoch % 2 == 1)]];
    let bump = at_address(program, account, &seeds)?;
    if account.owner != program {
        let seeds: [&[u8]; 4] = [seeds[0], seeds[1], seeds[2], &[bump]];
        create_account(author, account, system_account, program, SET_HEAD, &seeds)?;
        let mut content = account.try_borrow_mut_data()?;
        content[..8].copy_from_slice(SET_TAG);
        content[8..40].copy_from_slice(author.key.as_ref());
    }
    let mut set = ValidatorSet::read(&account.try_borrow_data()?)?;
    if set.recorded && set.epoch == epoch {
        return Err(SccpError::NothingToDo.into());
    }
    if restart {
        set = ValidatorSet::new(epoch);
    }
    // Stakes of two epochs never mix.
    expect(set.epoch == epoch)?;
    let start = set.account_len()?;
    let mut records = Vec::with_capacity(votes.len() * RECORD_LEN);
    for vote in votes {
        let stake = get_epoch_stake_for_vote_account(vote.key);
        if stake == 0 {
            continue;
        }
        // An account with stake was a vote account when the epoch before began. If it was closed
        // since then, nobody can tell whether it had a key.
        let identity = if *vote.owner == vote_program::ID {
            vote_identity(&vote.try_borrow_data()?)
        } else {
            UNREADABLE_IDENTITY
        };
        let address = vote
            .key
            .as_ref()
            .try_into()
            .map_err(|_| SccpError::BadAccount)?;
        records.extend_from_slice(&set.push(address, &identity, stake)?);
    }
    let end = set.account_len()?;
    if account.data_len() < end {
        let rent = Rent::get()?.minimum_balance(end);
        let missing = rent.saturating_sub(account.lamports());
        expect(*system_account.key == system_program::ID)?;
        invoke(
            &system::transfer(author.key, account.key, missing),
            &[author.clone(), account.clone(), system_account.clone()],
        )?;
        account.resize(end)?;
    }
    let mut content = account.try_borrow_mut_data()?;
    content[start..end].copy_from_slice(&records);
    set.write(&mut content);
    Ok(())
}

/// Record a set that holds the whole stake. Accounts: author, set account, event record, system,
/// epoch account.
///
/// An epoch has one recorded set. Its epoch account names the set account, so light-client keepers
/// need no transaction history, which anyone can flood.
fn finish_set(program: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let [author, account, record, system_account, epoch_account] = exactly::<5>(accounts)?;
    signer(author)?;
    data.is_empty()
        .then_some(())
        .ok_or(SccpError::BadInstruction)?;
    expect(is_ours(program, account, SET_TAG)?)?;
    let mut set = ValidatorSet::read(&account.try_borrow_data()?)?;
    expect(set.epoch == next_epoch()?)?;
    let epoch = set.epoch.to_be_bytes();
    let bump = at_address(program, epoch_account, &[b"epoch", &epoch])?;
    if epoch_account.owner == program {
        return Err(SccpError::NothingToDo.into());
    }
    if set.stake != get_epoch_total_stake() {
        return Err(SccpError::IncompleteSet.into());
    }
    record_event(
        program,
        author,
        &ZERO,
        record,
        system_account,
        EventKind::ValidatorSet,
        &[
            &epoch,
            &set.count.to_be_bytes(),
            &set.stake.to_be_bytes(),
            &set.hash,
        ],
    )?;
    let seeds: [&[u8]; 3] = [b"epoch", &epoch, &[bump]];
    create_account(author, epoch_account, system_account, program, 40, &seeds)?;
    let mut content = epoch_account.try_borrow_mut_data()?;
    content[..8].copy_from_slice(EPOCH_TAG);
    content[8..].copy_from_slice(account.key.as_ref());
    set.recorded = true;
    set.write(&mut account.try_borrow_mut_data()?);
    Ok(())
}

fn next_epoch() -> Out<u64> {
    Clock::get()?
        .epoch
        .checked_add(1)
        .ok_or(ProgramError::ArithmeticOverflow)
}
