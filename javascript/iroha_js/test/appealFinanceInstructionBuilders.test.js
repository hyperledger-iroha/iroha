import { test as baseTest } from "node:test";
import assert from "node:assert/strict";
import {
  buildCancelAssetLockInstruction,
  buildSetAssetTransferAvailabilityInstruction,
  buildSetAssetTransferBlacklistInstruction,
  buildSetAssetTransferControlInstruction,
  CANCEL_ASSET_LOCK_MAX_LOCK_ID_UTF8_BYTES_V1,
} from "../src/instructionBuilders.js";
import { blake2b256 } from "../src/blake2b.js";
import {
  noritoDecodeInstruction,
  noritoEncodeInstruction,
} from "../src/norito.js";
import { AccountAddress } from "../src/address.js";
import {
  makeNativeTest,
  nativeBinding,
  noritoRequiredMethods,
} from "./helpers/native.js";
import {
  assertNativeInstructionAdapterParity,
  normalizedHashHex,
  toByteArray,
  withNativeInstructionCodec,
} from "./helpers/instructionCodec.js";

const test = makeNativeTest(baseTest, { require: noritoRequiredMethods });
const SORA_I105_DISCRIMINANT = 0x2f1;
const ACCOUNT_SIGNATORY =
  "ED0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03";
const ACCOUNT_PUBLIC_KEY = Buffer.from(ACCOUNT_SIGNATORY.slice(6), "hex");
const ACCOUNT_ID = AccountAddress.fromAccount({
  algorithm: "ed25519", publicKey: ACCOUNT_PUBLIC_KEY,
}).toI105(SORA_I105_DISCRIMINANT);
const ASSET_DEFINITION_ID = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
const CANCEL_ASSET_LOCK_ESCROW_ID =
  "hash:996264C84790C64086AAB0EF693A1D33EC18FC0B1C1229774C461A00939A6687#F2BD";

baseTest("buildCancelAssetLockInstruction emits the exact two-field V1 payload", () => {
  const instruction = buildCancelAssetLockInstruction({
    lockId: "merchant-lock-001",
    expectedRemainingAmount: "1500",
  });
  assert.deepEqual(instruction, {
    CancelAssetLock: {
      escrow_id: CANCEL_ASSET_LOCK_ESCROW_ID,
      expected_remaining_amount: "1500",
    },
  });
  assert.equal(
    instruction.CancelAssetLock.escrow_id,
    normalizedHashHex(blake2b256(Buffer.from("merchant-lock-001", "utf8"))),
  );
});

baseTest("buildSetAssetTransferAvailabilityInstruction emits exact CAS state", () => {
  assert.deepEqual(
    buildSetAssetTransferAvailabilityInstruction({
      accountId: ACCOUNT_ID,
      assetDefinitionId: ASSET_DEFINITION_ID,
      expectedRevision: 7,
      incoming: "Disabled",
      outgoing: "Enabled",
      reason: "suspend incoming retail transfers",
    }),
    {
      SetAssetTransferAvailability: {
        account_id: ACCOUNT_ID,
        asset_definition_id: ASSET_DEFINITION_ID,
        expected_revision: "7",
        incoming: "Disabled",
        outgoing: "Enabled",
        reason: "suspend incoming retail transfers",
      },
    },
  );
  assert.equal(
    buildSetAssetTransferAvailabilityInstruction({
      accountId: ACCOUNT_ID,
      assetDefinitionId: ASSET_DEFINITION_ID,
      expectedRevision: 0n,
      incoming: "Enabled",
      outgoing: "Enabled",
    }).SetAssetTransferAvailability.reason,
    null,
  );
});

baseTest("asset availability builder rejects ambiguous or noncanonical input", () => {
  const valid = {
    accountId: ACCOUNT_ID,
    assetDefinitionId: ASSET_DEFINITION_ID,
    expectedRevision: 0,
    incoming: "Enabled",
    outgoing: "Disabled",
  };
  for (const [field, value] of [
    ["incoming", "enabled"],
    ["outgoing", "Frozen"],
    ["expectedRevision", -1],
    ["reason", ""],
    ["reason", " padded"],
    ["reason", "line\u000abreached"],
    ["reason", "ר".repeat(257)],
    ["accountId", ` ${ACCOUNT_ID}`],
    ["assetDefinitionId", `${ASSET_DEFINITION_ID} `],
  ]) {
    assert.throws(
      () =>
        buildSetAssetTransferAvailabilityInstruction({
          ...valid,
          [field]: value,
        }),
      undefined,
      `accepted invalid ${field}`,
    );
  }
  assert.throws(
    () =>
      buildSetAssetTransferAvailabilityInstruction({
        ...valid,
        expected_revision: 0,
      }),
    /not supported/u,
  );
});

baseTest("native instruction adapter roundtrips directional asset availability", () => {
  const instruction = buildSetAssetTransferAvailabilityInstruction({
    accountId: ACCOUNT_ID,
    assetDefinitionId: ASSET_DEFINITION_ID,
    expectedRevision: 3,
    incoming: "Disabled",
    outgoing: "Enabled",
    reason: "operator review",
  });
  withNativeInstructionCodec(({
    noritoDecodeInstruction,
    noritoEncodeInstruction,
  }) => {
    const encoded = noritoEncodeInstruction(instruction, 753);
    assert.deepEqual(noritoDecodeInstruction(encoded, 753), instruction);
  });
});

test("asset availability preserves the complete u64 revision domain", () => {
  const instruction = buildSetAssetTransferAvailabilityInstruction({
    accountId: ACCOUNT_ID,
    assetDefinitionId: ASSET_DEFINITION_ID,
    expectedRevision: 0xffff_ffff_ffff_ffffn,
    incoming: "Enabled",
    outgoing: "Disabled",
  });
  assert.equal(
    instruction.SetAssetTransferAvailability.expected_revision,
    "18446744073709551615",
  );
  withNativeInstructionCodec(({
    noritoDecodeInstruction,
    noritoEncodeInstruction,
  }) => {
    const encoded = noritoEncodeInstruction(instruction, 753);
    assert.deepEqual(noritoDecodeInstruction(encoded, 753), instruction);
  });
  assert.throws(
    () =>
      buildSetAssetTransferAvailabilityInstruction({
        accountId: ACCOUNT_ID,
        assetDefinitionId: ASSET_DEFINITION_ID,
        expectedRevision: 0x1_0000_0000_0000_0000n,
        incoming: "Enabled",
        outgoing: "Disabled",
      }),
    /unsigned 64-bit/u,
  );
});

baseTest("native instruction adapter rejects noncanonical availability reasons", () => {
  const base = buildSetAssetTransferAvailabilityInstruction({
    accountId: ACCOUNT_ID,
    assetDefinitionId: ASSET_DEFINITION_ID,
    expectedRevision: 0,
    incoming: "Disabled",
    outgoing: "Enabled",
  });
  withNativeInstructionCodec(({ noritoEncodeInstruction }) => {
    for (const reason of ["line\u000abreached", "ר".repeat(257)]) {
      assert.throws(
        () =>
          noritoEncodeInstruction({
            SetAssetTransferAvailability: {
              ...base.SetAssetTransferAvailability,
              reason,
            },
          }, 753),
        undefined,
      );
    }
  });
});

test("public adapter and native codec byte-match for asset availability", () => {
  const instruction = buildSetAssetTransferAvailabilityInstruction({
    accountId: ACCOUNT_ID,
    assetDefinitionId: ASSET_DEFINITION_ID,
    expectedRevision: 3,
    incoming: "Disabled",
    outgoing: "Enabled",
    reason: "operator review",
  });
  assertNativeInstructionAdapterParity(
    instruction,
    "SetAssetTransferAvailability",
  );
});

baseTest("asset transfer blacklist builder and native instruction adapter use the native shape", () => {
  const instruction = buildSetAssetTransferBlacklistInstruction({
    accountId: ACCOUNT_ID,
    assetDefinitionId: ASSET_DEFINITION_ID,
    blacklisted: true,
  });
  assert.deepEqual(instruction, {
    SetAssetTransferBlacklist: {
      account_id: ACCOUNT_ID,
      asset_definition_id: ASSET_DEFINITION_ID,
      blacklisted: true,
    },
  });
  withNativeInstructionCodec(({
    noritoDecodeInstruction,
    noritoEncodeInstruction,
  }) => {
    const encoded = noritoEncodeInstruction(instruction, 753);
    assert.deepEqual(noritoDecodeInstruction(encoded, 753), instruction);
  });
  for (const blacklisted of [0, "true", null, undefined]) {
    assert.throws(() =>
      buildSetAssetTransferBlacklistInstruction({
        accountId: ACCOUNT_ID,
        assetDefinitionId: ASSET_DEFINITION_ID,
        blacklisted,
      }),
    );
  }
});

test("asset transfer control builder canonicalizes complete window caps", () => {
  const instruction = buildSetAssetTransferControlInstruction({
    accountId: ACCOUNT_ID,
    assetDefinitionId: ASSET_DEFINITION_ID,
    limits: [
      { window: "MONTH", capAmount: "3000.25" },
      { window: "DAY", capAmount: 1000n },
      { window: "WEEK", capAmount: null },
    ],
  });
  assert.deepEqual(instruction, {
    SetAssetTransferControl: {
      account_id: ACCOUNT_ID,
      asset_definition_id: ASSET_DEFINITION_ID,
      limits: [
        { window: "Day", cap_amount: "1000" },
        { window: "Week", cap_amount: null },
        { window: "Month", cap_amount: "3000.25" },
      ],
    },
  });
  withNativeInstructionCodec(({
    noritoDecodeInstruction,
    noritoEncodeInstruction,
  }) => {
    const encoded = noritoEncodeInstruction(instruction, 753);
    assert.deepEqual(noritoDecodeInstruction(encoded, 753), instruction);
  });
  assert.deepEqual(
    buildSetAssetTransferControlInstruction({
      accountId: ACCOUNT_ID,
      assetDefinitionId: ASSET_DEFINITION_ID,
      limits: [],
    }).SetAssetTransferControl.limits,
    [],
  );
});

baseTest("asset transfer control rejects ambiguous or noncanonical limits", () => {
  const build = (limits) =>
    buildSetAssetTransferControlInstruction({
      accountId: ACCOUNT_ID,
      assetDefinitionId: ASSET_DEFINITION_ID,
      limits,
    });
  for (const limits of [
    [{ window: "day", capAmount: "1" }],
    [{ window: "YEAR", capAmount: "1" }],
    [{ window: "DAY" }],
    [{ window: "DAY", capAmount: 1 }],
    [
      { window: "DAY", capAmount: "1" },
      { window: "DAY", capAmount: null },
    ],
    [{ window: "DAY", capAmount: "1", cap_amount: "1" }],
  ]) {
    assert.throws(() => build(limits));
  }
  const sparse = new Array(1);
  assert.throws(() => build(sparse), /must not contain holes/u);
  assert.throws(() => build(null), /must be an array/u);
});

test("public adapter and native codec byte-match for transfer blacklist and caps", () => {
  const instructions = [
    buildSetAssetTransferBlacklistInstruction({
      accountId: ACCOUNT_ID,
      assetDefinitionId: ASSET_DEFINITION_ID,
      blacklisted: false,
    }),
    buildSetAssetTransferControlInstruction({
      accountId: ACCOUNT_ID,
      assetDefinitionId: ASSET_DEFINITION_ID,
      limits: [
        { window: "DAY", capAmount: "125.5" },
        { window: "MONTH", capAmount: null },
      ],
    }),
  ];
  for (const instruction of instructions) {
    assertNativeInstructionAdapterParity(
      instruction,
      Object.keys(instruction)[0],
    );
  }
});

baseTest("buildCancelAssetLockInstruction rejects legacy and ambiguous inputs", () => {
  assert.throws(
    () => buildCancelAssetLockInstruction({ lockId: "merchant-lock-001" }),
    /expectedRemainingAmount/,
  );
  assert.throws(
    () =>
      buildCancelAssetLockInstruction({
        lockId: "merchant-lock-001",
        expectedRemainingAmount: "1",
        expected_remaining_amount: "1",
      }),
    /not supported/,
  );
  assert.throws(
    () =>
      buildCancelAssetLockInstruction({
        lockId: "",
        expectedRemainingAmount: "1",
      }),
    /non-empty string/,
  );
  assert.throws(
    () =>
      buildCancelAssetLockInstruction({
        lockId: " merchant-lock-001",
        expectedRemainingAmount: "1",
      }),
    /surrounding whitespace/,
  );
  for (const lockId of ["\uFEFFmerchant-lock-001", "merchant-lock-001\uFEFF"]) {
    assert.throws(
      () =>
        buildCancelAssetLockInstruction({
          lockId,
          expectedRemainingAmount: "1",
        }),
      /surrounding whitespace/,
    );
  }
  for (const lockId of ["\ud800", "\udfff", "merchant\ud800lock"]) {
    assert.throws(
      () =>
        buildCancelAssetLockInstruction({
          lockId,
          expectedRemainingAmount: "1",
        }),
      /unpaired UTF-16 surrogates/u,
    );
  }
  for (const expectedRemainingAmount of [0n, "0", "-1", "01", "1.0", "+1", 1]) {
    assert.throws(
      () =>
        buildCancelAssetLockInstruction({
          lockId: "merchant-lock-001",
          expectedRemainingAmount,
        }),
      undefined,
      `accepted invalid expected remaining amount ${String(expectedRemainingAmount)}`,
    );
  }
});

baseTest("buildCancelAssetLockInstruction bounds the exact UTF-8 lock-id preimage", () => {
  const exactBound = "🔒".repeat(1_024);
  assert.equal(Buffer.byteLength(exactBound, "utf8"), 4_096);
  assert.equal(CANCEL_ASSET_LOCK_MAX_LOCK_ID_UTF8_BYTES_V1, 4_096);
  assert.doesNotThrow(() =>
    buildCancelAssetLockInstruction({
      lockId: exactBound,
      expectedRemainingAmount: "1",
    }),
  );

  const overBound = `${exactBound}a`;
  assert.equal(Buffer.byteLength(overBound, "utf8"), 4_097);
  assert.throws(
    () =>
      buildCancelAssetLockInstruction({
        lockId: overBound,
        expectedRemainingAmount: "1",
      }),
    /at most 4096 UTF-8 bytes/u,
  );
});

baseTest("native instruction adapter roundtrips CancelAssetLock and rejects the legacy shape", () => {
  withNativeInstructionCodec(({
    noritoDecodeInstruction,
    noritoEncodeInstruction,
  }) => {
    const instruction = buildCancelAssetLockInstruction({
      lockId: "merchant-lock-001",
      expectedRemainingAmount: "1.25",
    });
    const encoded = noritoEncodeInstruction(instruction, 753);
    assert.deepEqual(noritoDecodeInstruction(encoded, 753), instruction);

    assert.throws(
      () =>
        noritoEncodeInstruction({
          CancelAssetLock: { escrow_id: instruction.CancelAssetLock.escrow_id },
        }, 753),
      /CancelAssetLock is missing field\(s\): expected_remaining_amount/u,
    );
    for (const expected_remaining_amount of ["0", "01", "1.0"]) {
      assert.throws(
        () =>
          noritoEncodeInstruction({
            CancelAssetLock: {
              escrow_id: instruction.CancelAssetLock.escrow_id,
              expected_remaining_amount,
            },
          }, 753),
        undefined,
        `native instruction adapter accepted ${expected_remaining_amount}`,
      );
    }
    for (const escrow_id of [
      CANCEL_ASSET_LOCK_ESCROW_ID.slice(5, 69),
      CANCEL_ASSET_LOCK_ESCROW_ID.replace(
        /^hash:([0-9A-F]+)#/u,
        (_, body) => `hash:${body.toLowerCase()}#`,
      ),
      CANCEL_ASSET_LOCK_ESCROW_ID.toLowerCase(),
    ]) {
      assert.throws(
        () =>
          noritoEncodeInstruction({
            CancelAssetLock: {
              ...instruction.CancelAssetLock,
              escrow_id,
            },
          }, 753),
        /canonical uppercase checksummed hash literal/u,
      );
    }
  });
});

test("public adapter and native codec byte-match and cross-decode CancelAssetLock V1", () => {
  const instruction = buildCancelAssetLockInstruction({
    lockId: "merchant-lock-001",
    expectedRemainingAmount: "1.25",
  });
  assert.equal(
    instruction.CancelAssetLock.escrow_id,
    CANCEL_ASSET_LOCK_ESCROW_ID,
  );

  const adapterEncoded = withNativeInstructionCodec(({ noritoEncodeInstruction }) =>
    noritoEncodeInstruction(instruction, 753),
  );
  const nativeEncoded = nativeBinding.noritoEncodeInstruction(
    JSON.stringify(instruction), 753,
  );
  assert.deepEqual(toByteArray(adapterEncoded), toByteArray(nativeEncoded));

  assert.deepEqual(
    JSON.parse(nativeBinding.noritoDecodeInstruction(adapterEncoded, 753)),
    instruction,
  );
  assert.deepEqual(
    withNativeInstructionCodec(({ noritoDecodeInstruction }) =>
      noritoDecodeInstruction(nativeEncoded, 753),
    ),
    instruction,
  );

  assert.throws(
    () =>
      nativeBinding.noritoEncodeInstruction(
        JSON.stringify({
          CancelAssetLock: {
            escrow_id: instruction.CancelAssetLock.escrow_id,
          },
        }), 753,
      ),
    /CancelAssetLock is missing field\(s\): expected_remaining_amount/u,
  );
  assert.throws(
    () =>
      nativeBinding.noritoEncodeInstruction(
        JSON.stringify({
          CancelAssetLock: {
            escrow_id: instruction.CancelAssetLock.escrow_id,
            expected_remaining_amount: "0",
          },
        }), 753,
      ),
    /must be positive/,
  );
  for (const escrowId of [
    instruction.CancelAssetLock.escrow_id.slice(5, 69),
    instruction.CancelAssetLock.escrow_id.toLowerCase(),
  ]) {
    assert.throws(
      () =>
        nativeBinding.noritoEncodeInstruction(
          JSON.stringify({
            CancelAssetLock: {
              ...instruction.CancelAssetLock,
              escrow_id: escrowId,
            },
          }), 753,
        ),
      /canonical|hash:|uppercase|checksum/u,
    );
  }
});
