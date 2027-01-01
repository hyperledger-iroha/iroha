//! Account creation and the token calls of the program.

use crate::{
    account::{require, Account},
    constants::{ASSOCIATED_TOKEN_PROGRAM, METADATA_PROGRAM, TOKEN_PROGRAM},
    sys::{self, Meta},
    Error,
};

/// Address of the system program.
pub const SYSTEM_PROGRAM: [u8; 32] = [0; 32];
/// Decimals of the token, as on Taira.
const DECIMALS: u8 = 9;
/// Bytes of a mint.
const MINT_LEN: usize = 82;

fn signer_writable(account: &Account) -> Meta {
    Meta {
        key: *account.key(),
        signer: true,
        writable: true,
    }
}

fn signer(account: &Account) -> Meta {
    Meta {
        key: *account.key(),
        signer: true,
        writable: false,
    }
}

fn writable(account: &Account) -> Meta {
    Meta {
        key: *account.key(),
        signer: false,
        writable: true,
    }
}

fn readonly(key: [u8; 32]) -> Meta {
    Meta {
        key,
        signer: false,
        writable: false,
    }
}

/// Creates `account` at the program address of `seeds` with `len` zero bytes, owned by `owner`.
///
/// Anyone can send lamports to an address before its account exists, so this tops the balance up
/// instead of requiring it to be zero.
///
/// # Errors
///
/// [`Error::BadAccount`] if the account exists; failures of the system program abort.
pub fn create(
    payer: &Account,
    account: &Account,
    owner: &[u8; 32],
    len: usize,
    seeds: &[&[u8]],
) -> Result<(), Error> {
    payer.require_payer()?;
    require(account.owner() == SYSTEM_PROGRAM && account.data_len() == 0 && account.is_writable())?;
    let missing = sys::rent_exempt(len)
        .ok_or(Error::BadAccount)?
        .saturating_sub(account.lamports());
    if missing > 0 {
        let mut transfer = [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        transfer[4..].copy_from_slice(&missing.to_le_bytes());
        sys::invoke(
            &SYSTEM_PROGRAM,
            &[signer_writable(payer), writable(account)],
            &transfer,
            &[*payer, *account],
            &[],
        )?;
    }
    let mut allocate = [8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    allocate[4..].copy_from_slice(&(len as u64).to_le_bytes());
    sys::invoke(
        &SYSTEM_PROGRAM,
        &[signer_writable(account)],
        &allocate,
        &[*account],
        seeds,
    )?;
    let mut assign = [0_u8; 36];
    assign[0] = 1;
    assign[4..].copy_from_slice(owner);
    sys::invoke(
        &SYSTEM_PROGRAM,
        &[signer_writable(account)],
        &assign,
        &[*account],
        seeds,
    )
}

/// The metadata of the token, which nobody can change.
fn metadata(taira: &[u8; 32]) -> Vec<u8> {
    let mut uri = br#"data:application/json;utf8,{"name":"Taira XOR","symbol":"tXOR","description":"Redeemable only on Taira network "#.to_vec();
    for byte in taira {
        for digit in [byte >> 4, byte & 15] {
            uri.push(b"0123456789ABCDEF"[usize::from(digit)]);
        }
    }
    uri.extend_from_slice(b"\"}");
    // CreateMetadataAccountV3.
    let mut out = vec![33];
    let texts: [&[u8]; 3] = [b"Taira XOR", b"tXOR", &uri];
    for text in texts {
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out.extend_from_slice(text);
    }
    // No sale fee, creators, collection or uses; not mutable; no collection details.
    out.extend_from_slice(&[0; 7]);
    out
}

/// Creates the token mint: no freeze authority, and `route` as the only mint authority.
///
/// The metadata program checks the address of `described`, the account of the token's metadata.
///
/// # Errors
///
/// As [`create`].
pub fn create_mint(
    payer: &Account,
    route: &Account,
    [mint, described]: [&Account; 2],
    taira: &[u8; 32],
    mint_seeds: &[&[u8]],
    route_seeds: &[&[u8]],
) -> Result<(), Error> {
    create(payer, mint, &TOKEN_PROGRAM, MINT_LEN, mint_seeds)?;

    // InitializeMint2 without a freeze authority.
    let mut initialize = [0_u8; 35];
    initialize[0] = 20;
    initialize[1] = DECIMALS;
    initialize[2..34].copy_from_slice(route.key());
    sys::invoke(
        &TOKEN_PROGRAM,
        &[writable(mint)],
        &initialize,
        &[*mint],
        &[],
    )?;

    // The route is the mint authority and also the update authority, a right without effect.
    sys::invoke(
        &METADATA_PROGRAM,
        &[
            writable(described),
            readonly(*mint.key()),
            signer(route),
            signer_writable(payer),
            signer(route),
            readonly(SYSTEM_PROGRAM),
        ],
        &metadata(taira),
        &[*described, *mint, *route, *payer],
        route_seeds,
    )
}

/// Tokens in existence, from the mint account.
///
/// # Errors
///
/// [`Error::BadAccount`] if the account is no mint.
pub fn supply(mint: &Account) -> Result<u64, Error> {
    require(mint.owner() == TOKEN_PROGRAM)?;
    // SAFETY: the reference ends with this function.
    let data = unsafe { mint.data() };
    let bytes = data.get(36..44).ok_or(Error::BadAccount)?;
    Ok(u64::from_le_bytes(
        bytes.try_into().map_err(|_| Error::BadAccount)?,
    ))
}

/// The accounts that receive a mint.
pub struct Recipient<'a> {
    /// The wallet.
    pub wallet: &'a Account,
    /// Its associated token account, created if it does not exist.
    pub tokens: &'a Account,
}

/// Mints to the associated token account of a wallet.
///
/// # Errors
///
/// Failures of the called programs abort.
pub fn mint_to(
    payer: &Account,
    route: &Account,
    mint: &Account,
    to: &Recipient<'_>,
    amount: u64,
    route_seeds: &[&[u8]],
) -> Result<(), Error> {
    // CreateIdempotent refuses a token account that is not the wallet's own.
    sys::invoke(
        &ASSOCIATED_TOKEN_PROGRAM,
        &[
            signer_writable(payer),
            writable(to.tokens),
            readonly(*to.wallet.key()),
            readonly(*mint.key()),
            readonly(SYSTEM_PROGRAM),
            readonly(TOKEN_PROGRAM),
        ],
        &[1],
        &[*payer, *to.tokens, *to.wallet, *mint],
        &[],
    )?;
    sys::invoke(
        &TOKEN_PROGRAM,
        &[writable(mint), writable(to.tokens), signer(route)],
        &checked(14, amount),
        &[*mint, *to.tokens, *route],
        route_seeds,
    )
}

/// The wallet that a token account belongs to.
///
/// # Errors
///
/// [`Error::BadAccount`] for anything but an account of the token program.
pub fn holder(tokens: &Account) -> Result<[u8; 32], Error> {
    require(tokens.owner() == TOKEN_PROGRAM)?;
    // SAFETY: the reference ends with this function.
    let data = unsafe { tokens.data() };
    let holder = data.get(32..64).ok_or(Error::BadAccount)?;
    Ok(holder.try_into().expect("32 bytes"))
}

/// Burns from a token account that `owner`, a signer of the transaction, controls.
///
/// # Errors
///
/// Failures of the called program abort.
pub fn burn(owner: &Account, tokens: &Account, mint: &Account, amount: u64) -> Result<(), Error> {
    sys::invoke(
        &TOKEN_PROGRAM,
        &[writable(tokens), writable(mint), signer(owner)],
        &checked(15, amount),
        &[*tokens, *mint, *owner],
        &[],
    )
}

/// `MintToChecked` (14) or `BurnChecked` (15).
fn checked(tag: u8, amount: u64) -> [u8; 10] {
    let mut out = [0_u8; 10];
    out[0] = tag;
    out[1..9].copy_from_slice(&amount.to_le_bytes());
    out[9] = DECIMALS;
    out
}
