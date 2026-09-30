import { Buffer } from "buffer";
import { validateNoritoFrame } from "./norito.js";
import { AdmittedBrowserAccount, _createAdmittedBrowserAccount } from "./browserAdmittedAccount.js";
export { AdmittedBrowserAccount };
import { assertValidEd25519PublicKey } from "./ed25519Strict.js";
import { NetworkId } from "./networkId.js";
import { _createTransactionCodecWithAccounts } from "./transactionCodec.js";
import {
  parseStrictLosslessIntegerJson,
  stringifyStrictLosslessIntegerJson,
} from "./strictLosslessJson.js";

const MAX_REQUEST_BYTES = 64 * 1024;
const MAX_RESPONSE_BYTES = 1500 * 1024;
const preparedStorage = new WeakMap();

function record(value, allowed, context) {
  if (!value || typeof value !== "object" || Array.isArray(value)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) {
    throw new TypeError(`${context} must be a plain object`);
  }
  const output = Object.create(null);
  for (const key of Reflect.ownKeys(value)) {
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    if (typeof key !== "string" || !allowed.includes(key) || !descriptor || !("value" in descriptor)) {
      throw new TypeError(`${context} contains an unsupported field or accessor`);
    }
    output[key] = descriptor.value;
  }
  return output;
}

function publicKey(hex) {
  if (typeof hex !== "string" || !/^[a-f0-9]{64}$/u.test(hex)) {
    throw new TypeError("public keys must be exact lowercase 32-byte Ed25519 hex");
  }
  return Buffer.from(assertValidEd25519PublicKey(Buffer.from(hex, "hex")));
}

function unsigned(value, context, max = 0xffffffffffffffffn, nonzero = false) {
  if ((typeof value === "number" && !Number.isSafeInteger(value))
      || !["number", "bigint", "string"].includes(typeof value)
      || !/^(0|[1-9][0-9]*)$/u.test(String(value))) throw new TypeError(`${context} must be a canonical unsigned integer`);
  const result = BigInt(value);
  if (result > max || (nonzero && result === 0n)) throw new RangeError(`${context} is out of range`);
  return result;
}

function pinnedAccounts(input) {
  const entries = new Map([
    [input.authority, publicKey(input.authorityPublicKeyHex)],
    [input.destinationAccountId, publicKey(input.destinationPublicKeyHex)],
  ]);
  if (input.feePayment.payer === "sponsor") {
    const literal = input.feePayment.programId.split("/")[0];
    const key = publicKey(input.sponsorPublicKeyHex);
    if (entries.has(literal) && !entries.get(literal).equals(key)) throw new TypeError("sponsor account has inconsistent pinned keys");
    entries.set(literal, key);
  }
  if (input.authority === input.destinationAccountId
      && input.authorityPublicKeyHex !== input.destinationPublicKeyHex) {
    throw new TypeError("one account cannot carry two pinned keys");
  }
  const AccountAddress = Object.freeze({
    parseEncoded(literal, prefix) {
      const key = entries.get(literal);
      if (!key || prefix !== input.networkPrefix) throw new TypeError("account is outside the pinned transfer intent");
      return { chainDiscriminant: prefix, address: {
        toI105: (selected) => {
          if (selected !== prefix) throw new TypeError("network prefix mismatch");
          return literal;
        },
        controllerInfo: () => ({ tag: 0, curve: 1, publicKey: Buffer.from(key) }),
      } };
    },
    fromAccount({ algorithm, publicKey: key }) {
      if (algorithm !== "ed25519" || ![...entries.values()].some((pinned) => pinned.equals(Buffer.from(key)))) {
        throw new TypeError("controller is outside the pinned transfer intent");
      }
      assertValidEd25519PublicKey(Buffer.from(key));
    },
  });
  return _createTransactionCodecWithAccounts(AccountAddress);
}

function checkAccount(value, literal, keyHex) {
  const account = record(value, ["account_id", "public_key_hex", "canonical_hex"], "native account response");
  // The fixed single-Ed25519 address header is part of the native account contract.
  if (account.account_id !== literal || account.public_key_hex !== keyHex
      || account.canonical_hex !== `0x02000120${keyHex}`) {
    throw new Error("native account admission does not match the pinned controller");
  }
}

async function readResponse(response) {
  if (!/^application\/json(?:\s*;|$)/iu.test(response.headers.get("content-type") ?? "")) throw new TypeError("native codec requires an application/json response");
  if (!response.body || typeof response.body.getReader !== "function") {
    throw new TypeError("codec fetch must return a streaming Response");
  }
  const reader = response.body.getReader();
  const chunks = [];
  let length = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      length += value.byteLength;
      if (length > MAX_RESPONSE_BYTES) {
        await reader.cancel();
        throw new RangeError("native codec response exceeds its byte limit");
      }
      chunks.push(Buffer.from(value));
    }
  } finally { reader.releaseLock(); }
  return new TextDecoder("utf-8", { fatal: true }).decode(Buffer.concat(chunks, length));
}

/** An immutable validated native draft. Its bytes are copied at each signer boundary. */
export class PreparedBrowserTransfer {
  constructor(token, storage) {
    if (token !== preparedStorage) throw new TypeError("use ToriiBrowserCodec.prepareTransfer");
    preparedStorage.set(this, storage);
    Object.freeze(this);
  }
  get signable() {
    const { codec, signable } = preparedStorage.get(this);
    return codec.validateBrowserTransferSignable(signable);
  }
  finalize(signature) {
    const { codec, signable } = preparedStorage.get(this);
    return codec.finalizeBrowserSignedTransaction(signable, signature, signable.signingPublicKey);
  }
  async sign(sign) {
    if (typeof sign !== "function") throw new TypeError("sign must be a local signer callback");
    const signable = this.signable;
    const signature = await sign(Buffer.from(signable.payloadHashHex, "hex"), signable);
    return this.finalize(signature);
  }
}

/** Native-owned account admission with independently verified browser transfer signing. */
export class ToriiBrowserCodec {
  #url;
  #fetch;
  #headers;
  constructor(baseUrl, { fetch: fetchImpl = globalThis.fetch, apiToken, allowInsecure = false } = {}) {
    const url = new URL(baseUrl);
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) {
      throw new TypeError("codec base URL must be an HTTP(S) URL without credentials, query or fragment");
    }
    if (typeof fetchImpl !== "function") throw new TypeError("fetch is required");
    this.#url = new URL(`${url.pathname.replace(/\/$/u, "")}/v1/codec/transfer`, url).href;
    this.#fetch = fetchImpl;
    this.#headers = { "Content-Type": "application/json", Accept: "application/json" };
    if (apiToken !== undefined) {
      if (url.protocol !== "https:" && allowInsecure !== true) throw new TypeError("apiToken over HTTP requires allowInsecure");
      if (typeof apiToken !== "string" || !/^[\x21-\x7e]+$/u.test(apiToken)) throw new TypeError("apiToken must be nonempty ASCII text");
      this.#headers["X-API-Token"] = apiToken;
    }
  }
  async admitAccounts(value, { signal } = {}) {
    const input = record(value, ["networkId", "networkPrefix", "accounts"], "account admission");
    if (!(input.networkId instanceof NetworkId) || !Number.isInteger(input.networkPrefix)
        || input.networkPrefix < 0 || input.networkPrefix > 65535 || !Array.isArray(input.accounts)
        || input.accounts.length < 1 || input.accounts.length > 16) {
      throw new TypeError("admission requires a pinned NetworkId, u16 prefix and 1..16 accounts");
    }
    const accounts = input.accounts.map((value) => {
      const account = record(value, ["accountId", "publicKeyHex"], "account admission input");
      if (account.accountId === undefined && account.publicKeyHex === undefined) throw new TypeError("account requires an I105 literal or public key");
      if (account.accountId !== undefined && (typeof account.accountId !== "string" || Buffer.byteLength(account.accountId, "utf8") > 8192)) throw new TypeError("account literal exceeds its bound");
      if (account.publicKeyHex !== undefined) publicKey(account.publicKeyHex);
      return { account_id: account.accountId ?? null, public_key_hex: account.publicKeyHex ?? null };
    });
    const body = stringifyStrictLosslessIntegerJson({ network_id: input.networkId.toString(), network_prefix: input.networkPrefix, accounts }, "account admission request");
    const response = await this.#fetch(this.#url.replace(/transfer$/u, "accounts"), { method: "POST", headers: { ...this.#headers }, body,
      signal: signal ?? AbortSignal.timeout(30_000), cache: "no-store", credentials: "omit", redirect: "error" });
    if (!response.ok) throw new Error(`native account codec HTTP ${response.status}`);
    const result = record(parseStrictLosslessIntegerJson(await readResponse(response), "native account admission"),
      ["schema", "network_id", "network_prefix", "accounts"], "native account admission");
    if (result.schema !== "iroha.browser_accounts_codec.v1" || result.network_id !== input.networkId.toString()
        || result.network_prefix !== input.networkPrefix || !Array.isArray(result.accounts) || result.accounts.length !== accounts.length) {
      throw new Error("native account admission returned a different schema, network or account count");
    }
    return Object.freeze(result.accounts.map((value, index) => {
      const account = record(value, ["account_id", "public_key_hex", "canonical_hex"], "native account");
      if (account.public_key_hex !== null) publicKey(account.public_key_hex);
      if (typeof account.account_id !== "string" || Buffer.byteLength(account.account_id, "utf8") > 8192
          || (accounts[index].account_id !== null && account.account_id !== accounts[index].account_id)
          || (accounts[index].public_key_hex !== null && account.public_key_hex !== accounts[index].public_key_hex)) {
        throw new Error("native account admission changed the pinned identity");
      }
      return _createAdmittedBrowserAccount({ accountId: account.account_id, publicKeyHex: account.public_key_hex,
        canonicalHex: account.canonical_hex, networkId: input.networkId, networkPrefix: input.networkPrefix });
    }));
  }
  /** Return native frames for independent, operation-specific draft validation before signing. */
  async encodeInstructions(value, { signal } = {}) {
    const input = record(value, ["networkId", "networkPrefix", "instructions"], "instruction codec request");
    if (!(input.networkId instanceof NetworkId) || !Number.isInteger(input.networkPrefix)
        || input.networkPrefix < 0 || input.networkPrefix > 65535 || !Array.isArray(input.instructions)
        || input.instructions.length < 1 || input.instructions.length > 16) {
      throw new TypeError("instruction codec requires a pinned NetworkId, u16 prefix and 1..16 instructions");
    }
    const body = stringifyStrictLosslessIntegerJson({ network_id: input.networkId.toString(),
      network_prefix: input.networkPrefix, instructions: input.instructions }, "native instruction request");
    if (Buffer.byteLength(body, "utf8") > 1024 * 1024) throw new RangeError("instruction request exceeds one MiB");
    const response = await this.#fetch(this.#url.replace(/transfer$/u, "instructions"), { method: "POST", headers: { ...this.#headers }, body,
      signal: signal ?? AbortSignal.timeout(30_000), cache: "no-store", credentials: "omit", redirect: "error" });
    if (!response.ok) throw new Error(`native instruction codec HTTP ${response.status}`);
    const result = record(parseStrictLosslessIntegerJson(await readResponse(response), "native instruction codec response"),
      ["schema", "network_id", "network_prefix", "instruction_frames_b64"], "native instruction codec response");
    if (result.schema !== "iroha.browser_instructions_codec.v1" || result.network_id !== input.networkId.toString()
        || result.network_prefix !== input.networkPrefix || !Array.isArray(result.instruction_frames_b64)
        || result.instruction_frames_b64.length !== input.instructions.length) {
      throw new Error("native instruction codec changed schema, network or instruction count");
    }
    let total = 0;
    return Object.freeze(result.instruction_frames_b64.map((value) => {
      if (typeof value !== "string") throw new TypeError("native instruction frame must be base64 text");
      const frame = Buffer.from(value, "base64");
      total += frame.length;
      if (total > 1024 * 1024 || frame.toString("base64") !== value) throw new RangeError("native instruction frames exceed bound or use noncanonical base64");
      const parsed = validateNoritoFrame(frame, { expectedSchemaHash: Buffer.from("862a7d77075d4d23ff6c1261db027811", "hex"),
        expectedPaddingLength: 0, requireNonEmptyPayload: true });
      if (parsed.flags !== 2) throw new Error("native instruction frame must use current compact lengths");
      return frame;
    }));
  }
  async prepareTransfer(value, { signal } = {}) {
    const input = record(value, ["networkId", "networkPrefix", "authority", "authorityPublicKeyHex",
      "destinationAccountId", "destinationPublicKeyHex", "sourceAssetHoldingId", "quantity",
      "feePayment", "sponsorPublicKeyHex", "metadata", "creationTimeMs", "ttlMs", "nonce"], "browser transfer intent");
    if (!(input.networkId instanceof NetworkId)) throw new TypeError("networkId must be a pinned NetworkId");
    if (typeof input.quantity !== "string") throw new TypeError("quantity must be canonical decimal text");
    const fee = record(input.feePayment, ["payer", "chargeLimits", "gasLimit", "programId", "programRevision"], "feePayment");
    if (!["authority", "sponsor"].includes(fee.payer) || !Array.isArray(fee.chargeLimits) || fee.chargeLimits.length > 2) {
      throw new TypeError("browser transfer requires bounded typed fees");
    }
    const chargeLimits = fee.chargeLimits.map((value) => record(value,
      ["kind", "assetDefinitionId", "maxAmount"], "fee charge limit"));
    const metadataText = stringifyStrictLosslessIntegerJson(input.metadata ?? {}, "transfer metadata");
    if (Buffer.byteLength(metadataText, "utf8") > MAX_REQUEST_BYTES) throw new RangeError("metadata exceeds 64 KiB");
    const metadata = parseStrictLosslessIntegerJson(metadataText, "transfer metadata");
    const creationTimeMs = unsigned(input.creationTimeMs, "creationTimeMs");
    const ttlMs = unsigned(input.ttlMs, "ttlMs", undefined, true);
    if (creationTimeMs + ttlMs > 0xffffffffffffffffn) throw new RangeError("transfer lifetime overflows u64");
    const nonce = input.nonce == null ? null : unsigned(input.nonce, "nonce", 0xffffffffn, true);
    const gasLimit = fee.gasLimit == null ? null : unsigned(fee.gasLimit, "gasLimit", undefined, true);
        const feePayment = fee.payer === "authority" ? { payer: "authority", chargeLimits, gasLimit }
      : { payer: "sponsor", programId: fee.programId,
        programRevision: unsigned(fee.programRevision, "programRevision", undefined, true), chargeLimits, gasLimit };
    if (fee.payer === "authority" && (fee.programId !== undefined || fee.programRevision !== undefined || input.sponsorPublicKeyHex !== undefined)) throw new TypeError("authority-paid fee must not carry sponsor fields");
    input.feePayment = feePayment;
    const codec = pinnedAccounts(input);
    const payload = codec.buildBrowserTransferPayload({ networkId: input.networkId, networkPrefix: input.networkPrefix,
      authority: input.authority, destinationAccountId: input.destinationAccountId,
      sourceAssetHoldingId: input.sourceAssetHoldingId, quantity: input.quantity, feePayment,
      metadata, creationTimeMs, ttlMs, nonce });
    const body = stringifyStrictLosslessIntegerJson({ network_id: input.networkId.toString(), network_prefix: input.networkPrefix,
      authority: { account_id: input.authority, public_key_hex: input.authorityPublicKeyHex },
      destination: { account_id: input.destinationAccountId, public_key_hex: input.destinationPublicKeyHex },
      sponsor: fee.payer === "sponsor" ? { account_id: feePayment.programId.split("/")[0], public_key_hex: input.sponsorPublicKeyHex } : null,
      source_asset_holding_id: input.sourceAssetHoldingId, quantity: input.quantity,
      fee_payment: { payer: fee.payer, value: { ...(fee.payer === "sponsor" ? {
        program_id: { sponsor: feePayment.programId.split("/")[0], name: feePayment.programId.split("/")[1] },
        program_revision: feePayment.programRevision,
      } : {}), charge_limits: chargeLimits.map((limit) => ({
        kind: { kind: limit.kind === "pipelineGas" ? "pipeline_gas" : limit.kind, value: null },
        asset_definition_id: limit.assetDefinitionId, max_amount: limit.maxAmount,
      })), gas_limit: gasLimit } }, metadata, creation_time_ms: creationTimeMs, ttl_ms: ttlMs, nonce }, "transfer codec request");
    if (Buffer.byteLength(body, "utf8") > MAX_REQUEST_BYTES) throw new RangeError("transfer codec request exceeds 64 KiB");
    const response = await this.#fetch(this.#url, { method: "POST", headers: { ...this.#headers }, body,
      signal: signal ?? AbortSignal.timeout(30_000), cache: "no-store", credentials: "omit", redirect: "error" });
    if (!response.ok) throw new Error(`native transfer codec HTTP ${response.status}`);
    const result = record(parseStrictLosslessIntegerJson(await readResponse(response), "native transfer codec response"),
      ["schema", "submitted", "network_id", "network_prefix", "authority", "destination", "sponsor", "payload_b64", "payload_hash_hex"], "native transfer codec response");
    if (result.schema !== "iroha.browser_transfer_codec.v1" || result.submitted !== false
        || result.network_id !== input.networkId.toString() || result.network_prefix !== input.networkPrefix) {
      throw new Error("native transfer codec returned a different schema or network identity");
    }
    checkAccount(result.authority, input.authority, input.authorityPublicKeyHex);
    checkAccount(result.destination, input.destinationAccountId, input.destinationPublicKeyHex);
    if (fee.payer === "sponsor") checkAccount(result.sponsor, feePayment.programId.split("/")[0], input.sponsorPublicKeyHex);
    else if (result.sponsor !== null) throw new Error("authority-paid native response includes a sponsor");
    if (typeof result.payload_b64 !== "string" || result.payload_b64.length > MAX_RESPONSE_BYTES) throw new Error("invalid native payload encoding");
    const nativePayload = Buffer.from(result.payload_b64, "base64");
    if (nativePayload.toString("base64") !== result.payload_b64 || !payload.equals(nativePayload)) {
      throw new Error("native payload differs from the independently encoded pinned transfer intent");
    }
    const payloadHashHex = codec.browserTransactionPayloadHashHex(payload, input.networkPrefix);
    if (payloadHashHex !== result.payload_hash_hex) throw new Error("native transfer payload hash mismatch");
    const signable = codec.validateBrowserTransferSignable({ networkId: input.networkId, networkPrefix: input.networkPrefix,
      authority: input.authority, signingPublicKey: publicKey(input.authorityPublicKeyHex),
      signatureAlgorithm: "ed25519", payloadBytes: payload, payloadHashHex });
    return new PreparedBrowserTransfer(preparedStorage, { codec, signable });
  }
}
