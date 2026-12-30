import { parseStrictLosslessIntegerJson } from "./strictLosslessJson.js";
import { isExactJsonMediaType } from "./toriiBoundedResponse.js";

// Mirrors iroha_torii_shared::PipelineTransactionStatusNotFoundV1. A route
// failure is not evidence that this particular transaction is still pending.
export const PIPELINE_STATUS_MISS_MAX_BYTES = 4096;
const MISS_CODE = "pipeline_transaction_status_not_found";

// Node, browser and Nexus expose different error types. Retain the poller's
// original classification separately from mutable fields on a delegated error.
const waitFailures = new WeakMap();

/** Return evidence only for an SDK poll of this same signed transaction. */
export function pipelineWaitFailure(error, hash) {
  const failure = waitFailures.get(error);
  return failure?.hash === hash ? failure : null;
}

// Callers own their signal objects and can shadow `aborted`, `reason` and the
// listener methods. Read cancellation only through intrinsics captured here.
const AbortControllerIntrinsic = globalThis.AbortController;
const AbortSignalIntrinsic = globalThis.AbortSignal;
const getter = (type, name) =>
  type && Object.getOwnPropertyDescriptor(type.prototype, name)?.get;
const signalAborted = getter(AbortSignalIntrinsic, "aborted");
const signalReason = getter(AbortSignalIntrinsic, "reason");
const controllerSignal = getter(AbortControllerIntrinsic, "signal");
const controllerAbort = AbortControllerIntrinsic?.prototype.abort;
const addEventListener = globalThis.EventTarget?.prototype.addEventListener;
const combineSignals = AbortSignalIntrinsic?.any;

// Browsers and newer Node versions combine signals by internal state. Node 22
// reads each source's public `aborted` and `reason`, which a caller can shadow.
const combineReadsShadows = typeof combineSignals === "function" && (() => {
  const probe = new AbortControllerIntrinsic().signal;
  let read = false;
  Object.defineProperty(probe, "aborted", { get() { read = true; return false; } });
  Reflect.apply(combineSignals, AbortSignalIntrinsic, [[probe]]);
  return read;
})();
// Node's own abort subscription also runs after stopImmediatePropagation.
const addAbortListener = combineReadsShadows
  ? globalThis.process?.getBuiltinModule?.("node:events")?.addAbortListener
  : undefined;

// Where combining reads shadows, each caller signal has one private copy, which
// is never handed out. A follower keeps its copies and the caller's signals alive.
const privateSources = new WeakMap();

function createPrivateSource(caller) {
  const controller = new AbortControllerIntrinsic();
  const forward = () => Reflect.apply(
    controllerAbort, controller, [Reflect.apply(signalReason, caller, [])],
  );
  // Throws TypeError for anything but a real AbortSignal.
  if (!Reflect.apply(signalAborted, caller, [])) {
    if (typeof addAbortListener !== "function") {
      throw new Error("this runtime cannot observe an AbortSignal independently of its caller");
    }
    // The subscription sees this view, so it cannot reach a shadowed property.
    addAbortListener({
      aborted: false,
      addEventListener(type, listener, options) {
        Reflect.apply(addEventListener, caller, [type, listener, options]);
      },
      removeEventListener() {},
    }, forward);
  }
  return { caller, copy: Reflect.apply(controllerSignal, controller, []), forward };
}

function privateSourcesOf(signal) {
  let sources = privateSources.get(signal);
  if (!sources) {
    sources = [createPrivateSource(signal)];
    privateSources.set(signal, sources);
  }
  // An earlier listener of the same abort event can start an operation before
  // the subscription runs. Repeated forwarding has no effect.
  for (const { caller, forward } of sources) {
    if (Reflect.apply(signalAborted, caller, [])) forward();
  }
  return sources;
}

/** A private signal that aborts with the first of `signals`, whatever their public properties say. */
export function followAbortSignals(signals) {
  if (!combineReadsShadows) {
    return Reflect.apply(combineSignals, AbortSignalIntrinsic, [signals]);
  }
  const sources = signals.flatMap(privateSourcesOf);
  const follower = Reflect.apply(
    combineSignals, AbortSignalIntrinsic, [sources.map(({ copy }) => copy)],
  );
  privateSources.set(follower, sources);
  return follower;
}

// A sibling listener can stop propagation on the caller's signal before a
// transaction wait or request sees it. A private follower still aborts.
export function followAbortSignal(signal) {
  return signal == null ? signal : followAbortSignals([signal]);
}

/** A delegated waiter can reuse a status as its result and retain its callback. */
export function createStatusObserver(onStatus, active, classify) {
  return {
    notify: onStatus && ((kind, payload, attempt) => {
      if (!onStatus || !active()) return;
      const snapshot = structuredClone(payload);
      // Copying a delegated record can itself cancel the wait or consume its budget.
      if (!onStatus || !active()) return;
      // Built-in polls derive the kind from their validated snapshot. A delegated
      // waiter supplies the two independently, including null for an absence.
      if (classify) {
        const observed = snapshot === null ? null : classify(snapshot).kind;
        if (observed !== kind) {
          throw new TypeError("Transaction status callback kind does not match its observation");
        }
        if (!onStatus || !active()) return;
      }
      return onStatus(kind, snapshot, attempt);
    }),
    close() { onStatus = null; },
  };
}

/** Resolve a delegated waiter before dispatch and bind its result to the signed bytes. */
export function captureTransactionWaiter(client, builtIn, subscribeAbort, timeoutError, classify) {
  const wait = client.waitForTransactionStatus;
  if (typeof wait !== "function") {
    throw new TypeError("waitForTransactionStatus is required before submitting with a wait");
  }
  // Built-in pollers already own this budget and report actual attempts and
  // the last observation. A competing timer would discard those diagnostics.
  if (wait === builtIn) {
    return (hash, options) => Reflect.apply(wait, client, [hash, options]);
  }
  return (hash, options) => withStatusDeadline(
    options, subscribeAbort, () => timeoutError(hash, options.timeoutMs),
    async (signal, checkDeadline, observer) => {
      checkDeadline();
      let result;
      try {
        const pending = Reflect.apply(wait, client, [hash, { ...options, signal, onStatus: observer.notify }]);
        result = typeof pending?.then === "function" ? await pending : pending;
      } finally {
        // Result getters and queued tasks can still hold the waiter's callback.
        observer.close();
      }
      checkDeadline();
      // Rejections from the waiter retain their typed status and timeout details.
      // A fulfilled promise must still establish the requested transaction's result.
      let snapshot;
      try {
        snapshot = structuredClone(result);
        const { kind, resolvedFrom } = classify(snapshot, hash, "waitForTransactionStatus result");
        if (kind !== "Applied" || resolvedFrom !== "state") {
          throw new TypeError("Missing or inconsistent global execution status");
        }
      } catch (cause) {
        const error = new TypeError(`Transaction ${hash} has no confirmed global Applied result`, { cause });
        error.hashHex = hash;
        throw error;
      }
      checkDeadline();
      Object.freeze(snapshot.status);
      return Object.freeze(snapshot);
    },
    (payload) => classify(payload, hash, "transaction status callback"),
  );
}

/** Check a bounded HTTP 404 body against the exact pipeline status lookup. */
export function assertPipelineTransactionStatusMiss(text, contentType, hash, scope, rejectCode) {
  const context = "pipeline transaction status HTTP 404";
  if (rejectCode != null && rejectCode !== MISS_CODE) {
    throw new TypeError(`${context} has a conflicting rejection code`);
  }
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
  client, hash, headers, classify, statusError, timeoutError, subscribeAbort,
}) {
  let attempts = 0;
  let payload = null;
  const failure = (error, status = null) => {
    waitFailures.set(error, Object.freeze({ hash, status, payload }));
    return error;
  };
  const poll = async (readSignal, checkDeadline, { notify }, delay) => {
    for (;;) {
      checkDeadline();
      const read = client.getTransactionStatus;
      // A delegated method lookup can cancel the operation or consume the budget.
      checkDeadline();
      const options = { signal: readSignal, scope: "global" };
      if (headers !== undefined) options.headers = { ...headers };
      attempts += 1;
      const pending = Reflect.apply(read, client, [hash, options]);
      // Awaiting a plain record would let a queued callback recycle it first.
      const observed = typeof pending?.then === "function" ? await pending : pending;
      checkDeadline();
      // A delegated reader may reuse its record while an observer awaits.
      // Only a validated, on-time snapshot can replace the timeout diagnostic.
      const snapshot = structuredClone(observed);
      const resolution = snapshot === null ? null : classify(snapshot);
      const kind = resolution?.kind ?? null;
      checkDeadline();
      if (snapshot !== null) {
        Object.freeze(snapshot.status);
        Object.freeze(snapshot);
      }
      payload = snapshot;
      if (notify) await notify(kind, payload, attempts);
      checkDeadline();
      if (resolution?.resolvedFrom === "state") {
        if (kind === "Applied") return payload;
        if (kind === "Rejected" || kind === "Expired") throw failure(statusError(kind, payload), kind);
      }
      if (maxAttempts !== null && attempts >= maxAttempts) {
        throw failure(timeoutError(attempts, payload, true));
      }
      await delay(intervalMs);
    }
  };

  return withStatusDeadline(
    { signal, timeoutMs, onStatus }, subscribeAbort, () => failure(timeoutError(attempts, payload, false)), poll,
  );
}

async function withStatusDeadline({ signal, timeoutMs, onStatus }, subscribeAbort, expire, run, classify) {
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
  const delay = async (ms) => {
    // Even zero-delay polling must let cancellation and I/O run when a
    // transport resolves every read in the current microtask queue.
    const nextRead = Math.min(performance.now() + ms, deadline);
    let remaining = Math.max(0, nextRead - performance.now());
    do {
      await new Promise((resolve) => {
        intervalTimer = setTimeout(resolve, Math.min(remaining, 0x7fff_ffff));
      });
      remaining = nextRead - performance.now();
    } while (remaining > 0);
  };
  const unsubscribe = signal ? subscribeAbort(signal, interrupt) : undefined;
  const observer = createStatusObserver(
    onStatus, () => interruption === undefined && performance.now() < deadline, classify,
  );
  try {
    if (controller) armDeadline();
    // An injected transport or observer may ignore cancellation entirely.
    return await Promise.race([interrupted, run(readSignal, checkDeadline, observer, delay)]);
  } catch (error) {
    // A read or observer can throw after consuming the remaining budget
    // without yielding to the deadline timer.
    checkDeadline();
    throw error;
  } finally {
    observer.close();
    clearTimeout(deadlineTimer);
    clearTimeout(intervalTimer);
    unsubscribe?.();
  }
}
