import test from "node:test";
import assert from "node:assert/strict";

import { ToriiClient, IsoMessageTimeoutError } from "../src/toriiClient.js";

const MIN_ISO_POLL_INTERVAL_MS = 10;

function createClientWithStatusSequence(statusSequence) {
  const pollLog = [];
  const queue = [...statusSequence];
  const client = new ToriiClient("https://example.test", {
    fetchImpl: async () => {
      throw new Error("fetch should not be invoked in ISO wait helpers tests");
    },
  });
  client.getIsoMessageStatus = async (messageId) => {
    const next = queue.length > 0 ? queue.shift() ?? null : null;
    pollLog.push(next);
    return next === null || Object.hasOwn(next, "message_id") ? next : { message_id: messageId, ...next };
  };
  return { client, pollLog };
}

function isoStatus(status, transactionHash, pacs002Code) {
  const record = { status, pacs002_code: pacs002Code ?? null };
  if (transactionHash !== undefined) {
    record.transaction_hash = transactionHash;
  }
  return record;
}

test("getIsoMessageStatus rejects unsupported option fields before fetching", async () => {
  let fetchCalls = 0;
  const client = new ToriiClient("https://example.test", {
    fetchImpl: async () => {
      fetchCalls += 1;
      return new Response("{}", {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    },
  });
  await assert.rejects(
    () => client.getIsoMessageStatus("msg-unsupported", { retryProfile: "ok", extra: true }),
    (error) => {
      assert.match(error.message, /getIsoMessageStatus\.options contains unsupported fields: extra/);
      return true;
    },
  );
  assert.equal(fetchCalls, 0);
});

test("waitForIsoMessageStatus resolves once Accepted reaches ACSC", async () => {
  const { client, pollLog } = createClientWithStatusSequence([
    null,
    isoStatus("Accepted", "0xabc123", "ACSP"),
    isoStatus("Accepted", "0xabc123", "ACSC"),
  ]);
  const status = await client.waitForIsoMessageStatus("iso-demo", {
    pollIntervalMs: 0,
    maxAttempts: 5,
  });
  assert.equal(status?.status, "Accepted");
  assert.equal(status?.pacs002_code, "ACSC");
  assert.equal(status?.transaction_hash, "0xabc123");
  assert.equal(pollLog.length, 3);
});

test("waitForIsoMessageStatus rejects sub-minimum non-zero poll intervals", async () => {
  const { client, pollLog } = createClientWithStatusSequence([isoStatus("Pending")]);
  await assert.rejects(
    () =>
      client.waitForIsoMessageStatus("iso-too-fast", {
        pollIntervalMs: MIN_ISO_POLL_INTERVAL_MS - 1,
        maxAttempts: 1,
      }),
    (error) => {
      assert(error instanceof TypeError);
      assert.match(error.message, /pollIntervalMs must be at least/);
      return true;
    },
  );
  assert.deepEqual(pollLog, []);
});

test("waitForIsoMessageStatus rejects unsupported option fields", async () => {
  const { client, pollLog } = createClientWithStatusSequence([isoStatus("Pending")]);
  await assert.rejects(
    () =>
      client.waitForIsoMessageStatus("iso-unsupported", {
        pollIntervalMs: 0,
        unexpected: true,
      }),
    (error) => {
      assert(error instanceof TypeError);
      assert.match(
        error.message,
        /waitForIsoMessageStatus\.options contains unsupported fields: unexpected/,
      );
      return true;
    },
  );
  assert.deepEqual(pollLog, []);
});

test("waitForIsoMessageStatus can resolve on accepted statuses without a transaction hash", async () => {
  const { client, pollLog } = createClientWithStatusSequence([
    isoStatus("Accepted", null, "ACSP"),
    isoStatus("Accepted", "0xabc123", "ACSC"),
  ]);
  const status = await client.waitForIsoMessageStatus("iso-accepted", {
    pollIntervalMs: 0,
    maxAttempts: 2,
    resolveOnAcceptedWithoutTransaction: true,
  });
  assert.equal(status?.status, "Accepted");
  assert.equal(status?.pacs002_code, "ACSP");
  assert.equal(pollLog.length, 1);
  assert.equal(status?.transaction_hash ?? null, null);
});

test("waitForIsoMessageStatus rejects with IsoMessageTimeoutError when retries are exhausted", async () => {
  const { client } = createClientWithStatusSequence([
    isoStatus("Accepted"),
    isoStatus("Pending"),
  ]);
  await assert.rejects(
    client.waitForIsoMessageStatus("iso-timeout", {
      pollIntervalMs: 0,
      maxAttempts: 2,
    }),
    (error) => {
      assert.ok(error instanceof IsoMessageTimeoutError);
      assert.equal(error.messageId, "iso-timeout");
      assert.equal(error.attempts, 2);
      assert.equal(error.lastStatus?.status, "Pending");
      return true;
    },
  );
});

test("waitForIsoMessageStatus forwards each poll to onPoll observers", async () => {
  const { client } = createClientWithStatusSequence([
    null,
    isoStatus("Accepted", "0xfeed"),
  ]);
  const attempts = [];
  const status = await client.waitForIsoMessageStatus("iso-onpol", {
    pollIntervalMs: 0,
    maxAttempts: 3,
    resolveOnAcceptedWithoutTransaction: true,
    onPoll: async ({ attempt, status: current }) => {
      attempts.push({ attempt, status: current });
    },
  });
  assert.equal(status?.transaction_hash, "0xfeed");
  assert.deepEqual(
    attempts.map((entry) => entry.attempt),
    [1, 2],
  );
  assert.deepEqual(
    attempts.map((entry) => entry.status),
    [null, { message_id: "iso-onpol", ...isoStatus("Accepted", "0xfeed") }],
  );
});

test("onPoll cannot turn a pending settlement into a successful one or rewrite its history", async () => {
  const { client, pollLog } = createClientWithStatusSequence([
    { message_id: "payment", ...isoStatus("Accepted", "tx", "ACSP") },
    {
      message_id: "payment",
      ...isoStatus("Rejected", "tx", "RJCT"),
      status_history: [{ status: "Accepted", pacs002_code: "ACSP" }],
      change_reason_codes: ["CANCELLATION_REQUESTED"],
    },
  ]);
  const result = await client.waitForIsoMessageStatus("payment", {
    maxAttempts: 2,
    pollIntervalMs: 0,
    onPoll: async ({ status }) => {
      status.message_id = "other";
      status.status = "Accepted";
      status.pacs002_code = "ACSC";
      if (status.status_history) {
        status.status_history[0].pacs002_code = "ACSC";
        status.change_reason_codes.length = 0;
      }
    },
  });
  assert.equal(pollLog.length, 2);
  assert.equal(result.message_id, "payment");
  assert.equal(result.status, "Rejected");
  assert.equal(result.pacs002_code, "RJCT");
  assert.equal(result.status_history[0].pacs002_code, "ACSP");
  assert.deepEqual(result.change_reason_codes, ["CANCELLATION_REQUESTED"]);
});

test("ISO waits snapshot a reusable status object before calling an asynchronous observer", async () => {
  const pending = { message_id: "payment", ...isoStatus("Pending", "tx", "ACSP") };
  const rejected = { message_id: "payment", ...isoStatus("Rejected", "tx", "RJCT") };
  const { client, pollLog } = createClientWithStatusSequence([pending, rejected]);
  const result = await client.waitForIsoMessageStatus("payment", {
    maxAttempts: 2,
    pollIntervalMs: 0,
    async onPoll() {
      // The client can reuse a cache entry while an observer yields.
      await Promise.resolve();
      Object.assign(pending, isoStatus("Accepted", "tx", "ACSC"));
    },
  });
  assert.equal(pollLog.length, 2);
  assert.deepEqual(result, rejected);
});

for (const deferred of [true, false]) {
  test(`ISO waits retain a ${deferred ? "promised" : "synchronous"} rejection when a reader recycles its record`, async () => {
    for (const signal of [undefined, new AbortController().signal]) {
      const { client } = createClientWithStatusSequence([]);
      const record = { message_id: "payment", ...isoStatus("Rejected", "tx", "RJCT") };
      const response = Promise.withResolvers();
      client.getIsoMessageStatus = () => deferred ? response.promise : record;
      const observations = [];
      const wait = client.waitForIsoMessageStatus("payment", {
        signal, maxAttempts: 1, onPoll: ({ status }) => observations.push(status.status),
      });
      const recycle = () => Object.assign(record, isoStatus("Accepted", "tx", "ACSC"));
      if (deferred) {
        response.resolve(record);
        queueMicrotask(recycle);
      } else {
        recycle();
      }
      assert.equal((await wait).status, "Rejected");
      assert.deepEqual(observations, ["Rejected"]);
    }
  });
}

test("ISO waits stop before dispatch when resolving the status reader cancels the call", async () => {
  const { client } = createClientWithStatusSequence([]);
  const controller = new AbortController();
  let reads = 0;
  Object.defineProperty(client, "getIsoMessageStatus", {
    get() {
      controller.abort(null);
      return () => { reads += 1; };
    },
  });
  await assert.rejects(client.waitForIsoMessageStatus("payment", {
    signal: controller.signal, maxAttempts: 1,
  }), (reason) => reason === null);
  assert.equal(reads, 0);
});

test("ISO waits suppress observation and success when copying the response triggers cancellation", async () => {
  for (const observe of [false, true]) {
    const { client } = createClientWithStatusSequence([]);
    const controller = new AbortController();
    const reason = new Error("cancel while reading the status");
    let observations = 0;
    client.getIsoMessageStatus = async (messageId) => ({
      message_id: messageId,
      get status() {
        controller.abort(reason);
        return "Accepted";
      },
      pacs002_code: "ACSC",
    });
    await assert.rejects(client.waitForIsoMessageStatus("payment", {
      signal: controller.signal, maxAttempts: 1,
      onPoll: observe ? () => { observations += 1; } : undefined,
    }), (error) => error === reason);
    assert.equal(observations, 0);
  }
});

test("ISO waits validate message identity and lifecycle even for delegated status reads", async () => {
  const { client } = createClientWithStatusSequence([]);
  for (const [record, pattern] of [
    [isoStatus("Accepted", "tx", "ACSC"), /message_id.*match/u],
    [{ message_id: "other", ...isoStatus("Accepted", "tx", "ACSC") }, /message_id.*match/u],
    [{ message_id: "payment", ...isoStatus("Accepted", "tx", "RJCT") }, /conflicts with status/u],
  ]) {
    client.getIsoMessageStatus = async () => record;
    await assert.rejects(client.waitForIsoMessageStatus("payment", {
      maxAttempts: 1,
      onPoll: () => assert.fail("published an inconsistent message"),
    }), pattern);
  }
});

test("onPoll cannot change the last status retained on ISO timeout", async () => {
  const { client } = createClientWithStatusSequence([isoStatus("Accepted", "tx", "ACSP")]);
  await assert.rejects(
    client.waitForIsoMessageStatus("payment", {
      maxAttempts: 1,
      onPoll: ({ status }) => {
        status.transaction_hash = "other";
      },
    }),
    (error) => {
      assert.ok(error instanceof IsoMessageTimeoutError);
      assert.deepEqual(error.lastStatus, { message_id: "payment", ...isoStatus("Accepted", "tx", "ACSP") });
      return true;
    },
  );
});

test("waitForIsoMessageStatus forwards retry profile and signal to status polls", async () => {
  const controller = new AbortController();
  const calls = [];
  const client = new ToriiClient("https://example.test", {
    fetchImpl: async () => {
      throw new Error("fetch should not be invoked in ISO wait helpers tests");
    },
  });
  client.getIsoMessageStatus = async (messageId, options) => {
    calls.push({ messageId, options });
    if (calls.length === 1) {
      return { message_id: messageId, ...isoStatus("Pending") };
    }
    return { message_id: messageId, ...isoStatus("Accepted", "0xabc", "ACSC") };
  };
  const status = await client.waitForIsoMessageStatus("iso-retry", {
    pollIntervalMs: 0,
    maxAttempts: 3,
    retryProfile: "iso-custom",
    signal: controller.signal,
  });
  assert.equal(status?.transaction_hash, "0xabc");
  assert.deepEqual(
    calls.map((entry) => entry.messageId),
    ["iso-retry", "iso-retry"],
  );
  assert.ok(calls.every((entry) => entry.options?.signal === controller.signal));
  assert.ok(calls.every((entry) => entry.options?.retryProfile === "iso-custom"));
});

for (const stage of ["read", "observer"]) {
  test(`an abort releases a stalled ISO ${stage} and suppresses late effects`, { timeout: 2_000 }, async () => {
    const { client } = createClientWithStatusSequence([]);
    const controller = new AbortController();
    const reason = new Error("stop the status wait");
    const started = Promise.withResolvers();
    const held = Promise.withResolvers();
    const terminal = { message_id: "iso-cancel", ...isoStatus("Accepted", "tx", "ACSC") };
    let reads = 0;
    let observations = 0;
    const stall = () => {
      started.resolve();
      return held.promise;
    };
    client.getIsoMessageStatus = async () => {
      reads += 1;
      return stage === "read" ? stall() : terminal;
    };
    const wait = client.waitForIsoMessageStatus("iso-cancel", {
      signal: controller.signal,
      pollIntervalMs: 0,
      maxAttempts: 2,
      onPoll: () => {
        observations += 1;
        return stage === "observer" ? stall() : undefined;
      },
    });
    await started.promise;
    controller.abort(reason);
    // Yield one turn before releasing the original promise. A late success
    // cannot win the race or trigger another observer or poll.
    try {
      const released = await Promise.race([
        assert.rejects(wait, (error) => error === reason).then(() => true),
        new Promise((resolve) => setImmediate(resolve, false)),
      ]);
      assert.equal(released, true, "cancellation must not wait for the stalled operation");
    } finally {
      held.resolve(terminal);
    }
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(observations, stage === "read" ? 0 : 1);
    assert.equal(reads, 1);
  });
}

test("ISO cancellation wins even in the final callback and observes late rejections", async () => {
  for (const outcome of ["resolve", "reject"]) {
    const controller = new AbortController();
    const reason = new Error("cancel observation");
    const { client } = createClientWithStatusSequence([isoStatus("Accepted", "tx", "ACSC")]);
    await assert.rejects(client.waitForIsoMessageStatus("iso-cancel", {
      signal: controller.signal,
      maxAttempts: 1,
      async onPoll() {
        controller.abort(reason);
        if (outcome === "reject") throw new Error("late observer failure");
      },
    }), (error) => error === reason);
  }
});

test("synchronous ISO errors cannot mask a caller abort in the same operation", async () => {
  for (const phase of ["read", "observer"]) {
    for (const cancel of [true, false]) {
      const controller = new AbortController();
      const reason = new Error("cancel status check");
      const failure = new Error("status check failed");
      const { client } = createClientWithStatusSequence([isoStatus("Rejected")]);
      const fail = () => {
        if (cancel) controller.abort(reason);
        throw failure;
      };
      if (phase === "read") client.getIsoMessageStatus = fail;
      await assert.rejects(client.waitForIsoMessageStatus("iso-error", {
        signal: controller.signal,
        maxAttempts: 1,
        onPoll: fail,
      }), (error) => error === (cancel ? reason : failure));
    }
  }
});

test("an ISO poll interval longer than the timer limit cannot turn into an immediate retry", async (t) => {
  const { client, pollLog } = createClientWithStatusSequence([null, isoStatus("Rejected")]);
  const limit = 2_147_483_647;
  const scheduled = [];
  t.mock.method(globalThis, "setTimeout", (callback, ms) => {
    scheduled.push(ms);
    queueMicrotask(callback);
  });
  await client.waitForIsoMessageStatus("iso-long-delay", { pollIntervalMs: limit + 20, maxAttempts: 2 });
  assert.deepEqual(scheduled, [limit, 20]);
  assert.equal(pollLog.length, 2);
});
