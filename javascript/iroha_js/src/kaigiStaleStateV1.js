/** Retry signal for private Kaigi actions whose call state changed after proving. */

/** Exact texts of `KAIGI_STALE_*_ERROR_V1` in `iroha_data_model::kaigi`. */
const STALE_TEXTS = Object.freeze({
  rosterRoot: "roster root differs from authenticated call state",
  usageContext:
    "Kaigi usage differs from authenticated call, host, root, segment or billed tuple",
});

/**
 * Name the call state that changed after a proof was made, or return `null`.
 *
 * `"rosterRoot"` and `"usageContext"` mean: read the call state again and prove
 * again. An error is read together with the errors that caused it.
 *
 * @param {unknown} rejection rejection text or submission error
 * @returns {"rosterRoot" | "usageContext" | null}
 */
export function kaigiStaleStateV1(rejection) {
  const seen = new Set();
  for (let cause = rejection; cause !== undefined && cause !== null && !seen.has(cause);) {
    seen.add(cause);
    const text = typeof cause === "string" ? cause : cause.message;
    for (const [state, stale] of Object.entries(STALE_TEXTS)) {
      if (typeof text === "string" && text.includes(stale)) return state;
    }
    cause = cause.cause;
  }
  return null;
}
