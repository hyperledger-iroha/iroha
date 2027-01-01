import test from "node:test";
import assert from "node:assert/strict";

import { ConnectQueueJournal } from "../src/connectQueueJournal.js";
import { ConnectDirection, ConnectJournalRecord } from "../src/connectJournalRecord.js";

class FakeIndexedDbFactory {
  constructor() {
    this.databases = new Map();
  }

  open(name, _version) {
    const request = new FakeRequest();
    queueMicrotask(() => {
      let db = this.databases.get(name);
      if (!db) {
        db = new FakeDatabase();
        this.databases.set(name, db);
        request.result = db;
        request.onupgradeneeded?.({ target: request });
      }
      request.result = db;
      request.onsuccess?.({ target: request });
    });
    return request;
  }
}

class FakeDatabase {
  constructor() {
    this.stores = new Map();
  }

  get objectStoreNames() {
    return {
      contains: (name) => this.stores.has(name),
    };
  }

  createObjectStore(name) {
    const store = new FakeObjectStore();
    this.stores.set(name, store);
    return store;
  }

  transaction(name) {
    const store = this.stores.get(name);
    if (!store) {
      throw new Error(`unknown object store ${name}`);
    }
    return new FakeTransaction(store);
  }
}

class FakeTransaction {
  constructor(store) {
    this.store = store;
    this.original = store.entries.slice();
    // All fake requests finish in microtasks before the transaction commits.
    this.completion = setImmediate(() => {
      this.oncomplete?.();
    });
  }

  abort() {
    clearImmediate(this.completion);
    this.store.entries = this.original;
    this.onabort?.();
  }

  objectStore() {
    return this.store;
  }
}

class FakeObjectStore {
  constructor() {
    this.entries = [];
    this.autoIncrement = 1;
  }

  add(value) {
    const request = new FakeRequest();
    queueMicrotask(() => {
      this.entries.push({ id: this.autoIncrement, value: { ...value } });
      request.result = this.autoIncrement;
      this.autoIncrement += 1;
      request.onsuccess?.({ target: request });
    });
    return request;
  }

  delete(id) {
    const request = new FakeRequest();
    queueMicrotask(() => {
      const index = this.entries.findIndex((entry) => entry.id === id);
      if (index >= 0) {
        this.entries.splice(index, 1);
      }
      request.onsuccess?.({ target: request });
    });
    return request;
  }

  createIndex() {
    return new FakeIndex(this.entries);
  }

  index() {
    return new FakeIndex(this.entries);
  }
}

class FakeIndex {
  constructor(entries) {
    this.entries = entries;
  }

  openCursor(range) {
    const [sessionKey, direction] = range.lower;
    const matches = this.entries
      .filter(
        (entry) =>
          entry.value.sessionKey === sessionKey && entry.value.direction === direction,
      )
      .sort((a, b) => a.id - b.id);
    return new FakeCursorRequest(matches, this.entries);
  }
}

class FakeCursorRequest {
  constructor(entries, storeEntries) {
    this.entries = entries;
    this.storeEntries = storeEntries;
    this.index = 0;
    queueMicrotask(() => this.#dispatch());
  }

  #dispatch() {
    if (this.index >= this.entries.length) {
      this.onsuccess?.({ target: { result: null } });
      return;
    }
    const entry = this.entries[this.index];
    const cursor = new FakeCursor(
      entry,
      () => {
        this.index += 1;
        this.#dispatch();
      },
      () => {
        const idx = this.storeEntries.indexOf(entry);
        if (idx >= 0) {
          this.storeEntries.splice(idx, 1);
        }
      },
    );
    this.onsuccess?.({ target: { result: cursor } });
  }
}

class FakeCursor {
  constructor(entry, advance, remove) {
    this.primaryKey = entry.id;
    this.value = entry.value;
    this._advance = advance;
    this._remove = remove;
  }

  continue() {
    this._advance();
  }

  delete() {
    this._remove();
    return new FakeRequest().resolve(undefined);
  }
}

class FakeRequest {
  resolve(result) {
    this.result = result;
    queueMicrotask(() => this.onsuccess?.({ target: this }));
    return this;
  }
}

globalThis.IDBKeyRange ??= {
  bound(lower, upper) {
    return { lower, upper };
  },
};

for (const storage of ["memory", "indexeddb"]) {
  const direction = ConnectDirection.APP_TO_WALLET;
  const createJournal = () => new ConnectQueueJournal("AQIDBA", {
    storage,
    maxRecordsPerQueue: 2,
    indexedDbFactory: new FakeIndexedDbFactory(),
  });

  test(`${storage} journal rejects an oversized entry without evicting a full queue`, async () => {
    const ciphertext = Uint8Array.of(1, 2, 3);
    const maxBytesPerQueue = ConnectJournalRecord.fromCiphertext({
      direction, sequence: 1, ciphertext, receivedAtMs: 1, retentionMs: 100,
    }).encodedLength;
    const journal = new ConnectQueueJournal("AQIDBA", {
      storage, maxBytesPerQueue, indexedDbFactory: new FakeIndexedDbFactory(),
    });
    await journal.append(direction, 1, ciphertext, { receivedAtMs: 1 });
    await assert.rejects(
      journal.append(direction, 2, Uint8Array.of(1, 2, 3, 4), { receivedAtMs: 2 }),
      (error) => error.name === "ConnectJournalError" && /maxBytesPerQueue/u.test(error.message),
    );
    const records = await journal.records(direction, { nowMs: 3 });
    assert.deepEqual(records.map((record) => record.sequence), [1n]);
    await journal.append(direction, 3, ciphertext, { receivedAtMs: 4 });
    const popped = await journal.popOldest(direction, 2, { nowMs: 5 });
    assert.deepEqual(popped.map((record) => record.sequence), [3n]);
  });

  test(`${storage} journal retains the newest entries that fit both limits`, async () => {
    const small = Uint8Array.of(1);
    const size = ConnectJournalRecord.fromCiphertext({
      direction, sequence: 1, ciphertext: small, receivedAtMs: 1,
    }).encodedLength;
    const journal = new ConnectQueueJournal("AQIDBA", {
      storage, maxRecordsPerQueue: 2, maxBytesPerQueue: 2 * size,
      indexedDbFactory: new FakeIndexedDbFactory(),
    });
    const clock = { nowMs: 10 };
    for (let sequence = 1; sequence <= 3; sequence++) {
      await journal.append(direction, sequence, small, { receivedAtMs: sequence });
    }
    const live = await journal.records(direction, clock);
    assert.deepEqual(live.map((record) => record.sequence), [2n, 3n]);

    // One extra byte forces both older entries out, even though two entries fit by count.
    await journal.append(direction, 4, Uint8Array.of(1, 2), { receivedAtMs: 4 });
    const removed = await journal.popOldest(direction, 5, clock);
    assert.deepEqual(removed.map((record) => record.sequence), [4n]);
    assert.deepEqual(await journal.records(direction, clock), []);
  });

  test(`${storage} journal snapshots bytes and options when the operation starts`, async () => {
    const journal = createJournal();
    const ciphertext = Buffer.from([0, 1, 2, 0]).subarray(1, 3);
    const options = { receivedAtMs: 10, ttlMs: 20 };
    const pending = journal.append(direction, 1, ciphertext, options);
    ciphertext.fill(9);
    options.ttlMs = 5;
    await pending;
    const clock = { nowMs: 20 };
    const read = journal.records(direction, clock);
    clock.nowMs = 30;
    const [record] = await read;
    assert.deepEqual([...record.ciphertext], [1, 2]);
    assert.equal(record.expiresAtMs, 30);
    const pop = journal.popOldest(direction, 1, { nowMs: 29 });
    assert.deepEqual(await pop, [record]);
  });

  test(`${storage} journal reads cannot mutate the persisted entry`, async () => {
    const journal = createJournal();
    await journal.append(direction, 1, [1, 2], { receivedAtMs: 10 });
    const [record] = await journal.records(direction, { nowMs: 11 });
    record.ciphertext.fill(0);
    record.payloadHash.fill(0);
    const [stored] = await journal.popOldest(direction, 1, { nowMs: 12 });
    assert.deepEqual([...stored.ciphertext], [1, 2]);
    assert.notDeepEqual(stored.payloadHash, record.payloadHash);
  });

  test(`${storage} journal expires later entries before applying capacity limits`, async () => {
    const journal = createJournal();
    await journal.append(direction, 1, [1], { receivedAtMs: 10, ttlMs: 100 });
    await journal.append(direction, 2, [2], { receivedAtMs: 20, ttlMs: 5 });
    await journal.append(direction, 3, [3], { receivedAtMs: 25, ttlMs: 5 });
    const live = await journal.records(direction, { nowMs: 25 });
    assert.deepEqual(live.map((record) => record.sequence), [1n, 3n]);
    const clock = { nowMs: 30 };
    const pop = journal.popOldest(direction, 2, clock);
    clock.nowMs = 110;
    assert.deepEqual((await pop).map((record) => record.sequence), [1n]);
  });
}

test("a corrupt IndexedDB entry cannot displace a live entry at capacity", async () => {
  const factory = new FakeIndexedDbFactory();
  const direction = ConnectDirection.WALLET_TO_APP;
  const journal = new ConnectQueueJournal("AQIDBA", {
    indexedDbFactory: factory, maxRecordsPerQueue: 2,
  });
  await journal.append(direction, 1, [1], { receivedAtMs: 1 });
  await journal.append(direction, 2, [2], { receivedAtMs: 2 });
  const [db] = factory.databases.values();
  const store = db.stores.get("records");
  const frame = store.entries[1].value.encoded;
  frame[frame.length - 1] ^= 1;
  await journal.append(direction, 3, [3], { receivedAtMs: 3 });
  const records = await journal.popOldest(direction, 3, { nowMs: 4 });
  assert.deepEqual(records.map((record) => record.sequence), [1n, 3n]);
  assert.equal(store.entries.length, 0);
});

test("the session key is available before any storage operation", () => {
  const factory = new FakeIndexedDbFactory();
  const journal = new ConnectQueueJournal("AQID", { indexedDbFactory: factory });
  assert.equal(journal.sessionKey, "039058c6f2c0cb492c533b0a4d14ef77cc0f78abccced5287d84a1a2011cfb81");
});

test("a transient IndexedDB open failure only rejects the first operation", async (t) => {
  const factory = new FakeIndexedDbFactory();
  t.mock.method(factory, "open", () => {
    throw new Error("open failed");
  }, { times: 1 });
  const journal = new ConnectQueueJournal("AQID", { indexedDbFactory: factory });
  const direction = ConnectDirection.APP_TO_WALLET;
  const first = journal.append(direction, 1, [1]);
  const second = journal.append(direction, 2, [2]);
  await Promise.all([assert.rejects(first, /open failed/u), second]);
  assert.deepEqual((await journal.records(direction)).map((record) => record.sequence), [2n]);
});

for (const closure of ["browser", "explicit"]) {
  test(`after ${closure} IndexedDB close, queued operations reopen once and keep stored records`, async (t) => {
    const factory = new FakeIndexedDbFactory();
    const opens = t.mock.method(factory, "open");
    const journal = new ConnectQueueJournal("AQID", { indexedDbFactory: factory });
    const direction = ConnectDirection.APP_TO_WALLET;
    await journal.append(direction, 1, [1]);
    const [[name, db]] = factory.databases;
    const replacement = new FakeDatabase();
    replacement.stores = db.stores;
    factory.databases.set(name, replacement);
    db.transaction = () => { throw new DOMException("closed", "InvalidStateError"); };
    if (closure === "browser") db.onclose();
    const append = journal.append(direction, 2, [2]);
    const pop = journal.popOldest(direction, 2);
    const [, records] = await Promise.all([append, pop]);
    assert.deepEqual(records.map((record) => record.sequence), [1n, 2n]);
    assert.equal(opens.mock.callCount(), 2);
    assert.deepEqual(await journal.records(direction), []);
  });
}

test("IndexedDB never replays a pop when a deletion throws InvalidStateError", async (t) => {
  const factory = new FakeIndexedDbFactory();
  const journal = new ConnectQueueJournal("AQID", { indexedDbFactory: factory });
  await journal.append("app", 1, [1]);
  const [db] = factory.databases.values();
  const remove = t.mock.method(db.stores.get("records"), "delete", () => {
    throw new DOMException("failed deletion", "InvalidStateError");
  }, { times: 1 });
  await assert.rejects(journal.popOldest("app"), /failed deletion/u);
  assert.equal(remove.mock.callCount(), 1);
  assert.deepEqual((await journal.records("app")).map((record) => record.sequence), [1n]);
});

test("a version change releases the connection for another tab and reopens at the configured version", async (t) => {
  const factory = new FakeIndexedDbFactory();
  const opens = t.mock.method(factory, "open");
  const journal = new ConnectQueueJournal("AQID", { indexedDbFactory: factory, indexedDbVersion: 3 });
  await journal.records("app");
  const [db] = factory.databases.values();
  db.close = t.mock.fn();
  db.onversionchange?.({ oldVersion: 3, newVersion: null });
  assert.equal(db.close.mock.callCount(), 1);
  await journal.append("app", 1, [1]);
  assert.deepEqual(opens.mock.calls.map(({ arguments: args }) => args[1]), [3, 3]);
});

test("indexeddb journal continues queued operations after a failed transaction", async () => {
  const factory = new FakeIndexedDbFactory();
  const direction = ConnectDirection.WALLET_TO_APP;
  const journal = new ConnectQueueJournal("AQIDBA", { indexedDbFactory: factory });
  await journal.records(direction);
  const [db] = factory.databases.values();
  db.transaction = function () {
    delete this.transaction;
    throw new Error("transaction failed");
  };
  const failed = journal.append(direction, 1, [1]);
  const queued = journal.append(direction, 2, [2]);
  const read = journal.records(direction);
  const [, , records] = await Promise.all([assert.rejects(failed, /transaction failed/u), queued, read]);
  assert.deepEqual(records.map((record) => record.sequence), [2n]);
});

test("indexeddb rolls back earlier writes if cursor setup or a later deletion fails", async (t) => {
  const factory = new FakeIndexedDbFactory();
  const options = { indexedDbFactory: factory };
  const journal = new ConnectQueueJournal("AQIDBA", options);
  const direction = ConnectDirection.APP_TO_WALLET;
  await journal.append(direction, 1, [1]);
  const [db] = factory.databases.values();
  const store = db.stores.get("records");
  t.mock.method(store, "index", () => {
    throw new Error("cursor setup failed");
  }, { times: 1 });
  await assert.rejects(journal.append(direction, 2, [2]), /cursor setup failed/u);
  await journal.append(direction, 3, [3]);
  const reopened = new ConnectQueueJournal("AQIDBA", options);
  const sequences = async () => (await reopened.records(direction)).map((record) => record.sequence);
  assert.deepEqual(await sequences(), [1n, 3n]);

  const remove = t.mock.method(store, "delete");
  remove.mock.mockImplementationOnce(() => {
    throw new Error("second deletion failed");
  }, 1);
  await assert.rejects(reopened.popOldest(direction, 2), /second deletion failed/u);
  assert.deepEqual(await sequences(), [1n, 3n]);
});

test("indexeddb drops inconsistent expiry metadata and concatenated journal entries", async () => {
  const factory = new FakeIndexedDbFactory();
  const journal = new ConnectQueueJournal("AQIDBA", { indexedDbFactory: factory });
  const direction = ConnectDirection.APP_TO_WALLET;
  for (const sequence of [1, 2, 3]) {
    await journal.append(direction, sequence, [sequence], { receivedAtMs: 1, ttlMs: sequence * 10 });
  }
  const [db] = factory.databases.values();
  const { entries } = db.stores.get("records");
  entries[0].value.expiresAtMs = 100;
  entries[1].value.encoded = Uint8Array.of(...entries[1].value.encoded, ...entries[2].value.encoded);
  const records = await journal.records(direction, { nowMs: 11 });
  assert.deepEqual(records.map((record) => record.sequence), [3n]);
  assert.equal(entries.length, 1);
});

test("memory journal round-trip", async () => {
  const journal = new ConnectQueueJournal("AQIDBA", {
    storage: "memory",
    retentionMs: 1_000,
  });
  await journal.append(ConnectDirection.APP_TO_WALLET, 1, new Uint8Array([1, 2, 3]), {
    receivedAtMs: 100,
  });
  const records = await journal.records(ConnectDirection.APP_TO_WALLET, { nowMs: 150 });
  assert.equal(records.length, 1);
  assert.equal(records[0].sequence, 1n);
  assert.equal(records[0].ciphertext.length, 3);
});

test("memory journal pop oldest removes entries", async () => {
  const journal = new ConnectQueueJournal("AgMEBQ", {
    storage: "memory",
    retentionMs: 5_000,
  });
  for (let seq = 1; seq <= 3; seq += 1) {
    await journal.append(ConnectDirection.APP_TO_WALLET, seq, new Uint8Array([seq]), {
      receivedAtMs: 5 * seq,
    });
  }
  const removed = await journal.popOldest(ConnectDirection.APP_TO_WALLET, 2, { nowMs: 50 });
  assert.deepEqual(
    removed.map((record) => Number(record.sequence)),
    [1, 2],
  );
  const remaining = await journal.records(ConnectDirection.APP_TO_WALLET, { nowMs: 60 });
  assert.equal(remaining.length, 1);
  assert.equal(Number(remaining[0].sequence), 3);
});

test("memory journal decodes each live record once when draining one at a time", async (t) => {
  const journal = new ConnectQueueJournal("AQID", { storage: "memory" });
  const sequences = [4, 1, 3, 2];
  for (const sequence of sequences) {
    await journal.append("app", sequence, [sequence], { receivedAtMs: 10 });
  }
  const decode = t.mock.method(ConnectJournalRecord, "decode");
  const pops = await Promise.all(sequences.map(() => journal.popOldest("app", 1, { nowMs: 11 })));
  assert.deepEqual(pops.map(([record]) => record.sequence), sequences.map(BigInt));
  assert.equal(decode.mock.callCount(), sequences.length);
  assert.deepEqual(await journal.records("app", { nowMs: 11 }), []);
});

test("a memory pop expires the unpopped tail even if the clock later moves back", async () => {
  const journal = new ConnectQueueJournal("AQID", { storage: "memory" });
  await journal.append("app", 1, [1], { receivedAtMs: 10 });
  await journal.append("app", 2, [2], { receivedAtMs: 10, ttlMs: 5 });
  await journal.append("app", 3, [3], { receivedAtMs: 10 });
  await journal.append("wallet", 4, [4], { receivedAtMs: 10 });
  const [first] = await journal.popOldest("app", 1, { nowMs: 15 });
  assert.equal(first.sequence, 1n);
  const remaining = await journal.records("app", { nowMs: 14 });
  assert.deepEqual(remaining.map((record) => record.sequence), [3n]);
  const reverse = await journal.popOldest("wallet", 1, { nowMs: 14 });
  assert.deepEqual(reverse.map((record) => record.sequence), [4n]);
});

test("memory pops skip corrupt frames and full reads discard them permanently", async (t) => {
  const journal = new ConnectQueueJournal("AQID", { storage: "memory" });
  const encode = t.mock.method(ConnectJournalRecord.prototype, "encode");
  for (const sequence of [1, 2, 3, 4, 5]) {
    await journal.append("app", sequence, [sequence], { receivedAtMs: 10 });
  }
  const damaged = [encode.mock.calls[1].result, encode.mock.calls[3].result];
  for (const frame of damaged) frame[frame.length - 1] ^= 1;
  const clock = { nowMs: 11 };
  const popped = await journal.popOldest("app", 2, clock);
  assert.deepEqual(popped.map((record) => record.sequence), [1n, 3n]);
  const remaining = await journal.records("app", clock);
  assert.deepEqual(remaining.map((record) => record.sequence), [5n]);
  for (const frame of damaged) frame[frame.length - 1] ^= 1;
  assert.deepEqual(await journal.popOldest("app", 5, clock), remaining);
});

test("memory journal enforces limits", async () => {
  const journal = new ConnectQueueJournal("AQQDAQ", {
    storage: "memory",
    retentionMs: 5_000,
    maxRecordsPerQueue: 2,
    maxBytesPerQueue: 512,
  });
  for (let seq = 1; seq <= 4; seq += 1) {
    await journal.append(ConnectDirection.WALLET_TO_APP, seq, new Uint8Array([seq, seq]), {
      receivedAtMs: 10 * seq,
    });
  }
  const records = await journal.records(ConnectDirection.WALLET_TO_APP, { nowMs: 100 });
  assert.equal(records.length, 2);
  assert.deepEqual(
    records.map((entry) => Number(entry.sequence)),
    [3, 4],
  );
});

test("indexeddb journal persists entries", async () => {
  const journal = new ConnectQueueJournal("AQIDBAUG", {
    retentionMs: 1_000,
    maxRecordsPerQueue: 4,
    indexedDbFactory: new FakeIndexedDbFactory(),
  });
  await journal.append(ConnectDirection.APP_TO_WALLET, 1, new Uint8Array([9, 9]), {
    receivedAtMs: 25,
  });
  await journal.append(ConnectDirection.APP_TO_WALLET, 2, new Uint8Array([8, 8]), {
    receivedAtMs: 35,
  });
  const records = await journal.records(ConnectDirection.APP_TO_WALLET, { nowMs: 50 });
  assert.equal(records.length, 2);
  assert.deepEqual(
    records.map((record) => Number(record.sequence)),
    [1, 2],
  );
});

test("connect journal rejects invalid session id strings", () => {
  assert.throws(
    () => new ConnectQueueJournal("AQIDB*"),
    (error) => error?.name === "ConnectJournalError",
  );
});

test("connect journal rejects empty binary session ids", () => {
  assert.throws(
    () => new ConnectQueueJournal(new Uint8Array()),
    (error) => error?.name === "ConnectJournalError",
  );
});

test("connect journal rejects non-byte session ids", () => {
  for (const sessionId of [[256], ["1"], [true], [null]]) {
    assert.throws(
      () => new ConnectQueueJournal(sessionId),
      (error) => error?.name === "ConnectJournalError",
    );
  }
});

test("connect journal accepts array-like session ids", async () => {
  const journal = new ConnectQueueJournal([1, 2, 3], { storage: "memory" });
  const records = await journal.records(ConnectDirection.APP_TO_WALLET);
  assert.equal(records.length, 0);
});

test("connect journal rejects fractional retention", () => {
  assert.throws(
    () =>
      new ConnectQueueJournal("AQIDBA", {
        retentionMs: 1.5,
      }),
    (error) => error?.name === "ConnectJournalError" && /retentionMs/.test(error.message),
  );
});

test("connect journal rejects coercible numeric configuration", () => {
  for (const retentionMs of ["1000", true]) {
    assert.throws(
      () => new ConnectQueueJournal("AQIDBA", { retentionMs }),
      (error) => error?.name === "ConnectJournalError" && /retentionMs/.test(error.message),
    );
  }
});

test("connect journal append rejects non-positive TTL overrides", async () => {
  const journal = new ConnectQueueJournal("AQIDBA", { storage: "memory" });
  await assert.rejects(
    journal.append(
      ConnectDirection.APP_TO_WALLET,
      1,
      new Uint8Array([0x10]),
      { ttlMs: -1, receivedAtMs: 10 },
    ),
    (error) => error?.name === "ConnectJournalError" && /retentionMs/.test(error.message),
  );
});

test("connect journal rejects coercible clock values and unsafe pop counts", async () => {
  const journal = new ConnectQueueJournal("AQIDBA", { storage: "memory" });
  await assert.rejects(
    journal.records(ConnectDirection.APP_TO_WALLET, { nowMs: "10" }),
    (error) => error?.name === "ConnectJournalError" && /nowMs/.test(error.message),
  );
  await assert.rejects(
    journal.popOldest(
      ConnectDirection.APP_TO_WALLET,
      Number.MAX_SAFE_INTEGER + 1,
      { nowMs: 10 },
    ),
    (error) => error?.name === "ConnectJournalError" && /pop count/.test(error.message),
  );
});

test("indexeddb journal drops corrupted entries and keeps valid records", async () => {
  const factory = new FakeIndexedDbFactory();
  const journal = new ConnectQueueJournal("AQIDBAUGBwg", {
    retentionMs: 5_000,
    maxRecordsPerQueue: 8,
    indexedDbFactory: factory,
    indexedDbName: "iroha_connect_corrupted_records",
  });
  await journal.append(ConnectDirection.APP_TO_WALLET, 1, new Uint8Array([0x10]), {
    receivedAtMs: 10,
  });
  await journal.append(ConnectDirection.APP_TO_WALLET, 2, new Uint8Array([0x20]), {
    receivedAtMs: 20,
  });

  const db = factory.databases.get("iroha_connect_corrupted_records");
  assert.ok(db, "indexeddb test database should exist");
  const store = db.stores.get("records");
  assert.ok(store, "records object store should exist");
  store.entries[0].value.encoded = new Uint8Array([0x00, 0x01, 0x02]);

  const records = await journal.records(ConnectDirection.APP_TO_WALLET, { nowMs: 100 });
  assert.deepEqual(
    records.map((record) => Number(record.sequence)),
    [2],
  );

  const popped = await journal.popOldest(ConnectDirection.APP_TO_WALLET, 2, { nowMs: 150 });
  assert.deepEqual(
    popped.map((record) => Number(record.sequence)),
    [2],
  );
});
