import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { singleAuthorityWitness, encodeAuthorityWitness } from '../src/authorityWitness.js';
import {
  BrowserTransactionCodecError,
  browserSignedTransactionHashHex,
  _browserSignedTransferTransactionHashHex,
} from '../src/transactionCodec.js';

const fixtureText = readFileSync(new URL('../../../fixtures/norito_rpc/iroha_compact_hash_vector.properties', import.meta.url), 'utf8');
const encoded = fixtureText.split('\n').find(line => line.startsWith('versioned.base64=')).slice('versioned.base64='.length);
const canonicalEnvelope = Buffer.from(encoded, 'base64');
assert.equal(canonicalEnvelope.toString('base64'), encoded);
const length = value => {
  const bytes = [];
  do { const low = value % 128; value = Math.floor(value / 128); bytes.push(low | (value ? 128 : 0)); } while (value);
  return Buffer.from(bytes);
};
const field = bytes => Buffer.concat([length(bytes.length), bytes]);
function splitEnvelope(value) {
  const fields = [];
  let offset = 1;
  while (offset < value.length) {
    let count = 0, power = 1, octet;
    do { octet = value[offset++]; count += (octet & 127) * power; power *= 128; } while (octet & 128);
    fields.push(value.subarray(offset, offset + count)); offset += count;
  }
  assert.equal(offset, value.length);
  // signature, payload, multisig_signatures, authority_witness (spec section 5.2)
  assert.equal(fields.length, 4);
  return fields;
}
const [signature, payload, multisig, witness] = splitEnvelope(canonicalEnvelope);
const envelope = (payloadValue = payload, multisigValue = multisig, signatureValue = signature, witnessValue = witness) =>
  Buffer.concat([Buffer.of(1), field(signatureValue), field(payloadValue), field(multisigValue), field(witnessValue)]);
assert.deepEqual(envelope(), canonicalEnvelope);

test('transfer-only hashing rejects execution-sized payloads before parsing their contents', () => {
  assert.throws(
    () => _browserSignedTransferTransactionHashHex(envelope(Buffer.alloc(1024 * 1024 + 1)), 753),
    (error) => {
      assert.ok(error instanceof BrowserTransactionCodecError);
      assert.equal(error.code, 'bounds_exceeded');
      assert.equal(error.message, 'payloadBytes must contain 1..=1048576 bytes');
      return true;
    },
  );
});

test('transfer-only and general hash reject a canonically framed short Ed25519 signature', () => {
  const count = Buffer.alloc(8);
  count.writeBigUInt64LE(63n);
  const shortSignature = field(Buffer.concat([count, ...Array.from({ length: 63 }, () => field(Buffer.of(0)))]));
  const signed = envelope(payload, multisig, shortSignature);

  for (const hash of [browserSignedTransactionHashHex, _browserSignedTransferTransactionHashHex]) {
    assert.throws(() => hash(signed, 753), {
      name: 'BrowserTransactionCodecError',
      code: 'malformed_signed_transaction',
      message: 'signed transaction signature length does not match its controller',
    });
  }
});

const wrongVersion = Buffer.from(canonicalEnvelope); wrongVersion[0] = 2;
const overlongSignatureLength = Buffer.concat([canonicalEnvelope.subarray(0, 2), Buffer.of(canonicalEnvelope[2] | 128, 0), canonicalEnvelope.subarray(3)]);
for (const [label, value, code] of [
  ['empty bytes', Buffer.alloc(0), 'malformed_signed_transaction'],
  ['wrong version', wrongVersion, 'malformed_signed_transaction'],
  ['truncated final field', canonicalEnvelope.subarray(0, -1), 'malformed_payload'],
  ['trailing field bytes', Buffer.concat([canonicalEnvelope, Buffer.of(0)]), 'malformed_payload'],
  ['overlong signature length', overlongSignatureLength, 'malformed_payload'],
  ['empty intent', envelope(Buffer.alloc(0)), 'malformed_signed_transaction'],
  ['multisig attachment', envelope(payload, Buffer.of(1)), 'malformed_signed_transaction'],
  ['missing authority witness', canonicalEnvelope.subarray(0, canonicalEnvelope.length - witness.length - 1), 'malformed_payload'],
  ['multisig authority witness', envelope(payload, multisig, signature, encodeAuthorityWitness({
    kind: 'multisig', version: 1, threshold: 1,
    members: [{ algorithm: 'ed25519', publicKey: witness.subarray(witness.length - 32), weight: 1 }],
  })), 'malformed_signed_transaction'],
  ['structurally invalid witness key', envelope(payload, multisig, signature, Buffer.concat([witness.subarray(0, witness.length - 32), Buffer.alloc(32)])), 'malformed_signed_transaction'],
]) {
  test(`transfer-only and general hash reject ${label} at the shared frame boundary`, () => {
    let originalError;
    for (const hash of [browserSignedTransactionHashHex, _browserSignedTransferTransactionHashHex]) {
      assert.throws(() => hash(value, 753), error => {
        assert.ok(error instanceof BrowserTransactionCodecError);
        assert.ok(error instanceof TypeError);
        assert.equal(error.code, code);
        if (originalError) assert.equal(error.message, originalError.message);
        originalError = error;
        return true;
      });
    }
  });
}

test('both hash readers bind the Rust ML-DSA witness to the algorithm of its account', () => {
  const vector = JSON.parse(readFileSync(new URL(
    '../../../fixtures/sdk/nexus_connect_transfer_ml_dsa_v1.json', import.meta.url,
  ), 'utf8'));
  const signed = Buffer.from(vector.expected.signed_transaction_versioned_hex, 'hex');
  const prefix = vector.transfer_input.account_chain_discriminant;
  const [, , , mlDsaWitness] = splitEnvelope(signed);
  const substituted = envelope(payload, multisig, signature, mlDsaWitness);
  for (const hash of [browserSignedTransactionHashHex, _browserSignedTransferTransactionHashHex]) {
    assert.equal(hash(signed, prefix), vector.expected.signed_transaction_hash_hex);
    assert.throws(() => hash(substituted, 753), { code: 'authority_mismatch' });
  }
});

test('transfer-only and general hash refuse a witness that does not bind the authority', () => {
  // A structurally valid Ed25519 key (RFC 8032 TEST 1) of another account.
  const other = encodeAuthorityWitness(singleAuthorityWitness('ed25519', Buffer.from(
    'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a', 'hex')));
  assert.notDeepEqual(other, witness);
  for (const hash of [browserSignedTransactionHashHex, _browserSignedTransferTransactionHashHex]) {
    assert.throws(() => hash(envelope(payload, multisig, signature, other), 753), {
      name: 'BrowserTransactionCodecError',
      code: 'authority_mismatch',
      message: 'signed transaction authority witness does not bind its authority',
    });
  }
});
