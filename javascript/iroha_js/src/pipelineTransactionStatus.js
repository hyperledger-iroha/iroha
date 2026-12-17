import { parseStrictLosslessIntegerJson } from "./strictLosslessJson.js";
import { isExactJsonMediaType } from "./toriiBoundedResponse.js";

// Mirrors iroha_torii_shared::PipelineTransactionStatusNotFoundV1. A route
// failure is not evidence that this particular transaction is still pending.
export const PIPELINE_STATUS_MISS_MAX_BYTES = 4096;
const MISS_CODE = "pipeline_transaction_status_not_found";

// A sibling listener can stop propagation on the caller's signal before a
// transaction wait or request sees it. A private follower still aborts.
export function followAbortSignal(signal) {
  return signal == null ? signal : AbortSignal.any([signal]);
}

/** Check a bounded HTTP 404 body against the exact pipeline status lookup. */
export function assertPipelineTransactionStatusMiss(text, contentType, hash, scope) {
  const context = "pipeline transaction status HTTP 404";
  if (!isExactJsonMediaType(contentType)) {
    throw new TypeError(`${context} must use application/json`);
  }
  const envelope = parseStrictLosslessIntegerJson(text, context);
  const lookup = envelope?.details?.[MISS_CODE];
  if (
    envelope?.code !== MISS_CODE ||
    typeof envelope.message !== "string" ||
    Object.keys(envelope).length !== 3 ||
    lookup?.hash !== hash ||
    Object.keys(envelope.details).length !== 1 ||
    lookup.scope !== scope ||
    Object.keys(lookup).length !== 2
  ) {
    throw new TypeError(`${context} must establish absence for the requested hash and scope`);
  }
}

// All transports use the same finality rule and one budget for reads,
// observations and delays. They retain their own response and error types.
export async function pollPipelineTransactionStatus({
  intervalMs, timeoutMs, maxAttempts, signal, onStatus,
  read, classify, statusError, timeoutError, subscribeAbort,
}) {
  let attempts = 0;
  let payload = null;
  // Wall-clock corrections must never extend a wait or invalidate an on-time result.
  const deadline = timeoutMs === null ? Infinity : performance.now() + timeoutMs;
  const controller = timeoutMs === null ? null : new AbortController();
  const readSignal = controller?.signal ?? signal;
  let deadlineTimer;
  let intervalTimer;
  let rejectWait;
  const interrupted = new Promise((_, reject) => { rejectWait = reject; });
  let interruption;
  const interrupt = (reason) => {
    if (interruption !== undefined) return;
    interruption = reason;
    rejectWait(reason);
    controller?.abort(reason);
  };
  const expire = () => timeoutError(attempts, payload, false);
  const armDeadline = () => {
    const remaining = deadline - performance.now();
    if (remaining <= 0) {
      interrupt(expire());
    } else {
      // A longer timeout overflows the signed 32-bit platform timer.
      deadlineTimer = setTimeout(armDeadline, Math.min(remaining, 0x7fff_ffff));
    }
  };
  const checkDeadline = () => {
    if (interruption !== undefined) throw interruption;
    // Decoding and user callbacks can finish before the timer task runs.
    if (performance.now() >= deadline) {
      interrupt(expire());
      throw interruption;
    }
  };
  const poll = async () => {
    for (;;) {
      checkDeadline();
      attempts += 1;
      payload = await read(readSignal);
      checkDeadline();
      const resolution = payload === null ? null : classify(payload);
      const kind = resolution?.kind ?? null;
      checkDeadline();
      // An observer can annotate its own copy without changing a later
      // return value, rejection or timeout diagnostic.
      if (onStatus) await onStatus(kind, structuredClone(payload), attempts);
      checkDeadline();
      if (resolution?.resolvedFrom === "state") {
        if (kind === "Applied") return payload;
        if (kind === "Rejected" || kind === "Expired") throw statusError(kind, payload);
      }
      if (maxAttempts !== null && attempts >= maxAttempts) {
        throw timeoutError(attempts, payload, true);
      }
      // Even zero-delay polling must let cancellation and I/O run when a
      // transport resolves every read in the current microtask queue.
      const nextRead = Math.min(performance.now() + intervalMs, deadline);
      let remaining = Math.max(0, nextRead - performance.now());
      do {
        await new Promise((resolve) => {
          intervalTimer = setTimeout(resolve, Math.min(remaining, 0x7fff_ffff));
        });
        remaining = nextRead - performance.now();
      } while (remaining > 0);
    }
  };

  const unsubscribe = signal ? subscribeAbort(signal, interrupt) : undefined;
  try {
    if (controller) armDeadline();
    // An injected transport or observer may ignore cancellation entirely.
    return await Promise.race([interrupted, poll()]);
  } catch (error) {
    // A read or observer can throw after consuming the remaining budget
    // without yielding to the deadline timer.
    checkDeadline();
    throw error;
  } finally {
    clearTimeout(deadlineTimer);
    clearTimeout(intervalTimer);
    unsubscribe?.();
  }
}
