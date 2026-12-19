// Cross-check Rust's certified native payment projections with the SDK's own codecs.
// Frame validation and parity do not authenticate finality.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { AccountIdBytes } from "../src/accountIdCommitment.js";
import { blake2b256 } from "../src/blake2b.js";
import { canonicalHashLiteral } from "../src/instructionBuilderPrimitives.js";
import { encodeAssetDefinitionIdNoritoValue, encodeQuantityNoritoValue } from "../src/norito.js";
import {
  COMPACT_LEN_FLAG, decodeMetadataValue, decodeStructFields,
  encodeNameValue, encodeNoritoByteVec, encodeNoritoEnumTag, encodeNoritoField, encodeNoritoVec,
  encodeTupleValue, u64ToLittleEndianBuffer, validateNoritoFrame, withNoritoWireLayout,
} from "../src/noritoValueCodecs.js";

const vectors = JSON.parse(readFileSync(new URL(
  "../../../fixtures/sdk/native_payment_v1.json", import.meta.url,
)));
const { payment, full_return: full, partial_returns: parts } = vectors;
const bytes = (hex) => Buffer.from(hex, "hex");
const quantity = (value) => Buffer.from(encodeQuantityNoritoValue(value));
const asset = (id) => Buffer.from(encodeAssetDefinitionIdNoritoValue(id));

function account(literal) {
  const sora = 0x02f1;
  const id = AccountIdBytes.fromI105ForDiscriminant(literal, sora);
  assert.equal(id.toI105(sora), literal);
  return encodeNoritoByteVec(id.bytes);
}

function hash(domain, frame) {
  const digest = Buffer.from(blake2b256(Buffer.concat([Buffer.from(domain), frame])));
  digest[31] |= 1;
  return digest.toString("hex");
}

function fields(hex, type, names, padding = 0) {
  const { flags, payload } = validateNoritoFrame(bytes(hex), {
    expectedTypeName: `iroha_data_model::${type}`,
    expectedLayout: "current",
    expectedPaddingLength: padding,
  });
  assert.equal(flags, COMPACT_LEN_FLAG);
  return decodeStructFields(payload, type, names.split(" "));
}

function receiptFields(effect) {
  return fields(effect.receipt_frame_hex, "isi::settlement::SettlementReceipt",
    "authority metadata height block time details", 8);
}

function checkEffect(effect, height, sender, recipient) {
  const intent = fields(effect.intent_frame_hex, "isi::settlement::SettleAtomic",
    "network id movements escrows expiry metadata");
  const receipt = receiptFields(effect);
  const fee = fields(effect.fee_frame_hex, "block::consensus::NexusFeeReceipt",
    "version transaction dataSpace lane height debit asset revision lease amount settlement schedule");
  const bucket = (account) => encodeTupleValue([account, asset(effect.asset), encodeNoritoEnumTag(0)]);
  const oneMovement = (values) => encodeNoritoField(encodeNoritoVec([values], encodeTupleValue));
  const amount = quantity(effect.quantity);
  const empty = u64ToLittleEndianBuffer(0);
  assert.equal(effect.scope, "Global");
  assert.equal(effect.network, payment.network);
  assert.deepEqual(intent.network, bytes(payment.network));
  assert.deepEqual(intent.id, encodeTupleValue([sender, encodeNameValue(effect.reference, "reference")]));
  assert.deepEqual(intent.movements, oneMovement([bucket(sender), recipient, amount]));
  assert.deepEqual(intent.escrows, encodeNoritoField(empty));
  assert.equal(hash("iroha:settlement:atomic-intent:v1\0", bytes(effect.intent_frame_hex)), effect.intent_hash);
  assert.deepEqual(receipt.authority, sender);
  assert.deepEqual(receipt.height, u64ToLittleEndianBuffer(height));
  assert.deepEqual(receipt.metadata, intent.metadata);
  const details = encodeTupleValue([
    oneMovement([bucket(sender), bucket(recipient), amount, empty]), bytes(effect.intent_hash), empty,
  ]);
  assert.deepEqual(receipt.details, Buffer.concat([encodeNoritoEnumTag(3), encodeNoritoField(details)]));
  assert.deepEqual(fee.transaction, bytes(effect.transaction));
  assert.deepEqual(fee.height, receipt.height);
  assert.deepEqual(fee.debit, Buffer.concat([encodeNoritoEnumTag(0), encodeNoritoField(sender)]));
  assert.equal(effect.fee_asset, payment.fee_asset);
  assert.notEqual(effect.asset, effect.fee_asset);
  assert.equal(effect.original_transaction, payment.transaction);
  assert.deepEqual(fee.asset, asset(effect.fee_asset));
  assert.equal(effect.burn, "1");
  assert.deepEqual(fee.amount, quantity("1"));
  assert.deepEqual(fee.settlement, encodeNoritoEnumTag(0));
  return intent;
}

test("native payment, paid full return and split return share the original signed identity", () => {
  withNoritoWireLayout("current", () => {
    assert.equal(vectors.version, 1);
    assert.equal(payment.quantity, "250000");
    assert.equal(payment.remaining, payment.quantity);
    // Derive both authorities from the independently decoded account commitments.
    const payer = account(payment.source);
    const receiver = account(payment.recipient);
    assert.notDeepEqual(payer, receiver);
    const original = checkEffect(payment, 2, payer, receiver);
    assert.deepEqual(decodeMetadataValue(original.metadata, "payment metadata"), {
      payment_reference: "invoice-250000",
    });
    const link = {
      original_network: canonicalHashLiteral(original.network),
      original_transaction: canonicalHashLiteral(bytes(payment.transaction)),
      original_intent_hash: canonicalHashLiteral(bytes(payment.intent_hash)),
      original_settlement_id: { owner: payment.source, reference: payment.reference },
    };
    assert.equal(full.part, null);
    assert.equal(full.effect.quantity, payment.quantity);
    assert.equal(full.effect.remaining, "0");
    assert.deepEqual(parts.map(({ part }) => part), [1, 2]);
    assert.deepEqual(parts.map(({ effect }) => effect.quantity), ["150000", "100000"]);
    let remaining = BigInt(payment.quantity);
    for (const { effect } of parts) {
      remaining -= BigInt(effect.quantity);
      assert.equal(effect.remaining, remaining.toString());
    }
    assert.equal(remaining, 0n);
    const ids = new Set();
    for (const { part, identity_frame_hex: hex, effect } of [full, ...parts]) {
      const reverse = checkEffect(effect, part === 2 ? 4 : 3, receiver, payer);
      assert.equal(effect.source, payment.recipient);
      assert.equal(effect.recipient, payment.source);
      assert.equal(effect.asset, payment.asset);
      assert.deepEqual(decodeMetadataValue(reverse.metadata, "return link"), part === null
        ? { native_payment_full_return: link }
        : { native_payment_partial_return: { original: link, part } });
      const frame = bytes(hex);
      const types = [
        "iroha_data_model::id::model::NetworkId",
        "iroha_data_model::isi::settlement::model::SettlementId",
        "iroha_crypto::hash::HashOf<iroha_data_model::transaction::signed::model::SignedTransaction>",
      ];
      if (part !== null) types.push("core::num::nonzero::NonZero<u64>");
      const identity = validateNoritoFrame(frame, {
        expectedTypeName: `(${types.join(", ")})`,
        expectedLayout: "current",
        expectedPaddingLength: 0,
      });
      assert.equal(identity.flags, COMPACT_LEN_FLAG);
      const terms = [original.network, original.id, bytes(payment.transaction)];
      if (part !== null) terms.push(u64ToLittleEndianBuffer(part));
      assert.deepEqual(identity.payload, encodeTupleValue(terms));
      const kind = part === null ? "full" : "partial";
      const digest = hash(`iroha:native-payment:${kind}-return-id:v1\0`, frame);
      assert.equal(effect.reference, `return_${digest}`);
      ids.add(effect.reference);
    }
    assert.equal(ids.size, 3);
  });
});
