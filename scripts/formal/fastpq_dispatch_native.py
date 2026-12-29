#!/usr/bin/env python3
"""Compare the two arm64 Core adapter symbols and BR26 targets to Lean.

Use Python 3.11+ and --check to replay the retained records. To read the
original Mach-O member again, add --rlib FILE with the single-CGU iroha_core
archive from the pinned development build and an ar supporting BSD archives.
The offsets are in unlinked __text. The three consumer checks inspect local
branches only. They do not execute the policy or establish a Rust ABI.
"""

from __future__ import annotations

import argparse
from bisect import bisect_right
from dataclasses import dataclass
import hashlib
from pathlib import Path
import re
import struct

from fastpq_native import object_bytes, text_section

LEAN = Path(__file__).resolve().parents[2] / "formal/lean/tools/FastpqDispatchNative.lean"
ARCHIVE_SHA = "7de6bd516447baec2fe5c003df9dbb4afae7bdd3484d91bceae9996118a28f58"
OBJECT_SHA = "8d8bf484e79e484b3522d5ae74afd39ef2579962b1fad48155d2f1110bca626e"
EXECUTOR = "__RNvMsi_NtCsb32dOSuatMk_10iroha_core8executorNtB5_8Executor"


@dataclass(frozen=True)
class Window:
    """Symbol start and byte extent, then word-indexed samples and BR26 sites."""

    pc: int
    size: int
    words: tuple[tuple[int, tuple[int, ...]], ...]
    calls: tuple[tuple[int, str], ...]


SYMBOLS = {
    "direct": EXECUTOR + "19execute_instruction",
    "profile": EXECUTOR + "61execute_instruction_with_profile_and_contract_runtime_context",
    "policy": EXECUTOR + "39execute_instruction_with_policy_context",
    "context": ("__RNvMNtCs3bJEMBXHbwl_4core6optionINtB2_6OptionRNtNtCsb32dOSuatMk"
                "_10iroha_core8executor31ContractRuntimeExecutionContextE7is_someBM_"),
    "debit": ("__RINvMNtCs3bJEMBXHbwl_4core6optionINtB3_6OptionNtNtNtCsb32dOSuatMk"
              "_10iroha_core8executor11swap_output15SignedSwapDebitE11is_some_and"
              "NCNvMsi_BM_NtBM_8Executor27execute_initial_instructionsb_0EBO_"),
    "attachment": ("__RNvNtNtCsb32dOSuatMk_10iroha_core8executor17attachment_direct"
                   "28apply_authorized_instruction"),
    "x509": ("__RINvMs2_NtCs3bJEMBXHbwl_4core3anyDNtB6_3AnyEL_12downcast_refNtNtNtNtCsdi6w82ZXvHL"
             "_16iroha_data_model3isi7privacy12x509_request32SubmitPrivacyZkX509CertificateV1EB14_"),
    "initial": EXECUTOR + "27execute_initial_instruction",
    "borrowed": "__RNvNtNtCsb32dOSuatMk_10iroha_core14smartcontracts3isi28execute_borrowed_instruction",
}

# The adapters are complete. The remaining samples check option use at the
# policy entry, the Initial call sites and their native consumers.
RETAINED = {
    "direct": Window(0x869a35c, 32, (
        (0, (0xa9bf7bfd, 0x910003fd, 0x52800009, 0x12000124, 0xd2800005, 0x94000000,
             0xa8c17bfd, 0xd65f03c0)),
    ), ((5, "profile"),)),
    "profile": Window(0x86b527c, 48, (
        (0, (0xd10383ff, 0xa90d7bfd, 0x910343fd, 0x910023e6, 0xf90007ff, 0x9100a3e7,
             0x52800049, 0xf90017e9, 0x94000000, 0xa94d7bfd, 0x910383ff, 0xd65f03c0)),
    ), ((8, "policy"),)),
    "policy": Window(0x86b3c04, 532, (
        (11, (0xf9002be6, 0xf9002fe7, 0x39019fe4, 0x9101a3e0, 0xf90037e5, 0x381df3bf,
              0x52800028, 0x381df3a8, 0x94000000)),
    ), ((19, "context"),)),
    "context": Window(0x64c3a64, 24, (
        (0, (0xf9400008, 0xf1000108, 0x9a9f07e8, 0xf1000508, 0x1a9f17e0, 0xd65f03c0)),
    ), ()),
    "initial": Window(0x86a3fcc, 11252, (
        (2631, (0x94000000,)),
        (2752, (0x94000000,)),
    ), ((2631, "debit"), (2752, "attachment"))),
    "debit": Window(0x21d7dc, 184, (
        (8, (0xf9400008, 0xf1000908, 0x9a9f07e8, 0x37000048, 0x1400001a)),
        (38, (0x39011fff, 0x14000001, 0x39411fe8, 0x12000100, 0xa95c7bfd, 0xa95b6ffc,
              0x910743ff, 0xd65f03c0)),
    ), ()),
    "attachment": Window(0x8ddf474, 1008, (
        (10, (0xf9003fe3,)),
        (14, (0x94000000, 0xf90043e0, 0xf94043e8, 0xf1000108, 0x9a9f07e8, 0x37000048, 0x14000007)),
        (27, (0xf9403fe8, 0xf9400108, 0x37001468, 0x140000a8)),
        (198, (0xf9403be2, 0xf94037e1, 0xf94033e0, 0xf9402fe8, 0x94000000)),
    ), ((14, "x509"), (202, "borrowed"))),
}


def require(ok: bool, reason: str) -> None:
    if not ok:
        raise ValueError(reason)


def capture(code: bytes, symbols: dict[str, int], calls: dict[int, str]) -> dict[str, Window]:
    """Use exact owners and the next distinct Rust text symbol as the extent."""
    starts = sorted(set(symbols.values()) | {len(code)})
    targets = {v: k for k, v in SYMBOLS.items()}
    out = {}
    for key, model in RETAINED.items():
        pc = symbols.get(SYMBOLS[key])
        require(pc is not None and pc % 4 == 0 and pc < len(code), f"missing or invalid {key} symbol")
        end = starts[bisect_right(starts, pc)]
        require(end - pc == model.size, f"{key} symbol extent differs")
        words, sites = [], []
        for offset, expected in model.words:
            start = pc + 4 * offset
            require(start + 4 * len(expected) <= end, f"{key} crosses symbol boundary")
            words.append((offset, struct.unpack_from(f"<{len(expected)}I", code, start)))
            for i in range(offset, offset + len(expected)):
                target = calls.get(pc + 4 * i)
                if target is not None:
                    require(target in targets, f"{key} unrecognized BR26 target at word {i}")
                    sites.append((i, targets[target]))
        out[key] = Window(pc, end - pc, tuple(words), tuple(sites))
    return out


def archive(path: Path) -> dict[str, Window]:
    require(path.suffix == ".rlib", "expected an iroha_core .rlib")
    with path.open("rb") as f:
        require(hashlib.file_digest(f, "sha256").hexdigest() == ARCHIVE_SHA, "archive SHA-256 differs")
    data = object_bytes(path)
    require(hashlib.sha256(data).hexdigest() == OBJECT_SHA, "object SHA-256 differs")
    return capture(*text_section(data))


def check_tags(records: dict[str, Window]) -> None:
    """Check the profile's tag stores against the sampled consumer instructions."""
    def slots(name):
        return {i + k: word for i, words in records[name].words for k, word in enumerate(words)}

    # These bit extractions use the fixed opcodes and registers checked in check().
    # The policy takes the address of the spilled x5 for Option::is_some.
    direct, profile, policy = slots("direct"), slots("profile"), slots("policy")
    require((policy[14] >> 10 & 4095) == 8 * (policy[15] >> 10 & 4095), "context address")
    require((direct[4] >> 5 & 65535) == (slots("context")[1] >> 10 & 4095) == 0, "context null")
    # is_some_and compares the leading word to 2. Equality skips the callback
    # and reaches the strb wzr / ldrb / and / return sequence at word 38.
    debit = slots("debit")
    require((profile[5] >> 10 & 4095) == 8 * (profile[7] >> 10 & 4095) == 40, "debit address")
    require((profile[6] >> 5 & 65535) == (debit[9] >> 10 & 4095) == 2, "debit None")
    require(12 + (debit[12] & 0x3ffffff) == 38, "debit false branch")
    # A failed X509 downcast leads to testing bit 0 of [x3]. Zero selects
    # the borrowed handler at 198..202. The profile stores xzr at sp+8.
    a = slots("attachment")
    require((profile[3] >> 10 & 4095) == 8 * (profile[4] >> 10 & 4095) == 8, "attachment address")
    require(profile[4] & 31 == 31 and (a[29] >> 19 & 31) == 0, "attachment tag bit")
    require(20 + (a[20] & 0x3ffffff) == 27 and 30 + (a[30] & 0x3ffffff) == 198, "borrowed branch")


def check(source: str, records: dict[str, Window]) -> tuple[int, int]:
    """Bind the exact adapter instructions, entry offsets and both call sites."""
    require(records.keys() == RETAINED.keys(), "wrong set of native records")
    for key, expected in RETAINED.items():
        actual = records[key]
        require((actual.pc, actual.size) == (expected.pc, expected.size), f"{key} offsets differ")
        require(actual.words == expected.words, f"{key} words differ")
        require(actual.calls == expected.calls, f"{key} BR26 relocations differ")
    for key, name in (("direct", "entryPC"), ("profile", "profilePC"), ("policy", "policyPC")):
        hits = re.findall(rf"^def {name} : Nat := (0x[0-9a-fA-F]+)$", source, re.M)
        require(len(hits) == 1 and int(hits[0], 16) == records[key].pc, f"Lean {name} differs")
    patched = []
    for key, base, target in (("direct", "entryPC", "profilePC"), ("profile", "profilePC", "policyPC")):
        record = records[key]
        ((offset, words),), ((slot, callee),) = record.words, record.calls
        require(offset == 0 and len(words) * 4 == record.size, f"incomplete {key} adapter")
        literal = r"0x[0-9a-fA-F]+"
        hits = re.findall(rf"^def {key} : List Nat :=\s*\[({literal}(?:,\s*{literal})*)\]$", source, re.M)
        require(len(hits) == 1 and tuple(int(s, 16) for s in hits[0].split(",")) == words,
                f"Lean {key} instruction words differ")
        branch = rf"^ +if pc = {base}\+{slot * 4} then relocate w pc {target} else some w$"
        require(len(re.findall(branch, source, re.M)) == 1, f"Lean {key} relocation differs")
        delta = records[callee].pc - (record.pc + slot * 4)
        require(words[slot] == 0x94000000 and delta % 4 == 0 and -(1 << 27) <= delta < (1 << 27),
                f"invalid {key} BL site or displacement")
        patched.append(words[slot] | ((delta // 4) & 0x3ffffff))
    check_tags(records)
    return patched[0], patched[1]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare the retained records to Lean")
    parser.add_argument("--rlib", type=Path, help="also extract the original archive's Mach-O records")
    parser.add_argument("--lean", type=Path, default=LEAN, help="path to FastpqDispatchNative.lean")
    args = parser.parse_args()
    if not args.check and not args.rlib:
        parser.error("select --check or supply --rlib FILE")
    records = archive(args.rlib) if args.rlib else RETAINED
    first, second = check(args.lean.read_text(encoding="utf-8"), records)
    if args.rlib:
        print("Archive SHA-256", ARCHIVE_SHA)
        print("Object SHA-256", OBJECT_SHA)
    print(f"Matched 20 arm64 words and 2 adapter BR26 sites to Lean ({first:#x}, {second:#x}).")
    print("Checked context, attachment and debit tag consumers in", "the object." if args.rlib else "retained samples.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError) as error:
        raise SystemExit(error) from error
