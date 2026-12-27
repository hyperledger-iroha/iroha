import { signedTransactionSchemaHashHex } from "./fixtures/signedTransactionSchema.js";
import { test as baseTest } from "node:test";
import assert from "node:assert/strict";
import { ed25519 } from "@noble/curves/ed25519.js";
import {
  _createTransactionApi,
  buildMintAndTransferTransaction,
  buildRegisterDomainAndMintTransaction,
  buildRegisterAccountAndTransferTransaction,
  buildRegisterAssetDefinitionAndMintTransaction,
  buildRegisterAssetDefinitionMintAndTransferTransaction,
} from "../src/transaction.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import {
  LocalSigningContext,
  ToriiClient as BaseToriiClient,
} from "../src/toriiClient.js";
import { AccountAddress } from "../src/address.js";
import { NetworkId } from "../src/networkId.js";
import { TORII_TEST_NATIVE_BINDING } from "../src/toriiTestHooks.js";
import { makeNativeTest } from "./helpers/native.js";

const BASE_URL = "https://localhost:8080";
const PRIVATE_KEY = Buffer.alloc(32, 0x11);
const NETWORK_ID = NetworkId.parse(
  "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0",
);
const AUTHORITY_FEE_PAYMENT = Object.freeze({
  payer: "authority",
  chargeLimits: Object.freeze([]),
});
const NEW_ACCOUNT_PRIVATE_KEY = Buffer.alloc(32, 0x22);
const AUTHORITY_ID_RAW = AccountAddress.fromAccount({
  algorithm: "ed25519", publicKey: Buffer.from(ed25519.getPublicKey(PRIVATE_KEY)),
}).toI105();
const AUTHORITY_ID = i105FromEd25519AccountId(AUTHORITY_ID_RAW);
const AUTHORITY_ID_INPUT = i105FromEd25519AccountId(AUTHORITY_ID_RAW);
const NEW_ACCOUNT_ID_RAW = AccountAddress.fromAccount({
  algorithm: "ed25519", publicKey: Buffer.from(ed25519.getPublicKey(NEW_ACCOUNT_PRIVATE_KEY)),
}).toI105();
const NEW_ACCOUNT_ID = i105FromEd25519AccountId(NEW_ACCOUNT_ID_RAW);
const NEW_ACCOUNT_ID_INPUT = i105FromEd25519AccountId(NEW_ACCOUNT_ID_RAW);
const ASSET_DEFINITION_ID = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
const CANONICAL_ASSET_ID_INPUT = `${ASSET_DEFINITION_ID}#${AUTHORITY_ID}`;
const SECOND_CANONICAL_ASSET_ID_INPUT = `${ASSET_DEFINITION_ID}#${NEW_ACCOUNT_ID}`;
const ASSET_ID = CANONICAL_ASSET_ID_INPUT;
const ASSET_ID_INPUT = CANONICAL_ASSET_ID_INPUT;
const LOCAL_SIGNING_CONTEXT = new LocalSigningContext(NETWORK_ID, 753);
const CANONICAL_REQUEST_AUTH = Object.freeze({
  accountId: AUTHORITY_ID_RAW,
  privateKey: Buffer.alloc(32, 0x31),
});
const CANONICAL_SIGNED_TRANSACTION_NATIVE = Object.freeze({
  encodeSignedTransactionVersioned: (payload) => Buffer.from(payload),
});
class ToriiClient extends BaseToriiClient {
  constructor(baseUrl, options = {}) {
    super(baseUrl, {
      [TORII_TEST_NATIVE_BINDING]: CANONICAL_SIGNED_TRANSACTION_NATIVE,
      canonicalRequestAuth: CANONICAL_REQUEST_AUTH,
      localSigningContext: LOCAL_SIGNING_CONTEXT,
      ...options,
    });
  }
}
function acceptingTransport(fetchImpl, hashSignedTransaction) {
  return new ToriiClient(BASE_URL, {
    fetchImpl,
    [TORII_TEST_NATIVE_BINDING]: { ...CANONICAL_SIGNED_TRANSACTION_NATIVE, hashSignedTransaction },
  });
}

function acceptedSubmission(hash) {
  return new Response(null, {
    status: 202,
    headers: {
      "x-iroha-entrypoint-hash": hash,
      "x-iroha-signed-transaction-hash": hash,
    },
  });
}

const NODE_CAPABILITIES = {
  abi_version: 1,
  data_model_version: 5,
  signed_transaction_schema_hash_hex: signedTransactionSchemaHashHex,
  crypto: {
    sm: {
      enabled: false,
      allowed_signing: [],
      acceleration: {
        scalar: true,
        neon_sm3: false,
        neon_sm4: false,
        policy: "scalar",
      },
    },
    curves: {
      registry_version: 1,
      allowed_curve_ids: [1],
      allowed_curve_bitmap: [],
    },
  },
};

function pipelineTransactionStatus(hashBytes, kind, content = null) {
  const hashPrefix = Buffer.from(hashBytes).toString("hex");
  assert.ok(hashPrefix.length > 0 && hashPrefix.length <= 64);
  const hash = hashPrefix.padEnd(64, "0");
  const status =
    kind === "Applied"
      ? { kind, block_height: 7 }
      : { kind };
  return {
    hash,
    status: {
      ...status,
      ...(content === null ? {} : { content }),
    },
    scope: "global",
    resolved_from:
      kind === "Applied" || kind === "Rejected" || kind === "Expired"
        ? "state"
        : kind === "Queued"
          ? "queue"
          : "cache",
  };
}

const test = makeNativeTest(baseTest);

function i105FromEd25519AccountId(raw) {
  const trimmed = raw.trim();
  const atIndex = trimmed.lastIndexOf("@");
  if (atIndex === -1) {
    const { address } = AccountAddress.parseEncoded(trimmed);
    return address.toI105();
  }
  const signatory = trimmed.slice(0, atIndex).trim().toUpperCase();
  if (!signatory.startsWith("ED0120")) {
    throw new Error("expected ed25519 multihash signatory");
  }
  const publicKeyHex = signatory.slice(6);
  const publicKey = Buffer.from(publicKeyHex, "hex");
  return AccountAddress.fromAccount({ algorithm: "ed25519", publicKey }).toI105();
}

function encodeAssetIdForKnownAccount(assetDefinitionId, accountId) {
  assert.equal(assetDefinitionId, ASSET_DEFINITION_ID);
  if (accountId === AUTHORITY_ID || accountId === AUTHORITY_ID_INPUT) {
    return CANONICAL_ASSET_ID_INPUT;
  }
  if (accountId === NEW_ACCOUNT_ID || accountId === NEW_ACCOUNT_ID_INPUT) {
    return SECOND_CANONICAL_ASSET_ID_INPUT;
  }
  throw new Error(`unexpected account id for test asset encoding: ${accountId}`);
}

test("hashSignedTransaction delegates to native binding and returns hex", () => {
  const input = Buffer.from([0xde, 0xad]);
  const fakeHash = Buffer.from([0x01, 0x02, 0x03, 0x04]);
  withTransactionApi({ hashSignedTransaction: () => fakeHash }, (transaction) => {
    const result = transaction.hashSignedTransaction(input);
    assert.equal(result, fakeHash.toString("hex"));
  });
});

test("hashSignedTransactionPayload delegates to the native payload hasher", () => {
  const input = Buffer.from([0xca, 0xfe]);
  const fakeHash = Buffer.alloc(32, 0x5a);
  withTransactionApi({ hashSignedTransactionPayload: () => fakeHash }, (transaction) => {
    assert.equal(transaction.hashSignedTransactionPayload(input), fakeHash.toString("hex"));
    assert.deepEqual(
      transaction.hashSignedTransactionPayload(input, { encoding: "buffer" }),
      fakeHash,
    );
  });
});

test("decodeSignedTransaction parses the native JSON inspection envelope", () => {
  const input = Buffer.from([0xca, 0xfe]);
  const decoded = {
    payload: {
      domain: { kind: "network", value: NETWORK_ID.literal },
      authority: "account",
    },
  };
  withTransactionApi(
    { decodeSignedTransactionJson: () => JSON.stringify(decoded) },
    (transaction) => assert.deepEqual(transaction.decodeSignedTransaction(input, 753), decoded),
  );
  withTransactionApi(
    { decodeSignedTransactionJson: () => "[]" },
    (transaction) =>
      assert.throws(
        () => transaction.decodeSignedTransaction(input, 753),
        /must be an object/u,
      ),
  );
});

test("encodeContractArgumentRecord delegates exact JSON to the native encoder", () => {
  const calls = [];
  withTransactionApi(
    {
      encodeContractArgumentRecordJson: (schemaJson, payloadJson) => {
        calls.push([schemaJson, payloadJson]);
        return Buffer.from([1, 2, 3]);
      },
    },
    (transaction) => {
      assert.deepEqual(
        transaction.encodeContractArgumentRecord(
          { fields: [{ name: "amount" }] },
          { amount: 10 },
          753,
        ),
        Buffer.from([1, 2, 3]),
      );
    },
  );
  assert.deepEqual(calls, [
    ['{"fields":[{"name":"amount"}]}', '{"amount":10}'],
  ]);
  withTransactionApi(
    { encodeContractArgumentRecordJson: () => Buffer.alloc(0) },
    (transaction) =>
      assert.throws(
        () => transaction.encodeContractArgumentRecord(undefined, { amount: 10 }, 753),
        /must be JSON values/u,
      ),
  );
});

test("hashInstructionBatch serializes instructions and delegates to native", () => {
  const fakeHash = Buffer.alloc(32, 0x6b);
  const calls = [];
  withTransactionApi(
    {
      hashInstructionBatch: (instructions) => {
        calls.push(instructions);
        return fakeHash;
      },
    },
    (transaction) => {
      assert.equal(
        transaction.hashInstructionBatch([{ Log: { level: "INFO", msg: "bound" } }], 753),
        fakeHash.toString("hex"),
      );
      assert.deepEqual(
        transaction.hashInstructionBatch(
          [JSON.stringify({ Fail: { message: "stop" } })],
          753,
          { encoding: "buffer" },
        ),
        fakeHash,
      );
    },
  );
  assert.deepEqual(calls, [
    [JSON.stringify({ Log: { level: "INFO", msg: "bound" } })],
    [JSON.stringify({ Fail: { message: "stop" } })],
  ]);
});

test("submitSignedTransaction submits payload and polls until exact Applied finality", async () => {
  const txBytes = Buffer.from([0xaa]);
  const signedBytes = Buffer.from([0x01, 0xbb]);
  const hashBytes = Buffer.alloc(32, 0x11);
  const submissionResponse = acceptedSubmission(hashBytes.toString("hex"));
  const statusQueue = [
    createResponse({
      status: 200,
      jsonData: pipelineTransactionStatus(hashBytes, "Queued"),
      headers: { "content-type": "application/json" },
    }),
    createResponse({
      status: 200,
      jsonData: pipelineTransactionStatus(hashBytes, "Committed"),
      headers: { "content-type": "application/json" },
    }),
    createResponse({
      status: 200,
      jsonData: pipelineTransactionStatus(hashBytes, "Applied"),
      headers: { "content-type": "application/json" },
    }),
  ];
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({ url, init });
    if (url.endsWith("/v1/node/capabilities")) {
      return createResponse({
        status: 200,
        jsonData: NODE_CAPABILITIES,
        headers: { "content-type": "application/json" },
      });
    }
    if (url.endsWith("/v1/pipeline/transactions")) {
      assert.ok(Buffer.isBuffer(init.body));
      assert.deepEqual([...init.body.values()], [...signedBytes.values()]);
      return submissionResponse;
    }
    return statusQueue.shift() ?? statusQueue[statusQueue.length - 1];
  };
  const binding = {
    hashSignedTransaction: () => hashBytes,
    signTransaction: (networkId, tx) => {
      assert.deepEqual(Buffer.from(networkId), Buffer.from(NETWORK_ID.toBytes()));
      assert.deepEqual([...tx.values()], [...txBytes.values()]);
      return signedBytes;
    },
  };

  const client = acceptingTransport(fetchImpl, binding.hashSignedTransaction);
  const result = await withTransactionApi(binding, (transaction) =>
    transaction.submitSignedTransaction(client, txBytes, {
      waitForCommit: true,
      pollIntervalMs: 0,
      networkId: NETWORK_ID,
      privateKey: Buffer.alloc(32, 0x01),
    }),
  );

  assert.equal(result.hash, hashBytes.toString("hex"));
  assert.equal(result.status.status.kind, "Applied");
  assert.equal(result.status.scope, "global");
  assert.equal(result.status.resolved_from, "state");
  assert.equal(calls.length >= 3, true);
  const statusCalls = calls.filter((call) =>
    String(call.url).includes("/v1/pipeline/transactions/status"),
  );
  assert.equal(statusCalls.length, 3);
  assert.deepEqual(
    statusCalls.map((call) => new URL(call.url).searchParams.get("scope")),
    ["global", "global", "global"],
  );
});

test("submitSignedTransaction rejects removed finality options before signing or submission", async () => {
  const txBytes = Buffer.from([0xcc]);
  let nativeCalls = 0;
  const binding = {
    hashSignedTransaction: () => {
      nativeCalls += 1;
      return Buffer.alloc(32, 0x66);
    },
    signTransaction: () => {
      nativeCalls += 1;
      return Buffer.from([0xdd]);
    },
  };
  let fetchCalls = 0;
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async () => {
      fetchCalls += 1;
      throw new Error("removed scope must fail before fetch");
    },
  });

  for (const field of [
    "allowShortHash",
    "endpoints",
    "failureStatuses",
    "scope",
    "statusEndpoints",
    "successStatuses",
    "terminalStatuses",
    "transactionStatusScope",
  ]) {
    await assert.rejects(
      withTransactionApi(binding, (transaction) =>
        transaction.submitSignedTransaction(client, txBytes, {
          waitForCommit: true,
          networkId: NETWORK_ID,
          privateKey: Buffer.alloc(32, 0x01),
          [field]: null,
        }),
      ),
      new RegExp(`${field} is unsupported`, "u"),
    );
  }
  assert.equal(nativeCalls, 0);
  assert.equal(fetchCalls, 0);
});

test("submitSignedTransaction rejects even null removed scope", async () => {
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async () => {
      throw new Error("removed scope must fail before fetch");
    },
  });
  const binding = {
    hashSignedTransaction: () => Buffer.alloc(32, 0x67),
    signTransaction: () => Buffer.from([0xdd]),
  };

  await assert.rejects(
    withTransactionApi(binding, (transaction) =>
      transaction.submitSignedTransaction(client, Buffer.from([0xce]), {
        scope: null,
      }),
    ),
    /scope is unsupported/u,
  );
});

test("submitSignedTransaction times out without state-resolved Applied finality", async () => {
  const txBytes = Buffer.from([0x99]);
  const binding = {
    hashSignedTransaction: () => Buffer.alloc(32, 0x43),
    signTransaction: () => Buffer.concat([Buffer.from([0x01]), txBytes]),
  };
  const fetchImpl = async (url) => {
    if (url.endsWith("/v1/node/capabilities")) {
      return createResponse({
        status: 200,
        jsonData: NODE_CAPABILITIES,
        headers: { "content-type": "application/json" },
      });
    }
    if (url.endsWith("/v1/pipeline/transactions")) {
      return acceptedSubmission("43".repeat(32));
    }
    return createResponse({
      status: 200,
      jsonData: pipelineTransactionStatus(Buffer.alloc(32, 0x43), "Queued"),
      headers: { "content-type": "application/json" },
    });
  };
  const client = acceptingTransport(fetchImpl, binding.hashSignedTransaction);

  await withTransactionApi(binding, async (transaction) => {
    await assert.rejects(
      () =>
        transaction.submitSignedTransaction(client, txBytes, {
          waitForCommit: true,
          timeoutMs: 1,
          pollIntervalMs: 0,
          networkId: NETWORK_ID,
          privateKey: Buffer.alloc(32, 0x02),
        }),
      /did not reach state-resolved Applied finality within/i,
    );
  });
});

test("submitSignedTransaction rejects a deceptive non-canonical status envelope", async () => {
  const txBytes = Buffer.from([0x44]);
  const signedBytes = Buffer.from([0x01, 0x55]);
  const binding = {
    hashSignedTransaction: () => Buffer.alloc(32, 0x33),
    signTransaction: () => signedBytes,
  };
  const submissionResponse = acceptedSubmission("33".repeat(32));
  const statusPayload = pipelineTransactionStatus(
    Buffer.alloc(32, 0x33),
    "not_rejected_yet",
    { state: "Committed" },
  );
  const fetchImpl = async (url) => {
    if (url.endsWith("/v1/node/capabilities")) {
      return createResponse({
        status: 200,
        jsonData: NODE_CAPABILITIES,
        headers: { "content-type": "application/json" },
      });
    }
    if (url.endsWith("/v1/pipeline/transactions")) {
      return submissionResponse;
    }
    return createResponse({
      status: 200,
      jsonData: statusPayload,
      headers: { "content-type": "application/json" },
    });
  };
  const client = acceptingTransport(fetchImpl, binding.hashSignedTransaction);

  await withTransactionApi(binding, async (transaction) => {
    await assert.rejects(
      () =>
        transaction.submitSignedTransaction(client, txBytes, {
          waitForCommit: true,
          timeoutMs: 5,
          pollIntervalMs: 0,
          networkId: NETWORK_ID,
          privateKey: Buffer.alloc(32, 0x03),
        }),
      /unsupported fields: content/i,
    );
  });
});

test("resignSignedTransaction forwards an expanded ML-DSA-65 private key", () => {
  const input = Buffer.from([0xde]);
  const key = Buffer.alloc(4032, 0x11);
  const output = Buffer.from([0xef]);
  withTransactionApi(
    {
      signTransaction: (networkId, tx, pk) => {
        assert.deepEqual(Buffer.from(networkId), Buffer.from(NETWORK_ID.toBytes()));
        assert.deepEqual([...tx.values()], [...input.values()]);
        assert.deepEqual([...pk.values()], [...key.values()]);
        return output;
      },
    },
    (transaction) => {
      const result = transaction.resignSignedTransaction(NETWORK_ID, input, key);
      assert.deepEqual(result, output);
    },
  );
});

baseTest("resignSignedTransaction rejects non-nominal NetworkId before native dispatch", () => {
  let nativeCalls = 0;
  withTransactionApi(
    {
      signTransaction: () => {
        nativeCalls += 1;
        return Buffer.from([0xef]);
      },
    },
    (transaction) => {
      assert.throws(
        () =>
          transaction.resignSignedTransaction(
            NETWORK_ID.literal,
            Buffer.from([0xde]),
            Buffer.alloc(32, 0x11),
          ),
        /networkId must be a NetworkId/u,
      );
    },
  );
  assert.equal(nativeCalls, 0);
});

baseTest("submitSignedTransaction rejects retired identity aliases before re-signing", async () => {
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async () => {
      throw new Error("retired identity must fail before fetch");
    },
  });
  let nativeCalls = 0;
  await withTransactionApi(
    {
      signTransaction: () => {
        nativeCalls += 1;
        return Buffer.from([0xef]);
      },
    },
    async (transaction) => {
      for (const retired of ["chain", "chainId", "chain_id"]) {
        await assert.rejects(
          () =>
            transaction.submitSignedTransaction(client, Buffer.from([0xde]), {
              networkId: NETWORK_ID,
              privateKey: Buffer.alloc(32, 0x11),
              [retired]: "retired",
            }),
          /is unsupported; provide networkId when re-signing/u,
        );
      }
    },
  );
  assert.equal(nativeCalls, 0);
});
test("buildMintAndTransferTransaction yields multi-instruction payload", () => {
  const captures = [];
  const result = withTransactionApi(
    {
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x01]),
          hash: Buffer.alloc(32, 0x22),
        };
      },
    },
    (transaction) =>
      transaction.buildMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        mint: { assetId: ASSET_ID_INPUT, quantity: "7" },
        transfer: {
          quantity: "3",
          destinationAccountId: AUTHORITY_ID_INPUT,
        },
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [
    { authority, instructions },
  ] = captures;
  assert.equal(authority, AUTHORITY_ID);
  assert.equal(instructions.length, 2);
  assert.equal(result.hash.length, 32);
  assert.deepEqual(instructions[0], {
    Mint: { Asset: { destination: ASSET_ID, object: "7" } },
  });
  assert.deepEqual(instructions[1], {
    Transfer: {
      Asset: {
        source: ASSET_ID,
        object: "3",
        destination: AUTHORITY_ID,
      },
    },
  });
});

test("buildBurnAssetTransaction yields single burn instruction", () => {
  const captures = [];
  withTransactionApi(
    {
      encodeAssetId: encodeAssetIdForKnownAccount,
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x12]),
          hash: Buffer.alloc(32, 0x24),
        };
      },
    },
    (transaction) =>
      transaction.buildBurnAssetTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetId: ASSET_ID_INPUT,
        quantity: "4",
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ authority, instructions }] = captures;
  assert.equal(authority, AUTHORITY_ID);
  assert.equal(instructions.length, 1);
  assert.deepEqual(instructions[0], {
    Burn: { Asset: { destination: ASSET_ID, object: "4" } },
  });
});

test("buildBurnTriggerTransaction yields single trigger burn instruction", () => {
  const captures = [];
  withTransactionApi(
    {
      encodeAssetId: encodeAssetIdForKnownAccount,
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x21]),
          hash: Buffer.alloc(32, 0x25),
        };
      },
    },
    (transaction) =>
      transaction.buildBurnTriggerTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        triggerId: "cleanup-trigger",
        repetitions: 1,
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ authority, instructions }] = captures;
  assert.equal(authority, AUTHORITY_ID);
  assert.equal(instructions.length, 1);
  assert.deepEqual(instructions[0], {
    Burn: { TriggerRepetitions: { destination: "cleanup-trigger", object: 1 } },
  });
});

test("buildMintAndTransferTransaction supports transfer arrays", () => {
  const captures = [];
  withTransactionApi(
    {
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x11]),
          hash: Buffer.alloc(32, 0x23),
        };
      },
    },
    (transaction) =>
      transaction.buildMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        mint: { assetId: ASSET_ID_INPUT, quantity: "9" },
        transfers: [
          { quantity: "5", destinationAccountId: AUTHORITY_ID_INPUT },
          {
            sourceAssetId: SECOND_CANONICAL_ASSET_ID_INPUT,
            quantity: "1",
            destinationAccountId: NEW_ACCOUNT_ID_INPUT,
          },
        ],
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ instructions }] = captures;
  assert.equal(instructions.length, 3);
  assert.deepEqual(instructions[0], {
    Mint: { Asset: { destination: ASSET_ID, object: "9" } },
  });
  assert.deepEqual(instructions[1], {
    Transfer: {
      Asset: {
        source: ASSET_ID,
        object: "5",
        destination: AUTHORITY_ID,
      },
    },
  });
  assert.deepEqual(instructions[2], {
    Transfer: {
      Asset: {
        source: SECOND_CANONICAL_ASSET_ID_INPUT,
        object: "1",
        destination: NEW_ACCOUNT_ID,
      },
    },
  });
});

test("buildMintAndTransferTransaction rejects both transfer and transfers", () => {
  assert.throws(
    () =>
      buildMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        mint: { assetId: ASSET_ID_INPUT, quantity: "4" },
        transfer: { quantity: "2", destinationAccountId: AUTHORITY_ID_INPUT },
        transfers: [],
        privateKey: PRIVATE_KEY,
      }),
    /provide either transfer or transfers/i,
  );
});

test("buildMintAndTransferTransaction requires at least one transfer", () => {
  assert.throws(
    () =>
      buildMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        mint: { assetId: ASSET_ID_INPUT, quantity: "4" },
        privateKey: PRIVATE_KEY,
      }),
    /transfer or transfers options are required/i,
  );
});

test("buildRegisterDomainAndMintTransaction expands registration and mint", () => {
  const captures = [];
  withTransactionApi(
    {
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x02]),
          hash: Buffer.alloc(32, 0x33),
        };
      },
    },
    (transaction) =>
      transaction.buildRegisterDomainAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        domain: { domainId: "garden_of_live_flowers.sora", metadata: { key: "value" } },
        mint: { assetId: ASSET_ID_INPUT, quantity: "10" },
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ instructions }] = captures;
  assert.equal(instructions.length, 2);
  assert.deepEqual(instructions[0], {
    Register: {
      Domain: {
        id: "garden_of_live_flowers.sora",
        logo: null,
        metadata: { key: "value" },
      },
    },
  });
  assert.deepEqual(instructions[1], {
    Mint: { Asset: { destination: ASSET_ID, object: "10" } },
  });
});

test("buildRegisterDomainAndMintTransaction supports mint arrays", () => {
  const captures = [];
  withTransactionApi(
    {
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x0A]),
          hash: Buffer.alloc(32, 0x99),
        };
      },
    },
    (transaction) =>
      transaction.buildRegisterDomainAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        domain: { domainId: "garden_of_live_flowers.sora" },
        mints: [
          { assetId: ASSET_ID_INPUT, quantity: "3" },
          { assetId: CANONICAL_ASSET_ID_INPUT, quantity: "1" },
        ],
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ instructions }] = captures;
  assert.equal(instructions.length, 3);
  assert.deepEqual(instructions[0].Register.Domain.id, "garden_of_live_flowers.sora");
  assert.deepEqual(instructions[1], {
    Mint: { Asset: { destination: ASSET_ID, object: "3" } },
  });
  assert.deepEqual(instructions[2], {
    Mint: {
      Asset: {
        destination: CANONICAL_ASSET_ID_INPUT,
        object: "1",
      },
    },
  });
});

test("buildRegisterDomainAndMintTransaction rejects both mint and mints", () => {
  assert.throws(
    () =>
      buildRegisterDomainAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        domain: { domainId: "garden_of_live_flowers.sora" },
        mint: { assetId: ASSET_ID_INPUT, quantity: "2" },
        mints: [],
        privateKey: PRIVATE_KEY,
      }),
    /provide either mint or mints/i,
  );
});

test("buildRegisterDomainAndMintTransaction enforces assetId in mints", () => {
  assert.throws(
    () =>
      buildRegisterDomainAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        domain: { domainId: "garden_of_live_flowers.sora" },
        mints: [{ quantity: "2" }],
        privateKey: PRIVATE_KEY,
      }),
    /mints\[0\]\.assetId must be a non-empty string/i,
  );
});

test("buildRegisterAccountAndTransferTransaction expands registration and transfer", () => {
  const captures = [];
  withTransactionApi(
    {
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x03]),
          hash: Buffer.alloc(32, 0x44),
        };
      },
    },
    (transaction) =>
      transaction.buildRegisterAccountAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        account: {
          accountId: NEW_ACCOUNT_ID_INPUT,
          metadata: { nickname: "alice" },
        },
        transfer: {
          sourceAssetId: ASSET_ID,
          quantity: "4",
          destinationAccountId: NEW_ACCOUNT_ID_INPUT,
        },
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ instructions }] = captures;
  assert.equal(instructions.length, 2);
  assert.deepEqual(instructions[0], {
    Register: {
      Account: {
        id: NEW_ACCOUNT_ID,
        controller: null,
        label: null,
        uaid: null,
        opaque_ids: [],
        metadata: { nickname: "alice" },
      },
    },
  });
  assert.deepEqual(instructions[1], {
    Transfer: {
      Asset: {
        source: ASSET_ID,
        object: "4",
        destination: NEW_ACCOUNT_ID,
      },
    },
  });
});

test("buildRegisterAccountAndTransferTransaction supports transfer arrays", () => {
  const captures = [];
  const secondAccountIdRaw = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: Buffer.from(ed25519.getPublicKey(Buffer.alloc(32, 0x33))),
  }).toI105();
  const secondAccountId = i105FromEd25519AccountId(secondAccountIdRaw);
  withTransactionApi(
    {
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x07]),
          hash: Buffer.alloc(32, 0x88),
        };
      },
    },
    (transaction) =>
      transaction.buildRegisterAccountAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        account: {
          accountId: NEW_ACCOUNT_ID_INPUT,
        },
        transfers: [
          { sourceAssetId: ASSET_ID, quantity: "2", destinationAccountId: NEW_ACCOUNT_ID_INPUT },
          { sourceAssetId: ASSET_ID, quantity: "1", destinationAccountId: secondAccountIdRaw },
        ],
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ instructions }] = captures;
  assert.equal(instructions.length, 3);
  assert.deepEqual(instructions[0].Register.Account.id, NEW_ACCOUNT_ID);
  assert.deepEqual(instructions[0].Register.Account.opaque_ids, []);
  assert.deepEqual(instructions[1], {
    Transfer: {
      Asset: {
        source: ASSET_ID,
        object: "2",
        destination: NEW_ACCOUNT_ID,
      },
    },
  });
  assert.deepEqual(instructions[2], {
    Transfer: {
      Asset: {
        source: ASSET_ID,
        object: "1",
        destination: secondAccountId,
      },
    },
  });
});

test("buildRegisterAccountAndTransferTransaction rejects both transfer and transfers", () => {
  assert.throws(
    () =>
      buildRegisterAccountAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        account: {
          accountId: NEW_ACCOUNT_ID_INPUT,
        },
        transfer: { sourceAssetId: ASSET_ID, quantity: "1", destinationAccountId: NEW_ACCOUNT_ID_INPUT },
        transfers: [],
        privateKey: PRIVATE_KEY,
      }),
    /provide either transfer or transfers/i,
  );
});

test("buildRegisterAccountAndTransferTransaction enforces sourceAssetId in transfers", () => {
  assert.throws(
    () =>
      buildRegisterAccountAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        account: {
          accountId: NEW_ACCOUNT_ID_INPUT,
        },
        transfers: [{ quantity: "1", destinationAccountId: NEW_ACCOUNT_ID_INPUT }],
        privateKey: PRIVATE_KEY,
      }),
    /transfers\[0\]\.sourceAssetId is required/i,
  );
});

test("buildRegisterAssetDefinitionAndMintTransaction expands definition and mint", () => {
  const captures = [];
  withTransactionApi(
    {
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x04]),
          hash: Buffer.alloc(32, 0x55),
        };
      },
    },
    (transaction) =>
      transaction.buildRegisterAssetDefinitionAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null, balanceScopePolicy: "Global",
          metadata: { description: "Rose asset" },
          mintable: "Not",
          spec: { scale: 4 },
        },
        mint: {
          accountId: NEW_ACCOUNT_ID_INPUT,
          assetId: SECOND_CANONICAL_ASSET_ID_INPUT,
          quantity: "9",
        },
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ instructions }] = captures;
  assert.equal(instructions.length, 2);
  assert.deepEqual(instructions[0], {
    Register: {
      AssetDefinition: {
        id: ASSET_DEFINITION_ID,
        name: "Rose",
        logo: null,
        metadata: { description: "Rose asset" },
        mintable: "Not",
        spec: { scale: 4 },
        balance_scope_policy: "Global",
        owning_domain: null,
      },
    },
  });
  assert.deepEqual(instructions[1], {
    Mint: {
      Asset: {
        object: "9",
        destination: SECOND_CANONICAL_ASSET_ID_INPUT,
      },
    },
  });
});

test("buildRegisterAssetDefinitionAndMintTransaction rejects confidential policy bypass", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
          confidentialPolicy: { mode: "Convertible" },
        },
        mint: {
          accountId: NEW_ACCOUNT_ID_INPUT,
          quantity: "1",
        },
        privateKey: PRIVATE_KEY,
      }),
    /cannot carry confidential policy/u,
  );
});

test("buildRegisterAssetDefinitionAndMintTransaction supports mint arrays", () => {
  const captures = [];
  withTransactionApi(
    {
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x08]),
          hash: Buffer.alloc(32, 0x77),
        };
      },
    },
    (transaction) =>
      transaction.buildRegisterAssetDefinitionAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        mints: [
          { accountId: NEW_ACCOUNT_ID_INPUT, quantity: "4" },
          { assetId: CANONICAL_ASSET_ID_INPUT, quantity: "2" },
        ],
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ instructions }] = captures;
  assert.equal(instructions.length, 3);
  assert.deepEqual(instructions[1], {
    Mint: {
      Asset: {
        object: "4",
        destination: SECOND_CANONICAL_ASSET_ID_INPUT,
      },
    },
  });
  assert.deepEqual(instructions[2], {
    Mint: {
      Asset: {
        object: "2",
        destination: CANONICAL_ASSET_ID_INPUT,
      },
    },
  });
});

test("buildRegisterAssetDefinitionAndMintTransaction requires ownership intent", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          balanceScopePolicy: "Global",
        },
        privateKey: PRIVATE_KEY,
      }),
    /owningDomain is required/u,
  );
});

test("buildRegisterAssetDefinitionAndMintTransaction requires balance policy intent", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
        },
        privateKey: PRIVATE_KEY,
      }),
    /balanceScopePolicy is required/u,
  );
});

test("buildRegisterAssetDefinitionAndMintTransaction requires an exact asset name", () => {
  for (const name of [
    undefined,
    "",
    " Rose ",
    "rose#retail",
    "rose@retail",
    "rose\nretail",
    "é".repeat(65),
  ]) {
    assert.throws(
      () =>
        buildRegisterAssetDefinitionAndMintTransaction({
          networkId: NETWORK_ID,
          authority: AUTHORITY_ID_INPUT,
          feePayment: AUTHORITY_FEE_PAYMENT,
          assetDefinition: {
            assetDefinitionId: ASSET_DEFINITION_ID,
            name,
            owningDomain: null,
            balanceScopePolicy: "Global",
          },
          privateKey: PRIVATE_KEY,
        }),
      /assetDefinition\.name must /u,
    );
  }
  assert.throws(
    () =>
      buildRegisterAssetDefinitionAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "\uD800",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        privateKey: PRIVATE_KEY,
      }),
    /unpaired UTF-16 surrogates/u,
  );
});

test("buildRegisterAssetDefinitionAndMintTransaction rejects both mint and mints", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        mint: { accountId: NEW_ACCOUNT_ID_INPUT, quantity: "1" },
        mints: [],
        privateKey: PRIVATE_KEY,
      }),
    /provide either mint or mints/i,
  );
});

test("buildRegisterAssetDefinitionAndMintTransaction enforces mint destination fields", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        mints: [{ quantity: "1" }],
        privateKey: PRIVATE_KEY,
      }),
    /mints\[0\].*assetId.*accountId/i,
  );
});

test("buildRegisterAssetDefinitionAndMintTransaction rejects mismatched assetId/accountId", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionAndMintTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        mints: [
          {
            accountId: NEW_ACCOUNT_ID_INPUT,
            assetId: CANONICAL_ASSET_ID_INPUT,
            quantity: "1",
          },
        ],
        privateKey: PRIVATE_KEY,
      }),
    /must match/,
  );
});

test("buildRegisterAssetDefinitionMintAndTransferTransaction expands definition, mint, and transfer", () => {
  const captures = [];
  withTransactionApi(
    {
      encodeAssetId: encodeAssetIdForKnownAccount,
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x05]),
          hash: Buffer.alloc(32, 0x66),
        };
      },
    },
    (transaction) =>
      transaction.buildRegisterAssetDefinitionMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        mint: { accountId: NEW_ACCOUNT_ID_INPUT, quantity: "5" },
        transfer: { destinationAccountId: AUTHORITY_ID_INPUT, quantity: "2" },
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ instructions }] = captures;
  assert.equal(instructions.length, 3);
  assert.deepEqual(instructions[0].Register.AssetDefinition.id, ASSET_DEFINITION_ID);
  assert.deepEqual(instructions[1], {
    Mint: {
      Asset: {
        destination: SECOND_CANONICAL_ASSET_ID_INPUT,
        object: "5",
      },
    },
  });
  assert.deepEqual(instructions[2], {
    Transfer: {
      Asset: {
        source: SECOND_CANONICAL_ASSET_ID_INPUT,
        object: "2",
        destination: AUTHORITY_ID,
      },
    },
  });
});

test("buildRegisterAssetDefinitionMintAndTransferTransaction supports transfer arrays", () => {
  const captures = [];
  const secondAccountIdRaw = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: Buffer.from(ed25519.getPublicKey(Buffer.alloc(32, 0x44))),
  }).toI105();
  const secondAccountId = i105FromEd25519AccountId(secondAccountIdRaw);
  const secondAccountIdInput = i105FromEd25519AccountId(secondAccountIdRaw);
  withTransactionApi(
    {
      encodeAssetId: encodeAssetIdForKnownAccount,
      buildTransaction: (_chain, authority, instructions) => {
        captures.push({ authority, instructions: instructions.map((j) => JSON.parse(j)) });
        return {
          signed_transaction: Buffer.from([0x06]),
          hash: Buffer.alloc(32, 0x77),
        };
      },
    },
    (transaction) =>
      transaction.buildRegisterAssetDefinitionMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        mints: [
          { accountId: NEW_ACCOUNT_ID_INPUT, quantity: "6" },
          { assetId: CANONICAL_ASSET_ID_INPUT, quantity: "1" },
        ],
        transfers: [
          { quantity: "4", destinationAccountId: AUTHORITY_ID_INPUT },
          {
            sourceAssetId: CANONICAL_ASSET_ID_INPUT,
            destinationAccountId: secondAccountIdInput,
            quantity: "1",
          },
        ],
        privateKey: PRIVATE_KEY,
      }),
  );
  assert.equal(captures.length, 1);
  const [{ instructions }] = captures;
  assert.equal(instructions.length, 5);
  assert.deepEqual(instructions[3], {
    Transfer: {
      Asset: {
        source: SECOND_CANONICAL_ASSET_ID_INPUT,
        object: "4",
        destination: AUTHORITY_ID,
      },
    },
  });
  assert.deepEqual(instructions[4], {
    Transfer: {
      Asset: {
        source: CANONICAL_ASSET_ID_INPUT,
        object: "1",
        destination: secondAccountId,
      },
    },
  });
});

test("buildRegisterAssetDefinitionMintAndTransferTransaction rejects both transfer and transfers", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        mint: { accountId: NEW_ACCOUNT_ID_INPUT, quantity: "3" },
        transfer: { destinationAccountId: AUTHORITY_ID_INPUT, quantity: "2" },
        transfers: [],
        privateKey: PRIVATE_KEY,
      }),
    /provide either transfer or transfers/i,
  );
});

test("buildRegisterAssetDefinitionMintAndTransferTransaction rejects both mint and mints", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        mint: { accountId: NEW_ACCOUNT_ID_INPUT, quantity: "2" },
        mints: [],
        transfers: [{ quantity: "1", destinationAccountId: AUTHORITY_ID_INPUT }],
        privateKey: PRIVATE_KEY,
      }),
    /provide either mint or mints/i,
  );
});

test("buildRegisterAssetDefinitionMintAndTransferTransaction requires mint spec", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        transfers: [{ quantity: "1", destinationAccountId: AUTHORITY_ID_INPUT }],
        privateKey: PRIVATE_KEY,
      }),
    /mint or mints parameters are required/i,
  );
});

test("buildRegisterAssetDefinitionMintAndTransferTransaction validates mint destination", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        mints: [{ quantity: "1" }],
        transfers: [{ quantity: "1", destinationAccountId: AUTHORITY_ID_INPUT }],
        privateKey: PRIVATE_KEY,
      }),
    /mints\[0\].*assetId.*accountId/i,
  );
});

test("buildRegisterAssetDefinitionMintAndTransferTransaction rejects mismatched assetId/accountId", () => {
  assert.throws(
    () =>
      buildRegisterAssetDefinitionMintAndTransferTransaction({
        networkId: NETWORK_ID,
        authority: AUTHORITY_ID_INPUT,
        feePayment: AUTHORITY_FEE_PAYMENT,
        assetDefinition: {
          assetDefinitionId: ASSET_DEFINITION_ID,
          name: "Rose",
          owningDomain: null,
          balanceScopePolicy: "Global",
        },
        mints: [
          {
            accountId: NEW_ACCOUNT_ID_INPUT,
            assetId: CANONICAL_ASSET_ID_INPUT,
            quantity: "1",
          },
        ],
        transfers: [{ quantity: "1", destinationAccountId: AUTHORITY_ID_INPUT }],
        privateKey: PRIVATE_KEY,
      }),
    /must match/,
  );
});

function withTransactionApi(binding, fn) {
  return fn(_createTransactionApi(createNativeRuntime(binding)));
}

function createResponse({ status, jsonData = {}, arrayData, textBody, headers }) {
  let body;
  if (arrayData instanceof ArrayBuffer) {
    body = arrayData;
  } else if (ArrayBuffer.isView(arrayData)) {
    body = new Uint8Array(
      arrayData.buffer,
      arrayData.byteOffset,
      arrayData.byteLength,
    );
  } else {
    body =
      typeof textBody === "string" ? textBody : JSON.stringify(jsonData ?? {});
  }
  return new Response(body, { status, headers });
}
