#!/usr/bin/env python3
"""Check the two entrypoint memo writers against arm64 Rust object members.

Pass --check for retained words. Add --deps DIR to verify the data model
archive, the symbols, the text relocations, and both closure tables. All
addresses are member-relative. The queue and computation remain external.
"""
from __future__ import annotations

import argparse
from bisect import bisect_right
import hashlib
from pathlib import Path
import struct
import subprocess

from fastpq_dispatch_caller import Region, lean_region, require
import fastpq_dispatch_digest as digest
import fastpq_dispatch_memo as memo
from fastpq_dispatch_unwind import BR26, PAGE21, PAGEOFF12, tables

LEAN = digest.LEAN.with_name("FastpqDispatchWriterWords.lean")
# ARM64_RELOC_UNSIGNED, external, 8 bytes, absolute.
POINTER = 0x0E
VTABLE = (0, 8, 8, 0, 0)
# FnOnce::call_once is local. Its vtable shim is private external.
BINDINGS = {"computedCall": 14, "preparedCall": 14, "computedVtable": 31, "preparedVtable": 31}

MEMBERS = {
    "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.1.rcgu.o": (
        "dc90a68d869d46fd34abfbfaa6c040a7800e0d2989690eb9ef8a5f592b946d7f",
        ("computedForce", "preparedForce", "computedTake", "preparedTake")),
    "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.3.rcgu.o": (
        "186df98859a91945727eff85df315dab88851be1e500e7e442d077ab506f12d6",
        ("computedVtable", "preparedVtable", "computedCall", "preparedCall")),
    "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.4.rcgu.o": (
        "9044c3d2bd0ad0bc704d4c01073eae3a956b9697442bea3b93e1232bf6537012",
        ("memoStart", "computedValue", "install", "compute")),
    "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.7.rcgu.o": (
        "84e8385b37f5840c37d06c5bbff13818808c9a988043761e4c7b872f01a9b0ca",
        ("computedStart", "preparedStart", "getOrInit", "computedTry", "preparedTry",
         "computedWrite", "preparedWrite", "computedInit", "preparedInit",
         "preparedValue", "tryInsert", "setValue")),
}

SYMBOLS = {
    "memoStart": memo.SYMBOLS["memoStart"],
    "computedForce": (0xc90c, 168,
        "__RINvMs0_NtNtCsdnanKjkF2cC_3std4sync4onceNtB6_4Once15call_once_forceNCINvMNtB8_9once_lockINtB"
        "19_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_mo"
        "del11transaction6signed5model21TransactionEntrypointEE10initializeNCINvB18_11get_or_initNCINvM"
        "sd_B2r_NtB2r_18EntrypointHashMemo18get_or_try_computeNCNvMsl_B2r_NtB2p_17SignedTransaction24me"
        "moized_entrypoint_hash0E0E0zE0EB2v_"),
    "preparedForce": (0xc9b4, 168,
        "__RINvMs0_NtNtCsdnanKjkF2cC_3std4sync4onceNtB6_4Once15call_once_forceNCINvMNtB8_9once_lockINtB"
        "19_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_mo"
        "del11transaction6signed5model21TransactionEntrypointEE10initializeNCINvB18_11get_or_initNCNvB1"
        "8_10try_insert0E0zE0EB2v_"),
    "computedTake": (0x12e6e8, 128,
        "__RNCINvMs0_NtNtCsdnanKjkF2cC_3std4sync4onceNtB8_4Once15call_once_forceNCINvMNtBa_9once_lockIN"
        "tB1b_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_"
        "model11transaction6signed5model21TransactionEntrypointEE10initializeNCINvB1a_11get_or_initNCIN"
        "vMsd_B2t_NtB2t_18EntrypointHashMemo18get_or_try_computeNCNvMsl_B2t_NtB2r_17SignedTransaction24"
        "memoized_entrypoint_hash0E0E0zE0E0B2x_"),
    "preparedTake": (0x12e768, 128,
        "__RNCINvMs0_NtNtCsdnanKjkF2cC_3std4sync4onceNtB8_4Once15call_once_forceNCINvMNtBa_9once_lockIN"
        "tB1b_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_"
        "model11transaction6signed5model21TransactionEntrypointEE10initializeNCINvB1a_11get_or_initNCNv"
        "B1a_10try_insert0E0zE0E0B2x_"),
    "computedVtable": (0x488cc4, 40,
        "__RNSNvYNCINvMs0_NtNtCsdnanKjkF2cC_3std4sync4onceNtBd_4Once15call_once_forceNCINvMNtBf_9once_l"
        "ockINtB1g_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_"
        "data_model11transaction6signed5model21TransactionEntrypointEE10initializeNCINvB1f_11get_or_ini"
        "tNCINvMsd_B2y_NtB2y_18EntrypointHashMemo18get_or_try_computeNCNvMsl_B2y_NtB2w_17SignedTransact"
        "ion24memoized_entrypoint_hash0E0E0zE0E0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTRNtBd_9O"
        "nceStateEE9call_once6vtableB2C_"),
    "preparedVtable": (0x488cec, 40,
        "__RNSNvYNCINvMs0_NtNtCsdnanKjkF2cC_3std4sync4onceNtBd_4Once15call_once_forceNCINvMNtBf_9once_l"
        "ockINtB1g_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_"
        "data_model11transaction6signed5model21TransactionEntrypointEE10initializeNCINvB1f_11get_or_ini"
        "tNCNvB1f_10try_insert0E0zE0E0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTRNtBd_9OnceStateEE"
        "9call_once6vtableB2C_"),
    "computedCall": (0x9f9108, 52,
        "__RNvYNCINvMs0_NtNtCsdnanKjkF2cC_3std4sync4onceNtBb_4Once15call_once_forceNCINvMNtBd_9once_loc"
        "kINtB1e_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_da"
        "ta_model11transaction6signed5model21TransactionEntrypointEE10initializeNCINvB1d_11get_or_initN"
        "CINvMsd_B2w_NtB2w_18EntrypointHashMemo18get_or_try_computeNCNvMsl_B2w_NtB2u_17SignedTransactio"
        "n24memoized_entrypoint_hash0E0E0zE0E0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTRNtBb_9Onc"
        "eStateEE9call_onceB2A_"),
    "preparedCall": (0x9f913c, 52,
        "__RNvYNCINvMs0_NtNtCsdnanKjkF2cC_3std4sync4onceNtBb_4Once15call_once_forceNCINvMNtBd_9once_loc"
        "kINtB1e_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_da"
        "ta_model11transaction6signed5model21TransactionEntrypointEE10initializeNCINvB1d_11get_or_initN"
        "CNvB1d_10try_insert0E0zE0E0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTRNtBb_9OnceStateEE9c"
        "all_onceB2A_"),
    "computedValue": (0x2da974, 20,
        "__RNCINvMsd_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtB8_18EntrypointHashMemo1"
        "8get_or_try_computeNCNvMsl_B8_NtNtB8_5model17SignedTransaction24memoized_entrypoint_hash0E0Bc_"),
    "computedStart": (0x10d8c0, 60,
        "__RINvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB3_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4h"
        "ash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntry"
        "pointEE10initializeNCINvB2_11get_or_initNCINvMsd_B1G_NtB1G_18EntrypointHashMemo18get_or_try_co"
        "mputeNCNvMsl_B1G_NtB1E_17SignedTransaction24memoized_entrypoint_hash0E0E0zEB1K_"),
    "preparedStart": (0x10d8fc, 60,
        "__RINvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB3_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4h"
        "ash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntry"
        "pointEE10initializeNCINvB2_11get_or_initNCNvB2_10try_insert0E0zEB1K_"),
    "getOrInit": (0x10d938, 20,
        "__RINvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB3_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4h"
        "ash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntry"
        "pointEE11get_or_initNCINvMsd_B1G_NtB1G_18EntrypointHashMemo18get_or_try_computeNCNvMsl_B1G_NtB"
        "1E_17SignedTransaction24memoized_entrypoint_hash0E0EB1K_"),
    "computedTry": (0x10d94c, 132,
        "__RINvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB3_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4h"
        "ash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntry"
        "pointEE15get_or_try_initNCINvB2_11get_or_initNCINvMsd_B1G_NtB1G_18EntrypointHashMemo18get_or_t"
        "ry_computeNCNvMsl_B1G_NtB1E_17SignedTransaction24memoized_entrypoint_hash0E0E0zEB1K_"),
    "preparedTry": (0x10d9d0, 132,
        "__RINvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB3_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4h"
        "ash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntry"
        "pointEE15get_or_try_initNCINvB2_11get_or_initNCNvB2_10try_insert0E0zEB1K_"),
    "computedWrite": (0x72ded4, 136,
        "__RNCINvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB5_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto"
        "4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEnt"
        "rypointEE10initializeNCINvB4_11get_or_initNCINvMsd_B1I_NtB1I_18EntrypointHashMemo18get_or_try_"
        "computeNCNvMsl_B1I_NtB1G_17SignedTransaction24memoized_entrypoint_hash0E0E0zE0B1M_"),
    "preparedWrite": (0x72df5c, 136,
        "__RNCINvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB5_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto"
        "4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEnt"
        "rypointEE10initializeNCINvB4_11get_or_initNCNvB4_10try_insert0E0zE0B1M_"),
    "computedInit": (0x72dfe4, 56,
        "__RNCINvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB5_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto"
        "4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEnt"
        "rypointEE11get_or_initNCINvMsd_B1I_NtB1I_18EntrypointHashMemo18get_or_try_computeNCNvMsl_B1I_N"
        "tB1G_17SignedTransaction24memoized_entrypoint_hash0E0E0B1M_"),
    "preparedInit": (0x72e01c, 56,
        "__RNCINvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB5_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto"
        "4hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEnt"
        "rypointEE11get_or_initNCNvB4_10try_insert0E0B1M_"),
    "preparedValue": (0x7849d8, 132,
        "__RNCNvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB4_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4"
        "hash6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntr"
        "ypointEE10try_insert0B1L_"),
    "tryInsert": (0x79a390, 172,
        "__RNvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB2_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4ha"
        "sh6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntryp"
        "ointEE10try_insertB1J_"),
    "setValue": (0x79a484, 120,
        "__RNvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB2_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4ha"
        "sh6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntryp"
        "ointEE3setB1J_"),
    "install": (0x42afd8, 60,
        "__RNvMse_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtB5_26PreparedEntrypointIden"
        "tity7install"),
    "compute": (0x301d34, 20,
        "__RNCNvMsl_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtNtB7_5model17SignedTransa"
        "ction24memoized_entrypoint_hash0Bb_"),
}

IMPORTS = {
    "memcpy": "_memcpy",
    "atomicStart": memo.SYMBOLS["atomicStart"][2],
    "onceCall": "__RNvMNtNtNtNtCsdnanKjkF2cC_3std3sys4sync4once5queueNtB2_4Once4call",
    "computeHash": (
        "__RNvMsl_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtNtB5_5model17SignedTransact"
        "ion23compute_entrypoint_hash"),
    "tryBranch": (
        "__RNvXsp_NtCs3bJEMBXHbwl_4core6resultINtB5_6ResultINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashO"
        "fNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntrypointENtN"
        "tCsjqhWWlAsSQy_6norito4core5ErrorENtNtNtB7_3ops9try_trait3Try6branchB1B_"),
    "fromResidual": (
        "__RNvXsq_NtCs3bJEMBXHbwl_4core6resultINtB5_6ResultINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashO"
        "fNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntrypointENtN"
        "tCsjqhWWlAsSQy_6norito4core5ErrorEINtNtNtB7_3ops9try_trait12FromResidualIBy_NtNtB7_7convert10I"
        "nfallibleB2V_EE13from_residualB1B_"),
}

PAGES = {
    "computedTable": (0xa01260, "l_anon.f60e626965b80c76f9c4f81ffada7e75.92"),
    "preparedTable": (0xa01288, "l_anon.f60e626965b80c76f9c4f81ffada7e75.93"),
    "location": (0xa01180, "l_anon.f60e626965b80c76f9c4f81ffada7e75.86"),
    "errorLocation": (0x9c2cc0, "l_anon.491838fdb2725f88b5fd051791f19d2b.75"),
}

RETAINED = {
    "computedForce": Region("computedForce", 0xc90c, (
        0xd10203ff, 0xa9077bfd, 0x9101c3fd, 0xf90007e0, 0xf9000be1, 0x52800028,
        0x381ff3a8, 0x52800041, 0x94000000, 0xf9000fe0, 0x14000001, 0xf9400fe8,
        0xb4000308, 0x14000001, 0xf94007e0, 0xf9400be8, 0x381ff3bf, 0x3dc00100,
        0x3c9d03a0, 0xf9400908, 0xf81e03a8, 0x3cdd03a0, 0x910083e8, 0x3d800be0,
        0xf85e03a9, 0xf9001be9, 0xd10043a2, 0xf81f03a8, 0x52800028, 0x12000101,
        0x90000003, 0x91000063, 0x90000004, 0x91000084, 0x94000000, 0x14000002,
        0x14000003, 0x14000001, 0x14000001, 0xa9477bfd, 0x910203ff, 0xd65f03c0), ((8, "atomicStart"), (34, "onceCall"))),
    "preparedForce": Region("preparedForce", 0xc9b4, (
        0xd10203ff, 0xa9077bfd, 0x9101c3fd, 0xf90007e0, 0xf9000be1, 0x52800028,
        0x381ff3a8, 0x52800041, 0x94000000, 0xf9000fe0, 0x14000001, 0xf9400fe8,
        0xb4000308, 0x14000001, 0xf94007e0, 0xf9400be8, 0x381ff3bf, 0x3dc00100,
        0x3c9d03a0, 0xf9400908, 0xf81e03a8, 0x3cdd03a0, 0x910083e8, 0x3d800be0,
        0xf85e03a9, 0xf9001be9, 0xd10043a2, 0xf81f03a8, 0x52800028, 0x12000101,
        0x90000003, 0x91000063, 0x90000004, 0x91000084, 0x94000000, 0x14000002,
        0x14000003, 0x14000001, 0x14000001, 0xa9477bfd, 0x910203ff, 0xd65f03c0), ((8, "atomicStart"), (34, "onceCall"))),
    "computedTake": Region("computedTake", 0x12e6e8, (
        0xd101c3ff, 0xa9067bfd, 0x910183fd, 0xf90007e1, 0xf9400009, 0xf81e83bf,
        0x3dc00120, 0x3d800fe0, 0xf9400928, 0xf90023e8, 0x3cde83a0, 0x3d800120,
        0xf85f83a8, 0xf9000928, 0xf9401be8, 0xf1000108, 0x9a9f07e8, 0x37000048,
        0x1400000b, 0xf94007e1, 0x3dc00fe0, 0x910043e0, 0x3d8007e0, 0xf94023e8,
        0xf90013e8, 0x94000000, 0xa9467bfd, 0x9101c3ff, 0xd65f03c0), ((25, "computedWrite"),)),
    "preparedTake": Region("preparedTake", 0x12e768, (
        0xd101c3ff, 0xa9067bfd, 0x910183fd, 0xf90007e1, 0xf9400009, 0xf81e83bf,
        0x3dc00120, 0x3d800fe0, 0xf9400928, 0xf90023e8, 0x3cde83a0, 0x3d800120,
        0xf85f83a8, 0xf9000928, 0xf9401be8, 0xf1000108, 0x9a9f07e8, 0x37000048,
        0x1400000b, 0xf94007e1, 0x3dc00fe0, 0x910043e0, 0x3d8007e0, 0xf94023e8,
        0xf90013e8, 0x94000000, 0xa9467bfd, 0x9101c3ff, 0xd65f03c0), ((25, "preparedWrite"),)),
    "computedVtable": Region("computedVtable", 0x488cc4, (
        0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90007e1, 0xf9400000, 0xf94007e1,
        0x94000000, 0xa9417bfd, 0x910083ff, 0xd65f03c0), ((6, "computedCall"),)),
    "preparedVtable": Region("preparedVtable", 0x488cec, (
        0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90007e1, 0xf9400000, 0xf94007e1,
        0x94000000, 0xa9417bfd, 0x910083ff, 0xd65f03c0), ((6, "preparedCall"),)),
    "computedCall": Region("computedCall", 0x9f9108, (
        0xd10083ff, 0xa9017bfd, 0x910043fd, 0xaa0003e8, 0x910003e0, 0xf90003e8,
        0xf90007e1, 0xf94007e1, 0x94000000, 0x14000001, 0xa9417bfd, 0x910083ff,
        0xd65f03c0), ((8, "computedTake"),)),
    "preparedCall": Region("preparedCall", 0x9f913c, (
        0xd10083ff, 0xa9017bfd, 0x910043fd, 0xaa0003e8, 0x910003e0, 0xf90003e8,
        0xf90007e1, 0xf94007e1, 0x94000000, 0x14000001, 0xa9417bfd, 0x910083ff,
        0xd65f03c0), ((8, "preparedTake"),)),
    "computedValue": Region("computedValue", 0x2da974, (
        0x3dc00000, 0x3d800100, 0x3dc00400, 0x3d800500, 0xd65f03c0)),
    "computedStart": Region("computedStart", 0x10d8c0, (
        0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xaa0103e8, 0x910023e1, 0xf90007e8,
        0xf9000be0, 0x91001fe8, 0xf9000fe8, 0x91008000, 0x94000000, 0x14000001,
        0xa9427bfd, 0x9100c3ff, 0xd65f03c0), ((10, "computedForce"),)),
    "preparedStart": Region("preparedStart", 0x10d8fc, (
        0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xaa0103e8, 0x910023e1, 0xf90007e8,
        0xf9000be0, 0x91001fe8, 0xf9000fe8, 0x91008000, 0x94000000, 0x14000001,
        0xa9427bfd, 0x9100c3ff, 0xd65f03c0), ((10, "preparedForce"),)),
    "getOrInit": Region("getOrInit", 0x10d938, (
        0xa9bf7bfd, 0x910003fd, 0x94000000, 0xa8c17bfd, 0xd65f03c0), ((2, "computedTry"),)),
    "computedTry": Region("computedTry", 0x10d94c, (
        0xd10103ff, 0xa9037bfd, 0x9100c3fd, 0xf90003e0, 0xf90007e1, 0x52800028,
        0x381ff3a8, 0x91008000, 0x52800041, 0x94000000, 0xf9000be0, 0x14000001,
        0xf9400be8, 0xb40000e8, 0x14000001, 0xf94007e1, 0xf94003e0, 0x381ff3bf,
        0x94000000, 0x14000006, 0xf94003e8, 0xf81f03a8, 0xf85f03a8, 0xf9000fe8,
        0x14000005, 0x14000001, 0xf94003e8, 0xf9000fe8, 0x14000001, 0xf9400fe0,
        0xa9437bfd, 0x910103ff, 0xd65f03c0), ((9, "atomicStart"), (18, "computedStart"))),
    "preparedTry": Region("preparedTry", 0x10d9d0, (
        0xd10103ff, 0xa9037bfd, 0x9100c3fd, 0xf90003e0, 0xf90007e1, 0x52800028,
        0x381ff3a8, 0x91008000, 0x52800041, 0x94000000, 0xf9000be0, 0x14000001,
        0xf9400be8, 0xb40000e8, 0x14000001, 0xf94007e1, 0xf94003e0, 0x381ff3bf,
        0x94000000, 0x14000006, 0xf94003e8, 0xf81f03a8, 0xf85f03a8, 0xf9000fe8,
        0x14000005, 0x14000001, 0xf94003e8, 0xf9000fe8, 0x14000001, 0xf9400fe0,
        0xa9437bfd, 0x910103ff, 0xd65f03c0), ((9, "atomicStart"), (18, "preparedStart"))),
    "computedWrite": Region("computedWrite", 0x72ded4, (
        0xd10343ff, 0xa90c7bfd, 0x910303fd, 0xf90007e0, 0xf9400000, 0x910043e8,
        0x94000000, 0x14000001, 0xf94007e8, 0x3dc007e0, 0x3d800fe0, 0x3dc00be0,
        0x3d8013e0, 0xf9400508, 0x3dc00fe0, 0x3c9d03a0, 0x3dc013e0, 0x3c9e03a0,
        0x3cdd03a0, 0x3c9b03a0, 0x3cde03a0, 0x3c9c03a0, 0x3cdb03a0, 0x3d8017e0,
        0x3cdc03a0, 0x3d801be0, 0x3dc017e0, 0x3d800100, 0x3dc01be0, 0x3d800500,
        0x14000001, 0xa94c7bfd, 0x910343ff, 0xd65f03c0), ((6, "computedInit"),)),
    "preparedWrite": Region("preparedWrite", 0x72df5c, (
        0xd10343ff, 0xa90c7bfd, 0x910303fd, 0xf90007e0, 0xf9400000, 0x910043e8,
        0x94000000, 0x14000001, 0xf94007e8, 0x3dc007e0, 0x3d800fe0, 0x3dc00be0,
        0x3d8013e0, 0xf9400508, 0x3dc00fe0, 0x3c9d03a0, 0x3dc013e0, 0x3c9e03a0,
        0x3cdd03a0, 0x3c9b03a0, 0x3cde03a0, 0x3c9c03a0, 0x3cdb03a0, 0x3d8017e0,
        0x3cdc03a0, 0x3d801be0, 0x3dc017e0, 0x3d800100, 0x3dc01be0, 0x3d800500,
        0x14000001, 0xa94c7bfd, 0x910343ff, 0xd65f03c0), ((6, "preparedInit"),)),
    "computedInit": Region("computedInit", 0x72dfe4, (
        0xd10103ff, 0xa9037bfd, 0x9100c3fd, 0xf90007e8, 0x910043e8, 0x94000000,
        0xf94007e8, 0x3dc007e0, 0x3d800100, 0x3dc00be0, 0x3d800500, 0xa9437bfd,
        0x910103ff, 0xd65f03c0), ((5, "computedValue"),)),
    "preparedInit": Region("preparedInit", 0x72e01c, (
        0xd10103ff, 0xa9037bfd, 0x9100c3fd, 0xf90007e8, 0x910043e8, 0x94000000,
        0xf94007e8, 0x3dc007e0, 0x3d800100, 0x3dc00be0, 0x3d800500, 0xa9437bfd,
        0x910103ff, 0xd65f03c0), ((5, "preparedValue"),)),
    "preparedValue": Region("preparedValue", 0x7849d8, (
        0xd10203ff, 0xa9077bfd, 0x9101c3fd, 0xf90007e8, 0xaa0003e1, 0xf9000be1,
        0xd10087a8, 0xf9000fe8, 0x381df3bf, 0x9100bbe0, 0x52800428, 0xaa0803e2,
        0xf90013e2, 0x94000000, 0xf9400be0, 0xf9400fe1, 0xf94013e2, 0x94000000,
        0x3940bbe8, 0x37000048, 0x1400000a, 0xf94007e8, 0x9100bbe9, 0x3cc01120,
        0x3d800100, 0x3cc11120, 0x3d800500, 0xa9477bfd, 0x910203ff, 0xd65f03c0), ((13, "memcpy"), (17, "memcpy"))),
    "tryInsert": Region("tryInsert", 0x79a390, (
        0xd10283ff, 0xa9097bfd, 0x910243fd, 0xf90007e8, 0xaa0103e8, 0x3dc00100,
        0x91007fe1, 0x3c801020, 0x3dc00500, 0x3c811020, 0x52800028, 0x39007fe8,
        0x94000000, 0xf9000be0, 0x14000001, 0x39407fe8, 0x37000048, 0x14000012,
        0xf94007e0, 0xf9400be8, 0x91007fe9, 0x3cc01120, 0x3d8013e0, 0x3cc11120,
        0x3d8017e0, 0xd100a3a1, 0xf81d83a8, 0x3dc013e0, 0x3c808020, 0x3dc017e0,
        0x3c818020, 0x52800508, 0xaa0803e2, 0x94000000, 0x14000006, 0xf94007e8,
        0xf9400be9, 0xf9000509, 0xf900011f, 0x14000001, 0xa9497bfd, 0x910283ff,
        0xd65f03c0), ((12, "preparedTry"), (33, "memcpy"))),
    "setValue": Region("setValue", 0x79a484, (
        0xd10183ff, 0xa9057bfd, 0x910143fd, 0xf90003e8, 0x910023e8, 0x94000000,
        0xf94007e8, 0xf1000108, 0x9a9f07e8, 0x37000048, 0x1400000e, 0xf94003e9,
        0x910023e8, 0x3cc08100, 0x3c9e03a0, 0x3cc18100, 0x3c9f03a0, 0x3cde03a0,
        0x3c801120, 0x3cdf03a0, 0x3c811120, 0x52800028, 0x39000128, 0x14000004,
        0xf94003e8, 0x3900011f, 0x14000001, 0xa9457bfd, 0x910183ff, 0xd65f03c0), ((5, "tryInsert"),)),
    "install": Region("install", 0x42afd8, (
        0xd10183ff, 0xa9057bfd, 0x910143fd, 0xf9400009, 0x3cc08000, 0xd10083a1,
        0x3c9e03a0, 0x3cc18000, 0x3c9f03a0, 0x91003fe8, 0x91076120, 0x94000000,
        0xa9457bfd, 0x910183ff, 0xd65f03c0), ((11, "setValue"),)),
    "compute": Region("compute", 0x301d34, (
        0xa9bf7bfd, 0x910003fd, 0x94000000, 0xa8c17bfd, 0xd65f03c0), ((2, "computeHash"),)),
    "computedCold": Region("memoStart", 0x25e39c, (
        0xf94023e0, 0x3818f3bf, 0x9103c3e8, 0x94000000, 0x14000004), ((3, "compute"),)),
    "computedBranch": Region("memoStart", 0x25e3bc, (
        0x910243e8, 0x9103c3e0, 0x94000000, 0x14000001, 0x394243e8, 0x53001d08,
        0x7103fd08, 0x9a9f07e8, 0x37000048, 0x14000013), ((2, "tryBranch"),)),
    "computedError": Region("memoStart", 0x25e3e4, (
        0x910243e1, 0x910543e0, 0xf9000be0, 0x52800c08, 0xaa0803e2, 0xf9000fe2,
        0x94000000, 0xf9400be1, 0xf9400fe2, 0xd101c3a0, 0xf90013e0, 0x94000000,
        0xf94013e0, 0xf9401be8, 0x90000001, 0x91000021, 0x94000000, 0x14000022), ((6, "memcpy"), (11, "memcpy"), (16, "fromResidual"))),
    "computedErrorBack": Region("memoStart", 0x25e4b0, (
        0x17ffffc0,)),
    "computedSubmit": Region("memoStart", 0x25e42c, (
        0xf9401fe0, 0xf94017e8, 0x910243e9, 0x3cc01120, 0x3d800100, 0x3cc11120,
        0x3d800500, 0x3dc00100, 0x9101c3e1, 0x3d801fe0, 0x3dc00500, 0x3d8023e0,
        0x94000000, 0xf90007e0, 0x14000001, 0xf9401be9, 0xf94017e8, 0xf94007ea,
        0x3dc00140, 0x3d800900, 0x3dc00540, 0x3d800d00, 0x3dc00900, 0x3c801120,
        0x3dc00d00, 0x3c811120, 0x52801fe8, 0x39000128, 0x14000001), ((12, "getOrInit"),)),
}

# Page operands are relative to the beginnings of retained windows.
PAGE_SITES = {
    "computedForce": ((30, "computedTable"), (32, "location")),
    "preparedForce": ((30, "preparedTable"), (32, "location")),
    "computedError": ((14, "errorLocation"),),
}


def const_section(data: bytes):
    """Read the fifth section of the pinned objects with page references."""
    pos = 32
    for _ in range(struct.unpack_from("<I", data, 16)[0]):
        cmd, size = struct.unpack_from("<II", data, pos)
        if cmd == 0x19:
            require(size >= 72 + 5*80, "missing writer data section")
            section = struct.unpack_from("<16s16sQQ4I", data, pos+72+4*80)
            name, seg, base, length, raw, _, rel, count = section
            require((name.rstrip(b"\0"), seg.rstrip(b"\0")) == (b"__const", b"__DATA"),
                    "wrong writer data section")
            require(max(raw+length, rel+8*count) <= len(data), "writer data out of range")
            view = memoryview(data)
            return base, view[raw:raw+length], view[rel:rel+8*count]
        pos += size
    raise ValueError("missing writer segment")


def check_member(data: bytes, owners: tuple[str, ...]) -> None:
    """Bind each BL and pointer slot to its own nlist item, even for identical code."""
    code, relocs, symbols, start, end = tables(data)

    def name(offset: int) -> str:
        stop = data.find(b"\0", start+offset, end)
        require(stop >= 0, "unterminated writer symbol")
        return data[start+offset:stop].decode()

    by_pc = {SYMBOLS[k][0]: k for k in owners}
    starts = {len(code)}
    definitions = {}
    for idx, (offset, ty, sec, _, pc) in enumerate(struct.iter_unpack("<IBBHQ", symbols)):
        if sec == 1 and ty & 14 == 14:
            starts.add(pc)
            key = by_pc.get(pc)
            if key and name(offset) == SYMBOLS[key][2]:
                require(key not in definitions, f"duplicate writer symbol {key}")
                require(ty == BINDINGS.get(key, 15),
                        f"wrong writer binding {key}")
                definitions[key] = idx
    require(definitions.keys() == set(owners), "writer symbol missing")
    edges = sorted(starts)
    for key in owners:
        pc, length, _ = SYMBOLS[key]
        require(pc+length <= len(code) and edges[bisect_right(edges, pc)] == pc+length,
                f"wrong writer extent {key}")

    def resolve(info: int, kind: int, target: str):
        idx = info & 0xffffff
        require(info >> 24 == kind and (idx+1)*16 <= len(symbols), "invalid writer relocation")
        offset, ty, sec, _, addr = struct.unpack_from("<IBBHQ", symbols, idx*16)
        if target in PAGES:
            require((ty, sec) == (14, 5) and (addr, name(offset)) == PAGES[target],
                    f"wrong page reference {target}")
        elif target in definitions:
            require(idx == definitions[target], f"wrong local writer target {target}")
        else:
            expected = IMPORTS[target] if target in IMPORTS else SYMBOLS[target][2]
            require((ty, sec, addr, name(offset)) == (1, 0, 0, expected), f"wrong writer import {target}")

    pcs = set()
    targets = {}
    pages = set()
    for key, r in RETAINED.items():
        if r.owner not in owners:
            continue
        require(struct.unpack_from(f"<{len(r.words)}I", code, r.pc) == r.words, f"{key} words differ")
        pcs.update(r.pc + i*4 for i in range(len(r.words)))
        for i, target in r.calls:
            targets[r.pc + i*4] = (BR26, target)
        for i, target in PAGE_SITES.get(key, ()):
            pages.add(target)
            targets[r.pc + i*4] = (PAGE21, target)
            targets[r.pc + i*4+4] = (PAGEOFF12, target)
    for pc, info in struct.iter_unpack("<II", relocs):
        if pc & ~3 in pcs:
            require(pc in targets, "unexpected or duplicate writer relocation")
            resolve(info, *targets.pop(pc))
    require(not targets, "missing writer relocation")

    if pages:
        base, buf, pointers = const_section(data)
        for key in pages:
            off = PAGES[key][0] - base
            require(0 <= off < len(buf), "wrong writer page section")
            if not key.endswith("Table"):
                continue
            require(off % 8 == 0 and off+40 <= len(buf) and
                    struct.unpack_from("<5Q", buf, off) == VTABLE, "wrong closure vtable")
            prefix = key.removesuffix("Table")
            slots = {off+24: prefix+"Vtable", off+32: prefix+"Take"}
            for pos, info in struct.iter_unpack("<II", pointers):
                if off <= pos < off+40:
                    require(pos in slots, "unexpected closure slot")
                    resolve(info, POINTER, slots.pop(pos))
            require(not slots, "missing closure slot")


def archive(deps: Path) -> None:
    """Check each distinct member of the pinned data model artifact."""
    path = deps / digest.MODEL
    with path.open("rb") as f:
        sha = hashlib.file_digest(f, "sha256").hexdigest()
    require(sha == digest.ARCHIVES[digest.MODEL], "writer archive SHA-256 differs")
    print(digest.MODEL, "archive SHA-256", sha)
    members = subprocess.check_output(["ar", "-t", str(path)], text=True).splitlines()
    for member, (expected, owners) in MEMBERS.items():
        require(members.count(member) == 1, f"expected one {member}")
        data = subprocess.check_output(["ar", "-p", str(path), member])
        require(hashlib.sha256(data).hexdigest() == expected, f"{member} SHA-256 differs")
        check_member(data, owners)
        print(member, "member SHA-256", expected)
        del data


def check(source: str, records: dict[str, Region]) -> None:
    """Compare retained Lean instructions and both raw tables with the pinned records."""
    require(records == RETAINED, "writer records differ")
    require(sorted(k for _, keys in MEMBERS.values() for k in keys) == sorted(SYMBOLS),
            "incomplete writer symbol inventory")
    for key, r in records.items():
        base, size, _ = SYMBOLS[r.owner]
        require(base <= r.pc and r.pc+4*len(r.words) <= base+size, "writer window outside symbol")
        require(tuple(i for i, w in enumerate(r.words) if w >> 26 == 37) == tuple(i for i, _ in r.calls)
                and all(r.words[i] == 0x94000000 and (t in IMPORTS or t in SYMBOLS)
                        for i, t in r.calls), f"untracked writer call {key}")
        lean_region(source, key, r)
    for key in ("computedTable", "preparedTable"):
        lean_region(source, key, Region(key, PAGES[key][0], VTABLE))


def main() -> None:
    """Compare the Lean and object views of publication."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", required=True)
    parser.add_argument("--deps", type=Path, help="pinned dependency directory")
    args = parser.parse_args()
    check(LEAN.read_text(encoding="utf8"), RETAINED)
    if args.deps:
        archive(args.deps)
    words = sum(len(r.words) for r in RETAINED.values())
    calls = sum(len(r.calls) for r in RETAINED.values())
    print(f"Matched {len(RETAINED)} writer windows, {words} arm64 words, {calls} BR26 sites, "
          "10 page operands and 4 vtable pointers.")


if __name__ == "__main__":
    main()
