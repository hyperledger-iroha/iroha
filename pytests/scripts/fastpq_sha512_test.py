"""Check FASTPQ SHA-512 source provenance, register routing and Lean correspondence."""

import importlib
import shutil
import subprocess
import sys
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
VECTOR = "sha2/sha512/aarch64_sha3.rs"
UNROLL = "sha2/sha512/soft/unroll.rs"
GENERIC = "graviola/low/generic/sha512.rs"
CONTEXT = "graviola/mid/sha2.rs"
BLOCKWISE = "graviola/low/generic/blockwise.rs"


@pytest.fixture(scope="module")
def sha():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("fastpq_sha512")


@pytest.fixture(scope="module")
def pair(sha):
    try:
        return sha.cargo_pair()
    except FileNotFoundError as err:
        pytest.skip(str(err))


@pytest.fixture(scope="module")
def src(sha, pair):
    return sha.sources(*pair)


def changed(text, old, new):
    assert old in text and old != new
    return text.replace(old, new, 1)


def test_reviewed_sources(sha, src):
    assert len(src) == 275
    sha.check_lock((ROOT / "Cargo.lock").read_text())
    sha.check_transcript((ROOT / sha.SIGNATURE).read_text(), (ROOT / sha.MODEL).read_text(),
                         src["sha2/consts.rs"])
    sha.check_padding(src, (ROOT / sha.BLOCK).read_text())
    sha.check_dispatch(src, (ROOT / sha.ENGINE).read_text())
    sha.check_arm(src[VECTOR], (ROOT / sha.ARM).read_text())
    sha.check_soft(src[UNROLL], (ROOT / sha.SOFT).read_text())
    sha.check_native(src, (ROOT / sha.MANIFEST).read_text(), (ROOT / sha.SIGNATURE).read_text(),
                     (ROOT / sha.NATIVE).read_text())
    sha.check_generic(src, (ROOT / sha.GENERIC).read_text())
    sha.check_context(src, (ROOT / sha.CONTEXT).read_text())
    assert sha.registers(1) == ["gh", "ab", "cd", "ef"]
    assert sha.registers(40) == sha.registers(0)


def test_lock_dependency_chain(sha):
    lock = (ROOT / "Cargo.lock").read_text()
    for edge, checksum in sha.CHAIN.items():
        with pytest.raises(ValueError, match="Cargo.lock"):
            sha.check_lock(changed(lock, checksum, "0" * 64))
        # Leave the package itself intact and change only dependency selection.
        selected = "graviola" if edge.startswith("graviola ") else edge
        with pytest.raises(ValueError, match="depend on"):
            sha.check_lock(lock.replace(f'\n "{selected}",', '\n "other 1.0.0",'))


def test_checksum_precedes_archive_access(sha, tmp_path):
    crate = tmp_path / "forged.crate"
    crate.write_bytes(b"truncated or substituted")
    with pytest.raises(ValueError, match="archive differs"):
        sha.sources(crate, tmp_path)


def test_offline_cli_and_installed_tree_checks(sha, pair, tmp_path):
    crate, source = pair
    for edge in sha.CHAIN:
        package = edge.replace(" ", "-")
        shutil.copy(crate.with_name(package + ".crate"), tmp_path)
        shutil.copytree(source.with_name(package), tmp_path / package)
    cmd = [sys.executable, "-B", sha.__file__, "--check", "--root", ROOT,
           "--crate", tmp_path / crate.name, "--source", tmp_path / source.name]
    success = subprocess.run(cmd, cwd=tmp_path, text=True, capture_output=True, check=True)
    assert "40 SHA-512 pairs and 80 unrolled software rounds" in success.stdout
    path = tmp_path / "block-buffer-0.12.1/src/sealed.rs"
    extra = tmp_path / source.name / "src/other.rs"
    extra.write_text("")
    with pytest.raises(ValueError, match="unexpected files"):
        sha.sources(tmp_path / crate.name, tmp_path / source.name)
    extra.unlink()
    path.write_text(path.read_text() + "\n")
    diff = subprocess.run(cmd, cwd=tmp_path, text=True, capture_output=True, check=False)
    assert diff.returncode == 2 and "sealed.rs differs from the archive" in diff.stderr
    path.unlink()
    with pytest.raises(ValueError, match="missing or duplicate"):
        sha.sources(tmp_path / crate.name, tmp_path / source.name)


@pytest.mark.parametrize(("old", "new"), [
    ("s0, rk(0)", "s0, rk(1)"),
    ("s6, rk(t + 12)", "s6, rk(t + 14)"),
    ("(16..80).step_by(16)", "(16..80).step_by(8)"),
    ("initial_sum, initial_sum, 1", "initial_sum, initial_sum, 0"),
    ("vextq_u64(ef, gh, 1)", "vextq_u64(gh, ef, 1)"),
    ("vsha512h2q_u64(intermed, cd, ab)", "vsha512h2q_u64(intermed, ab, cd)"),
    ("cd = vaddq_u64(cd, intermed)", "gh = vaddq_u64(cd, intermed)"),
    ("vsha512su0q_u64(s7, s0), s6", "vsha512su0q_u64(s7, s0), s5"),
    ("vextq_u64(s7, s0, 1)", "vextq_u64(s7, s1, 1)"),
    ("vaddq_u64(gh, gh_orig)", "vaddq_u64(gh, ef_orig)"),
    ("K64[i..][..2]", "K64[2*i..][..2]"),
    ("block[16 * i..]", "block[8 * i..]"),
    ("vrev64q_u8(b)", "b"),
    ("state[2 * i..]", "state[i..]"),
    ("state_dst[2 * i..]", "state_dst[0..]"),
    ("[ab, cd, ef, gh]", "[ab, cd, gh, ef]"),
    ("store_state(state", "return; store_state(state"),
])
def test_arm_program_drift(sha, src, old, new):
    with pytest.raises(ValueError, match="aarch64_sha3"):
        sha.check_arm(changed(src[VECTOR], old, new), (ROOT / sha.ARM).read_text())


@pytest.mark.parametrize(("old", "new"), [
    ("let $i = 56;", "let $i = 55;"),
    ("K64.as_ptr().add(i)", "K64.as_ptr().add(i+1)"),
    ("i < 16", "i <= 16"),
    ("(i - 15) % 16", "(i - 14) % 16"),
    ("w2.rotate_right(61)", "w2.rotate_right(60)"),
    ("block[(i - 7) % 16]", "block[(i - 8) % 16]"),
    ("e.rotate_right(41)", "e.rotate_right(42)"),
    ("!e", "!f"),
    ("wrapping_add(rk(i))", "wrapping_add(rk(0))"),
    ("wrapping_add(w)", "saturating_add(w)"),
    ("h = g;", "g = h;"),
    ("state[7].wrapping_add(h)", "state[7].wrapping_add(g)"),
])
def test_software_program_drift(sha, src, old, new):
    with pytest.raises(ValueError, match="soft/unroll"):
        sha.check_soft(changed(src[UNROLL], old, new), (ROOT / sha.SOFT).read_text())


@pytest.mark.parametrize(("file", "old", "new"), [
    ("sha2/sha512.rs", "sha3_hwcap::get()", "!sha3_hwcap::get()"),
    ("sha2/sha512.rs", 'sha3_hwcap, "sha3"', 'sha3_hwcap, "neon"'),
    ("sha2/sha512/soft.rs", "from_be_bytes", "from_le_bytes"),
    ("sha2/sha512/soft.rs", "use unroll::compress", "use compact::compress"),
    ("sha2/block_api.rs", "len128_padding_be", "len64_padding_be"),
    ("sha2/block_api.rs", "let bs = Self::BlockSize::U64 as u128", "let bs = 64"),
    ("sha2/lib.rs", "Sha512VarCore, U64", "Sha512VarCore, U48"),
    ("digest/digest.rs", "Update::update(&mut self, data.as_ref());", "Update::update(&mut self, &[]);"),
    ("digest/buffer_macros/fixed.rs", "digest_blocks(data", "digest_blocks(&[]"),
    ("block-buffer/sealed.rs", "pos < block_size", "pos <= block_size"),
    ("block-buffer/sealed.rs", "N::USIZE - 1", "N::USIZE - 2"),
    ("block-buffer/lib.rs", "self.set_pos_unchecked(pos + input.len())", "self.set_pos_unchecked(pos)"),
    ("block-buffer/lib.rs", "ptr::write_bytes(p.add(1), 0", "ptr::write_bytes(p.add(1), 1"),
    ("block-buffer/lib.rs", "if pad_len < suffix.len()", "if pad_len <= suffix.len()"),
    ("block-buffer/lib.rs", "buf[suffix_dst_pos..]", "buf[..suffix_dst_pos]"),
    ("block-buffer/lib.rs", "self.0.reset();", "return;"),
])
def test_dispatch_and_buffer_drift(sha, src, file, old, new):
    altered = {**src, file: changed(src[file], old, new)}
    with pytest.raises(ValueError):
        if "sha512" in file:
            sha.check_dispatch(altered, (ROOT / sha.ENGINE).read_text())
        else:
            sha.check_padding(altered, (ROOT / sha.BLOCK).read_text())


def test_caller_and_constant_drift(sha, src):
    rust = (ROOT / sha.SIGNATURE).read_text()
    spec = (ROOT / sha.MODEL).read_text()
    table = src["sha2/consts.rs"]
    for old, new in (
        (".chain_update(self.bytes)", ".chain_update(message)"),
        ("from_bytes_mod_order_wide(&digest)", "from_bytes_mod_order(&digest)"),
        ("key.verify_equation::<false, false>", "key.verify_equation::<true, false>"),
        ("matches_direct(&self.point", "matches(&self.point"),
    ):
        with pytest.raises(ValueError):
            sha.check_transcript(changed(rust, old, new), spec, table)
    for word in ("0x6a09e667f3bcc908", "0x6c44198c4a475817"):
        with pytest.raises(ValueError):
            sha.check_transcript(rust, spec, changed(table, word, "0xfedcba9876543210"))
        with pytest.raises(ValueError):
            sha.check_transcript(rust, changed(spec, word, "0xfedcba9876543210"), table)
    with pytest.raises(ValueError):
        sha.check_transcript(rust, changed(spec, "r ++ key", "key ++ r"), table)


def test_lean_program_drift(sha, src):
    for file, checker, source, old, new in (
        (sha.ARM, sha.check_arm, src[VECTOR], "gh := u.1", "gh := u.2"),
        (sha.ARM, sha.check_arm, src[VECTOR], "pairAt w (i+14)", "pairAt w (i+12)"),
        (sha.ARM, sha.check_arm, src[VECTOR], "r (head+7)", "r (head+1)"),
        (sha.ARM, sha.check_arm, src[VECTOR], "⟨Ring.read⟩", "⟨fun r i => r.read (i+1)⟩"),
        (sha.ARM, sha.check_arm, src[VECTOR], "if j = head then q", "if j = head+1 then q"),
        (sha.SOFT, sha.check_soft, src[UNROLL], "slot (i - 15)", "slot (i - 14)"),
        (sha.SOFT, sha.check_soft, src[UNROLL], "let h := s.g", "let h := s.f"),
        (sha.BLOCK, sha.check_padding, src, "chunk.length < 128", "chunk.length ≤ 128"),
        (sha.BLOCK, sha.check_padding, src, "writeLE 16", "writeLE 8"),
        (sha.ENGINE, sha.check_dispatch, src, "if sha3 then", "if !sha3 then"),
        (sha.ENGINE, sha.check_dispatch, src, "ks.drop 16", "ks.drop 14"),
        (sha.GENERIC, sha.check_generic, src, "ShaSoft.slot (t-16)", "ShaSoft.slot (t-1)"),
        (sha.GENERIC, sha.check_generic, src, "let h := s.g", "let h := s.f"),
        (sha.CONTEXT, sha.check_context, src, "128 - b.used", "128 - xs.length"),
        (sha.CONTEXT, sha.check_context, src, "128*8", "128*7"),
    ):
        with pytest.raises(ValueError, match="Lean"):
            checker(source, changed((ROOT / file).read_text(), old, new))


@pytest.mark.parametrize(("file", "old", "new"), [
    ("graviola/low/mod.rs", "generic::sha512::sha512_compress_blocks", "other::compress"),
    (GENERIC, "$x.rotate_right(19)", "$x.rotate_right(18)"),
    (GENERIC, "let mut f = state[5]", "let mut f = state[4]"),
    (GENERIC, "for t in 0..80", "for t in 0..79"),
    (GENERIC, "block[t * 8..(t + 1) * 8]", "block[0..8]"),
    (GENERIC, "w[t] = w_t", "w[t] = 0"),
    (GENERIC, "SSIG0!(w[(t - 15)", "SSIG0!(w[(t - 14)"),
    (GENERIC, "w[t % 16] = w_t", "w[0] = w_t"),
    (GENERIC, "CH!(e, f, g)", "CH!(f, e, g)"),
    (GENERIC, "wrapping_add(K[t])", "wrapping_add(K[0])"),
    (GENERIC, "d.wrapping_add(t1)", "d.wrapping_add(t2)"),
    (GENERIC, "state[6].wrapping_add(g)", "state[6].wrapping_add(f)"),
    (GENERIC, "blocks.as_chunks::<128>()", "blocks.as_chunks::<64>()"),
    (GENERIC, "0x6c44198c4a475817", "0x6c44198c4a475816"),
    (CONTEXT, "0x6a09e667f3bcc908", "0x6a09e667f3bcc909"),
    (CONTEXT, "self.nblocks as u128", "self.nblocks as u64"),
    (CONTEXT, "bits.to_be_bytes()", "bits.to_le_bytes()"),
    (CONTEXT, "sha512_compress_blocks(&mut self.h, blocks)", "sha512_compress_blocks(&mut self.h, &[])"),
    (BLOCKWISE, "trailing.len()].copy_from_slice", "self.used].copy_from_slice"),
    (BLOCKWISE, "self.used += take", "self.used = take"),
    (BLOCKWISE, "if required > space", "if required >= space"),
    (BLOCKWISE, "delim[0] = 0x80", "delim[0] = 0x40"),
    (BLOCKWISE, "Self::One(one) => &one[..]", "Self::One(one) => &one[..64]"),
])
def test_graviola_compressor_and_context_drift(sha, src, file, old, new):
    # The preceding 256-bit hasher uses the same length-encoding call.
    if file == CONTEXT:
        before, start, body = src[file].partition("impl Sha512Context {")
        changed_file = before + start + changed(body, old, new)
    else:
        changed_file = changed(src[file], old, new)
    altered = {**src, file: changed_file}
    with pytest.raises(ValueError):
        if file in (CONTEXT, BLOCKWISE):
            sha.check_context(altered, (ROOT / sha.CONTEXT).read_text())
        else:
            sha.check_generic(altered, (ROOT / sha.GENERIC).read_text())


@pytest.mark.parametrize(("file", "old", "new"), [
    ("MANIFEST", 'ed25519-native = ["dep:graviola"]', "ed25519-native = []"),
    ("SIGNATURE", "!cfg!(debug_assertions)", "cfg!(debug_assertions)"),
    ("SIGNATURE", "native::verify_borrowed(key_payload, signature, message)",
     "native::verify_borrowed(key_payload, message, signature)"),
    ("NATIVE", "public_key::validate(bytes)", "public_key::validate(key)"),
    ("NATIVE", "sig[..32]", "sig[32..]"),
    ("NATIVE", "key.verify(sig, message)", "key.verify(message, sig)"),
    ("graviola/low/aarch64/cpu.rs", '&& have_cpu_feature!("sha2")', '&& have_cpu_feature!("sha3")'),
    ("graviola/high/ed25519.rs", "self.0.verify(", "self.0.verify_any("),
    ("graviola/mid/ed25519.rs", "ed25519_digest(r_sig, &self.bytes, msg)",
     "ed25519_digest(&self.bytes, r_sig, msg)"),
    ("graviola/mid/ed25519.rs", "h.update(x2);", "h.update(x1);"),
    ("graviola/mid/ed25519.rs", "if r_sig == r.0", "if r_sig != r.0"),
])
def test_native_call_path_drift(sha, src, file, old, new):
    inputs = {name: (ROOT / getattr(sha, name)).read_text()
              for name in ("MANIFEST", "SIGNATURE", "NATIVE")}
    if file in inputs:
        inputs[file] = changed(inputs[file], old, new)
    else:
        src = {**src, file: changed(src[file], old, new)}
    with pytest.raises(ValueError):
        sha.check_native(src, inputs["MANIFEST"], inputs["SIGNATURE"], inputs["NATIVE"])
