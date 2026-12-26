import assert from "node:assert/strict";
import test from "node:test";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { NetworkId } from "../src/networkId.js";
import { _createTransactionApi } from "../src/transaction.js";

const networkId = NetworkId.fromBytes(Buffer.alloc(32, 0xab));
const api = _createTransactionApi(createNativeRuntime({}));

test("single-instruction transactions check the network before reading the payload", () => {
  for (const build of [
    api.buildMintAssetTransaction,
    api.buildTransferRwaTransaction,
    api.buildCreateKaigiTransaction,
    api.buildRegisterSmartContractCodeTransaction,
  ]) {
    const input = {
      networkId,
      chainId: "retired",
      get authority() { assert.fail("read authority before rejecting chainId"); },
    };
    assert.throws(() => build(input), /input.chainId is unsupported/);
  }
});

test("single-instruction transactions read only their own fields before validation", () => {
  for (const [build, fields] of [
    [api.buildMintAssetTransaction, ["assetHoldingId", "assetId", "quantity"]],
    [api.buildBurnAssetTransaction, ["assetHoldingId", "assetId", "quantity"]],
    [api.buildBurnTriggerTransaction, ["triggerId", "repetitions"]],
    [api.buildMintTriggerTransaction, ["triggerId", "repetitions"]],
    [api.buildTransferAssetTransaction, [
      "sourceAssetHoldingId", "sourceAssetId", "quantity", "destinationAccountId",
    ]],
    [api.buildRegisterMultisigTransaction, ["accountId", "spec"]],
    [api.buildTransferAssetDefinitionTransaction, [
      "sourceAccountId", "assetDefinitionId", "destinationAccountId",
    ]],
    [api.buildTransferDomainTransaction, ["sourceAccountId", "domainId", "destinationAccountId"]],
    [api.buildTransferNftTransaction, ["sourceAccountId", "nftId", "destinationAccountId"]],
    [api.buildRegisterRwaTransaction, ["rwa", "rwaJson"]],
    [api.buildTransferRwaTransaction, ["sourceAccountId", "rwaId", "quantity", "destinationAccountId"]],
    [api.buildMergeRwasTransaction, ["merge", "mergeJson"]],
    [api.buildRedeemRwaTransaction, ["rwaId", "quantity"]],
    [api.buildFreezeRwaTransaction, ["rwaId"]],
    [api.buildUnfreezeRwaTransaction, ["rwaId"]],
    [api.buildHoldRwaTransaction, ["rwaId", "quantity"]],
    [api.buildReleaseRwaTransaction, ["rwaId", "quantity"]],
    [api.buildForceTransferRwaTransaction, ["rwaId", "quantity", "destinationAccountId"]],
    [api.buildSetRwaControlsTransaction, ["rwaId", "controls", "controlsJson"]],
    [api.buildSetRwaKeyValueTransaction, ["rwaId", "key", "value"]],
    [api.buildRemoveRwaKeyValueTransaction, ["rwaId", "key"]],
    [api.buildCreateKaigiTransaction, ["call"]],
    [api.buildJoinKaigiTransaction, ["join"]],
    [api.buildLeaveKaigiTransaction, ["leave"]],
    [api.buildEndKaigiTransaction, ["end"]],
    [api.buildRecordKaigiUsageTransaction, ["usage"]],
    [api.buildSetKaigiRelayManifestTransaction, ["manifest"]],
    [api.buildRegisterKaigiRelayTransaction, ["relay"]],
    [api.buildUnregisterKaigiRelayTransaction, ["relayId"]],
    [api.buildReportKaigiRelayHealthTransaction, ["report"]],
    [api.buildProposeDeployContractTransaction, ["proposal"]],
    [api.buildCastZkBallotTransaction, ["ballot"]],
    [api.buildCastPlainBallotTransaction, ["ballot"]],
    [api.buildUpdatePlainConvictionTransaction, ["update"]],
    [api.buildRegisterZkAssetTransaction, ["registration"]],
    [api.buildScheduleConfidentialPolicyTransitionTransaction, ["transition"]],
    [api.buildCancelConfidentialPolicyTransitionTransaction, ["cancellation"]],
    [api.buildCreateElectionTransaction, ["election"]],
    [api.buildSubmitBallotTransaction, ["ballot"]],
    [api.buildFinalizeElectionTransaction, ["finalization"]],
    [api.buildRegisterSmartContractCodeTransaction, ["artifactId", "manifest"]],
    [api.buildRegisterSmartContractBytesTransaction, ["artifactId", "code"]],
    [api.buildRemoveSmartContractBytesTransaction, ["artifactId", "reason"]],
  ]) {
    const reads = [];
    const stop = new Error(`stop before ${build.name}`);
    const input = new Proxy({ networkId }, {
      get(target, key) {
        reads.push(key);
        if (key === "privateKeyAlgorithm") throw stop;
        return target[key];
      },
      ownKeys() { assert.fail("unrelated fields must not be enumerated"); },
    });
    assert.throws(() => build(input), (error) => error === stop);
    assert.deepEqual(reads, [
      "networkId", "networkId", "authority", "feePayment", ...fields,
      "metadata", "creationTimeMs", "ttlMs", "nonce", "privateKey", "privateKeyAlgorithm",
    ], build.name);
  }
});

test("instruction validation precedes codec options and uses the bound runtime", () => {
  const input = { networkId, triggerId: "daily", repetitions: 2 };
  const badOptions = { format: "unknown" };
  assert.throws(
    () => api.buildBurnTriggerTransaction({ ...input, repetitions: 0 }, badOptions),
    /repetitions/,
  );
  assert.throws(() => api.buildBurnTriggerTransaction(input, badOptions), /codec format/);
  assert.throws(() => api.buildBurnTriggerTransaction(input), /native binding 'build_transaction' is unavailable/);
});
