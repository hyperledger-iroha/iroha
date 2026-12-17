import { sha256 } from "@noble/hashes/sha2.js";

import {
  ConnectDirection,
  ConnectJournalRecord,
  ConnectJournalError,
} from "./connectJournalRecord.js";

const DEFAULT_MAX_RECORDS = 32;
const DEFAULT_MAX_BYTES = 1 << 20;
const DEFAULT_RETENTION_MS = 24 * 60 * 60 * 1000;
const DEFAULT_DB_NAME = "iroha_connect_journal";
const DEFAULT_DB_VERSION = 1;

export class ConnectQueueJournal {
  constructor(sessionId, options = {}) {
    if (sessionId === undefined || sessionId === null) {
      throw new ConnectJournalError("sessionId must be provided");
    }
    this.#sessionKey = toHex(sha256(normalizeSessionId(sessionId)));
    this.#config = {
      maxRecordsPerQueue: normalizePositive(
        options.maxRecordsPerQueue ?? DEFAULT_MAX_RECORDS,
        "maxRecordsPerQueue",
      ),
      maxBytesPerQueue: normalizePositive(
        options.maxBytesPerQueue ?? DEFAULT_MAX_BYTES,
        "maxBytesPerQueue",
      ),
      retentionMs: normalizePositive(options.retentionMs ?? DEFAULT_RETENTION_MS, "retentionMs"),
      indexedDbName: options.indexedDbName ?? DEFAULT_DB_NAME,
      indexedDbVersion: options.indexedDbVersion ?? DEFAULT_DB_VERSION,
      storage: normalizeStorage(options.storage ?? "indexeddb"),
      indexedDbFactory: options.indexedDbFactory ?? globalThis.indexedDB,
    };
    this.#mutex = Promise.resolve();
  }

  async append(direction, sequence, ciphertext, options = {}) {
    const record = ConnectJournalRecord.fromCiphertext({
      direction,
      sequence,
      ciphertext,
      retentionMs: options.ttlMs ?? options.retentionMs ?? this.#config.retentionMs,
      receivedAtMs: options.receivedAtMs,
    });
    const nowMs = normalizeNonNegative(
      options.nowMs ?? record.receivedAtMs ?? currentTimestamp(),
      "nowMs",
    );
    if (record.encodedLength > this.#config.maxBytesPerQueue) {
      throw new ConnectJournalError("journal entry exceeds maxBytesPerQueue");
    }
    const entry = {
      direction: record.direction,
      encoded: record.encode(),
      expiresAtMs: record.expiresAtMs,
    };
    return this.#runLocked((store) => store.append(entry, nowMs));
  }

  async records(direction, options = {}) {
    const canonical = normalizeDirection(direction);
    const nowMs = options.nowMs;
    return this.#runLocked((store) =>
      store.records(
        canonical,
        normalizeNonNegative(nowMs ?? currentTimestamp(), "nowMs"),
      ),
    );
  }

  async popOldest(direction, count = 1, options = {}) {
    if (!Number.isSafeInteger(count) || count <= 0) {
      throw new ConnectJournalError("pop count must be a positive integer");
    }
    const canonical = normalizeDirection(direction);
    const nowMs = options.nowMs;
    return this.#runLocked((store) =>
      store.popOldest(
        canonical,
        count,
        normalizeNonNegative(nowMs ?? currentTimestamp(), "nowMs"),
      ),
    );
  }

  get sessionKey() {
    return this.#sessionKey;
  }

  #runLocked(callback) {
    const result = this.#mutex.then(() => {
      // Open inside the operation so failures reach its caller and the next
      // queued operation can retry without creating another journal.
      this.#store ??= selectStore(this.#sessionKey, this.#config);
      return callback(this.#store);
    });
    // Only the caller of the failed operation should receive its error.
    this.#mutex = result.then(() => {}, () => {});
    return result;
  }

  #sessionKey;
  #config;
  #store;
  #mutex;
}

class MemoryJournalStore {
  constructor(config) {
    this.config = config;
    this.queues = {
      [ConnectDirection.APP_TO_WALLET]: [],
      [ConnectDirection.WALLET_TO_APP]: [],
    };
  }

  async append(entry, nowMs) {
    this.queues[entry.direction].push(entry);
    this.#prune(entry.direction, nowMs);
  }

  async records(direction, nowMs) {
    this.#prune(direction, nowMs);
    this.#compactCorrupted(direction);
    return this.queues[direction].map((entry) => decodeEntry(entry));
  }

  async popOldest(direction, count, nowMs) {
    this.#prune(direction, nowMs);
    this.#compactCorrupted(direction);
    const queue = this.queues[direction];
    const removed = queue.splice(0, Math.min(count, queue.length));
    return removed.map((entry) => decodeEntry(entry));
  }

  #prune(direction, nowMs) {
    // Per-entry TTLs can expire out of insertion order.
    const queue = this.queues[direction].filter((entry) => entry.expiresAtMs > nowMs);
    this.queues[direction] = queue;
    while (queue.length > this.config.maxRecordsPerQueue) {
      queue.shift();
    }
    let totalBytes = queue.reduce((sum, entry) => sum + entry.encoded.length, 0);
    while (totalBytes > this.config.maxBytesPerQueue && queue.length > 0) {
      const removed = queue.shift();
      totalBytes -= removed.encoded.length;
    }
  }

  #compactCorrupted(direction) {
    const queue = this.queues[direction];
    const compacted = [];
    for (const entry of queue) {
      if (decodeEntrySafe(entry) !== null) {
        compacted.push(entry);
      }
    }
    this.queues[direction] = compacted;
  }
}

class IndexedDbJournalStore {
  #db;

  constructor(sessionKey, config) {
    this.sessionKey = sessionKey;
    this.config = config;
  }

  async #open() {
    const { indexedDbName, indexedDbVersion, indexedDbFactory } = this.config;
    const db = await openIndexedDb(indexedDbName, indexedDbVersion, indexedDbFactory);
    const forget = () => {
      if (this.#db === db) this.#db = undefined;
    };
    db.onclose = forget;
    db.onversionchange = () => {
      // Release upgrades in other tabs once outstanding transactions finish.
      forget();
      db.close();
    };
    this.#db = db;
    return db;
  }

  async append(entry, nowMs) {
    await this.#withStore(async (store) => {
      await requestToPromise(
        store.add({ ...entry, sessionKey: this.sessionKey }),
      );
      await this.#collectAndPrune(store, entry.direction, nowMs, { appending: true });
    });
  }

  async records(direction, nowMs) {
    return this.#withStore(async (store) => {
      const entries = await this.#collectAndPrune(store, direction, nowMs);
      return entries.map((entry) => entry.record);
    });
  }

  async popOldest(direction, count, nowMs) {
    return this.#withStore(async (store) => {
      const entries = await this.#collectAndPrune(store, direction, nowMs);
      const removed = entries.slice(0, count);
      for (const entry of removed) {
        await requestToPromise(store.delete(entry.id));
      }
      return removed.map((entry) => entry.record);
    });
  }

  async #collectAndPrune(store, direction, nowMs, { appending = false } = {}) {
    const entries = await this.#collectEntries(store, direction, nowMs);
    const { maxRecordsPerQueue, maxBytesPerQueue } = this.config;
    let totalBytes = entries.reduce((sum, entry) => sum + entry.encodedLength, 0);
    // Avoid decoding the entire queue on an append that needs no eviction.
    if (appending && entries.length <= maxRecordsPerQueue && totalBytes <= maxBytesPerQueue) {
      return;
    }
    const valid = [];
    for (const entry of entries) {
      const record = decodeEntrySafe(entry);
      if (!record || record.direction !== direction || record.expiresAtMs !== entry.expiresAtMs) {
        totalBytes -= entry.encodedLength;
        await requestToPromise(store.delete(entry.id));
        continue;
      }
      valid.push({ id: entry.id, encodedLength: entry.encodedLength, record });
    }
    // Corrupt records must never displace live ciphertext at capacity.
    while (valid.length > maxRecordsPerQueue || totalBytes > maxBytesPerQueue) {
      const removed = valid.shift();
      totalBytes -= removed.encodedLength;
      await requestToPromise(store.delete(removed.id));
    }
    return valid;
  }

  async #collectEntries(store, direction, nowMs) {
    const index = store.index("by_session_direction_id");
    const keyRange = resolveKeyRange();
    const range = keyRange.bound(
      [this.sessionKey, direction, 0],
      [this.sessionKey, direction, Number.MAX_SAFE_INTEGER],
    );
    const entries = [];
    await iterateCursor(index.openCursor(range), async (cursor) => {
      const { encoded, expiresAtMs } = cursor.value;
      if (expiresAtMs <= nowMs || !(encoded instanceof Uint8Array)) {
        await requestToPromise(cursor.delete());
        return;
      }
      entries.push({ id: cursor.primaryKey, encoded, encodedLength: encoded.byteLength, expiresAtMs });
    });
    return entries;
  }

  async #withStore(callback) {
    let tx;
    if (this.#db) {
      try {
        tx = this.#db.transaction("records", "readwrite");
      } catch (error) {
        // An explicit close emits no close event. Reopen only if no
        // transaction was created, never after a write or pop has started.
        if (error?.name !== "InvalidStateError") throw error;
        this.#db = undefined;
      }
    }
    if (!tx) tx = (await this.#open()).transaction("records", "readwrite");
    const store = tx.objectStore("records");
    try {
      const [, result] = await Promise.all([transactionComplete(tx), callback(store)]);
      return result;
    } catch (error) {
      // A JavaScript exception after a successful request does not abort the
      // transaction automatically. Roll back any earlier adds or deletions.
      try {
        tx.abort();
      } catch {
        // A request error may already have aborted the transaction.
      }
      throw error;
    }
  }
}

function selectStore(sessionKey, config) {
  if (config.storage === "memory") {
    return new MemoryJournalStore(config);
  }
  if (!hasIndexedDbSupport(config.indexedDbFactory)) {
    throw new ConnectJournalError("IndexedDB storage is unavailable");
  }
  return new IndexedDbJournalStore(sessionKey, config);
}

function normalizeStorage(value) {
  if (value === "indexeddb" || value === "memory") {
    return value;
  }
  throw new ConnectJournalError("storage must be \"indexeddb\" or \"memory\"");
}

function normalizeSessionId(input) {
  if (input instanceof Uint8Array) {
    return ensureNonEmptyBytes(new Uint8Array(input), "sessionId");
  }
  if (ArrayBuffer.isView(input)) {
    const view = new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
    return ensureNonEmptyBytes(view.slice(), "sessionId");
  }
  if (input instanceof ArrayBuffer) {
    const view = new Uint8Array(input);
    return ensureNonEmptyBytes(view.slice(), "sessionId");
  }
  if (Array.isArray(input)) {
    return normalizeByteArray(input, "sessionId");
  }
  if (typeof input === "string") {
    const decoded = decodeBase64Url(input);
    if (decoded.length === 0) {
      throw new ConnectJournalError("sessionId must not be empty");
    }
    return decoded;
  }
  if (input && typeof input.length === "number") {
    return normalizeByteArray(input, "sessionId");
  }
  throw new ConnectJournalError("sessionId must be binary data or base64url string");
}

function ensureNonEmptyBytes(bytes, name) {
  if (bytes.length === 0) {
    throw new ConnectJournalError(`${name} must not be empty`);
  }
  return bytes;
}

function normalizeByteArray(value, name) {
  const bytes = Array.from(value);
  if (bytes.length === 0) {
    throw new ConnectJournalError(`${name} must not be empty`);
  }
  const normalized = bytes.map((entry, index) => {
    if (
      typeof entry !== "number"
      || !Number.isInteger(entry)
      || entry < 0
      || entry > 0xff
    ) {
      throw new ConnectJournalError(`${name}[${index}] must be a byte`);
    }
    return entry;
  });
  return new Uint8Array(normalized);
}

function decodeBase64Url(input) {
  if (!input) {
    throw new ConnectJournalError("sessionId must not be empty");
  }
  const trimmed = input.trim();
  if (!trimmed) {
    throw new ConnectJournalError("sessionId must not be empty");
  }
  const normalized = trimmed.replace(/-/g, "+").replace(/_/g, "/");
  let padded = normalized;
  const paddingIndex = normalized.indexOf("=");
  if (paddingIndex !== -1) {
    const head = normalized.slice(0, paddingIndex);
    const padding = normalized.slice(paddingIndex);
    if (!/^[0-9A-Za-z+/]*$/.test(head) || !/^={1,2}$/.test(padding)) {
      throw new ConnectJournalError("sessionId must be a valid base64url string");
    }
    if (normalized.length % 4 !== 0) {
      throw new ConnectJournalError("sessionId must be a valid base64url string");
    }
  } else {
    if (!/^[0-9A-Za-z+/]+$/.test(normalized) || normalized.length % 4 === 1) {
      throw new ConnectJournalError("sessionId must be a valid base64url string");
    }
    const padLength = (4 - (normalized.length % 4)) % 4;
    padded = normalized + "=".repeat(padLength);
  }
  const decoded = atob(padded);
  if (btoa(decoded) !== padded) {
    throw new ConnectJournalError("sessionId must be a valid base64url string");
  }
  return Uint8Array.from(decoded, (byte) => byte.charCodeAt(0));
}

function hasIndexedDbSupport(factory) {
  return !!factory && typeof factory.open === "function";
}

function resolveKeyRange() {
  const keyRange =
    typeof globalThis !== "undefined" && globalThis.IDBKeyRange
      ? globalThis.IDBKeyRange
      : null;
  if (keyRange) {
    return keyRange;
  }
  throw new ConnectJournalError("IndexedDB key range is unavailable");
}

async function openIndexedDb(name, version, factory) {
  if (!factory) {
    throw new ConnectJournalError("IndexedDB factory is unavailable");
  }
  return new Promise((resolve, reject) => {
    const request = factory.open(name, version);
    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains("records")) {
        const store = db.createObjectStore("records", { keyPath: "id", autoIncrement: true });
        store.createIndex("by_session_direction_id", ["sessionKey", "direction", "id"]);
      }
    };
    request.onerror = () => reject(request.error ?? new Error("failed to open IndexedDB"));
    request.onsuccess = () => resolve(request.result);
  });
}

function normalizeDirection(direction) {
  const key = typeof direction === "string" ? direction.trim().toLowerCase() : direction;
  switch (key) {
    case ConnectDirection.APP_TO_WALLET:
    case "app-to-wallet":
    case "app_to_wallet":
    case "app":
      return ConnectDirection.APP_TO_WALLET;
    case ConnectDirection.WALLET_TO_APP:
    case "wallet-to-app":
    case "wallet_to_app":
    case "wallet":
      return ConnectDirection.WALLET_TO_APP;
    default:
      throw new ConnectJournalError(`Unknown Connect queue direction: ${direction}`);
  }
}

function normalizePositive(value, name) {
  if (
    typeof value !== "number" ||
    !Number.isFinite(value) ||
    !Number.isInteger(value) ||
    !Number.isSafeInteger(value) ||
    value <= 0
  ) {
    throw new ConnectJournalError(`${name} must be a positive integer`);
  }
  return value;
}

function normalizeNonNegative(value, name) {
  if (
    typeof value !== "number" ||
    !Number.isFinite(value) ||
    !Number.isInteger(value) ||
    !Number.isSafeInteger(value) ||
    value < 0
  ) {
    throw new ConnectJournalError(`${name} must be a non-negative integer`);
  }
  return value;
}

function requestToPromise(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("IndexedDB request failed"));
  });
}

function transactionComplete(tx) {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error("IndexedDB transaction failed"));
    tx.onabort = () => reject(tx.error ?? new Error("IndexedDB transaction aborted"));
  });
}

async function iterateCursor(request, callback) {
  return new Promise((resolve, reject) => {
    request.onerror = () => reject(request.error ?? new Error("IndexedDB cursor error"));
    request.onsuccess = async (event) => {
      const cursor = event.target.result;
      if (!cursor) {
        resolve();
        return;
      }
      try {
        await callback(cursor);
        cursor.continue();
      } catch (error) {
        reject(error);
      }
    };
  });
}

function decodeEntry(entry) {
  const { record, bytesConsumed } = ConnectJournalRecord.decode(entry.encoded);
  if (bytesConsumed !== entry.encoded.byteLength) {
    throw new ConnectJournalError("expected exactly one journal record per entry");
  }
  return record;
}

function decodeEntrySafe(entry) {
  try {
    return decodeEntry(entry);
  } catch {
    return null;
  }
}

function currentTimestamp() {
  return Date.now();
}

function toHex(bytes) {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}
