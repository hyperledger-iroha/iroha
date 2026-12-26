// SPDX-License-Identifier: Apache-2.0
// Node-only local proving. The browser-safe public transport stays independent.
import { Buffer } from "node:buffer";
import { isAbsolute } from "node:path";
import { types } from "node:util";
import { snapshotBoundedBytes } from "./boundedByteSnapshot.js";
import { defaultNativeRuntime, resolveNativeRuntimeBinding } from "./nativeRuntime.js";
import { networkIdBytes } from "./networkId.js";
import { checkAnonymousParliamentDraft } from "./parliamentApiV1.js";
import { followAbortSignals } from "./pipelineTransactionStatus.js";

const BODY_LIMIT = 163_840;
// The canonical V1 record ceiling is tighter than the 1 MiB HTTP read limit.
const BOARD_LIMIT = BODY_LIMIT + 1_000 * 512 + 8_192;

function fields(input, keys) {
  if (input === null || typeof input !== "object" ||
      ![Object.prototype, null].includes(Object.getPrototypeOf(input)) ||
      Reflect.ownKeys(input).length !== keys.length) {
    throw new TypeError("Unexpected Parliament wallet fields");
  }
  const data = Object.create(null);
  for (const key of keys) {
    const property = Object.getOwnPropertyDescriptor(input, key);
    if (!property || !("value" in property)) throw new TypeError("Expected own wallet data fields");
    data[key] = property.value;
  }
  return data;
}

function text(value, maximum, label) {
  if (typeof value !== "string" || !value.length || value.length > maximum ||
      !value.isWellFormed() || value.includes("\0") || Buffer.byteLength(value) > maximum) {
    throw new TypeError(`Invalid Parliament wallet ${label}`);
  }
  return value;
}

function bytes(value, maximum, label) {
  if (!types.isUint8Array(value)) throw new TypeError(`${label} must be a Uint8Array`);
  return snapshotBoundedBytes(value, label, maximum, RangeError);
}

function records({ authenticatedSeal, board }) {
  return [
    bytes(authenticatedSeal, BOARD_LIMIT, "authenticatedSeal"),
    bytes(board, BOARD_LIMIT, "board"),
  ];
}

async function prepare(signal, start) {
  // An independent follower keeps caller-owned listeners from hiding an abort.
  const stop = signal === undefined ? undefined : followAbortSignals([signal]);
  stop?.throwIfAborted();
  const binding = resolveNativeRuntimeBinding(defaultNativeRuntime);
  const job = start(binding);
  let cancelled = false;
  const cancel = () => { cancelled = binding.parliamentWalletCancelV1(job); };
  stop?.addEventListener("abort", cancel, { once: true });
  try {
    // Cancellation requests discard. Always join before settling this promise.
    // A late abort cannot revoke a result the native owner already published.
    const result = await binding.parliamentWalletFinishV1(job);
    if (cancelled) stop.throwIfAborted();
    return result;
  } catch (error) {
    if (cancelled) stop.throwIfAborted();
    throw error;
  } finally {
    stop?.removeEventListener("abort", cancel);
  }
}

/** One owner-private seat directory on one authenticated network. Performs no HTTP requests. */
export class AnonymousBallotWalletV1 {
  #directory;
  #network;

  constructor(directory, networkId) {
    this.#directory = text(directory, 4096, "directory");
    if (!isAbsolute(this.#directory)) throw new TypeError("Expected an absolute wallet directory");
    networkIdBytes(networkId);
    this.#network = networkId.literal;
  }

  /** Prepare the public instruction and the local frame used by the signed credential draft. */
  async prepareRegistration(input, signal) {
    const { accountId, bodyContext, assignmentId } = fields(input, ["accountId", "bodyContext", "assignmentId"]);
    const account = text(accountId, 4096, "account");
    const body = bytes(bodyContext, BODY_LIMIT, "bodyContext");
    if (typeof assignmentId !== "string" || !/^[0-9a-f]{64}$/u.test(assignmentId)) {
      throw new TypeError("Expected a lowercase hexadecimal assignment identifier");
    }
    const result = await prepare(signal, (native) =>
      native.parliamentWalletStartRegistrationV1(this.#directory, this.#network, account, body, assignmentId));
    const instruction = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(result.bytes));
    const expectedFrame = result.expectedFrame;
    checkAnonymousParliamentDraft("credentials", instruction, expectedFrame);
    return { instruction, expectedFrame };
  }

  /** Present this entire text before asking the voter to confirm a choice. */
  async disclosure(input) {
    const snapshots = records(fields(input, ["authenticatedSeal", "board"]));
    return resolveNativeRuntimeBinding(defaultNativeRuntime)
      .parliamentWalletDisclosureV1(this.#network, ...snapshots);
  }

  /** Lock the acknowledged choice locally, then prove and mine its signerless envelope. */
  async prepareBallot(input, signal) {
    const request = fields(input, ["authenticatedSeal", "board", "choice", "acknowledgement"]);
    const snapshots = records(request);
    if (!["aye", "nay", "abstain"].includes(request.choice)) throw new TypeError("Invalid public ballot choice");
    const accepted = text(request.acknowledgement, 4096, "acknowledgement");
    const result = await prepare(signal, (native) =>
      native.parliamentWalletStartBallotV1(this.#directory, this.#network, ...snapshots, request.choice, accepted));
    return bytes(result.bytes, 262_144, "ballot envelope");
  }
}
