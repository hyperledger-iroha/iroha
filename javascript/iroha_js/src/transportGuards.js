// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

// Delays above the signed 32-bit timer limit can otherwise fire in 1 ms.
// Return a cancellation function that always clears the current chunk.
export function scheduleTransportTimeout(callback, ms, schedule = setTimeout, cancel = clearTimeout) {
  const limit = 0x7fff_ffff;
  let timer;
  const arm = (remaining) => {
    timer = remaining > limit
      ? schedule(() => arm(remaining - limit), limit)
      : schedule(callback, remaining);
  };
  arm(ms);
  return () => cancel(timer);
}

// A custom transport can ignore cancellation or abort synchronously before
// returning its promise. Always observe that promise, including late failures.
export async function awaitWithSignal(pending, signal) {
  if (!signal) return pending;
  let onAbort;
  const cancelled = new Promise((_, reject) => {
    onAbort = () => reject(signal.reason);
    signal.addEventListener("abort", onAbort, { once: true });
    if (signal.aborted) onAbort();
  });
  try {
    return await Promise.race([cancelled, pending]);
  } finally {
    signal.removeEventListener("abort", onAbort);
  }
}

export function emitTransportTelemetry(hook, event) {
  if (typeof hook !== "function") return;
  try {
    // Telemetry must never block a request or leave an unhandled rejection.
    Promise.resolve(hook({ ...event, timestampMs: Date.now() })).catch(() => {});
  } catch {
    // Synchronous observer failures are isolated too.
  }
}
