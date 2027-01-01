//! The syscalls of the Solana VM that the program uses, and their stand-ins for other targets.
//!
//! Group points are the big-endian encodings of SIMD-0388: 48 or 96 bytes compressed, 96 or 192
//! bytes uncompressed. The stand-ins use `blst` and must refuse exactly what the syscalls refuse.

/// A point of G1, uncompressed.
pub type G1 = [u8; 96];
/// A point of the curve that contains G2, uncompressed.
pub type G2 = [u8; 192];

/// One account of a cross-program call.
#[derive(Clone, Copy)]
pub struct Meta {
    /// Address.
    pub key: [u8; 32],
    /// Whether it signs.
    pub signer: bool,
    /// Whether it may change.
    pub writable: bool,
}

/// Number of a syscall in SBPF v3 (SIMD-0178): the 32-bit Murmur3 hash of its name with seed 0.
#[must_use]
pub const fn code(name: &str) -> u32 {
    let name = name.as_bytes();
    let (mut hash, mut at) = (0_u32, 0);
    while at < name.len() {
        // A word is four bytes, little-endian; the last one may be shorter.
        let (mut word, mut index) = (0_u32, 0);
        while index < 4 && at + index < name.len() {
            word |= (name[at + index] as u32) << (8 * index);
            index += 1;
        }
        word = word.wrapping_mul(0xcc9e_2d51).rotate_left(15);
        hash ^= word.wrapping_mul(0x1b87_3593);
        if index == 4 {
            hash = hash
                .rotate_left(13)
                .wrapping_mul(5)
                .wrapping_add(0xe654_6b64);
        }
        at += index;
    }
    hash ^= name.len() as u32;
    hash = (hash ^ (hash >> 16)).wrapping_mul(0x85eb_ca6b);
    hash = (hash ^ (hash >> 13)).wrapping_mul(0xc2b2_ae35);
    hash ^ (hash >> 16)
}

#[cfg(target_os = "solana")]
mod imp {
    #[cfg(not(target_feature = "static-syscalls"))]
    compile_error!("build for SBPF v3: Solana finalizes no program of an older version");

    use super::{code, Meta, G1, G2};
    use crate::{account::Account, Error};

    /// `SolAccountMeta` of the C interface.
    #[repr(C)]
    struct RawMeta {
        key: *const u8,
        writable: bool,
        signer: bool,
    }

    /// `SolInstruction` of the C interface.
    #[repr(C)]
    struct RawInstruction {
        program: *const u8,
        metas: *const RawMeta,
        meta_count: u64,
        data: *const u8,
        data_len: u64,
    }

    /// `SolAccountInfo` of the C interface.
    #[repr(C)]
    struct RawAccount {
        key: *const u8,
        lamports: *mut u64,
        data_len: u64,
        data: *mut u8,
        owner: *const u8,
        rent_epoch: u64,
        signer: bool,
        writable: bool,
        executable: bool,
    }

    const G1_BE: u64 = 5 | 0x80;
    const G2_BE: u64 = 6 | 0x80;
    const PAIRING_BE: u64 = 4 | 0x80;
    const ADD: u64 = 0;
    const SUB: u64 = 1;

    /// Declares syscalls. SBPF v3 calls one by its number, which the compiler sees as the constant
    /// address of a function.
    macro_rules! syscalls {
        ($(fn $name:ident($($arg:ident: $kind:ty),* $(,)?) -> $out:ty;)*) => {$(
            #[inline(always)]
            unsafe fn $name($($arg: $kind),*) -> $out {
                #[repr(usize)]
                enum Number {
                    Code = code(stringify!($name)) as usize,
                }
                // SAFETY: the loader maps a call of this number to the syscall of this signature.
                unsafe {
                    let call: extern "C" fn($($kind),*) -> $out = std::mem::transmute(Number::Code);
                    call($($arg),*)
                }
            }
        )*};
    }

    syscalls! {
        fn sol_sha256(slices: *const &[u8], count: u64, out: *mut u8) -> u64;
        fn sol_keccak256(slices: *const &[u8], count: u64, out: *mut u8) -> u64;
        fn sol_log_data(slices: *const &[u8], count: u64) -> ();
        fn sol_curve_group_op(
            curve: u64,
            op: u64,
            lhs: *const u8,
            rhs: *const u8,
            out: *mut u8,
        ) -> u64;
        fn sol_curve_decompress(curve: u64, point: *const u8, out: *mut u8) -> u64;
        fn sol_curve_pairing_map(
            curve: u64,
            pairs: u64,
            g1: *const u8,
            g2: *const u8,
            out: *mut u8,
        ) -> u64;
        fn sol_try_find_program_address(
            seeds: *const &[u8],
            count: u64,
            program: *const u8,
            address: *mut u8,
            bump: *mut u8,
        ) -> u64;
        fn sol_get_clock_sysvar(out: *mut u8) -> u64;
        fn sol_get_rent_sysvar(out: *mut u8) -> u64;
        fn sol_get_stack_height() -> u64;
        fn sol_invoke_signed_c(
            instruction: *const RawInstruction,
            accounts: *const RawAccount,
            account_count: u64,
            signers: *const &[&[u8]],
            signer_count: u64,
        ) -> u64;
    }

    /// The program address of the seeds with the highest valid bump, and that bump.
    pub fn find_address(seeds: &[&[u8]], program: &[u8; 32]) -> Option<([u8; 32], u8)> {
        let (mut address, mut bump) = ([0_u8; 32], 0_u8);
        // SAFETY: the seeds are an (address, length) list; the syscall writes 32 bytes and one byte.
        let code = unsafe {
            sol_try_find_program_address(
                seeds.as_ptr(),
                seeds.len() as u64,
                program.as_ptr(),
                address.as_mut_ptr(),
                &mut bump,
            )
        };
        (code == 0).then_some((address, bump))
    }

    /// The clock in milliseconds.
    pub fn now_ms() -> Option<u64> {
        // slot, epoch start, epoch, leader schedule epoch, unix time: five 64-bit words.
        let mut clock = [0_u64; 5];
        // SAFETY: the syscall writes 40 bytes at a multiple of 8.
        if unsafe { sol_get_clock_sysvar(clock.as_mut_ptr().cast()) } != 0 {
            return None;
        }
        u64::try_from(clock[4] as i64).ok()?.checked_mul(1000)
    }

    /// Lamports that keep an account of `len` bytes.
    pub fn rent_exempt(len: usize) -> Option<u64> {
        // Lamports per byte, the exemption threshold as an `f64`, and one byte with its padding.
        let mut rent = [0_u64; 3];
        // SAFETY: the syscall writes 24 bytes at a multiple of 8.
        if unsafe { sol_get_rent_sysvar(rent.as_mut_ptr().cast()) } != 0 {
            return None;
        }
        // The threshold was two years and is one since SIMD-0194; no other value is defined.
        let years = [1_u64, 2]
            .into_iter()
            .find(|years| rent[1] == (*years as f64).to_bits())?;
        rent[0].checked_mul(years)?.checked_mul(128 + len as u64)
    }

    /// Whether this instruction is part of the transaction itself, not a cross-program call.
    pub fn is_top_level() -> bool {
        // SAFETY: the syscall takes and changes no memory.
        (unsafe { sol_get_stack_height() }) == 1
    }

    /// Calls another program. A failure of that program ends the transaction.
    ///
    /// # Errors
    ///
    /// A call that the VM refuses to start.
    pub fn invoke(
        program: &[u8; 32],
        metas: &[Meta],
        data: &[u8],
        accounts: &[Account],
        seeds: &[&[u8]],
    ) -> Result<(), Error> {
        let raw_metas: Vec<RawMeta> = metas
            .iter()
            .map(|meta| RawMeta {
                key: meta.key.as_ptr(),
                writable: meta.writable,
                signer: meta.signer,
            })
            .collect();
        let raw_accounts: Vec<RawAccount> = accounts
            .iter()
            .map(|account| RawAccount {
                key: account.key().as_ptr(),
                lamports: account.lamports_ptr(),
                data_len: account.data_len() as u64,
                data: account.data_ptr(),
                owner: account.owner_ptr(),
                rent_epoch: 0,
                signer: account.is_signer(),
                writable: account.is_writable(),
                executable: account.is_executable(),
            })
            .collect();
        let instruction = RawInstruction {
            program: program.as_ptr(),
            metas: raw_metas.as_ptr(),
            meta_count: raw_metas.len() as u64,
            data: data.as_ptr(),
            data_len: data.len() as u64,
        };
        let signers = [seeds];
        // SAFETY: every pointer names memory that lives through the call, in the layout of the C
        // interface; a slice is its `(address, length)` seed entry.
        let code = unsafe {
            sol_invoke_signed_c(
                &instruction,
                raw_accounts.as_ptr(),
                raw_accounts.len() as u64,
                signers.as_ptr(),
                u64::from(!seeds.is_empty()),
            )
        };
        if code == 0 {
            Ok(())
        } else {
            Err(Error::BadAccount)
        }
    }

    /// SHA-256 of the concatenated parts.
    pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
        let mut out = [0_u8; 32];
        // SAFETY: a slice of byte slices is the (address, length) list the syscall reads.
        unsafe { sol_sha256(parts.as_ptr(), parts.len() as u64, out.as_mut_ptr()) };
        out
    }

    /// Keccak-256 of the concatenated parts.
    pub fn keccak256(parts: &[&[u8]]) -> [u8; 32] {
        let mut out = [0_u8; 32];
        // SAFETY: as in `sha256`.
        unsafe { sol_keccak256(parts.as_ptr(), parts.len() as u64, out.as_mut_ptr()) };
        out
    }

    /// Logs one event: its name, then its fields.
    pub fn log(fields: &[&[u8]]) {
        // SAFETY: as in `sha256`.
        unsafe { sol_log_data(fields.as_ptr(), fields.len() as u64) }
    }

    /// Decompresses a point; `None` for a bad encoding or a point outside G1.
    pub fn g1_decompress(point: &[u8; 48]) -> Option<G1> {
        let mut out = [0_u8; 96];
        // SAFETY: the syscall reads 48 bytes and writes 96.
        (unsafe { sol_curve_decompress(G1_BE, point.as_ptr(), out.as_mut_ptr()) } == 0)
            .then_some(out)
    }

    /// Decompresses a point; `None` for a bad encoding or a point outside G2.
    pub fn g2_decompress(point: &[u8; 96]) -> Option<G2> {
        let mut out = [0_u8; 192];
        // SAFETY: the syscall reads 96 bytes and writes 192.
        (unsafe { sol_curve_decompress(G2_BE, point.as_ptr(), out.as_mut_ptr()) } == 0)
            .then_some(out)
    }

    /// Sum of two points; `None` if either is not on the curve.
    pub fn g1_add(lhs: &G1, rhs: &G1) -> Option<G1> {
        let mut out = [0_u8; 96];
        // SAFETY: the syscall reads two 96-byte points and writes one.
        let code =
            unsafe { sol_curve_group_op(G1_BE, ADD, lhs.as_ptr(), rhs.as_ptr(), out.as_mut_ptr()) };
        (code == 0).then_some(out)
    }

    fn g2_op(op: u64, lhs: &G2, rhs: &G2) -> Option<G2> {
        let mut out = [0_u8; 192];
        // SAFETY: the syscall reads two 192-byte points and writes one.
        let code =
            unsafe { sol_curve_group_op(G2_BE, op, lhs.as_ptr(), rhs.as_ptr(), out.as_mut_ptr()) };
        (code == 0).then_some(out)
    }

    /// Sum of two points; `None` if either is not on the curve.
    pub fn g2_add(lhs: &G2, rhs: &G2) -> Option<G2> {
        g2_op(ADD, lhs, rhs)
    }

    /// Difference of two points; `None` if either is not on the curve.
    pub fn g2_sub(lhs: &G2, rhs: &G2) -> Option<G2> {
        g2_op(SUB, lhs, rhs)
    }

    /// Whether `e(g1[0], g2[0]) · e(g1[1], g2[1])` is one. A point outside its group gives `false`.
    pub fn pairing_product_is_one(g1: &[G1; 2], g2: &[G2; 2]) -> bool {
        let mut out = [0_u8; 576];
        // SAFETY: the syscall reads two points of each group and writes 576 bytes.
        let code = unsafe {
            sol_curve_pairing_map(
                PAIRING_BE,
                2,
                g1.as_ptr().cast(),
                g2.as_ptr().cast(),
                out.as_mut_ptr(),
            )
        };
        // One is 575 zero bytes and a final 1 in the big-endian encoding.
        code == 0 && out[575] == 1 && out[..575].iter().all(|byte| *byte == 0)
    }
}

#[cfg(not(target_os = "solana"))]
mod imp {
    use std::cell::RefCell;

    use blst::{
        blst_fp12, blst_p1, blst_p1_add_or_double_affine, blst_p1_affine, blst_p1_affine_in_g1,
        blst_p1_affine_serialize, blst_p1_deserialize, blst_p1_from_affine, blst_p1_to_affine,
        blst_p1_uncompress, blst_p2, blst_p2_add_or_double_affine, blst_p2_affine,
        blst_p2_affine_in_g2, blst_p2_affine_serialize, blst_p2_cneg, blst_p2_deserialize,
        blst_p2_from_affine, blst_p2_to_affine, blst_p2_uncompress, BLST_ERROR,
    };
    use curve25519_dalek::edwards::CompressedEdwardsY;
    use sha2::{Digest as _, Sha256};
    use sha3::Keccak256;

    use super::{Meta, G1, G2};
    use crate::{account::Account, Error};

    /// The parts of the Solana runtime that a test replaces.
    pub trait Runtime {
        /// The clock in milliseconds.
        fn now_ms(&self) -> u64;

        /// Runs a cross-program call. `signer` is the program address that the seeds prove.
        ///
        /// # Errors
        ///
        /// Any failure of the called program.
        fn invoke(
            &mut self,
            program: &[u8; 32],
            metas: &[Meta],
            data: &[u8],
            accounts: &[Account],
            signer: Option<[u8; 32]>,
        ) -> Result<(), Error>;

        /// Address of the running program, the last input of a program address.
        fn program(&self) -> [u8; 32];

        /// Whether the instruction is part of the transaction itself.
        fn is_top_level(&self) -> bool {
            true
        }
    }

    thread_local! {
        static RUNTIME: RefCell<Option<Box<dyn Runtime>>> = const { RefCell::new(None) };
    }

    /// Installs the runtime of this thread.
    pub fn set_runtime(runtime: Box<dyn Runtime>) {
        RUNTIME.set(Some(runtime));
    }

    fn address(seeds: &[&[u8]], program: &[u8; 32]) -> Option<[u8; 32]> {
        let mut parts = seeds.to_vec();
        parts.extend_from_slice(&[program, b"ProgramDerivedAddress"]);
        let address = sha256(&parts);
        CompressedEdwardsY(address)
            .decompress()
            .is_none()
            .then_some(address)
    }

    /// The program address of the seeds with the highest valid bump, and that bump.
    pub fn find_address(seeds: &[&[u8]], program: &[u8; 32]) -> Option<([u8; 32], u8)> {
        (0..=u8::MAX).rev().find_map(|bump| {
            let bump_seed = [bump];
            let mut all = seeds.to_vec();
            all.push(&bump_seed);
            address(&all, program).map(|address| (address, bump))
        })
    }

    /// The clock in milliseconds.
    pub fn now_ms() -> Option<u64> {
        RUNTIME.with_borrow(|runtime| runtime.as_ref().map(|runtime| runtime.now_ms()))
    }

    /// Lamports that keep an account of `len` bytes.
    pub fn rent_exempt(len: usize) -> Option<u64> {
        Some((128 + len as u64) * 6960)
    }

    /// Whether this instruction is part of the transaction itself, not a cross-program call.
    pub fn is_top_level() -> bool {
        RUNTIME.with_borrow(|runtime| {
            runtime
                .as_ref()
                .is_some_and(|runtime| runtime.is_top_level())
        })
    }

    /// Hands a cross-program call to the installed runtime.
    ///
    /// # Errors
    ///
    /// The failure of the called program.
    pub fn invoke(
        program: &[u8; 32],
        metas: &[Meta],
        data: &[u8],
        accounts: &[Account],
        seeds: &[&[u8]],
    ) -> Result<(), Error> {
        RUNTIME.with_borrow_mut(|runtime| {
            let runtime = runtime.as_mut().ok_or(Error::BadAccount)?;
            let own = runtime.program();
            let signer = if seeds.is_empty() {
                None
            } else {
                address(seeds, &own)
            };
            runtime.invoke(program, metas, data, accounts, signer)
        })
    }

    thread_local! {
        static LOG: RefCell<Vec<Vec<Vec<u8>>>> = const { RefCell::new(Vec::new()) };
    }

    /// SHA-256 of the concatenated parts.
    pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
        let mut hash = Sha256::new();
        parts.iter().for_each(|part| hash.update(part));
        hash.finalize().into()
    }

    /// Keccak-256 of the concatenated parts.
    pub fn keccak256(parts: &[&[u8]]) -> [u8; 32] {
        let mut hash = Keccak256::new();
        parts.iter().for_each(|part| hash.update(part));
        hash.finalize().into()
    }

    /// Logs one event: its name, then its fields.
    pub fn log(fields: &[&[u8]]) {
        LOG.with_borrow_mut(|log| log.push(fields.iter().map(|field| field.to_vec()).collect()));
    }

    /// Takes the events this thread logged since the last call.
    pub fn take_log() -> Vec<Vec<Vec<u8>>> {
        LOG.with_borrow_mut(std::mem::take)
    }

    /// Decompresses a point; `None` for a bad encoding or a point outside G1.
    pub fn g1_decompress(point: &[u8; 48]) -> Option<G1> {
        let mut affine = blst_p1_affine::default();
        let mut out = [0_u8; 96];
        // SAFETY: every pointer names a live value of the size the function expects.
        unsafe {
            if blst_p1_uncompress(&mut affine, point.as_ptr()) != BLST_ERROR::BLST_SUCCESS
                || !blst_p1_affine_in_g1(&affine)
            {
                return None;
            }
            blst_p1_affine_serialize(out.as_mut_ptr(), &affine);
        }
        Some(out)
    }

    /// Decompresses a point; `None` for a bad encoding or a point outside G2.
    pub fn g2_decompress(point: &[u8; 96]) -> Option<G2> {
        let mut affine = blst_p2_affine::default();
        let mut out = [0_u8; 192];
        // SAFETY: as in `g1_decompress`.
        unsafe {
            if blst_p2_uncompress(&mut affine, point.as_ptr()) != BLST_ERROR::BLST_SUCCESS
                || !blst_p2_affine_in_g2(&affine)
            {
                return None;
            }
            blst_p2_affine_serialize(out.as_mut_ptr(), &affine);
        }
        Some(out)
    }

    fn g1_point(point: &G1) -> Option<blst_p1_affine> {
        let mut affine = blst_p1_affine::default();
        // SAFETY: as in `g1_decompress`. The function checks the curve equation, not the subgroup.
        let code = unsafe { blst_p1_deserialize(&mut affine, point.as_ptr()) };
        (point[0] & 0x80 == 0 && code == BLST_ERROR::BLST_SUCCESS).then_some(affine)
    }

    fn g2_point(point: &G2) -> Option<blst_p2_affine> {
        let mut affine = blst_p2_affine::default();
        // SAFETY: as in `g1_point`.
        let code = unsafe { blst_p2_deserialize(&mut affine, point.as_ptr()) };
        (point[0] & 0x80 == 0 && code == BLST_ERROR::BLST_SUCCESS).then_some(affine)
    }

    /// Sum of two points; `None` if either is not on the curve.
    pub fn g1_add(lhs: &G1, rhs: &G1) -> Option<G1> {
        let (lhs, rhs) = (g1_point(lhs)?, g1_point(rhs)?);
        let (mut sum, mut affine, mut out) =
            (blst_p1::default(), blst_p1_affine::default(), [0_u8; 96]);
        // SAFETY: as in `g1_decompress`.
        unsafe {
            blst_p1_from_affine(&mut sum, &lhs);
            let start = sum;
            blst_p1_add_or_double_affine(&mut sum, &start, &rhs);
            blst_p1_to_affine(&mut affine, &sum);
            blst_p1_affine_serialize(out.as_mut_ptr(), &affine);
        }
        Some(out)
    }

    fn g2_op(lhs: &G2, rhs: &G2, negate: bool) -> Option<G2> {
        let (lhs, rhs) = (g2_point(lhs)?, g2_point(rhs)?);
        let mut other = blst_p2::default();
        let (mut sum, mut affine, mut out) =
            (blst_p2::default(), blst_p2_affine::default(), [0_u8; 192]);
        // SAFETY: as in `g1_decompress`.
        unsafe {
            blst_p2_from_affine(&mut other, &rhs);
            blst_p2_cneg(&mut other, negate);
            blst_p2_add_or_double_affine(&mut sum, &other, &lhs);
            blst_p2_to_affine(&mut affine, &sum);
            blst_p2_affine_serialize(out.as_mut_ptr(), &affine);
        }
        Some(out)
    }

    /// Sum of two points; `None` if either is not on the curve.
    pub fn g2_add(lhs: &G2, rhs: &G2) -> Option<G2> {
        g2_op(lhs, rhs, false)
    }

    /// Difference of two points; `None` if either is not on the curve.
    pub fn g2_sub(lhs: &G2, rhs: &G2) -> Option<G2> {
        g2_op(lhs, rhs, true)
    }

    /// Whether `e(g1[0], g2[0]) · e(g1[1], g2[1])` is one. A point outside its group gives `false`.
    pub fn pairing_product_is_one(g1: &[G1; 2], g2: &[G2; 2]) -> bool {
        let mut product = blst_fp12::default();
        for (left, right) in g1.iter().zip(g2) {
            let (Some(left), Some(right)) = (g1_point(left), g2_point(right)) else {
                return false;
            };
            // SAFETY: both points are live values of their types.
            if !unsafe { blst_p1_affine_in_g1(&left) && blst_p2_affine_in_g2(&right) } {
                return false;
            }
            product *= blst_fp12::miller_loop(&right, &left);
        }
        product.final_exp() == blst_fp12::default()
    }
}

pub use imp::*;
