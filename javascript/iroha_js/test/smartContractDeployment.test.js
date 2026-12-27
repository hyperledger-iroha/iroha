import { universalArtifactInput } from "./contractArtifactTestHelpers.js";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { ed25519 } from "@noble/curves/ed25519.js";

import { AccountAddress } from "../src/address.js";
import { parseCanonicalContractAddress } from "../src/contractAddress.js";
import {
  buildCancelSmartContractCodeUploadInstruction,
  buildCommitContractDeploymentInstruction,
  buildFinalizeSmartContractCodeUploadInstruction,
  buildUploadSmartContractCodeChunkInstruction,
} from "../src/instructionBuilders.js";
import { computeIvmArtifactHashes, IVM_PROGRAM_HEADER_LENGTH } from "../src/ivmArtifact.js";
import { NetworkId } from "../src/networkId.js";
import {
  noritoDecodeInstruction,
  noritoEncodeInstruction,
} from "../src/norito.js";
import {
  deploySmartContractBrowser,
  deriveContractAddress,
  prepareBrowserContractArtifact,
} from "../src/smartContractDeployment.js";
import { ToriiBrowserClient } from "../src/toriiBrowserClient.js";
import {
  browserTransactionPayloadHashHex,
  browserSignedTransactionHashHex,
  buildBrowserInstructionTransactionPayload,
  finalizeBrowserInstructionTransaction,
  validateBrowserInstructionTransactionSignable,
} from "../src/transactionCodec.js";
import { parseStrictLosslessIntegerJson } from "../src/strictLosslessJson.js";

const CURRENT_ARTIFACT_FIXTURE = parseStrictLosslessIntegerJson(
  readFileSync(
    new URL("./fixtures/current_rust_contract_artifact.json", import.meta.url),
    "utf8",
  ),
  "current Rust contract artifact fixture",
);
const ABI_HASH = CURRENT_ARTIFACT_FIXTURE.artifact_semantics.abi_hash_hex;
const PRIVATE_KEY = Buffer.from(
  "CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53",
  "hex",
);
const PUBLIC_KEY = Buffer.from(ed25519.getPublicKey(PRIVATE_KEY));
const NETWORK_ID = NetworkId.parse(
  "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0",
);
const AUTHORITY = AccountAddress.fromAccount({
  algorithm: "ed25519",
  publicKey: PUBLIC_KEY,
}).toI105(753);
const AUTHORITY_FEE_PAYMENT = Object.freeze({
  payer: "authority",
  chargeLimits: Object.freeze([]),
});
function deploymentFixture() {
  return {
    artifactBytes: Buffer.from(CURRENT_ARTIFACT_FIXTURE.artifact_base64, "base64"),
    codeHashHex: CURRENT_ARTIFACT_FIXTURE.artifact_semantics.code_hash_hex,
    manifest: structuredClone(CURRENT_ARTIFACT_FIXTURE.manifest),
  };
}

function hashLiteral(hex) {
  const body = hex.toUpperCase();
  let crc = 0xffff;
  for (const byte of Buffer.from(`hash:${body}`, "utf8")) {
    crc ^= (byte & 0xff) << 8;
    for (let bit = 0; bit < 8; bit += 1) {
      crc =
        (crc & 0x8000) !== 0
          ? ((crc << 1) ^ 0x1021) & 0xffff
          : (crc << 1) & 0xffff;
    }
  }
  return `hash:${body}#${crc.toString(16).toUpperCase().padStart(4, "0")}`;
}

function deploymentState(overrides = {}) {
  return {
    authority: AUTHORITY,
    contract_alias: "demo::universal",
    deploy_nonce: "7",
    dataspace_alias: "universal",
    dataspace_id: "0",
    previous_contract_address: null,
    observed_block_height: "10",
    observed_block_hash: "ab".repeat(32),
    ledger_time_ms: "123456",
    chain_discriminant: "753",
    ...overrides,
  };
}

test("current smart-contract deployment instructions round-trip through Norito", () => {
  const { codeHashHex } = deploymentFixture();
  const instructions = [
    buildUploadSmartContractCodeChunkInstruction(universalArtifactInput({
      codeHash: codeHashHex,
      totalSize: 4,
      chunkIndex: 0,
      chunkCount: 1,
      chunk: Uint8Array.from([1, 2, 3, 4]),
    })),
    buildFinalizeSmartContractCodeUploadInstruction(universalArtifactInput({
      codeHash: codeHashHex,
      totalSize: 4,
      chunkCount: 1,
    })),
    buildCancelSmartContractCodeUploadInstruction(universalArtifactInput({ codeHash: codeHashHex })),
    buildCommitContractDeploymentInstruction({
      expectedDeployNonce: 7,
      contractAddress: "irohac1qyqqqqqqqqqqqqzudkaymtar80ks74yh9u6nftj5antqjcs7h0p72",
      codeHash: codeHashHex,
      contractAlias: "demo::universal",
      leaseExpiryMs: 123_456,
      expectedPreviousContractAddress: null,
    }),
  ];
  for (const instruction of instructions) {
    assert.deepEqual(
      noritoDecodeInstruction(noritoEncodeInstruction(instruction, 753), 753),
      instruction,
    );
  }
});

test("artifact preparation verifies the authenticated CNTR envelope before upload", () => {
  const fixture = deploymentFixture();
  const prepared = prepareBrowserContractArtifact({
    dataspaceId: "0",
    artifactBytes: fixture.artifactBytes,
    manifest: fixture.manifest,
    compilerCodeHash: fixture.codeHashHex,
    compilerAbiHash: ABI_HASH,
  });
  assert.equal(prepared.codeHash, fixture.codeHashHex);
  assert.equal(prepared.abiHash, ABI_HASH);
  assert.equal(prepared.chunkCount, 1);
  assert.deepEqual(
    prepared.steps.map(({ kind }) => kind),
    ["upload_chunk", "finalize_upload"],
  );
  fixture.artifactBytes[0] = 0;
  assert.equal(prepared.artifactBytes[0], 0x49);

  const malformed = deploymentFixture();
  // Corrupt the CNTR marker that immediately follows the fixed program header.
  malformed.artifactBytes[IVM_PROGRAM_HEADER_LENGTH] ^= 1;
  const malformedHash = computeIvmArtifactHashes(malformed.artifactBytes).codeHashHex;
  malformed.manifest.code_hash =
    buildCancelSmartContractCodeUploadInstruction(universalArtifactInput({ codeHash: malformedHash }))
      .CancelSmartContractCodeUpload.artifact_id.code_hash;
  assert.throws(
    () =>
      prepareBrowserContractArtifact({
    dataspaceId: "0",
        artifactBytes: malformed.artifactBytes,
        manifest: malformed.manifest,
        compilerCodeHash: malformedHash,
        compilerAbiHash: ABI_HASH,
      }),
    /CNTR interface section/u,
  );
});

test("contract-address derivation matches the pinned current-Rust V1 vector", () => {
  assert.equal(
    deriveContractAddress({
      networkId: NETWORK_ID,
      chainDiscriminant: 753,
      authority: AUTHORITY,
      deployNonce: 7,
      dataspaceId: 0,
    }),
    "irohac1qyqqqqqqqqqqqqzudkaymtar80ks74yh9u6nftj5antqjcs7h0p72",
  );
});

test("contract-address derivation separates equal chain names by exact genesis identity", () => {
  const foreignBytes = NETWORK_ID.toBytes();
  foreignBytes[0] ^= 1;
  const firstDeployment = { chainName: "pk3", networkId: NETWORK_ID };
  const secondDeployment = {
    chainName: "pk3",
    networkId: NetworkId.fromBytes(foreignBytes),
  };
  assert.equal(firstDeployment.chainName, secondDeployment.chainName);
  assert.notDeepEqual(
    firstDeployment.networkId.toBytes(),
    secondDeployment.networkId.toBytes(),
  );
  const common = {
    chainDiscriminant: 753,
    authority: AUTHORITY,
    deployNonce: 7,
    dataspaceId: 0,
  };
  assert.notEqual(
    deriveContractAddress({ ...common, networkId: firstDeployment.networkId }),
    deriveContractAddress({ ...common, networkId: secondDeployment.networkId }),
  );
});

test("contract-address derivation rejects retired chainId input", () => {
  assert.throws(
    () =>
      deriveContractAddress({
        networkId: NETWORK_ID,
        chainId: "pk3",
        chainDiscriminant: 753,
        authority: AUTHORITY,
        deployNonce: 7,
        dataspaceId: 0,
      }),
    /unsupported fields: chainId/u,
  );
});

test("contract-address parsing rejects a checksum-valid legacy HRP", () => {
  assert.throws(
    () =>
      parseCanonicalContractAddress(
        "sorac1qyqqqqqqqqqqqq9rdnnncuwseflztqwhmppl0fyvc37w8gqgs6g62",
      ),
    /canonical irohac prefix/u,
  );
});

test("deployment instruction transactions are locally signed and verified", async () => {
  const { codeHashHex } = deploymentFixture();
  const instruction = buildCancelSmartContractCodeUploadInstruction(universalArtifactInput({
    codeHash: codeHashHex,
  }));
  const payloadBytes = buildBrowserInstructionTransactionPayload({
    networkId: NETWORK_ID,
    networkPrefix: 753,
    authority: AUTHORITY,
    instructions: [instruction],
    feePayment: AUTHORITY_FEE_PAYMENT,
    creationTimeMs: 123_456,
    nonce: 1,
  });
  const unsigned = {
    networkId: NETWORK_ID,
    networkPrefix: 753,
    payloadBytes,
    payloadHashHex: browserTransactionPayloadHashHex(payloadBytes, 753),
    authority: AUTHORITY,
    signingPublicKey: PUBLIC_KEY,
  };
  assert.throws(
    () => validateBrowserInstructionTransactionSignable({ ...unsigned, signatureAlgorithm: "0" }),
    { code: "unsupported_algorithm" },
  );
  const signable = validateBrowserInstructionTransactionSignable({
    ...unsigned,
    signatureAlgorithm: "ed25519",
  });
  assert.equal(signable.signatureAlgorithm, "ed25519");
  const signature = Buffer.from(
    ed25519.sign(Buffer.from(signable.payloadHashHex, "hex"), PRIVATE_KEY),
  );
  const finalized = finalizeBrowserInstructionTransaction(
    signable,
    signature,
    PUBLIC_KEY,
  );
  assert.equal(finalized.signedTransaction[0], 1);
  assert.match(finalized.hashHex, /^[0-9a-f]{63}[13579bdf]$/u);
  assert.equal(
    browserSignedTransactionHashHex(finalized.signedTransaction, 753),
    finalized.hashHex,
  );

  const tampered = Buffer.from(signature);
  tampered[0] ^= 1;
  assert.throws(
    () =>
      finalizeBrowserInstructionTransaction(signable, tampered, PUBLIC_KEY),
    /signature does not verify/u,
  );

  const expectedReceiptHeaders = {
    "x-iroha-entrypoint-hash": finalized.hashHex,
    "x-iroha-signed-transaction-hash": finalized.hashHex,
  };
  const client = new ToriiBrowserClient("https://torii.example", {
    networkPrefix: 753,
    fetchImpl: async () =>
      new Response("{}", {
        status: 202,
        headers: {
          "content-type": "application/json",
          ...expectedReceiptHeaders,
          "x-iroha-entrypoint-hash": "01".repeat(32),
        },
      }),
  });
  await assert.rejects(
    client.submitTransaction(finalized.signedTransaction),
    /does not match the locally signed transaction/u,
  );
});

test("browser deployment retains the existing key locally and commits every step", async () => {
  const fixture = deploymentFixture();
  const submissions = [];
  const sharedStatus = {
    hash: "",
    status: { kind: "Applied", block_height: 10 },
    scope: "global",
    resolved_from: "state",
  };
  let stateReads = 0;
  const result = await deploySmartContractBrowser({
    artifactBytes: fixture.artifactBytes,
    manifest: fixture.manifest,
    compilerCodeHash: fixture.codeHashHex,
    compilerAbiHash: ABI_HASH,
    networkId: NETWORK_ID,
    chainDiscriminant: 753,
    authority: AUTHORITY,
    signerPublicKey: PUBLIC_KEY,
    feePayment: AUTHORITY_FEE_PAYMENT,
    contractAlias: "demo::universal",
    clock: () => 123_456,
    nonceForStep: (_step, sequence) => sequence + 1,
    readNodeCapabilities(input) {
      assert.deepEqual(input, {
        networkId: NETWORK_ID,
        chainDiscriminant: "753",
      });
      return {
        abi_version: 1,
        data_model_version: 5,
        signed_transaction_schema_hash_hex:
          "7ab5ff9c572efb316deac478f19209c5",
      };
    },
    signManifest(input) {
      assert.equal(Object.hasOwn(input, "privateKey"), false);
      assert.equal(input.payloadBytes.subarray(0, 4).toString("ascii"), "NRT0");
      return ed25519.sign(input.payloadBytes, PRIVATE_KEY);
    },
    sign(input) {
      assert.equal(Object.hasOwn(input, "privateKey"), false);
      return ed25519.sign(input.payloadHashBytes, PRIVATE_KEY);
    },
    submitAndWait(input) {
      assert.equal(Object.hasOwn(input, "privateKey"), false);
      assert.equal(input.signedTransaction[0], 1);
      submissions.push(input);
      sharedStatus.hash = input.hashHex;
      sharedStatus.status.block_height += 1;
      return sharedStatus;
    },
    readDeploymentState(input) {
      stateReads += 1;
      assert.deepEqual(input, {
        authority: AUTHORITY,
        contract_alias: "demo::universal",
      });
      return deploymentState();
    },
  });
  assert.equal(stateReads, 1);
  assert.deepEqual(
    submissions.map(({ step }) => step.kind),
    ["upload_chunk", "finalize_upload", "register_manifest", "commit_deployment"],
  );
  const registeredManifest = submissions.find(
    ({ step }) => step.kind === "register_manifest",
  ).step.instruction.RegisterSmartContractCode.manifest;
  assert.equal(
    registeredManifest.provenance.signer,
    `ed0120${PUBLIC_KEY.toString("hex").toUpperCase()}`,
  );
  assert.match(registeredManifest.provenance.signature, /^[0-9A-F]{128}$/u);
  assert.equal(
    result.contractAddress,
    "irohac1qyqqqqqqqqqqqqzudkaymtar80ks74yh9u6nftj5antqjcs7h0p72",
  );
  assert.equal(result.observedBlockHeight, "10");
  assert.equal(result.observedBlockHash, "ab".repeat(32));
  assert.equal(result.observedBlockHashHex, "ab".repeat(32));
  assert.equal(result.ledgerTimeMs, "123456");
  assert.equal(Object.hasOwn(result, "artifactAdmission"), false);
  assert.equal(result.transactions.length, 4);
  sharedStatus.status.block_height = 99;
  for (const [index, transaction] of result.transactions.entries()) {
    assert.equal(transaction.status.hash, submissions[index].hashHex);
    assert.equal(transaction.status.status.block_height, 11 + index);
    assert.ok(Object.isFrozen(transaction.status));
    assert.ok(Object.isFrozen(transaction.status.status));
  }
});

test("browser deployment rejects retired pre-release options before callbacks", async () => {
  const fixture = deploymentFixture();
  let externalCalls = 0;
  const options = {
    artifactBytes: fixture.artifactBytes,
    manifest: fixture.manifest,
    compilerCodeHash: fixture.codeHashHex,
    compilerAbiHash: ABI_HASH,
    networkId: NETWORK_ID,
    chainDiscriminant: 753,
    authority: AUTHORITY,
    signerPublicKey: PUBLIC_KEY,
    feePayment: AUTHORITY_FEE_PAYMENT,
    contractAlias: "demo::universal",
    readNodeCapabilities() {
      externalCalls += 1;
      throw new Error("must not read node capabilities");
    },
    readDeploymentState() {
      externalCalls += 1;
      throw new Error("must not read deployment state");
    },
    signManifest() {
      externalCalls += 1;
      throw new Error("must not sign manifest");
    },
    sign() {
      externalCalls += 1;
      throw new Error("must not sign transaction");
    },
    submitAndWait() {
      externalCalls += 1;
      throw new Error("must not submit transaction");
    },
  };
  const retiredVerifierOption = "artifactAdmission" + "Verifier";
  await assert.rejects(
    deploySmartContractBrowser({
      ...options,
      [retiredVerifierOption]: {},
    }),
    /deployment options contains unsupported fields: artifactAdmissionVerifier/u,
  );
  assert.equal(externalCalls, 0);
});

test("browser deployment refuses a signer key that does not bind the authority before callbacks", async () => {
  const fixture = deploymentFixture();
  let callbackCalls = 0;
  const unexpectedCallback = () => {
    callbackCalls += 1;
    assert.fail("a signer key that does not bind the authority must reject before callbacks");
  };
  const base = {
    artifactBytes: fixture.artifactBytes,
    manifest: fixture.manifest,
    compilerCodeHash: fixture.codeHashHex,
    compilerAbiHash: ABI_HASH,
    networkId: NETWORK_ID,
    chainDiscriminant: 753,
    authority: AUTHORITY,
    feePayment: AUTHORITY_FEE_PAYMENT,
    contractAlias: "demo::universal",
    sign: unexpectedCallback,
    signManifest: unexpectedCallback,
    submitAndWait: unexpectedCallback,
    readNodeCapabilities: unexpectedCallback,
    readDeploymentState: unexpectedCallback,
  };
  // Forgery: the options name AUTHORITY but carry the forger's own Ed25519 key,
  // whose account is another one. Only the binding refuses it.
  const forgerKey = Buffer.from(ed25519.getPublicKey(Buffer.alloc(32, 0x42)));
  assert.notEqual(
    AccountAddress.fromAccount({ algorithm: "ed25519", publicKey: forgerKey }).toI105(753),
    AUTHORITY,
  );
  for (const [signerPublicKey, message] of [
    [forgerKey, "deployment options.signerPublicKey does not match the authority"],
    [PUBLIC_KEY.subarray(0, 31), "deployment options.signerPublicKey must be a 32-byte Ed25519 public key"],
    [undefined, "deployment options.signerPublicKey is required"],
  ]) {
    await assert.rejects(
      deploySmartContractBrowser({ ...base, signerPublicKey }),
      { name: "TypeError", message },
    );
  }
  assert.equal(callbackCalls, 0);
});

test("browser deployment stops without exact persisted Applied finality and authoritative state", async () => {
  const fixture = deploymentFixture();
  const base = {
    artifactBytes: fixture.artifactBytes,
    manifest: fixture.manifest,
    compilerCodeHash: fixture.codeHashHex,
    compilerAbiHash: ABI_HASH,
    networkId: NETWORK_ID,
    chainDiscriminant: 753,
    authority: AUTHORITY,
    signerPublicKey: PUBLIC_KEY,
    feePayment: AUTHORITY_FEE_PAYMENT,
    contractAlias: "demo::universal",
    clock: () => 123_456,
    nonceForStep: (_step, sequence) => sequence + 1,
    readNodeCapabilities: () => ({
      abi_version: 1,
      data_model_version: 5,
      signed_transaction_schema_hash_hex:
        "7ab5ff9c572efb316deac478f19209c5",
    }),
    signManifest: ({ payloadBytes }) =>
      ed25519.sign(payloadBytes, PRIVATE_KEY),
    sign: ({ payloadHashBytes }) => ed25519.sign(payloadHashBytes, PRIVATE_KEY),
  };
  let submissions = 0;
  await assert.rejects(
    deploySmartContractBrowser({
      ...base,
      submitAndWait() {
        submissions += 1;
        return {
          hash: "01".repeat(32),
          status: { kind: "Applied", block_height: 11 },
          scope: "global",
          resolved_from: "state",
        };
      },
      readDeploymentState: () => deploymentState(),
    }),
    /status hash does not match the submitted transaction/u,
  );
  assert.equal(submissions, 1);

  await assert.rejects(
    deploySmartContractBrowser({
      ...base,
      submitAndWait: ({ hashHex }) => ({
        hash: hashHex,
        status: { kind: "Applied", block_height: 11 },
        scope: "global",
        resolved_from: "state",
      }),
      readDeploymentState: () => ({
        ...deploymentState(),
        signatureVerified: true,
      }),
    }),
    /unsupported fields: signatureVerified/u,
  );
});

test("deployment rejects incompatible node bytes and invalid manifest provenance before upload", async () => {
  const fixture = deploymentFixture();
  const base = {
    artifactBytes: fixture.artifactBytes,
    manifest: fixture.manifest,
    compilerCodeHash: fixture.codeHashHex,
    compilerAbiHash: ABI_HASH,
    networkId: NETWORK_ID,
    chainDiscriminant: 753,
    authority: AUTHORITY,
    signerPublicKey: PUBLIC_KEY,
    feePayment: AUTHORITY_FEE_PAYMENT,
    contractAlias: "demo::universal",
    sign: ({ payloadHashBytes }) => ed25519.sign(payloadHashBytes, PRIVATE_KEY),
    submitAndWait() {
      throw new Error("no deployment bytes may be submitted");
    },
    readDeploymentState: () => deploymentState(),
  };
  let manifestSignCalls = 0;
  await assert.rejects(
    deploySmartContractBrowser({
      ...base,
      readNodeCapabilities: () => ({
        abi_version: 1,
        data_model_version: 5,
        signed_transaction_schema_hash_hex: "00".repeat(16),
      }),
      signManifest() {
        manifestSignCalls += 1;
        throw new Error("manifest must not be signed");
      },
    }),
    /signed_transaction_schema_hash_hex does not match/u,
  );
  assert.equal(manifestSignCalls, 0);

  await assert.rejects(
    deploySmartContractBrowser({
      ...base,
      readNodeCapabilities: () => ({
        abi_version: 1,
        data_model_version: 5,
        signed_transaction_schema_hash_hex:
          "7ab5ff9c572efb316deac478f19209c5",
      }),
      signManifest: () => Buffer.alloc(64, 1),
    }),
    /manifest signature does not verify/u,
  );
});

test("deployment rejects non-Rust aliases and state/address disagreement before signing", async () => {
  const fixture = deploymentFixture();
  let signCalls = 0;
  const base = {
    artifactBytes: fixture.artifactBytes,
    manifest: fixture.manifest,
    compilerCodeHash: fixture.codeHashHex,
    compilerAbiHash: ABI_HASH,
    networkId: NETWORK_ID,
    chainDiscriminant: 753,
    authority: AUTHORITY,
    signerPublicKey: PUBLIC_KEY,
    feePayment: AUTHORITY_FEE_PAYMENT,
    readNodeCapabilities: () => ({
      abi_version: 1,
      data_model_version: 5,
      signed_transaction_schema_hash_hex:
        "7ab5ff9c572efb316deac478f19209c5",
    }),
    signManifest() {
      signCalls += 1;
      throw new Error("manifest signing must not be reached");
    },
    sign() {
      throw new Error("transaction signing must not be reached");
    },
    submitAndWait() {
      throw new Error("submission must not be reached");
    },
  };

  for (const observed_block_hash of [
    hashLiteral("ab".repeat(32)), "AB".repeat(32), "aa".repeat(32), "ab".repeat(31),
  ]) {
    await assert.rejects(
      deploySmartContractBrowser({
        ...base,
        contractAlias: "demo::universal",
        readDeploymentState: () => deploymentState({ observed_block_hash }),
      }),
      /observed_block_hash/u,
    );
  }

  for (const field of ["chain", "chain_id", "chainId"]) {
    await assert.rejects(
      deploySmartContractBrowser({
        ...base,
        [field]: "pk3",
        contractAlias: "demo::universal",
        readDeploymentState: () => deploymentState(),
      }),
      new RegExp(`deployment options contains unsupported fields: ${field}`, "u"),
    );
  }
  for (const networkId of [
    NETWORK_ID.literal,
    NETWORK_ID.toBytes(),
    { literal: NETWORK_ID.literal, toBytes: () => NETWORK_ID.toBytes() },
  ]) {
    await assert.rejects(
      deploySmartContractBrowser({
        ...base,
        networkId,
        contractAlias: "demo::universal",
        readDeploymentState: () => deploymentState(),
      }),
      /deployment options\.networkId must be a NetworkId/u,
    );
  }

  await assert.rejects(
    deploySmartContractBrowser({
      ...base,
      contractAlias: "demo#bad::universal",
      readDeploymentState: () => deploymentState(),
    }),
    /canonical contract-alias syntax/u,
  );

  const wrongDataspaceAddress = deriveContractAddress({
    networkId: NETWORK_ID,
    chainDiscriminant: 753,
    authority: AUTHORITY,
    deployNonce: 6,
    dataspaceId: 1,
  });
  await assert.rejects(
    deploySmartContractBrowser({
      ...base,
      contractAlias: "demo::universal",
      readDeploymentState: () =>
        deploymentState({ previous_contract_address: wrongDataspaceAddress }),
    }),
    /different deployment dataspace/u,
  );
  assert.equal(signCalls, 0);
});

test("browser deployment rejects valid multisig and non-Ed25519 authorities before callbacks", async () => {
  const vectors = JSON.parse(
    readFileSync(new URL("../../../fixtures/account/address_vectors.json", import.meta.url), "utf8"),
  );
  const multisigVector = vectors.cases.positive.find(
    (vector) => vector.case_id === "addr-multisig-council-threshold3",
  );
  assert.ok(multisigVector);
  const multisig = AccountAddress.fromI105(multisigVector.encodings.i105.string);
  assert.deepEqual(
    Buffer.from(multisig.canonicalBytes()),
    Buffer.from(multisigVector.encodings.canonical_hex.replace(/^0x/u, ""), "hex"),
  );
  const secp256k1 = AccountAddress.fromAccount({
    algorithm: "secp256k1",
    publicKey: Buffer.from(
      readFileSync(new URL("../../../fixtures/account/secp256k1_public_key.hex", import.meta.url), "utf8").trim(),
      "hex",
    ),
  });
  for (const [kind, address] of [["multisig", multisig], ["secp256k1", secp256k1]]) {
    const accountId = address.toI105(753);
    assert.deepEqual(
      Buffer.from(AccountAddress.fromI105(accountId).canonicalBytes()),
      Buffer.from(address.canonicalBytes()),
      `${kind}: native-admitted canonical account`,
    );
    const expected = {
      name: "TypeError",
      message: "browser deployment requires a single-key Ed25519 I105 authority",
    };
    assert.throws(
      () => deriveContractAddress({
        networkId: NETWORK_ID,
        chainDiscriminant: 753,
        authority: accountId,
        deployNonce: 7,
        dataspaceId: 0,
      }),
      expected,
      kind,
    );
    const fixture = deploymentFixture();
    let callbackCalls = 0;
    const unexpectedCallback = () => {
      callbackCalls += 1;
      assert.fail(`${kind}: unsupported authority must reject before callbacks`);
    };
    await assert.rejects(
      deploySmartContractBrowser({
        artifactBytes: fixture.artifactBytes,
        manifest: fixture.manifest,
        compilerCodeHash: fixture.codeHashHex,
        compilerAbiHash: ABI_HASH,
        networkId: NETWORK_ID,
        chainDiscriminant: 753,
        authority: accountId,
        signerPublicKey: PUBLIC_KEY,
        feePayment: AUTHORITY_FEE_PAYMENT,
        contractAlias: "demo::universal",
        sign: unexpectedCallback,
        signManifest: unexpectedCallback,
        submitAndWait: unexpectedCallback,
        readNodeCapabilities: unexpectedCallback,
        readDeploymentState: unexpectedCallback,
      }),
      expected,
      kind,
    );
    assert.equal(callbackCalls, 0, kind);
  }
});
