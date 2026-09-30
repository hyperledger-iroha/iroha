import { Buffer } from "buffer";
import { validateNoritoFrame } from "./norito.js";
import { AdmittedBrowserAccount, _createAdmittedBrowserAccount } from "./browserAdmittedAccount.js";
export { AdmittedBrowserAccount };
import { assertValidEd25519PublicKey } from "./ed25519Strict.js";
import { computeIvmArtifactHashes } from "./ivmArtifact.js";
import { canonicalContractPayloadJson } from "./contractPayload.js";
import { NetworkId } from "./networkId.js";
import { _createTransactionCodecWithAccounts } from "./transactionCodec.js";
import {
  parseStrictLosslessIntegerJson,
  stringifyStrictLosslessIntegerJson,
} from "./strictLosslessJson.js";

const MAX_REQUEST_BYTES = 64 * 1024;
const MAX_RESPONSE_BYTES = 1500 * 1024;
const preparedStorage = new WeakMap();
const ARGUMENT_RECORD_SCHEMA_HASH = "87eabd05a0dae4719e421ca815f34449";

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

function checkAccount(value, literal, keyHex, networkId, networkPrefix) {
  const account = record(value, ["account_id", "public_key_hex", "canonical_hex", "account_archive_b64"], "native account response");
  // The fixed single-Ed25519 address header is part of the native account contract.
  if (account.account_id !== literal || account.public_key_hex !== keyHex
      || account.canonical_hex !== `0x02000120${keyHex}`) {
    throw new Error("native account admission does not match the pinned controller");
  }
  _createAdmittedBrowserAccount({ accountId: literal, publicKeyHex: keyHex, canonicalHex: account.canonical_hex, accountArchiveBase64: account.account_archive_b64, networkId, networkPrefix });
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
      const account = record(value, ["account_id", "public_key_hex", "canonical_hex", "account_archive_b64"], "native account");
      if (account.public_key_hex !== null) publicKey(account.public_key_hex);
      if (typeof account.account_id !== "string" || Buffer.byteLength(account.account_id, "utf8") > 8192
          || (accounts[index].account_id !== null && account.account_id !== accounts[index].account_id)
          || (accounts[index].public_key_hex !== null && account.public_key_hex !== accounts[index].public_key_hex)) {
        throw new Error("native account admission changed the pinned identity");
      }
      return _createAdmittedBrowserAccount({ accountId: account.account_id, publicKeyHex: account.public_key_hex,
        canonicalHex: account.canonical_hex, accountArchiveBase64: account.account_archive_b64, networkId: input.networkId, networkPrefix: input.networkPrefix });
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
      ["schema", "network_id", "network_prefix", "instruction_frames_b64", "instructions"], "native instruction codec response");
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
  /** Native argument admission is tied to the independently hashed complete compiled artifact. */
  /** Project canonical native input frames for operation-specific local semantic review. */
  async decodeInstructions(value, { signal } = {}) {
    const input = record(value,["networkId","networkPrefix","instructionFrames"],"instruction projection request");
    if (!(input.networkId instanceof NetworkId) || !Number.isInteger(input.networkPrefix) || input.networkPrefix < 0 || input.networkPrefix > 65535 || !Array.isArray(input.instructionFrames) || input.instructionFrames.length < 1 || input.instructionFrames.length > 16) throw new TypeError("instruction projection requires the selected network and 1..16 frames");
    const encoded = input.instructionFrames.map((bytes) => { const frame = Buffer.from(bytes); validateNoritoFrame(frame,{expectedSchemaHash:Buffer.from("862a7d77075d4d23ff6c1261db027811","hex"),expectedPaddingLength:0,requireNonEmptyPayload:true});return frame.toString("base64"); });
    const body = stringifyStrictLosslessIntegerJson({network_id:input.networkId.toString(),network_prefix:input.networkPrefix,instructions:encoded},"instruction projection request");
    if (Buffer.byteLength(body,"utf8") > 1024*1024) throw new RangeError("instruction projection request exceeds one MiB");
    const response = await this.#fetch(this.#url.replace(/transfer$/u,"instructions"),{method:"POST",headers:{...this.#headers},body,signal:signal??AbortSignal.timeout(30000),cache:"no-store",credentials:"omit",redirect:"error"});
    if (!response.ok) throw new Error(`native instruction projection HTTP ${response.status}`);
    const result = record(parseStrictLosslessIntegerJson(await readResponse(response),"native instruction projection"),["schema","network_id","network_prefix","instruction_frames_b64","instructions"],"native instruction projection");
    if (result.schema!=="iroha.browser_instructions_codec.v1" || result.network_id!==input.networkId.toString() || result.network_prefix!==input.networkPrefix || !Array.isArray(result.instruction_frames_b64) || result.instruction_frames_b64.length!==encoded.length || result.instruction_frames_b64.some((frame,index)=>frame!==encoded[index]) || !Array.isArray(result.instructions) || result.instructions.length!==encoded.length) throw new Error("native instruction projection changed the selected network or exact frames");
    return Object.freeze(result.instructions.map((value)=>Object.freeze(record(value,Object.keys(value),"native instruction projection value"))));
  }

  async encodeContractArguments(value, { signal } = {}) {
    const input = record(value, ["networkId", "networkPrefix", "artifact", "codeHashHex", "entrypoint", "payload"], "native argument request");
    if (!(input.networkId instanceof NetworkId) || !Number.isInteger(input.networkPrefix) || input.networkPrefix < 0 || input.networkPrefix > 65535
        || typeof input.entrypoint !== "string" || input.entrypoint.length < 1 || Buffer.byteLength(input.entrypoint, "utf8") > 256 || input.entrypoint.trim() !== input.entrypoint) throw new TypeError("native argument codec requires a pinned network and exact entrypoint");
    const artifact = Buffer.from(input.artifact);
    if (computeIvmArtifactHashes(artifact).codeHashHex !== input.codeHashHex) throw new Error("contract artifact does not match the pinned code hash");
    const payloadJson = input.payload === null ? "null" : canonicalContractPayloadJson(input.payload);
    if (Buffer.byteLength(payloadJson, "utf8") > 65536) throw new RangeError("reviewed contract argument JSON exceeds 64 KiB");
    const request = { network_id: input.networkId.toString(), network_prefix: input.networkPrefix,
      code_b64: artifact.toString("base64"), code_hash_hex: input.codeHashHex, entrypoint: input.entrypoint, payload: JSON.parse(payloadJson) };
    const response = await this.#fetch(this.#url.replace(/transfer$/u, "arguments"), { method: "POST", headers: { ...this.#headers }, body: JSON.stringify(request),
      signal: signal ?? AbortSignal.timeout(30_000), cache: "no-store", credentials: "omit", redirect: "error" });
    if (!response.ok) throw new Error(`native argument codec HTTP ${response.status}`);
    const result = record(parseStrictLosslessIntegerJson(await readResponse(response), "native argument codec response"),
      ["schema", "network_id", "network_prefix", "code_hash_hex", "entrypoint", "payload", "argument_record_b64", "argument_schema_b64"], "native argument response");
    if (result.schema !== "iroha.browser_arguments_codec.v1" || result.network_id !== input.networkId.toString() || result.network_prefix !== input.networkPrefix
        || result.code_hash_hex !== input.codeHashHex || result.entrypoint !== input.entrypoint || (result.payload === null ? "null" : canonicalContractPayloadJson(result.payload)) !== payloadJson) throw new Error("native argument admission changed the pinned artifact, entrypoint or reviewed payload");
    const decode = (value, limit, schemaHash) => {
      if (value === null) return null;
      if (typeof value !== "string") throw new TypeError("native argument frame must be canonical base64");
      const bytes = Buffer.from(value, "base64");
      if (bytes.length > limit || bytes.toString("base64") !== value) throw new RangeError("native argument frame is oversized or noncanonical");
      const frame = validateNoritoFrame(bytes, { expectedSchemaHash: Buffer.from(schemaHash, "hex"), expectedPaddingLength: 0, requireNonEmptyPayload: true });
      if (frame.flags !== 2) throw new Error("native argument frame must use compact canonical lengths");
      return bytes;
    };
    const argumentRecord = decode(result.argument_record_b64, 1024 * 1024, ARGUMENT_RECORD_SCHEMA_HASH);
    const argumentSchema = decode(result.argument_schema_b64, 65536, "c87966a4103ad5d1ce81ead2de65b1ed");
    if ((argumentRecord === null) !== (argumentSchema === null) || (argumentRecord === null) !== (input.payload === null)) throw new Error("native argument admission changed payload or schema presence");
    return Object.freeze({ codeHashHex: input.codeHashHex, entrypoint: input.entrypoint, payloadJson,
      get argumentRecordBytes() { return argumentRecord === null ? null : Buffer.from(argumentRecord); },
      get argumentSchemaBytes() { return argumentSchema === null ? null : Buffer.from(argumentSchema); } });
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
    checkAccount(result.authority, input.authority, input.authorityPublicKeyHex, input.networkId, input.networkPrefix);
    checkAccount(result.destination, input.destinationAccountId, input.destinationPublicKeyHex, input.networkId, input.networkPrefix);
    if (fee.payer === "sponsor") checkAccount(result.sponsor, feePayment.programId.split("/")[0], input.sponsorPublicKeyHex, input.networkId, input.networkPrefix);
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
