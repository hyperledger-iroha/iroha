#!/usr/bin/env python3
"""Check the Rust SHA-512 programs used by FASTPQ's single-signature model.

Read-only, Python 3.11+. Run with --check after fetching the workspace crates.
The default CARGO_HOME is ~/.cargo. For offline use, --crate and --source
select the sha2 archive and source directory. Place the corresponding digest,
block-buffer and graviola archives and source directories beside those paths.
The check covers the little-endian aarch64 Graviola branch and both outcomes
of RustCrypto's SHA-3 feature query. Instruction semantics and compiler
lowering are separate obligations.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import os
from pathlib import Path
import re
import tarfile
import tomllib


ROOT = Path(__file__).resolve().parents[2]
SIGNATURE = "crates/iroha_crypto/src/signature/ed25519.rs"
NATIVE = "crates/iroha_crypto/src/signature/ed25519/native.rs"
MANIFEST = "crates/iroha_crypto/Cargo.toml"
MODEL = "formal/lean/tools/FastpqSignatureInput.lean"
ARM = "formal/lean/tools/FastpqShaArm.lean"
SOFT = "formal/lean/tools/FastpqShaSoft.lean"
BLOCK = "formal/lean/tools/FastpqShaBlock.lean"
ENGINE = "formal/lean/tools/FastpqShaEngine.lean"
GENERIC = "formal/lean/tools/FastpqShaGraviola.lean"
CONTEXT = "formal/lean/tools/FastpqShaContext.lean"
CHAIN = {
    "sha2 0.11.1": "47d7069beb7d6ac7b9acd1039986e73443f24234f41074da099d6f994ac9ad19",
    "digest 0.11.3": "f1dd6dbb5841937940781866fa1281a1ff7bd3bf827091440879f9994983d5c2",
    "block-buffer 0.12.1": "d2f6c7dbe95a6ed67ad9f18e57daf93a2f034c524b99fd2b76d18fdfeb6660aa",
    "graviola 0.4.5": "bc0377ccc5ef095424121430046e475cf06658e23475b1af526655cfad0b86b2",
}


def check_lock(lock: str) -> None:
    """Follow the selected dependency edges, including the version disambiguators."""
    packages = tomllib.loads(lock)["package"]
    (crypto,) = [p for p in packages if p["name"] == "iroha_crypto"]
    owners = {"sha2": crypto, "graviola": crypto}
    for edge, checksum in CHAIN.items():
        name, version = edge.split()
        owner = owners[name]
        selected = name if name == "graviola" else edge
        deps = [d for d in owner["dependencies"] if d.split()[0] == name]
        if deps != [selected]:
            raise ValueError(f"expected {owner['name']} to depend on {edge}, found {deps}")
        (pkg,) = [p for p in packages if p["name"] == name
                  and (name == "graviola" or p["version"] == version)]
        if (pkg["source"] != "registry+https://github.com/rust-lang/crates.io-index"
                or pkg["version"] != version or pkg["checksum"] != checksum):
            raise ValueError(f"unreviewed Cargo.lock entry for {edge}")
        if name == "sha2":
            owners["digest"] = pkg
        if name == "digest":
            owners["block-buffer"] = pkg


def cargo_pair() -> tuple[Path, Path]:
    registry = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry"
    candidates = sorted((registry / "cache").glob("*/sha2-0.11.1.crate"))
    if not candidates:
        raise FileNotFoundError(f"missing sha2-0.11.1.crate in {registry}/cache")
    if len(candidates) != 1:
        raise ValueError("multiple sha2-0.11.1 archives, select --crate and --source explicitly")
    path = candidates[0]
    return path, registry / "src" / path.parent.name / path.stem


def sources(crate: Path, source: Path) -> dict[str, str]:
    """Compare installed files against the reviewed archives before parsing Rust."""
    result = {}
    for edge, checksum in CHAIN.items():
        name, version = edge.split()
        package = f"{name}-{version}"
        path = crate if name == "sha2" else crate.with_name(package + ".crate")
        base = source if name == "sha2" else source.with_name(package)
        data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() != checksum:
            raise ValueError(f"{package} archive differs from the reviewed Cargo.lock")
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
            installed = {p.relative_to(base).as_posix() for p in base.rglob("*")
                         if p.is_file() and p != base / ".cargo-ok"}
            for member in archive:
                if not member.isfile():
                    continue
                rel = member.name.removeprefix(package + "/")
                if rel not in installed:
                    raise ValueError(f"missing or duplicate {member.name}")
                installed.remove(rel)
                content = archive.extractfile(member).read()
                if content != (base / rel).read_bytes():
                    raise ValueError(f"installed {member.name} differs from the archive")
                if rel.startswith("src/") and rel.endswith(".rs"):
                    result[f"{name}/{rel[4:]}"] = content.decode()
            if installed:
                raise ValueError(f"unexpected files in {package}: {sorted(installed)}")
    return result


def tokens(text: str) -> list[str]:
    """Tokenize the reviewed Rust fragments, retaining strings, punctuation and order."""
    return [t for t in re.findall(r'//[^\n]*|"(?:[^"\\]|\\.)*"|\w+|::|\.\.|=>|->|>>|\S', text)
            if not t.startswith("//")]


def exact(label: str, source: str, expected: str) -> None:
    got, want = tokens(source), tokens(expected)
    if got != want:
        i = next((i for i, (g, w) in enumerate(zip(got, want)) if g != w),
                 min(len(got), len(want)))
        raise ValueError(f"{label} token {i}: expected {want[i:i+6]}, got {got[i:i+6]}")


def require(label: str, source: str, *parts: str) -> None:
    """Require each selected instruction sequence exactly once in its locked file."""
    stream = " " + " ".join(tokens(source)) + " "
    for part in parts:
        if stream.count(" " + " ".join(tokens(part)) + " ") != 1:
            raise ValueError(f"{label}: missing or ambiguous {part.strip()[:60]!r}")


def definition(module: str, name: str, body: str) -> None:
    """Match an entire Lean definition body, including every continuation line."""
    (actual,) = re.findall(rf"^def {name} [^\n]*? :=([^\n]*(?:\n [^\n]*)*)", module, re.M)
    if "//" in actual:
        raise ValueError(f"unsupported Lean token in {name}")
    exact(f"Lean {name}", actual, body)


def registers(index: int) -> list[str]:
    regs = ["ab", "cd", "ef", "gh"]
    return [regs[(j - index) % 4] for j in range(4)]


SU = (0, 1, 7, 4, 5)


def arm_pair(index: int) -> str:
    """Route a pair of rounds through its physical state and schedule registers."""
    a, c, e, g = registers(index)
    # For words i,i+1 the two cross-pair reads start at i-15 and i-7.
    w, nxt, last, x, y = [f"s{(index + j) % 8}" for j in SU]
    update = ""
    k = str(2 * index)
    if index >= 8:
        update = (f"{w} = vsha512su1q_u64(vsha512su0q_u64({w},{nxt}),"
                  f"{last},vextq_u64({x},{y},1));")
        k = "t" if index == 8 else f"t + {2 * (index - 8)}"
    init = "let mut " if index == 0 else ""
    return update + f"""
        {init}initial_sum = vaddq_u64({w}, rk({k}));
        {init}sum = vaddq_u64(vextq_u64(initial_sum, initial_sum, 1), {g});
        {init}intermed = vsha512hq_u64(sum, vextq_u64({e},{g},1), vextq_u64({c},{e},1));
        {g} = vsha512h2q_u64(intermed, {c}, {a});
        {c} = vaddq_u64({c}, intermed);
    """


def check_arm(source: str, module: str) -> None:
    """Check the eight initial pairs and the four passes over the same emitted loop."""
    regs = registers(0)
    exact("aarch64_sha3", source, """
        use core::arch::aarch64::*;
        #[cfg(not(target_arch = "aarch64"))]
        compile_error!("aarch64-sha3 backend can be used only on aarch64 target arches");
        #[target_feature(enable = "sha3")]
        pub(super) fn compress(state: &mut [u64;8], blocks: &[[u8;128]]) {
            let [mut ab, mut cd, mut ef, mut gh] = load_state(state);
            for block in blocks {
    """ + "".join(f"let {r}_orig = {r};" for r in regs)
        + "let [" + "".join(f"mut s{j}," for j in range(8)) + "] = load_block(block);"
        + "".join(arm_pair(i) for i in range(8))
        + "for t in (16..80).step_by(16) {"
        + "".join(arm_pair(i) for i in range(8, 16)) + "}"
        + "".join(f"{r} = vaddq_u64({r}, {r}_orig);" for r in regs) + """
            }
            store_state(state, [ab,cd,ef,gh]);
        }
        #[inline] #[target_feature(enable = "neon")]
        fn rk(i: usize) -> uint64x2_t {
            let chunk = &crate::consts::K64[i..][..2];
            unsafe { vld1q_u64(chunk.as_ptr()) }
        }
        #[inline] #[target_feature(enable = "neon")]
        fn load_block(block: &[u8;128]) -> [uint64x2_t;8] {
            core::array::from_fn(|i| {
                let chunk = &block[16*i..][..16];
                let b = unsafe { vld1q_u8(chunk.as_ptr()) };
                vreinterpretq_u64_u8(vrev64q_u8(b))
            })
        }
        #[inline] #[target_feature(enable = "neon")]
        fn load_state(state: &[u64;8]) -> [uint64x2_t;4] {
            core::array::from_fn(|i| {
                let chunk = &state[2*i..][..2];
                unsafe { vld1q_u64(chunk.as_ptr()) }
            })
        }
        #[inline] #[target_feature(enable = "neon")]
        fn store_state(state_dst: &mut [u64;8], state: [uint64x2_t;4]) {
            for i in 0..4 {
                let chunk = &mut state_dst[2*i..][..2];
                unsafe { vst1q_u64(chunk.as_mut_ptr(), state[i]) };
            }
        }
    """)
    phases = ["match p with"]
    for i in range(4):
        a, c, e, g = registers(i)
        phases.append(f"| .p{i} => let u := mix r.{a} r.{c} r.{e} r.{g} k w"
                      f" {{r with {g} := u.1, {c} := u.2}}")
    definition(module, "issue", " ".join(phases))
    definition(module, "vadd", "(a.1+b.1,a.2+b.2)")
    definition(module, "ext1", "(a.2,b.1)")
    require("ARM phase", module, "def successor : Phase → Phase " + " ".join(
        f"| .p{i} => .p{(i+1)%4}" for i in range(4)))
    definition(module, "mix", """
        let initial := vadd w k
        let sum := vadd (ext1 initial initial) gh
        let intermed := sha512h sum (ext1 ef gh) (ext1 cd ef)
        (sha512h2 intermed cd ab, vadd cd intermed)
    """)
    definition(module, "load", "⟨" + ",".join(f"(s.{x},s.{y})" for x, y in regs) + "⟩")
    definition(module, "store", "⟨" + ",".join(f"r.{r}.1,r.{r}.2" for r in regs) + "⟩")
    definition(module, "feed", "⟨" + ",".join(f"vadd r.{r} orig.{r}" for r in regs) + "⟩")
    require("ARM update", module, "def update (s0 s1 s7 s4 s5 : Pair) : Pair :=")
    definition(module, "update", "su1 (su0 s0 s1) s7 (ext1 s4 s5)")
    definition(module, "next", "update (pairAt w i)" + "".join(
        f" (pairAt w (i+{2*j}))" for j in SU[1:]))
    require("Lean ARM ring", module, """
        structure Ring where read : Fin 8 → Pair
        instance : CoeFun Ring (fun _ => Fin 8 → Pair) := ⟨Ring.read⟩
    """)
    definition(module, "slots", "⟨fun j => pairAt w (2 * (j-head).val)⟩")
    reads = " ".join(f"(r (head+{j}))" for j in SU[1:])
    definition(module, "commit", "let q := update (r head) " + reads +
               " ⟨fun j => if j = head then q else r j⟩")


def soft_ops(lean: bool, *, graviola: bool = False) -> tuple[str, str]:
    """Render one ordered assignment list in the two expression grammars."""
    def var(x):
        return "s." + x if lean and x in "abcdefgh" else x

    def add(x, *ys):
        out = x
        for y in ys:
            if lean:
                if out.startswith("wrappingAdd"):
                    out = f"({out})"
                out = f"wrappingAdd {out} {y}"
            else:
                out += f".wrapping_add({y})"
        return out

    def sigma(x, p, q, r, small=False):
        xs = []
        for n in (p, q, r):
            if small and n == r:
                xs.append(f"({x} >>> {n})" if lean else f"({x} >> {n})")
            elif lean:
                xs.append(f"rotateRight {x} {n}")
            else:
                term = f"{x}.rotate_right({n})"
                xs.append(f"({term})" if small else term)
        return xor.join(xs)

    def let(name, value):
        if lean:
            return f"let {name} := {value} "
        prefix = "" if name in "abcdefgh" else "let "
        return f"{prefix}{name} = {value};"

    def slot(offset, *, argument=False):
        counter = "t" if graviola else "i"
        index = f"({counter} - {offset})" if offset else counter
        if not lean:
            return ("w" if graviola else "block") + f"[{index}%16]"
        slot_name = "ShaSoft.slot" if graviola else "slot"
        expr = f"b ({slot_name} {index})"
        return f"({expr})" if argument else expr

    def call(name, *args):
        if lean:
            return f"({name} {' '.join(args)})"
        return f"{name.upper()}!({','.join(args)})"

    xor, mask, inv = (" ^^^ ", " &&& ", "~~~") if lean else (" ^ ", " & ", "!")
    a, b, c, d, e, f, g, h = map(var, "abcdefgh")
    choose = f"({e}{mask}{f}){xor}(({inv}{e}){mask}{g})"
    maj = xor.join(f"({x}{mask}{y})" for x, y in ((a, b), (a, c), (b, c)))
    key = "k" if lean else "rk(i)"
    if graviola:
        word = "w" if lean else "w_t"
        key = "k" if lean else "K[t]"
        hi = add(h, call("bsig1", e), call("ch", e, f, g), key, word)
        lo = add(call("bsig0", a), call("maj", a, b, c))
        first = [("t1", hi), ("t2", lo)]
    else:
        first = [
            ("s1", sigma(e, 14, 18, 41)), ("ch", choose), ("t1", add("s1", "ch", key, "w", h)),
            ("s0", sigma(a, 28, 34, 39)), ("maj", maj), ("t2", add("s0", "maj")),
        ]
    round_body = "".join(let(name, value) for name, value in [
        *first,
        ("h", g), ("g", f), ("f", e), ("e", add(d, "t1")),
        ("d", c), ("c", b), ("b", a), ("a", add("t1", "t2")),
    ])
    if graviola:
        if lean:
            saved = (let("s1", "ssig1 " + slot(2, argument=True)) + let("w7", slot(7))
                     + let("s0", "ssig0 " + slot(15, argument=True)) + let("w16", slot(16))
                     + add("s1", "w7", "s0", "w16"))
        else:
            saved = add(call("ssig1", slot(2)), slot(7), call("ssig0", slot(15)), slot(16))
        return saved, round_body
    saved = add(slot(0, argument=True), "s0", slot(7, argument=True), "s1")
    schedule = (let("w15", slot(15))
                + let("s0", sigma("w15", 1, 8, 7, small=True))
                + let("w2", slot(2))
                + let("s1", sigma("w2", 19, 61, 6, small=True))
                + (saved if lean else f"{slot(0)} = {saved}; {slot(0)}"))
    return schedule, round_body


def stores() -> str:
    return "".join(f"state[{i}] = state[{i}].wrapping_add({r});"
                   for i, r in enumerate("abcdefgh"))


def check_soft(source: str, module: str) -> None:
    """Consume the complete macro, indexed schedule, round and feed-forward stores."""
    schedule, step = soft_ops(lean=False)
    exact("soft/unroll", source, """
        use crate::consts::K64;
        #[rustfmt::skip] macro_rules! repeat80 {
            ($i:ident, $b:block) => {
    """ + "".join(f"let $i = {i}; $b;" for i in range(80)) + """
            };
        }
        fn rk(i:usize) -> u64 {
            unsafe { let p = K64.as_ptr().add(i); core::ptr::read_volatile(p) }
        }
        fn compress_block(state: &mut [u64;8], block: &[u8;128]) {
            let mut block = super::to_u64s(block);
            let [mut a,mut b,mut c,mut d,mut e,mut f,mut g,mut h] = *state;
            repeat80!(i,{
                let w = if i < 16 { block[i] } else {
    """ + schedule + "};" + step + """
            });
    """ + stores() + """
        }
        pub(in super::super) fn compress(state: &mut [u64;8], blocks: &[[u8;128]]) {
            for block in blocks { compress_block(state,block); }
        }
    """)
    schedule, step = soft_ops(lean=True)
    definition(module, "next", schedule)
    definition(module, "step", step + "⟨a,b,c,d,e,f,g,h⟩")
    definition(module, "slot", "⟨i%16,Nat.mod_lt _ (by decide)⟩")
    definition(module, "load", "fun p => ws[p.val]!")
    definition(module, "save", "fun p => if p = slot i then w else b p")
    definition(module, "rotateRight", "UInt64.ofBitVec (x.toBitVec.rotateRight n)")
    definition(module, "wrappingAdd", "UInt64.ofBitVec (x.toBitVec + y.toBitVec)")
    definition(module, "tick", """
        if small : i < 16 then ⟨m.block,step m.state k (m.block ⟨i,small⟩)⟩
        else let block := save m.block i (next m.block i)
             ⟨block,step m.state k (block (slot i))⟩
    """)
    definition(module, "process", "(run ⟨load ws,s⟩ 0 ks).state")
    require("soft round loop", module, """
        def run (m : Machine) (i : Nat) : List UInt64 → Machine
          | [] => m | k :: ks => run (tick m i k) (i+1) ks
    """)
    definition(module, "rounds", "process Sha.iv (Sha.initial raw) Sha.constants")
    definition(module, "feedForward", "[" + ",".join(
        f"wrappingAdd s.{r} t.{r}" for r in "abcdefgh") + "]")
    definition(module, "block", "(feedForward Sha.iv (process Sha.iv words Sha.constants))"
               ".flatMap fun w => (writeLE 8 w.toNat).reverse")


def check_dispatch(src: dict[str, str], module: str) -> None:
    """Lock the two exits of the default little-endian aarch64 path."""
    require("sha512 dispatch", src["sha2/sha512.rs"], """
        } else if #[cfg(target_arch = "aarch64")] {
            mod aarch64_sha3; cpufeatures::new!(sha3_hwcap, "sha3");
        }
    """, """
        } else if #[cfg(target_arch = "aarch64")] {
            if sha3_hwcap::get() {
                return unsafe { aarch64_sha3::compress(state, blocks) };
            }
        } }
        soft::compress(state, blocks);
        } } }
        pub fn compress512(state: &mut [u64;8], blocks: &[[u8;128]]) { compress(state, blocks) }
    """)
    exact("soft dispatch", src["sha2/sha512/soft.rs"], """
        cfg_if::cfg_if! {
            if #[cfg(sha2_backend_soft = "compact")] {
                mod compact; pub(super) use compact::compress;
            } else {
                mod unroll; pub(super) use unroll::compress;
            }
        }
        #[inline(always)]
        fn to_u64s(block: &[u8;128]) -> [u64;16] {
            core::array::from_fn(|i| {
                let chunk = block[8*i..][..8].try_into().unwrap();
                u64::from_be_bytes(chunk)
            })
        }
    """)
    require("initial rounds", module, """
        def first (p : Phase) (r : Regs) : List UInt64 → List UInt64 → Option Regs
          | [],[] => some r
          | a::b::ks,x::y::ws => first (successor p) (issue p r (a,b) (x,y)) ks ws
          | _,_ => none
    """)
    require("scheduled rounds", module, """
        def later (p : Phase) (r : Regs) (head : Fin 8) (msg : Ring) : List UInt64 → Option Regs
          | [] => some r
          | [_] => none
          | a::b::ks =>
            let new := commit head msg
            later (successor p) (issue p r (a,b) (new head)) (head+1) new ks
    """)
    definition(module, "process", """
        do let r ← first .p0 (ShaArm.load s) (ks.take 16) w.toList
           later .p0 r 0 (slots 0 w) (ks.drop 16)
    """)
    definition(module, "arm", """
        do let r ← process Sha.iv w Sha.constants
           let out := ShaArm.store (feed r (ShaArm.load Sha.iv))
           return (words out).flatMap fun x => (writeLE 8 x.toNat).reverse
    """)
    definition(module, "compress", """
        let w := (ShaBlock.words block).toArray
        if sha3 then arm w else some (ShaSoft.block w)
    """)
    definition(module, "hash", "do let (block, _) ← ShaBlock.run chunks compress sha3 block")


def check_padding(src: dict[str, str], module: str) -> None:
    """Select each call from chain_update through the single eager padding block."""
    require("Sha512 wrapper", src["sha2/lib.rs"],
            "pub struct Sha512(CtOutWrapper<block_api::Sha512VarCore, U64>);")
    require("Digest", src["digest/digest.rs"], """
        fn chain_update(mut self, data: impl AsRef<[u8]>) -> Self {
            Update::update(&mut self, data.as_ref()); self
        }
        #[inline] fn finalize(self) -> Output<Self> { FixedOutput::finalize_fixed(self) }
    """)
    require("FixedOutput", src["digest/lib.rs"], """
        fn finalize_fixed(self) -> Output<Self> {
            let mut out = Default::default(); self.finalize_into(&mut out); out
        }
    """)
    require("buffer_fixed", src["digest/buffer_macros/fixed.rs"], """
        fn update(&mut self, data: &[u8]) {
            let Self {core,buffer} = self;
            buffer.digest_blocks(data, |blocks| {
                $crate::block_api::UpdateCore::update_blocks(core,blocks)
            });
        }
    """, """
        fn finalize_into(mut self, out: &mut $crate::Output<Self>) {
            let Self {core,buffer} = &mut self;
            $crate::block_api::FixedOutputCore::finalize_fixed_core(core,buffer,out);
        }
    """)
    require("CtOutWrapper", src["digest/block_api/ct_variable.rs"],
            "inner: T::new(OutSize::USIZE).unwrap(),",
            "self.inner.finalize_variable_core(buffer, &mut full_res);",
            "TruncSide::Left => out.copy_from_slice(&full_res[..n]),")
    require("Sha512VarCore", src["sha2/block_api.rs"],
            "impl BlockSizeUser for Sha512VarCore { type BlockSize = U128; }",
            "impl BufferKindUser for Sha512VarCore { type BufferKind = Eager; }",
            "impl OutputSizeUser for Sha512VarCore { type OutputSize = U64; }",
            "64 => consts::H512_512, _ => return Err(InvalidOutputSize), }; let block_len = 0;",
            """
            let bs = Self::BlockSize::U64 as u128;
            let bit_len = 8 * (buffer.get_pos() as u128 + bs * self.block_len);
            buffer.len128_padding_be(bit_len, |b| compress512(&mut self.state, &[b.0]));
            let (chunks, tail) = out.as_chunks_mut();
            assert!(tail.is_empty());
            for (chunk,val) in chunks.iter_mut().zip(self.state.iter()) {
                *chunk = val.to_be_bytes();
            }
            """)
    require("Eager", src["block-buffer/sealed.rs"],
            "let last_byte_ptr = buf_ptr.add(N::USIZE - 1); ptr::read(last_byte_ptr)",
            "let last_byte_ptr = buf_ptr.add(N::USIZE - 1); ptr::write(last_byte_ptr, val as u8);",
            "fn invariant(pos:usize,block_size:usize) -> bool {pos < block_size}")
    require("BlockBuffer", src["block-buffer/lib.rs"],
            "K::set_pos(&mut buffer, &mut pos, 0); Self {buffer,pos}",
            "fn drop(&mut self) { self.0.reset(); }", """
            let pos = self.get_pos(); let rem = self.size() - pos; let n = input.len();
            if K::invariant(n,rem) {
                unsafe {
                    let buf_ptr = self.buffer.as_mut_ptr().cast::<u8>().add(pos);
                    ptr::copy_nonoverlapping(input.as_ptr(),buf_ptr,input.len());
                    self.set_pos_unchecked(pos+input.len());
                }
                return;
            }
            """, """
            pub fn len128_padding_be(&mut self, data_len: u128, compress: impl FnMut(&Array<u8,BS>)) {
                self.digest_pad(0x80, &data_len.to_be_bytes(), compress);
            }
            """, """
            let pos = self.get_pos(); let size = self.size();
            let pad_len = size - pos - 1;
            let suffix_dst_pos = size.checked_sub(suffix.len())
                .expect("suffix must be smaller than buffer block size");
            let g = ResetGuard(self);
            let buf = unsafe {
                let p: *mut u8 = g.0.buffer.as_mut_ptr().cast::<u8>().add(pos);
                ptr::write(p,delim); ptr::write_bytes(p.add(1),0,pad_len);
                g.0.buffer.assume_init_mut()
            };
            if pad_len < suffix.len() { compress(buf); buf.fill(0); }
            buf[suffix_dst_pos..].copy_from_slice(suffix);
            compress(buf);
            """)
    definition(module, "empty", "⟨List.replicate 127 none, 0⟩")
    definition(module, "update", """
        let pos := b.last.toNat
        if chunk.length < 128 - pos then
            let n := pos + chunk.length
            some ⟨b.data.take pos ++ chunk.map some ++ b.data.drop n, n.toUInt8⟩
        else none
    """)
    definition(module, "padded", """
        let n := b.last.toNat
        let suffix := (writeLE 16 (8 * (n + 128 * 0))).reverse
        let zeroed := b.data.take n ++ [some 128] ++ List.replicate (128-n-1) (some 0)
        zeroed.take (128 - suffix.length) ++ suffix.map some
    """)
    definition(module, "reset", "⟨block.take 127,0⟩")
    definition(module, "finish", """
        do guard (128-b.last.toNat-1 ≥ 16)
           let cells := padded b
           let block ← cells.mapM id
           return (block,reset cells)
    """)
    definition(module, "word", "(little bs.reverse).toUInt64")
    definition(module, "load", "let chunk := (block.drop (16*i)).take 16"
               " [word (chunk.take 8),word (chunk.drop 8)]")


def table(consts: str, name: str, width: int) -> list[str]:
    (part,) = re.findall(rf"const {name}: [^\n]* = \[([^\]]*)\];", consts)
    values = [x.strip() for x in part.rstrip().removesuffix(",").split(",")]
    if len(values) != width or not all(re.fullmatch("0x[0-9a-f]{16}", x) for x in values):
        raise ValueError(f"expected {width} 64-bit entries in {name}")
    return values


def check_transcript(rust: str, model: str, consts: str) -> None:
    """Compare the live equation_terms transcript, IV and ordered round constants."""
    _, rest = rust.split("impl ValidatedPublicPoint<'_> {")
    terms, _ = rest.split("    fn verify_equation<")
    exact("equation_terms", terms, """
        fn equation_terms(&self, message: &[u8], signature: &Signature,)
            -> Result<EquationTerms, Error> {
            use curve25519_dalek::{scalar::Scalar,traits::Identity};
            use sha2::Sha512;
            if signature.r_bytes() == CompressedEdwardsY::identity().as_bytes() {
                return Err(Error::BadSignature);
            }
            let scalar = Option::<Scalar>::from(Scalar::from_canonical_bytes(*signature.s_bytes()))
                .ok_or(Error::BadSignature)?;
            let digest: [u8;64] = Sha512::new().chain_update(signature.r_bytes())
                .chain_update(self.bytes).chain_update(message).finalize().into();
            let challenge = Scalar::from_bytes_mod_order_wide(&digest);
            Ok(EquationTerms {challenge,scalar,#[cfg(feature="ecc-batch")] digest,})
        }
    """)
    require("uncached direct call", rust, """
        let key = public_key::parse(key_payload).map_err(UncachedRejection::Key)?;
        let parsed = Signature::try_from(signature).map_err(|_| UncachedRejection::Signature)?;
        key.verify_equation::<false,false>(message, &parsed)
            .map_err(|_| UncachedRejection::Signature)
    """, """
        } = self.equation_terms(message,signature)?;
        let matches = if REUSE_KEY {
            comb::matches(self.bytes,&self.point,&challenge,&scalar,signature.r_bytes(),)
        } else {
            comb::matches_direct(&self.point,&challenge,&scalar,signature.r_bytes())
        };
    """)
    definition(model, "transcript", "r ++ key ++ msg.toList")
    definition(model, "challenge", "little (Sha.digest (transcript key msg r))%order")
    definition(model, "pad", "raw ++ [128] ++ List.replicate 29 0 ++ [3,0]")
    definition(model, "initial", "((List.range 16).map fun i => "
               "(little (((pad raw).drop (8*i)).take 8).reverse).toUInt64).toArray")
    for symbol, width, name, brackets in (
        ("H512_512", 8, "iv", "⟨⟩"),
        ("K64", 80, "constants", "[]"),
    ):
        values = table(consts, symbol, width)
        definition(model, name, brackets[0] + ",".join(values) + brackets[1])


def check_generic(src: dict[str, str], module: str) -> None:
    """Graviola on aarch64 uses its generic 16-word rolling SHA-512 program."""
    _, arm = src["graviola/low/mod.rs"].split('} else if #[cfg(target_arch = "aarch64")] {')
    require("Graviola ARM dispatch", arm.split("} else {")[0],
            "pub(crate) use aarch64::cpu::is_cpu_supported;",
            "pub(crate) use generic::sha512::sha512_compress_blocks;")
    macros = """
        macro_rules! CH { ($x:expr,$y:expr,$z:expr) => { ($x & $y) ^ (!$x & $z) }; }
        macro_rules! MAJ { ($x:expr,$y:expr,$z:expr) => { ($x & $y) ^ ($x & $z) ^ ($y & $z) }; }
    """
    definition(module, "ch", "(x &&& y) ^^^ ((~~~x) &&& z)")
    definition(module, "maj", "(x &&& y) ^^^ (x &&& z) ^^^ (y &&& z)")
    for name, p, q, r in (("BSIG0", 28, 34, 39), ("BSIG1", 14, 18, 41),
                          ("SSIG0", 1, 8, 7), ("SSIG1", 19, 61, 6)):
        small = name.startswith("S")
        right = f"($x >> {r})" if small else f"$x.rotate_right({r})"
        macros += (f"macro_rules! {name} {{ ($x:expr) => {{ "
                   f"$x.rotate_right({p}) ^ $x.rotate_right({q}) ^ {right} }}; }}")
        term = f"(x >>> {r})" if small else f"rotateRight x {r}"
        definition(module, name.lower(), f"rotateRight x {p} ^^^ rotateRight x {q} ^^^ {term}")
    schedule, step = soft_ops(lean=False, graviola=True)
    loads = "".join(f"let mut {r} = state[{i}];" for i, r in enumerate("abcdefgh"))
    constants = table(src["sha2/consts.rs"], "K64", 80)
    exact("Graviola compression", src["graviola/low/generic/sha512.rs"], macros + """
        fn sha512_compress_block(state:&mut [u64;8], block:&[u8]) {
    """ + loads + """
            let mut w:[u64;16] = [0;16];
            for t in 0..80 {
                let w_t = if t < 16 {
                    let w_t = u64::from_be_bytes(block[t*8..(t+1)*8].try_into().unwrap());
                    w[t] = w_t; w_t
                } else {
                    let w_t = """ + schedule + "; w[t%16] = w_t; w_t };" + step + "}" + stores() + """
        }
        pub(crate) fn sha512_compress_blocks(state:&mut [u64;8], blocks:&[u8]) {
            debug_assert!(blocks.len().is_multiple_of(128));
            let (chunks, _) = blocks.as_chunks::<128>();
            for block in chunks { sha512_compress_block(state,block); }
        }
        static K:[u64;80] = [""" + ",".join(constants) + ",];")
    schedule, step = soft_ops(lean=True, graviola=True)
    definition(module, "chunk", "(bytes.take ((t.val+1)*8)).drop (t.val*8)")
    definition(module, "read", "fun t => (little (chunk bytes t).reverse).toUInt64")
    definition(module, "next", schedule)
    definition(module, "step", step + "⟨a,b,c,d,e,f,g,h⟩")
    definition(module, "tick", """
        let w := if h : t < 16 then input ⟨t,h⟩ else next m.block t
        ⟨ShaSoft.save m.block t w,step m.state k w⟩
    """)
    definition(module, "process", "(run input ⟨fun _ => 0,s⟩ 0 ks).state")
    definition(module, "compress", "ShaSoft.feedForward s (process s input ks)")
    definition(module, "finish",
               "(compress Sha.iv input Sha.constants).flatMap fun w => (writeLE 8 w.toNat).reverse")


def check_context(src: dict[str, str], module: str) -> None:
    """Check Graviola's separate cursor, block counter and one-block finishing path."""
    iv = table(src["sha2/consts.rs"], "H512_512", 8)
    _, body = src["graviola/mid/sha2.rs"].split("impl Sha512Context {")
    body, _ = body.split("#[cfg(test)]", 1)
    exact("Sha512Context", body, """
        pub const fn new() -> Self {
            Self { h: [""" + ",".join(iv) + """,], blockwise:Blockwise::new(), nblocks:0, }
        }
        pub fn update(&mut self, bytes:&[u8]) {
            if self.blockwise.used() == 0 && bytes.len().is_multiple_of(Self::BLOCK_SZ) {
                self.update_blocks(bytes);
                return;
            }
            let bytes = self.blockwise.add_leading(bytes);
            if let Some(block) = self.blockwise.take() { self.update_blocks(&block); }
            let (whole_blocks,remainder) = {
                let whole_len = bytes.len() - (bytes.len() & (Self::BLOCK_SZ - 1));
                (&bytes[..whole_len], &bytes[whole_len..])
            };
            self.update_blocks(whole_blocks);
            self.blockwise.add_trailing(remainder);
        }
        pub fn finish(mut self) -> [u8;Self::OUTPUT_SZ] {
            let bits = (self.nblocks as u128) * (Self::BLOCK_SZ as u128 * 8)
                + (self.blockwise.used() as u128 * 8);
            let last_blocks = self.blockwise.md_pad_with_length(&bits.to_be_bytes());
            self.update_blocks(last_blocks.as_ref());
            let mut r = [0u8;Self::OUTPUT_SZ];
            let (chunks,_) = r.as_chunks_mut::<8>();
            for (out,state) in chunks.iter_mut().zip(self.h.iter()) {
                out.copy_from_slice(&state.to_be_bytes());
            }
            r
        }
        fn update_blocks(&mut self, blocks:&[u8]) {
            debug_assert!(blocks.len().is_multiple_of(Self::BLOCK_SZ));
            if !blocks.is_empty() {
                crate::low::sha512_compress_blocks(&mut self.h,blocks);
                self.nblocks = self.nblocks.saturating_add((blocks.len()/Self::BLOCK_SZ) as u64);
            }
        }
        pub const BLOCK_SZ:usize=128;
        pub const OUTPUT_SZ:usize=64;
        }
    """)
    require("Blockwise", src["graviola/low/generic/blockwise.rs"],
            "Self {buffer:[0u8;N],used:0,}", "fn used(&self) -> usize {self.used}", """
        pub(crate) fn add_leading<'a>(&mut self, bytes:&'a [u8]) -> &'a [u8] {
            if self.used == 0 { return bytes; }
            let space = N - self.used;
            let take = core::cmp::min(bytes.len(),space);
            let (taken,returned) = bytes.split_at(take);
            self.buffer[self.used..self.used+take].copy_from_slice(taken);
            self.used += take;
            returned
        }
        pub(crate) fn take(&mut self) -> Option<[u8;N]> {
            if self.used == N { self.used=0; Some(self.buffer) } else { None }
        }
    """, """
        pub(crate) fn add_trailing(&mut self, trailing:&[u8]) {
            self.buffer[..trailing.len()].copy_from_slice(trailing);
            self.used += trailing.len();
        }
        pub(crate) fn md_pad_with_length(&mut self,length_bits:&[u8]) -> FinalBlocks<N> {
            let space = N - self.used;
            let required = 1 + length_bits.len();
            if required > space {
    """, """
            } else {
                let (_used,trailer) = self.buffer.split_at_mut(self.used);
                let (padding,length) = trailer.split_at_mut(trailer.len()-length_bits.len());
                let (delim,zeroes) = padding.split_at_mut(1);
                delim[0]=0x80; zeroes.fill(0x00); length.copy_from_slice(length_bits);
                self.used=0;
                FinalBlocks::One(self.buffer)
            }
        }
    """, "Self::One(one) => &one[..],")
    definition(module, "empty", "⟨⟨List.replicate 128 0,0⟩,0,[]⟩")
    definition(module, "blocks", """
        if xs.isEmpty then c else
          let count := min (c.nblocks.toNat + xs.length / 128) (2^64-1)
          {c with nblocks := count.toUInt64, calls := c.calls ++ [xs]}
    """)
    definition(module, "leading", """
        if b.used = 0 then (b,xs) else
          let n := min xs.length (128 - b.used)
          let copy := b.buffer.take b.used ++ xs.take n ++ b.buffer.drop (b.used+n)
          (⟨copy,b.used+n⟩,xs.drop n)
    """)
    definition(module, "take", "if b.used=128 then ({b with used:=0},some b.buffer) else (b,none)")
    definition(module, "trailing", "⟨xs ++ b.buffer.drop xs.length,b.used+xs.length⟩")
    definition(module, "remainder", """
        let whole := xs.length - (xs.length &&& 127)
        let next := blocks c (xs.take whole)
        {next with block := trailing next.block (xs.drop whole)}
    """)
    definition(module, "update", """
        if c.block.used = 0 ∧ xs.length % 128 = 0 then blocks c xs else
          let (buf,rest) := leading c.block xs
          let (b,full) := take buf
          let c' := {c with block := b}
          remainder (match full with | some x => blocks c' x | none => c') rest
    """)
    definition(module, "bits", "c.nblocks.toNat * (128*8) + c.block.used*8")
    require("Graviola length guard", module,
            "let space := 128 - b.used if 1 + suffix.length > space then do",
            """
            else
                let trailer := b.buffer.drop b.used
                let padSize := trailer.length - suffix.length
                let out := b.buffer.take b.used ++ [128] ++ List.replicate (padSize-1) 0 ++ suffix
                some (⟨out,0⟩,out)
            """)
    definition(module, "finish", """
        do let (reset,last) ← mdPad c.block (writeLE 16 (bits c)).reverse
           return blocks {c with block := reset} last
    """)


def check_native(src: dict[str, str], manifest: str, rust: str, native: str) -> None:
    """Follow the release feature branch through both Graviola verification wrappers."""
    cargo = tomllib.loads(manifest)
    platforms = 'cfg(any(target_arch = "aarch64", target_arch = "x86_64"))'
    features = cargo["features"]
    dep = cargo["target"][platforms]["dependencies"]["graviola"]
    if (features["default"] != ["node-crypto"] or "consensus" not in features["node-crypto"]
            or "ed25519-native" not in features["consensus"]
            or features["ed25519-native"] != ["dep:graviola"]
            or dep != {"version": "0.4.5", "default-features": False, "optional": True}):
        raise ValueError("unreviewed native feature selection")
    require("native selection", rust, """
        pub(crate) fn verify_uncached_with_strict_key(
            message:&[u8], signature:&[u8], key_payload:&[u8],
        ) -> Result<(),UncachedRejection> {
            #[cfg(all(feature="ed25519-native",any(target_arch="aarch64",target_arch="x86_64")))]
            if !cfg!(debug_assertions) && native::available() {
                return native::verify_borrowed(key_payload,signature,message);
            }
            let key = public_key::parse(key_payload).map_err(UncachedRejection::Key)?;
    """)
    require("native admission", native,
            "use graviola::signing::eddsa::{Ed25519SigningKey,Ed25519VerifyingKey};", """
        pub(super) fn available() -> bool {
            #[cfg(target_arch="x86_64")]
            if !(std::is_x86_feature_detected!("bmi2") && std::is_x86_feature_detected!("adx")
                 && std::is_x86_feature_detected!("ssse3")) { return false; }
            graviola::util::is_cpu_supported()
        }
        pub(super) fn verify_borrowed(key:&[u8],signature:&[u8],message:&[u8],)
            -> Result<(), UncachedRejection> {
            use curve25519_dalek::{edwards::CompressedEdwardsY, traits::Identity};
            let bytes = public_key::array(key).map_err(UncachedRejection::Key)?;
            public_key::validate(bytes).map_err(UncachedRejection::Key)?;
            let sig:&[u8;64] = signature.try_into().map_err(|_| UncachedRejection::Signature)?;
            if sig[..32] == CompressedEdwardsY::identity().to_bytes() {
                return Err(UncachedRejection::Signature);
            }
            Ed25519VerifyingKey::from_bytes(bytes).and_then(|key| key.verify(sig,message))
                .map_err(|_| UncachedRejection::Signature)
        }
    """)
    require("CPU query", src["graviola/high/util.rs"],
            "pub fn is_cpu_supported() -> bool { crate::low::is_cpu_supported() }")
    require("CPU gate", src["graviola/low/aarch64/cpu.rs"], """
        pub(crate) fn is_cpu_supported() -> bool {
            have_cpu_feature!("neon") && have_cpu_feature!("aes")
                && have_cpu_feature!("pmull") && have_cpu_feature!("sha2")
        }
    """)
    require("Graviola public verification", src["graviola/high/ed25519.rs"], """
        pub fn from_bytes(bytes:&[u8]) -> Result<Self,Error> {
            let _entry = Entry::new_public();
            ed25519::VerifyingKey::from_bytes(bytes).map(Self)
        }
    """, """
        pub fn verify(&self,signature:&[u8],message:&[u8]) -> Result<(), Error> {
            let _entry = Entry::new_public();
            self.0.verify(signature.try_into().map_err(|_| Error::BadSignature)?, message,)
        }
    """)
    require("Graviola transcript", src["graviola/mid/ed25519.rs"], """
        EdwardsPoint::decompress_from(bytes).map(|point| Self {bytes:*bytes,point,})
        }
        pub(crate) fn verify(&self,sig:&[u8;64],msg:&[u8]) -> Result<(),Error> {
            let (r_sig,s) = sig.split_at(32);
            let s = s.try_into().unwrap();
            let s = Scalar::try_from_le_bytes(s).ok_or(Error::BadSignature)?;
            let k = {
                let k = ed25519_digest(r_sig, &self.bytes, msg);
                Scalar::reduce_from_le_bytes(&k)
            };
            let r = EdwardsPoint::scalarmuldouble(&k, &self.point.negate(), &s).compress();
            if r_sig == r.0 { Ok(()) } else { Err(Error::BadSignature) }
        }
    """, """
        fn ed25519_digest(x1:&[u8],x2:&[u8],x3:&[u8]) -> [u8;64] {
            let mut h = Sha512Context::new();
            h.update(x1); h.update(x2); h.update(x3);
            h.finish()
        }
    """)


def check(root: Path, crate: Path, source: Path) -> None:
    check_lock((root / "Cargo.lock").read_text())
    src = sources(crate, source)
    signature = (root / SIGNATURE).read_text()
    check_transcript(signature, (root / MODEL).read_text(), src["sha2/consts.rs"])
    check_padding(src, (root / BLOCK).read_text())
    check_dispatch(src, (root / ENGINE).read_text())
    check_arm(src["sha2/sha512/aarch64_sha3.rs"], (root / ARM).read_text())
    check_soft(src["sha2/sha512/soft/unroll.rs"], (root / SOFT).read_text())
    check_native(src, (root / MANIFEST).read_text(), signature, (root / NATIVE).read_text())
    check_context(src, (root / CONTEXT).read_text())
    check_generic(src, (root / GENERIC).read_text())


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", required=True, help="verify all inputs")
    parser.add_argument("--root", type=Path, default=ROOT, help="Iroha checkout containing Cargo.lock")
    parser.add_argument("--crate", type=Path, help="path to the locked sha2-0.11.1.crate")
    parser.add_argument("--source", type=Path, help="unpacked sha2-0.11.1 directory")
    args = parser.parse_args()
    try:
        crate, source = args.crate, args.source
        if crate is None or source is None:
            archive, installed = cargo_pair()
            crate, source = crate or archive, source or installed
        check(args.root, crate, source)
    except (OSError, ValueError, KeyError, tarfile.TarError) as error:
        parser.error(str(error))
    print("Checked four locked crates, R || A || M, both buffers, 8 IV and 80 K words, "
          "aarch64 dispatch, 40 SHA-512 pairs and 80 unrolled software rounds, "
          "and the 80-round Graviola path.")


if __name__ == "__main__":
    main()
