/**
 * Payload frames of `GET /v1/events/sse`, shared by both Torii clients.
 *
 * Every unnamed SSE frame carries one JSON object with `category` and `event`
 * (`specs/torii/collection_queries.md`, "Event streams"). As in collection
 * pages, integers beyond `Number.MAX_SAFE_INTEGER` (heights, dataspace ids)
 * decode as `bigint`. Unrecognized `category` and `event` values are
 * delivered unchanged, and named frames such as `stream_error` pass through.
 */
import { ToriiError } from "./toriiErrors.js";
import { parseStrictLosslessJson } from "./strictLosslessJson.js";
import { hasUnquotedLongInteger, toPlainJson } from "./query/page.js";

// Count UTF-16 code units after normalizing line endings. The blank line
// delimiter is excluded even when its two line endings arrive separately.
export const SSE_FRAME_MAX_CHARS = 8 * 1024 * 1024;

function requireBoundedSseFrame(length) {
  if (length > SSE_FRAME_MAX_CHARS) {
    throw new Error(`Torii SSE frame exceeds ${SSE_FRAME_MAX_CHARS} characters`);
  }
}

function parseSseEventFrame(rawFrame) {
  let event = null;
  let id = null;
  let retry = null;
  const dataLines = [];
  for (const line of rawFrame.split("\n")) {
    if (line === "" || line.startsWith(":")) continue;
    const separator = line.indexOf(":");
    const field = separator === -1 ? line : line.slice(0, separator);
    let value = separator === -1 ? "" : line.slice(separator + 1);
    if (value.startsWith(" ")) value = value.slice(1);
    if (field === "event") {
      event = value || null;
    } else if (field === "data") {
      dataLines.push(value);
    } else if (field === "id" && !value.includes("\0")) {
      id = value || null;
    } else if (field === "retry" && /^\d+$/u.test(value)) {
      const parsed = Number(value);
      if (Number.isSafeInteger(parsed)) retry = parsed;
    }
  }
  if (dataLines.length === 0) return null;
  const raw = dataLines.join("\n");
  let data = raw;
  if (raw.trim() !== "") {
    try {
      data = JSON.parse(raw);
    } catch {
      data = raw;
    }
  }
  return { event, data, id, retry, raw };
}

/**
 * Decode a single SSE connection. Both CR and LF end lines, but a CRLF pair
 * counts only once even across reads. Only a blank line dispatches an event.
 * Calling the decoder without bytes flushes UTF-8 validation at EOF.
 */
function createSseDecoder({ fatal = false } = {}) {
  const decoder = new TextDecoder("utf-8", { fatal });
  let buffer = "";
  let afterCr = false;
  return function* decode(bytes) {
    let chunk = decoder.decode(bytes, { stream: bytes !== undefined });
    if (!chunk) return;
    if (afterCr && chunk.startsWith("\n")) chunk = chunk.slice(1);
    afterCr = chunk.endsWith("\r");
    let start = Math.max(0, buffer.length - 1);
    buffer += chunk.replace(/\r\n?/gu, "\n");
    let end;
    while ((end = buffer.indexOf("\n\n", start)) !== -1) {
      requireBoundedSseFrame(end);
      const event = parseSseEventFrame(buffer.slice(0, end));
      buffer = buffer.slice(end + 2);
      start = 0;
      if (event !== null) yield event;
    }
    // A final LF may be the first half of the blank line between frames.
    requireBoundedSseFrame(buffer.endsWith("\n") ? buffer.length - 1 : buffer.length);
  };
}

/**
 * Keep one abort listener for the connection and only the current pending
 * read. Racing every chunk against the same unresolved promise would retain
 * one callback per read until the stream closed.
 */
export async function* readSseEvents(body, {
  signal, subscribeAbort, throwIfAborted, fatal = false, onOpen,
}) {
  const decoder = createSseDecoder({ fatal });
  const reader = typeof body.getReader === "function" ? body.getReader() : null;
  const iterator = reader ? null : body[Symbol.asyncIterator]?.();
  let finished = false;
  let rejectPending;
  let unsubscribe;
  const cancel = (reason) => {
    if (finished) return;
    finished = true;
    rejectPending?.(reason);
    try {
      const cleanup = reader ? reader.cancel?.(reason) : iterator?.return?.();
      Promise.resolve(cleanup).catch(() => {});
    } catch {
      // Cleanup must not prevent cancellation or replace the stream error.
    }
  };
  try {
    if (reader ? typeof reader.read !== "function" : typeof iterator?.next !== "function") {
      throw new TypeError("SSE response body is not readable");
    }
    if (signal) unsubscribe = subscribeAbort(signal, cancel);
    while (true) {
      throwIfAborted(signal);
      const pending = Promise.resolve(reader ? reader.read() : iterator.next());
      if (onOpen) {
        // Reject a read that is already closed or failed. A live subscription
        // may not send its first event until after the transaction is posted.
        const first = await Promise.race([pending, undefined]);
        throwIfAborted(signal);
        if (first?.done) {
          finished = true;
          throw new Error("SSE response body closed before opening");
        }
        onOpen();
        onOpen = undefined;
      }
      const result = signal
        ? await new Promise((resolve, reject) => {
            rejectPending = reject;
            pending.then(resolve, reject);
            throwIfAborted(signal);
          })
        : await pending;
      rejectPending = undefined;
      throwIfAborted(signal);
      const done = result.done;
      if (done) finished = true;
      for (const event of decoder(done ? undefined : result.value)) {
        yield event;
        throwIfAborted(signal);
      }
      if (done) return;
    }
  } finally {
    unsubscribe?.();
    cancel();
    try {
      reader?.releaseLock?.();
    } catch {
      // A cancelled reader may still have an outstanding read.
    }
  }
}

function exactIntegers(raw, data, context) {
  if (typeof raw !== "string" || !hasUnquotedLongInteger(raw)) return data;
  try {
    return toPlainJson(parseStrictLosslessJson(raw.trim(), context, { floatingPointPaths: [] }));
  } catch {
    // Not strictly canonical JSON (for example a fractional number): keep
    // the standard decoding.
    return data;
  }
}

/**
 * Decode one frame: unnamed frames must carry a JSON object.
 *
 * @template F
 * @param {F & {event: string | null, data: unknown, raw: string | null}} frame
 * @param {string} context
 * @returns {F}
 */
export function decodeEventFrame(frame, context) {
  if (frame.event !== null && frame.event !== undefined) return frame;
  const data = exactIntegers(frame.raw, frame.data, context);
  if (data === null || typeof data !== "object" || Array.isArray(data)) {
    throw new ToriiError(`${context} sent an event whose data is not a JSON object`, {
      code: "invalid_response",
    });
  }
  return data === frame.data ? frame : { ...frame, data };
}

/**
 * Decode every frame of an SSE frame iterator. Leaving the loop or aborting
 * closes the underlying stream.
 *
 * @param {AsyncIterable<object>} frames
 * @param {string} context
 */
export async function* decodeEventFrames(frames, context) {
  for await (const frame of frames) {
    yield decodeEventFrame(frame, context);
  }
}
