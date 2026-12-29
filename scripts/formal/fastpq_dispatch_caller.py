#!/usr/bin/env python3
"""Replay the arm64 metered instruction closure and its two lifecycle callers.

Python 3.11+ and --check compare retained words, offsets and BR26 records to
the Lean sources. Add --rlib FILE to read the pinned Core archive with ar.
The caller, attachment test, unwind thunk, fee input constructor, two cell
constructors, transaction accessor, origin map helpers and journal accessors
are complete symbol windows. The meter, lifecycle scope and origin selectors
are sampled. The ordinary instruction path includes the lifecycle guards,
transaction accessors and pointer comparison. Core imports slice and option
helpers from other objects. The batch arm and hash body are outside the
windows. Replay checks records without executing the library or unwinder.
"""

from __future__ import annotations

import argparse
from bisect import bisect_right
from dataclasses import dataclass
import hashlib
from pathlib import Path
import re
import struct

import fastpq_dispatch_native as native
from fastpq_native import object_bytes, text_section

CALLER = native.LEAN.with_name("FastpqDispatchCaller.lean")
CAPTURE = native.LEAN.with_name("FastpqDispatchCapture.lean")
ORIGIN = native.LEAN.with_name("FastpqDispatchOriginWords.lean")
GUARD = native.LEAN.with_name("FastpqDispatchGuardWords.lean")
require = native.require

# Exact owner, section offset and byte extent in the pinned Core object.
SYMBOLS = {
    "caller": (0x6038218, 168,
        "__RNCNvMsi_NtCsb32dOSuatMk_10iroha_core8executorNtB7_8Executor28execute_metered_instructionss0"
        "_0B9_"),
    "custody": (0x6495584, 24,
        "__RNvMNtCs3bJEMBXHbwl_4core6optionINtB2_6OptionQNtNtNtCsb32dOSuatMk_10iroha_core8executor18att"
        "achment_custody17AttachmentCustodyE7is_someBO_"),
    "meter": (0x86ac4e8, 5312,
        "__RNvMsi_NtCsb32dOSuatMk_10iroha_core8executorNtB5_8Executor28execute_metered_instructions"),
    "feeTransaction": (0x84313bc, 8,
        "__RNvMse_NtCsb32dOSuatMk_10iroha_core8executorNtB5_17ExecutionFeeInput11transaction"),
    "feeNew": (0x84316b4, 108,
        "__RNvMse_NtCsb32dOSuatMk_10iroha_core8executorNtB5_17ExecutionFeeInput3new"),
    "feeCell": (0x789dc50, 48,
        "__RNvMs7_NtCs3bJEMBXHbwl_4core4cellINtB5_4CellINtNtB7_6option6OptionTRejEEE3new"
        "Csb32dOSuatMk_10iroha_core"),
    "feeOnce": (0x650e514, 76,
        "__RNvMNtNtCs3bJEMBXHbwl_4core4cell4onceINtB2_8OnceCellNtNtNtCsb32dOSuatMk_10iroha_core"
        "8executor9root_fees13GlobalFeeReadE3newBU_"),
    "life": (0x9517a4, 992,
        "__RINvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB5_16StateTransaction29with_tr"
        "igger_lifecycle_originINtNtCs3bJEMBXHbwl_4core6result6ResultuNtNtNtCsdi6w82ZXvHL_16iroha_data_"
        "model8executor5model14ValidationFailENCNvMsi_NtB7_8executorNtB3H_8Executor28execute_metered_in"
        "structionss0_0EB7_"),
    "thunk": (0x5544188, 76,
        "__RNCINvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB7_16StateTransaction29with_"
        "trigger_lifecycle_originINtNtCs3bJEMBXHbwl_4core6result6ResultuNtNtNtCsdi6w82ZXvHL_16iroha_dat"
        "a_model8executor5model14ValidationFailENCNvMsi_NtB9_8executorNtB3J_8Executor28execute_metered_"
        "instructionss0_0E0B9_"),
    "entry": (native.RETAINED["direct"].pc, native.RETAINED["direct"].size, native.SYMBOLS["direct"]),
    "deref": (0x649552c, 88,
        "__RNvMNtCs3bJEMBXHbwl_4core6optionINtB2_6OptionQNtNtNtCsb32dOSuatMk_10iroha_core8executor18att"
        "achment_custody17AttachmentCustodyE12as_deref_mutBO_"),
    "attached": (0x6716930, 544,
        "__RNvMNtNtCsb32dOSuatMk_10iroha_core8executor17attachment_directNtB4_8Executor35execute_origin"
        "al_direct_instruction"),
    "origin": (0x66f1a58, 728,
        "__RNvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB4_16StateTransaction31direct_t"
        "rigger_lifecycle_origin"),
    "catch": (0x2d42f3c, 252,
        "__RINvNtCsdnanKjkF2cC_3std5panic12catch_unwindINtNtNtCs3bJEMBXHbwl_4core5panic11unwind_safe16A"
        "ssertUnwindSafeNCINvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB1P_16StateTrans"
        "action29with_trigger_lifecycle_originINtNtBN_6result6ResultuNtNtNtCsdi6w82ZXvHL_16iroha_data_m"
        "odel8executor5model14ValidationFailENCNvMsi_NtB1R_8executorNtB5c_8Executor28execute_metered_in"
        "structionss0_0E0EB3z_EB1R_"),
    "tryIndex": (0x943d55c, 72,
        "__RNvXs0_NtNtNtCs3bJEMBXHbwl_4core7convert3num18ptr_try_from_implsmINtB9_7TryFromjE8try_from"
        "Csb32dOSuatMk_10iroha_core"),
    "mapOr": (0x7b3a88, 132,
        "__RINvMNtCs3bJEMBXHbwl_4core6resultINtB3_6ResultmNtNtNtB5_3num5error15TryFromIntErrorE6map_o"
        "rNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model5block16execution_output17trigger_lifecycle24Trigge"
        "rLifecycleOriginV1NCNvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB3j_16StateT"
        "ransaction31direct_trigger_lifecycle_origins0_0EB3l_"),
    "makeDirect": (0x5d99394, 12,
        "__RNCNvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB6_16StateTransaction31dire"
        "ct_trigger_lifecycle_origins0_0B8_"),
    "derived": (0x66f1d30, 256,
        "__RNvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB4_16StateTransaction32derive"
        "d_trigger_lifecycle_origin"),
    "getter": (0x74c66dc, 40,
        "__RNvMs3_NtNtNtNtNtCsb32dOSuatMk_10iroha_core14smartcontracts3isi8triggers3set17lifecycle_jo"
        "urnalNtB7_14SetTransaction16lifecycle_origin"),
    "asRef": (0x6444a50, 60,
        "__RNvMNtCs3bJEMBXHbwl_4core6optionINtB2_6OptionNtNtNtNtNtNtCsb32dOSuatMk_10iroha_core14smart"
        "contracts3isi8triggers3set17lifecycle_journal16LifecycleJournalE6as_refBT_"),
    "mapOrigin": (0x38d4c4, 104,
        "__RINvMNtCs3bJEMBXHbwl_4core6optionINtB3_6OptionRNtNtNtNtNtNtCsb32dOSuatMk_10iroha_core14sma"
        "rtcontracts3isi8triggers3set17lifecycle_journal16LifecycleJournalE3mapNtNtNtNtCsdi6w82ZXvHL_"
        "16iroha_data_model5block16execution_output17trigger_lifecycle24TriggerLifecycleOriginV1NCNvM"
        "s3_BL_NtBN_14SetTransaction16lifecycle_origin0EBV_"),
    "originField": (0x5edd834, 24,
        "__RNCNvMs3_NtNtNtNtNtCsb32dOSuatMk_10iroha_core14smartcontracts3isi8triggers3set17lifecycle_"
        "journalNtB9_14SetTransaction16lifecycle_origin0Bh_"),
    "setter": (0x74c6a94, 68,
        "__RNvMs3_NtNtNtNtNtCsb32dOSuatMk_10iroha_core14smartcontracts3isi8triggers3set17lifecycle_jo"
        "urnalNtB7_14SetTransaction20set_lifecycle_origin"),
    "withPolicy": (0x9536cc, 136,
        "__RINvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB5_16StateTransaction29with_"
        "trigger_lifecycle_policyINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecNtNtNtNtCsdi6w82ZXvHL_16iroha_data_"
        "model7trigger5model5model9TriggerIdENCNvMs1X_B5_BW_36decrease_trigger_repeats_and_cleanups_0"
        "EB7_"),
    "enable": (0x74c6810, 80,
        "__RNvMs3_NtNtNtNtNtCsb32dOSuatMk_10iroha_core14smartcontracts3isi8triggers3set17lifecycle_jo"
        "urnalNtB7_14SetTransaction17lifecycle_enabled"),
    "journalSome": (0x6444aa4, 24,
        "__RNvMNtCs3bJEMBXHbwl_4core6optionINtB2_6OptionNtNtNtNtNtNtCsb32dOSuatMk_10iroha_core14smart"
        "contracts3isi8triggers3set17lifecycle_journal16LifecycleJournalE7is_someBT_"),
    "active": (0x7003314, 24,
        "__RNvMs1X_NtCsb32dOSuatMk_10iroha_core5stateNtB6_16StateTransaction25execution_callback_acti"
        "ve"),
    "instructions": (0x8889428, 20,
        "__RNvMsl_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtNtB5_5model17SignedTransa"
        "ction12instructionsCsb32dOSuatMk_10iroha_core"),
    "payloadBody": (0x835fac4, 8,
        "__RNvMsc_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtNtB5_5model18TransactionP"
        "ayload12instructionsCsb32dOSuatMk_10iroha_core"),
    "entryHash": (0x88898f0, 20,
        "__RNvMsl_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtNtB5_5model17SignedTransa"
        "ction18hash_as_entrypointCsb32dOSuatMk_10iroha_core"),
    "ptrSome": (0x2ea1d8, 88,
        "__RINvMNtCs3bJEMBXHbwl_4core6optionINtB3_6OptionRNtNtCsdi6w82ZXvHL_16iroha_data_model3isi14I"
        "nstructionBoxE11is_some_andNCNvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB1Y"
        "_16StateTransaction31direct_trigger_lifecycle_origins_0EB20_"),
    "ptrEq": (0x5d993a0, 12,
        "__RNCNvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB6_16StateTransaction31dire"
        "ct_trigger_lifecycle_origins_0B8_"),
}
EXTERNAL = {
    "constDeref": (
        "__RNvXs1_NtCsiovNh89PywJ_16iroha_primitives9const_vecINtB5_8ConstVecNtNtCsdi6w82ZXvHL_16iroh"
        "a_data_model3isi14InstructionBoxENtNtNtCs3bJEMBXHbwl_4core3ops5deref5Deref5derefB16_"),
    "sliceGet": (
        "__RINvMNtCs3bJEMBXHbwl_4core5sliceSNtNtCsdi6w82ZXvHL_16iroha_data_model3isi14InstructionBox3"
        "getjEBz_"),
    "indexNone": (
        "__RNvMNtCs3bJEMBXHbwl_4core6optionINtB2_6OptionyE7is_noneCs40RMiCbhBWj_10num_bigint"),
    "sealSome": (
        "__RNvMNtCs3bJEMBXHbwl_4core6optionINtB2_6OptionbE7is_someCs2wdBz6LmH3d_4toml"),
    "memcpy": "_memcpy",
    "next": ("__RNvXs_NtNtNtCs3bJEMBXHbwl_4core4iter8adapters9enumerateINtB4_9EnumerateINtNtNtBa_5slice4iter"
             "4IterNtNtCsdi6w82ZXvHL_16iroha_data_model3isi14InstructionBoxEENtNtNtB8_6traits8iterator8Itera"
             "tor4nextB1B_"),
}


@dataclass(frozen=True)
class Region:
    """The PC is the first sampled word. Call indices are relative to it."""

    owner: str
    pc: int
    words: tuple[int, ...]
    calls: tuple[tuple[int, str], ...] = ()


ORIGIN_REGIONS = {
    "originEntry": Region("origin", 0x66f1a58, (
        0xd106c3ff, 0xa9196ffc, 0xa91a7bfd, 0x910683fd, 0xd102e7a9, 0xf90017e9, 0xf9001be8,
        0xf9002fe0, 0xf9001fe1, 0xf90023e2, 0xf90027e3, 0xb90057e4, 0x9101b3e8, 0x94000000), ((13, "derived"),)),
    "originEnabled": Region("origin", 0x66f1ae0, (
        0x37000160, 0x14000004)),
    "originFallback": Region("origin", 0x66f1af4, (
        0xf9401be9, 0xf846c3e8, 0xf9000128, 0xb94077e8, 0xb9000928, 0x14000086)),
    "originBody": Region("origin", 0x66f1b0c, (
        0xb94057e8, 0x37000048, 0x17fffff8)),
    "originCallback": Region("origin", 0x66f1b20, (
        0x3707fea0, 0x14000001)),
    "originPointer": Region("origin", 0x66f1bc8, (
        0x37000100, 0x14000001)),
    "originRejected": Region("origin", 0x66f1bd0, (
        0xf9401be9, 0xf846c3e8, 0xf9000128, 0xb94077e8, 0xb9000928, 0x1400004f)),
    "originEntryHash": Region("origin", 0x66f1c14, (
        0x3707fde0, 0x14000001)),
    "originCallHash": Region("origin", 0x66f1c74, (
        0x3707fae0, 0x14000001)),
    "originTxHash": Region("origin", 0x66f1cc0, (
        0x3707f880, 0x14000001)),
    "originSelect": Region("origin", 0x66f1cd4, (
        0x3707f7e0, 0x14000001, 0xf94027e0, 0x94000000, 0xf94017ea, 0xf9401be8, 0xf8089140,
        0xf8489149, 0xf8061149, 0xf8461149, 0xf8091149, 0xf8491140, 0xf846c3e9, 0xd10083a1,
        0xf8099149, 0xb94077e9, 0xb81e83a9, 0x94000000, 0x14000001, 0xa95a7bfd, 0xa9596ffc,
        0x9106c3ff, 0xd65f03c0), ((3, "tryIndex"), (17, "mapOr"))),
    "tryIndex": Region("tryIndex", 0x943d55c, (
        0xd10043ff, 0xf90003e0, 0x12800008, 0xeb080008, 0x540000c8, 0x14000001, 0xf94003e8,
        0xb9000fe8, 0x390023ff, 0x14000006, 0x52800048, 0x390027e8, 0x52800028, 0x390023e8,
        0x14000001, 0xf94007e0, 0x910043ff, 0xd65f03c0)),
    "mapOr": Region("mapOr", 0x7b3a88, (
        0xd10103ff, 0xa9037bfd, 0x9100c3fd, 0xf90007e8, 0xf9000be1, 0xf81f03a0, 0xf85f03a8,
        0xf9000fe8, 0x52800028, 0x381ff3a8, 0x394063e8, 0x37000048, 0x14000009, 0xf94007e9,
        0xf9400be8, 0x381ff3bf, 0xf940010a, 0xf900012a, 0xb9400908, 0xb9000928, 0x14000006,
        0xf94007e8, 0xb9401fe0, 0x94000000, 0x14000001, 0x14000001, 0x394063e8, 0x37000048,
        0x14000002, 0x14000001, 0xa9437bfd, 0x910103ff, 0xd65f03c0), ((23, "makeDirect"),)),
    "makeDirect": Region("makeDirect", 0x5d99394, (
        0xb9000500, 0x3900011f, 0xd65f03c0)),
    "derivedEntry": Region("derived", 0x66f1d30, (
        0xd10103ff, 0xa9037bfd, 0x9100c3fd, 0xf90007e8, 0xf950b408, 0xf9000be8, 0x92400908,
        0xb4000048, 0x14000006, 0xf9400be8, 0xf1000108, 0x1a9f17e8, 0x36000108, 0x14000011)),
    "derivedRead": Region("derived", 0x66f1d80, (
        0xf9400be8, 0x91130100, 0xd10033a8, 0x94000000, 0x385f43a8, 0x53001d08, 0x7103fd08,
        0x9a9f07e8, 0x370000a8, 0x1400000d), ((3, "getter"),)),
    "derivedFinish": Region("derived", 0x66f1db4, (
        0x385f43a8, 0xf90003e8, 0xb40000e8, 0x14000001, 0xf94003e8, 0xf1000508, 0x540000a0,
        0x14000001, 0x14000008, 0xb81ec3bf, 0x1400000b, 0xb85f83a9, 0xb85fc3a8, 0xb81ec3a9,
        0xb81f03a8, 0x14000006, 0xb85f83a8, 0xb81f03a8, 0x52800028, 0xb81ec3a8, 0x14000001,
        0xf94007e9, 0xb85ec3aa, 0xb85f03a8, 0xb900052a, 0xb9000928, 0x52800028, 0x39000128,
        0xa9437bfd, 0x910103ff, 0xd65f03c0)),
    "getter": Region("getter", 0x74c66dc, (
        0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90007e8, 0x94000000, 0xf94007e8, 0x94000000,
        0xa9417bfd, 0x910083ff, 0xd65f03c0), ((4, "asRef"), (6, "mapOrigin"))),
    "asRef": Region("asRef", 0x6444a50, (
        0xd10043ff, 0xf90003e0, 0xf9400008, 0xf1000908, 0x9a9f07e8, 0x37000048, 0x14000004,
        0xf94003e8, 0xf90007e8, 0x14000003, 0xf90007ff, 0x14000001, 0xf94007e0, 0x910043ff,
        0xd65f03c0)),
    "mapOrigin": Region("mapOrigin", 0x38d4c4, (
        0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90003e8, 0xf90007e0, 0xf94007e8, 0xf1000108,
        0x9a9f07e8, 0x37000048, 0x1400000a, 0xf94007e0, 0xd10033a8, 0x94000000, 0xf94003e9,
        0xf85f43a8, 0xf9000128, 0xb85fc3a8, 0xb9000928, 0x14000005, 0xf94003e9, 0x52801fe8,
        0x39000128, 0x14000001, 0xa9427bfd, 0x9100c3ff, 0xd65f03c0), ((12, "originField"),)),
    "originField": Region("originField", 0x5edd834, (
        0xaa0803e9, 0xf940a808, 0xf9000128, 0xb9415808, 0xb9000928, 0xd65f03c0)),
    "setter": Region("setter", 0x74c6a94, (
        0xd10043ff, 0xf90003e0, 0xf90007e1, 0xf9400008, 0xf1000908, 0x9a9f07e8, 0x37000048,
        0x14000008, 0xf94003e9, 0xf94007e8, 0xf940010a, 0xf900a92a, 0xb9400908, 0xb9015928,
        0x14000001, 0x910043ff, 0xd65f03c0)),
    "lifeFetch": Region("life", 0x9517dc, (
        0xf950b408, 0xf90033e8, 0x92400908, 0xb4000048, 0x14000006, 0xf94033e8, 0xf1000108,
        0x1a9f17e8, 0x36000108, 0x1400000c)),
    "lifeRead": Region("life", 0x95181c, (
        0xf94033e8, 0x91130100, 0x910273e8, 0x94000000, 0x14000004), ((3, "getter"),)),
    "lifeSave": Region("life", 0x951854, (
        0xf94027e8, 0xf849c3e9, 0xf9004be9, 0xb940a7e9, 0xb9009be9, 0xf950b508, 0xf9001fe8,
        0x92400908, 0xb40001c8, 0x14000012)),
    "lifeNull": Region("life", 0x9518ac, (
        0xf9401fe8, 0xf1000108, 0x1a9f17e8, 0x36000108, 0x14000011)),
    "lifeInstall": Region("life", 0x9518d8, (
        0xf9402be8, 0xf9401fe9, 0x91130120, 0xf9400109, 0xd10103a1, 0xf81c03a9, 0xb9400908,
        0xb81c83a8, 0x94000000, 0x14000004), ((8, "setter"),)),
    "lifeAfter": Region("life", 0x951954, (
        0x14000001, 0xf94027e8, 0x52800029, 0x381bd3a9, 0x381be3a9, 0xf950b508, 0xf9000fe8,
        0x92400908, 0xb4000048, 0x14000006, 0xf9400fe8, 0xf1000108, 0x1a9f17e8, 0x36000108,
        0x14000010)),
    "lifeRestore": Region("life", 0x9519a8, (
        0xf9400fe8, 0x91130100, 0xf9404be8, 0xd100c3a1, 0xf81d03a8, 0xb9409be8, 0xb81d83a8,
        0x94000000, 0x1400000e), ((7, "setter"),)),
    "policyEntry": Region("withPolicy", 0x9536cc, (
        0xd10143ff, 0xa9047bfd, 0x910103fd, 0xf90007e8, 0xf9000be0, 0xb9001fe3, 0xf90013e4,
        0xb81ec3a1, 0xb81f03a2, 0xb85ec3a8, 0xaa0803e0, 0xaa0003e8, 0x37000048, 0x1400000d,
        0xf94013e2, 0xf9400be0, 0xf94007e8)),
    "policyFields": Region("withPolicy", 0x953710, (
        0xb9401fe9, 0xb85f03aa, 0xd10033a1, 0xb81f83aa, 0x381f53a9, 0x52800049, 0x381f43a9)),
}

GUARD_REGIONS = {
    "enableLoad": Region("origin", 0x66f1a90, (
        0xf9402fe0, 0xf950b408, 0xf90033e8, 0x92400908, 0xb4000048, 0x14000006, 0xf94033e8,
        0xf1000108, 0x1a9f17e8, 0x36000108, 0x1400000c)),
    "enableCall": Region("origin", 0x66f1ad4, (
        0xf94033e8, 0x91130100, 0x94000000), ((2, "enable"),)),
    "activeCall": Region("origin", 0x66f1b18, (
        0xf9402fe0, 0x94000000), ((1, "active"),)),
    "bodyLoad": Region("origin", 0x66f1b28, (
        0xf9401fe0, 0x94000000, 0xf9000fe0, 0xf940000a, 0xd2f00008, 0x8b080148, 0xd2f0000b,
        0x52800069, 0xeb0b014a, 0x9a892108, 0xf90013e8, 0xb4000108, 0x14000001, 0xf94013e8,
        0xf1001108, 0x54000160, 0x14000001, 0xf9003fff, 0x14000010, 0xf9400fe8, 0x91002100,
        0x94000000, 0xf94027e2, 0x94000000, 0xf9003fe0, 0x14000009), ((1, "instructions"), (21, "constDeref"), (23, "sliceGet"))),
    "slotCheck": Region("origin", 0x66f1bb0, (
        0xf9401fe0, 0x910217e8, 0x94000000, 0xf94023e1, 0xf9403fe0, 0x94000000), ((2, "entryHash"), (5, "ptrSome"))),
    "indexCheck": Region("origin", 0x66f1cc8, (
        0xf9402fe8, 0x91050100, 0x94000000), ((2, "indexNone"),)),
    "enable": Region("enable", 0x74c6810, (
        0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90003e0, 0x94000000, 0x370000e0, 0x14000001,
        0xf94003e8, 0x91096500, 0x94000000, 0x381ff3a0, 0x14000004, 0x52800028, 0x381ff3a8,
        0x14000001, 0x385ff3a8, 0x12000100, 0xa9417bfd, 0x910083ff, 0xd65f03c0), ((4, "journalSome"), (9, "sealSome"))),
    "journalSome": Region("journalSome", 0x6444aa4, (
        0xf9400008, 0xf1000908, 0x9a9f07e8, 0xf1000508, 0x1a9f17e0, 0xd65f03c0)),
    "active": Region("active", 0x7003314, (
        0x5284c788, 0x78686808, 0x53003d08, 0x71000108, 0x1a9f07e0, 0xd65f03c0)),
    "instructions": Region("instructions", 0x8889428, (
        0xa9bf7bfd, 0x910003fd, 0x94000000, 0xa8c17bfd, 0xd65f03c0), ((2, "payloadBody"),)),
    "payloadBody": Region("payloadBody", 0x835fac4, (
        0x91028000, 0xd65f03c0)),
    "ptrSome": Region("ptrSome", 0x2ea1d8, (
        0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90007e1, 0xf9000be0, 0xf9400be8, 0xf1000108,
        0x9a9f07e8, 0x37000048, 0x14000006, 0xf94007e0, 0xf9400be1, 0x94000000, 0x381ff3a0,
        0x14000003, 0x381ff3bf, 0x14000001, 0x385ff3a8, 0x12000100, 0xa9427bfd, 0x9100c3ff,
        0xd65f03c0), ((12, "ptrEq"),)),
    "ptrEq": Region("ptrEq", 0x5d993a0, (
        0xeb000028, 0x1a9f17e0, 0xd65f03c0)),
}

RETAINED = {
    "caller": Region("caller", 0x6038218, (
        0xd10143ff, 0xa9047bfd, 0x910103fd, 0xf81e83a8, 0xf81f03a0, 0xf81f83a1, 0xf9400000,
        0x94000000, 0x37000140, 0x14000001, 0xf85f83a1, 0xf85e83a8, 0xf85f03a9, 0xf9400520,
        0xf9400922, 0xf9400d23, 0x94000000, 0x14000016, 0xf85f03a8, 0xf9400509, 0xf90013e9,
        0xf9400909, 0xf90007e9, 0xf9400d09, 0xf9000be9, 0xf9401109, 0xf9400129, 0xf9000fe9,
        0xf9400100, 0x94000000, 0xf85e83a8, 0xf85f83a1, 0xf94007e2, 0xf9400be3, 0xf9400fe4,
        0xaa0003e5, 0xf94013e0, 0x94000000, 0x14000001, 0xa9447bfd, 0x910143ff, 0xd65f03c0), ((7, "custody"), (16, "entry"), (29, "deref"), (37, "attached"))),
    "custody": Region("custody", 0x6495584, (
        0xf9400008, 0xf1000108, 0x9a9f07e8, 0xf1000508, 0x1a9f17e0, 0xd65f03c0)),
    "meterOrigin": Region("meter", 0x86ac518, (
        0x914007ea, 0x9124d14a, 0xf90167ea)),
    "meterSpill": Region("meter", 0x86ac530, (
        0xf90173e0, 0xf90187e1, 0xf90177e2, 0xf9018fe3, 0xf9017be4, 0xf9017fe5, 0xf9018be6,
        0xf9019fe7)),
    "meterFee": Region("meter", 0x86ac5a0, (
        0xf9418be6, 0xf9418fe3, 0xf94193e8, 0x394200c9, 0xb9032fe9, 0xf9400069, 0xf9019be9)),
    "feeTransaction": Region("feeTransaction", 0x84313bc, (0xf9400000, 0xd65f03c0)),
    "feeNew": Region("feeNew", 0x84316b4, (
        0xd10243ff, 0xa9087bfd, 0x910203fd, 0xf9000be8, 0xf90007e0, 0x9100e3e0, 0xf9001fff,
        0x910083e8, 0x94000000, 0xd100c3a8, 0xf9000fe8, 0x94000000, 0xf94007e0, 0xf9400be8,
        0xf9400fe1, 0xf9000100, 0x3dc00be0, 0x3c808100, 0xf9401be9, 0xf9000d09, 0x91008100,
        0x52800608, 0xaa0803e2, 0x94000000, 0xa9487bfd, 0x910243ff, 0xd65f03c0),
        ((8, "feeCell"), (11, "feeOnce"), (23, "memcpy"))),
    "feeCell": Region("feeCell", 0x789dc50, (
        0xd10083ff, 0xaa0803e9, 0x3dc00000, 0x3d8003e0, 0xf9400808, 0xf9000be8, 0x3dc003e0,
        0x3d800120, 0xf9400be8, 0xf9000928, 0x910083ff, 0xd65f03c0)),
    "feeOnce": Region("feeOnce", 0x650e514, (
        0xd10243ff, 0xa9087bfd, 0x910203fd, 0xf90007e8, 0xd100c3a1, 0xf81d03bf, 0x910083e0,
        0xf9000be0, 0x52800608, 0xaa0803e2, 0xf9000fe2, 0x94000000, 0xf94007e0, 0xf9400be1,
        0xf9400fe2, 0x94000000, 0xa9487bfd, 0x910243ff, 0xd65f03c0),
        ((11, "memcpy"), (15, "memcpy"))),
    "iterNext": Region("meter", 0x86acae4, (
        0x9133c3e0, 0x94000000), ((1, "next"),)),
    "iterSpill": Region("meter", 0x86acaec, (
        0xf900f3e0, 0xf900f7e1, 0x14000001, 0xf940f7e8, 0xf940f3e9, 0xf90687e9, 0xf9068be8,
        0xf9468be8, 0xf1000108, 0x9a9f07e8, 0x37000048, 0x1400000d, 0xf9419be1, 0xf94187e0,
        0xf94687e8, 0xf9068fe8, 0xf9468be2, 0xf900efe2)),
    "originCall": Region("meter", 0x86ad600, (
        0xf94187e0, 0xf9419be1, 0xf940efe2, 0xf9468fe3, 0x914007e8, 0x9124d108, 0x52800029,
        0x12000124, 0x94000000, 0x14000001), ((8, "origin"),)),
    "setup": Region("meter", 0x86ad628, (
        0xf94187e0, 0xf94167e8, 0xf940efe9, 0xf94177ea, 0xf94173eb, 0x910ce3ec, 0x914007e2,
        0x9126e042, 0xf90cdfec, 0xf90ce3eb, 0xf90ce7ea, 0xf90cebe9, 0x913463e9, 0xf90cefe9,
        0xf9400108, 0x91400be1, 0x91124021, 0xf9124be8, 0xb9593fe8, 0xb9249be8, 0x914007e8,
        0x91250108, 0x94000000), ((22, "life"),)),
    "lifeEntry": Region("life", 0x9517a4, (
        0xa9be6ffc, 0xa9017bfd, 0x910043fd, 0xd10903ff, 0xf90023e8, 0xf90027e0, 0xf9002be1,
        0xf9002fe2)),
    "lifeCheck": Region("life", 0x95183c, (
        0x394273e8, 0x53001d08, 0x7103fd08, 0x9a9f07e8, 0x37000048, 0x1400000b)),
    "lifeDirect": Region("life", 0x95187c, (
        0xf9402fe1, 0x381bf3bf, 0x9101a3e0, 0xf9001be0, 0x52800508, 0xaa0803e2, 0x94000000,
        0xf9401be0, 0xf94023e8, 0xf94027e1, 0x94000000, 0x140000b3), ((6, "memcpy"), (10, "caller"))),
    "lifeCatch": Region("life", 0x95190c, (
        0xf9402fe1, 0x381bf3bf, 0xd10403a0, 0xf90013e0, 0x52800508, 0xaa0803e2, 0x94000000,
        0xf94027e8, 0xf94013e1, 0xf81283a8, 0x910483e0, 0xf90017e0, 0x52800608, 0xaa0803e2,
        0x94000000, 0xf94017e0, 0x9102a3e8, 0x94000000), ((6, "memcpy"), (14, "memcpy"), (17, "catch"))),
    "lifeResult": Region("life", 0x951a00, (
        0xf94057e9, 0xd2800008, 0xb1000929, 0x9a9f1508, 0x37000048, 0x1400000e, 0xf94027e8,
        0x381be3bf, 0x52800029, 0x381bc3a9, 0xf9405bea, 0xf9405fe9, 0xf81a83aa, 0xf81b03a9,
        0xf950b508, 0xf9000be8, 0x92400908, 0xb40002a8, 0x14000019, 0x381bd3bf, 0x9102a3e1,
        0xd10343a0, 0xf90003e0, 0x52800f08, 0xaa0803e2, 0xf90007e2, 0x94000000, 0xf94023e0,
        0xf94003e1, 0xf94007e2, 0x94000000, 0x381bd3bf, 0x381be3bf, 0x14000001, 0x910903ff,
        0xa9417bfd, 0xa8c26ffc, 0xd65f03c0), ((26, "memcpy"), (30, "memcpy"))),
    "lifeResume": Region("life", 0x951b74, (0x17ffffc5,)),
    "thunk": Region("thunk", 0x5544188, (
        0xd10143ff, 0xa9047bfd, 0x910103fd, 0xf9000be8, 0xaa0003e1, 0xf90007e1, 0x910063e0,
        0xf90003e0, 0x52800508, 0xaa0803e2, 0x94000000, 0xf94003e0, 0xf94007e9, 0xf9400be8,
        0xf9401521, 0x94000000, 0xa9447bfd, 0x910143ff, 0xd65f03c0), ((10, "memcpy"), (15, "caller"))),
    **ORIGIN_REGIONS,
    **GUARD_REGIONS,
}


def extract(code: bytes, symbols: dict[str, int], calls: dict[int, str]) -> dict[str, Region]:
    """Read by exact mangled symbol, checking every covered call slot."""
    starts = sorted(set(symbols.values()) | {len(code)})
    names = {symbol: key for key, (_, _, symbol) in SYMBOLS.items()}
    names.update({symbol: key for key, symbol in EXTERNAL.items()})
    for key, (pc, size, symbol) in SYMBOLS.items():
        require(symbols.get(symbol) == pc and pc + size <= len(code), f"wrong {key} symbol")
        require(starts[bisect_right(starts, pc)] == pc + size, f"wrong {key} extent")
    for name in EXTERNAL.values():
        require(name not in symbols, f"expected external symbol {name}")
    out = {}
    for key, region in RETAINED.items():
        count = len(region.words)
        words = struct.unpack_from(f"<{count}I", code, region.pc)
        sites = []
        for i in range(count):
            target = calls.get(region.pc + i * 4)
            if target is not None:
                require(target in names, f"unexpected {key} BR26 destination at word {i}")
                sites.append((i, names[target]))
        out[key] = Region(region.owner, region.pc, words, tuple(sites))
    return out


def archive(path: Path) -> dict[str, Region]:
    require(path.suffix == ".rlib", "expected a Core .rlib")
    with path.open("rb") as f:
        require(hashlib.file_digest(f, "sha256").hexdigest() == native.ARCHIVE_SHA, "archive SHA-256 differs")
    data = object_bytes(path)
    require(hashlib.sha256(data).hexdigest() == native.OBJECT_SHA, "object SHA-256 differs")
    code, symbols, calls = text_section(data)
    require(native.capture(code, symbols, calls) == native.RETAINED, "native adapter mismatch")
    return extract(code, symbols, calls)


def lean_region(source: str, key: str, region: Region) -> None:
    """Compare one PC and every literal, preserving order and multiplicity."""
    number = r"0x[0-9a-fA-F]+"
    pc = re.findall(rf"^def {key}PC : Nat := ({number})$", source, re.M)
    require(len(pc) == 1 and int(pc[0], 16) == region.pc, f"Lean {key}PC differs")
    hits = re.findall(rf"^def {key} : List Nat :=\s*\[({number}(?:,\s*{number})*)\]$", source, re.M)
    require(len(hits) == 1 and tuple(int(w, 16) for w in hits[0].split(",")) == region.words,
            f"Lean {key} words differ")


def direct_resume(records: dict[str, Region]) -> None:
    """Check both signed B displacements from the closure's LR to the shared epilogue."""
    direct, resume, result = (records[key] for key in ("lifeDirect", "lifeResume", "lifeResult"))
    require(direct.owner == resume.owner == result.owner == "life", "wrong lifecycle owner")
    for r, i, dest in ((direct, 11, resume.pc), (resume, 0, result.pc + 34*4)):
        require(i < len(r.words) and r.words[i] >> 26 == 5, "expected lifecycle B instruction")
        imm = r.words[i] & 0x3ffffff
        delta = imm - (1 << 26) if imm & (1 << 25) else imm
        require(r.pc + 4*(i+delta) == dest, "wrong lifecycle B destination")


def local_calls(records: dict[str, Region]) -> dict[tuple[str, int], int]:
    """Resolve the intra-object sites under a common text slide."""
    patched = {}
    for key, region in records.items():
        owner_pc, size, _ = SYMBOLS[region.owner]
        require(owner_pc <= region.pc and region.pc + len(region.words) * 4 <= owner_pc + size,
                f"{key} leaves its symbol")
        if region.owner == key:
            require(len(region.words) * 4 == size, f"incomplete {key}")
        sites = [i for i, word in enumerate(region.words) if word >> 26 == 37]
        require(sites == [i for i, _ in region.calls], f"missing or extra BR26 in {key}")
        for i, target in region.calls:
            require(region.words[i] == 0x94000000, f"unexpected BR26 addend in {key}")
            if target in EXTERNAL:
                continue
            delta = SYMBOLS[target][0] - (region.pc + 4 * i)
            require(delta % 4 == 0 and -(1 << 27) <= delta < (1 << 27), f"{key} BR26 out of range")
            patched[key, i] = 0x94000000 | ((delta // 4) & 0x3ffffff)
    return patched


def check(caller: str, capture: str, adapter: str, origin: str, guard: str,
          records: dict[str, Region]) -> dict[tuple[str, int], int]:
    """Bind the caller to the same direct adapter and compare all captured code."""
    native.check(adapter, native.RETAINED)
    require(records.keys() == RETAINED.keys(), "wrong set of caller regions")
    direct_resume(records)
    origin_pc = re.findall(r"^def originPC : Nat := (0x[0-9a-fA-F]+)$", capture, re.M)
    require(len(origin_pc) == 1 and int(origin_pc[0], 16) == records["originEntry"].pc
            == SYMBOLS["origin"][0], "Lean metered origin target differs")
    entry_pc = re.findall(r"^def entryHashPC : Nat := (0x[0-9a-fA-F]+)$", guard, re.M)
    require(len(entry_pc) == 1 and int(entry_pc[0], 16) == SYMBOLS["entryHash"][0],
            "Lean entryHashPC differs")
    for key, expected in RETAINED.items():
        actual = records[key]
        require((actual.owner, actual.pc) == (expected.owner, expected.pc), f"{key} location differs")
        require(actual.words == expected.words, f"{key} words differ")
        require(actual.calls == expected.calls, f"{key} BR26 relocations differ")
        if key in GUARD_REGIONS:
            source = guard
        elif key in ORIGIN_REGIONS:
            source = origin
        else:
            source = caller if key in ("caller", "custody") else capture
        lean_region(source, key, actual)
    for slot, label in ((7, "custodyPC"), (16, "entryPC")):
        branch = rf"^ +(?:else )?if pc = callerPC\+{slot * 4} then relocate w pc {label}$"
        require(len(re.findall(branch, caller, re.M)) == 1, f"Lean caller relocation to {label} differs")
    return local_calls(records)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare retained records with Lean")
    parser.add_argument("--rlib", type=Path, help="extract the pinned Core library again")
    parser.add_argument("--caller", type=Path, default=CALLER, help="FastpqDispatchCaller.lean path")
    parser.add_argument("--capture", type=Path, default=CAPTURE, help="FastpqDispatchCapture.lean path")
    parser.add_argument("--native", type=Path, default=native.LEAN, help="FastpqDispatchNative.lean path")
    parser.add_argument("--origin", type=Path, default=ORIGIN, help="FastpqDispatchOriginWords.lean path")
    parser.add_argument("--guard", type=Path, default=GUARD, help="FastpqDispatchGuardWords.lean path")
    args = parser.parse_args()
    if not args.check and not args.rlib:
        parser.error("select --check or supply --rlib FILE")
    records = archive(args.rlib) if args.rlib else RETAINED
    sources = [p.read_text(encoding="utf-8") for p in (args.caller, args.capture, args.native, args.origin, args.guard)]
    patched = check(*sources, records)
    if args.rlib:
        print("Archive SHA-256", native.ARCHIVE_SHA)
        print("Object SHA-256", native.OBJECT_SHA)
    words = sum(len(r.words) for r in records.values())
    sites = sum(len(r.calls) for r in records.values())
    print(f"Matched {words} arm64 words in {len(records)} Lean regions. Checked {sites} BR26 sites "
          f"({len(patched)} local, {sites-len(patched)} external).")
    print(f"Caller BL instructions {patched['caller', 7]:#x} and {patched['caller', 16]:#x}.")
    print(f"Fee constructor BL instructions {patched['feeNew', 8]:#x} and {patched['feeNew', 11]:#x}.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError) as error:
        raise SystemExit(error) from error
