import test from "node:test";
import assert from "node:assert/strict";
import os from "node:os";
import path from "node:path";
import fs from "node:fs/promises";
import { fileURLToPath } from "node:url";
import {
  appendConnectQueueMetric,
  exportConnectQueueEvidence,
  defaultConnectQueueRoot,
  deriveConnectSessionDirectory,
  readConnectQueueSnapshot,
  updateConnectQueueSnapshot,
  writeConnectQueueSnapshot,
} from "../src/connectQueueDiagnostics.js";
import { ConnectDirection } from "../src/connectJournalRecord.js";
import { ConnectQueueJournal } from "../src/connectQueueJournal.js";

async function withTempDir(prefix, fn) {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), prefix));
  try {
    await fn(dir);
  } finally {
    await fs.rm(dir, { recursive: true, force: true });
  }
}

test("connect queue diagnostics snapshot + evidence", async () => {
  await withTempDir("iroha-js-connect-", async (rootDir) => {
    const sid = "AQIDBA"; // base64url for 0x01020304
    const updated = await updateConnectQueueSnapshot(
      sid,
      (snapshot) => {
        const next = { ...snapshot };
        next.state = "throttled";
        next.reason = "disk_watermark";
        next.app_to_wallet = {
          ...next.app_to_wallet,
          depth: 4,
          bytes: 2048,
        };
        return next;
      },
      { rootDir },
    );
    assert.equal(updated.state, "throttled");
    const { snapshot } = await readConnectQueueSnapshot({ sid, rootDir });
    assert.equal(snapshot.app_to_wallet.depth, 4);
    await appendConnectQueueMetric(
      sid,
      { state: "throttled", app_to_wallet_depth: 4, wallet_to_app_depth: 0 },
      { rootDir },
    );
    const exportDir = path.join(rootDir, "bundle");
    const { manifest } = await exportConnectQueueEvidence(sid, exportDir, { rootDir });
    assert.equal(manifest.snapshot.state, "throttled");
    assert.equal(manifest.files.metrics_filename, "metrics.ndjson");
    const manifestPath = path.join(exportDir, "manifest.json");
    const manifestDisk = JSON.parse(await fs.readFile(manifestPath, "utf8"));
    assert.equal(manifestDisk.schema_version, manifest.schema_version);
  });
});

test("connect queue root resolves config before env and gates env usage", () => {
  const originalEnvRoot = process.env.IROHA_CONNECT_QUEUE_ROOT;
  const originalNodeEnv = process.env.NODE_ENV;
  try {
    process.env.IROHA_CONNECT_QUEUE_ROOT = path.join(os.tmpdir(), "iroha-js-env-root");
    process.env.NODE_ENV = "production";

    const defaultRoot = path.join(os.homedir(), ".iroha", "connect");
    assert.equal(defaultConnectQueueRoot(), path.resolve(defaultRoot));

    const envRoot = path.resolve(process.env.IROHA_CONNECT_QUEUE_ROOT);
    const configRoot = path.join(os.tmpdir(), "iroha-js-config-root");
    const connectConfig = { connect: { queue: { root: configRoot } } };
    assert.equal(defaultConnectQueueRoot({ connectConfig }), path.resolve(configRoot));
    for (const [options, expected] of [
      [{}, envRoot],
      [{ connectConfig }, configRoot],
      [{ connectConfig, rootDir: "explicit" }, "explicit"],
      [{ connectConfig: "  configured  " }, "configured"],
      [{ connectConfig: { connectQueueRoot: "  configured  " } }, "  configured  "],
      [{ connectConfig: { connect_queue_root: "  " } }, envRoot],
    ]) {
      assert.equal(defaultConnectQueueRoot({ ...options, allowEnvOverride: true }), path.resolve(expected));
    }

    process.env.NODE_ENV = "test";
    const withTestEnv = defaultConnectQueueRoot();
    assert.equal(withTestEnv, path.resolve(defaultRoot));
    const testEnvAllowed = defaultConnectQueueRoot({ allowEnvOverride: true });
    assert.equal(testEnvAllowed, envRoot);

    const sessionDir = deriveConnectSessionDirectory({ sid: "AQIDBA", connectConfig });
    assert.ok(sessionDir.startsWith(path.resolve(configRoot)));
  } finally {
    if (originalEnvRoot === undefined) {
      delete process.env.IROHA_CONNECT_QUEUE_ROOT;
    } else {
      process.env.IROHA_CONNECT_QUEUE_ROOT = originalEnvRoot;
    }
    if (originalNodeEnv === undefined) {
      delete process.env.NODE_ENV;
    } else {
      process.env.NODE_ENV = originalNodeEnv;
    }
  }
});

test("queue diagnostics and journal agree on byte views and canonical session ID spellings", () => {
  const bytes = Uint8Array.of(0xfb, 0xff);
  const view = new DataView(Uint8Array.of(1, ...bytes, 2).buffer, 1, 2);
  const rootDir = os.tmpdir();
  const expected = new ConnectQueueJournal(bytes).sessionKey;
  for (const sid of [view, bytes.buffer, { 0: 251, 1: 255, length: 2 }, "-_8", " -_8= ", "+/8", "+/8="]) {
    assert.equal(new ConnectQueueJournal(sid).sessionKey, expected);
    assert.equal(deriveConnectSessionDirectory({ sid, rootDir }), path.join(rootDir, expected));
  }
});

test("only diagnostics interpret malformed or noncanonical base64 session IDs as text", () => {
  const rootDir = os.tmpdir();
  for (const sid of ["A", "AQ=", "AQ===", "A=ID", "AB==", "-_9"]) {
    assert.throws(() => new ConnectQueueJournal(sid), {
      name: "ConnectJournalError", message: "sessionId must be a valid base64url string",
    });
    const rawKey = new ConnectQueueJournal(Buffer.from(sid, "utf8")).sessionKey;
    assert.equal(deriveConnectSessionDirectory({ sid, rootDir }), path.join(rootDir, rawKey));
  }
});

test("connect queue diagnostics encodes non-base64 session ids as utf8", () => {
  const rootDir = path.join(os.tmpdir(), "iroha-js-connect-session");
  const sid = "session*id";
  const sessionDir = deriveConnectSessionDirectory({ sid, rootDir });
  assert.equal(path.basename(sessionDir), "3e5048e3078d4372c15e3eec2e7432c491eb3a606711a4e6bd6c876490c75540");
});

test("connect queue diagnostics rejects empty binary session ids", () => {
  const rootDir = path.join(os.tmpdir(), "iroha-js-connect-empty");
  assert.throws(
    () => deriveConnectSessionDirectory({ sid: new Uint8Array(), rootDir }),
    (error) => error instanceof TypeError,
  );
});

test("connect queue diagnostics rejects non-byte session ids", () => {
  const rootDir = path.join(os.tmpdir(), "iroha-js-connect-invalid");
  assert.throws(
    () => deriveConnectSessionDirectory({ sid: [256], rootDir }),
    (error) => error instanceof TypeError,
  );
});

test("connect queue diagnostics rejects coercible non-byte session id entries", () => {
  const rootDir = path.join(os.tmpdir(), "iroha-js-connect-coercible");
  for (const entry of ["1", true, null]) {
    assert.throws(
      () => deriveConnectSessionDirectory({ sid: [entry], rootDir }),
      (error) => error instanceof TypeError && /Connect session id\[0\]/.test(error.message),
    );
  }
});

test("connect queue diagnostics accepts array-like session ids", () => {
  const rootDir = path.join(os.tmpdir(), "iroha-js-connect-array");
  const sessionDir = deriveConnectSessionDirectory({ sid: [1, 2, 3, 4], rootDir });
  assert.equal(path.basename(sessionDir), "9f64a747e1b97f131fabb6b447296c9b6f0201e79fb3c5356e6c77e89b6a806a");
});

test("the shared CLI and Swift fixture preserves the full unsigned sequence range", async () => {
  const rootDir = fileURLToPath(new URL("../../../fixtures/sdk/connect_queue_v1/", import.meta.url));
  const { snapshot } = await readConnectQueueSnapshot({ rootDir, sid: [0xfb, 0xff] });
  assert.equal(snapshot.session_id_base64, "-_8");
  assert.equal(snapshot.state, "throttled");
  assert.equal(snapshot.app_to_wallet.newest_sequence, 18446744073709551615n);
  assert.equal(snapshot.wallet_to_app.newest_sequence, null);
});

test("snapshot and journal share the CLI directory derived from the SID bytes", async () => {
  await withTempDir("iroha-connect-sid-", async (rootDir) => {
    const sid = "AQID";
    const journal = new ConnectQueueJournal(sid, { storage: "memory" });
    await journal.records(ConnectDirection.APP_TO_WALLET);
    assert.equal(journal.sessionKey, "039058c6f2c0cb492c533b0a4d14ef77cc0f78abccced5287d84a1a2011cfb81");
    const { snapshot } = await readConnectQueueSnapshot({ rootDir, sid });
    const { statePath } = await writeConnectQueueSnapshot(snapshot, { rootDir });
    assert.equal(statePath, path.join(rootDir, journal.sessionKey, "state.json"));
    assert.equal(snapshot.session_id_base64, sid);
    assert.equal(path.dirname(statePath), deriveConnectSessionDirectory({
      sid: Uint8Array.of(1, 2, 3), connectConfig: { connect: { queueRoot: rootDir } },
    }));
  });
});

test("concurrent updates count every frame and a throwing updater rolls back just its own edit", async () => {
  await withTempDir("iroha-connect-write-", async (rootDir) => {
    const sid = "AQID";
    const options = { rootDir };
    await updateConnectQueueSnapshot(sid, { state: "healthy" }, options);
    const writes = Array.from({ length: 32 }, (_, i) => {
      if (i === 9) {
        return assert.rejects(updateConnectQueueSnapshot(sid, (draft) => {
          draft.app_to_wallet.depth = 100;
          throw new Error("interrupted edit");
        }, options), /interrupted edit/u);
      }
      return updateConnectQueueSnapshot(i % 2 ? sid : [1, 2, 3], (draft) => {
        draft.app_to_wallet.depth += 1;
        return draft;
      }, options);
    });
    await Promise.all(writes);
    const { snapshot } = await readConnectQueueSnapshot({ rootDir, sid });
    assert.equal(snapshot.app_to_wallet.depth, 31);
  });
});

test("in-place and asynchronous snapshot updates commit complete records in invocation order", async () => {
  await withTempDir("iroha-connect-draft-", async (rootDir) => {
    const options = { rootDir };
    const sid = Uint8Array.of(1, 2, 3);
    const first = updateConnectQueueSnapshot(sid, (draft) => {
      assert.deepEqual(draft.app_to_wallet, draft.wallet_to_app);
      draft.app_to_wallet.depth = 5;
      assert.equal(draft.wallet_to_app.depth, 0);
    }, options);
    sid.fill(0);
    const next = updateConnectQueueSnapshot("AQID", async (draft) => {
      await new Promise((resolve) => setImmediate(resolve));
      draft.app_to_wallet.depth += 2;
    }, options);
    const [one, two] = await Promise.all([first, next]);
    assert.equal(one.session_id_base64, "AQID");
    assert.equal(two.app_to_wallet.depth, 7);
    const { snapshot } = await readConnectQueueSnapshot({ sid: "AQID", rootDir });
    assert.deepEqual(snapshot, two);
  });
});

test("reading, updating and exporting retain exact UInt64 sequence numbers", async () => {
  await withTempDir("iroha-connect-u64-", async (rootDir) => {
    const options = { rootDir, sid: "AQID" };
    const { snapshot, statePath } = await readConnectQueueSnapshot(options);
    snapshot.app_to_wallet.newest_sequence = 18446744073709551615n;
    await writeConnectQueueSnapshot(snapshot, options);
    const reopened = await readConnectQueueSnapshot(options);
    assert.equal(reopened.snapshot.app_to_wallet.newest_sequence, 18446744073709551615n);
    await updateConnectQueueSnapshot(options.sid, { state: "healthy" }, options);
    const target = path.join(rootDir, "bundle");
    await exportConnectQueueEvidence(options.sid, target, options);
    for (const file of [statePath, path.join(target, "manifest.json")]) {
      assert.match(await fs.readFile(file, "utf8"), /"newest_sequence":\s*18446744073709551615[,}]/u);
    }
    await assert.rejects(updateConnectQueueSnapshot(options.sid, (draft) => {
      draft.app_to_wallet.newest_sequence = Number.MAX_SAFE_INTEGER + 1;
    }, options), /newest_sequence/u);
    assert.equal((await readConnectQueueSnapshot(options)).snapshot.app_to_wallet.newest_sequence,
      18446744073709551615n);
  });
});

test("snapshot identity and version survive a misplaced file or failed replacement", async () => {
  await withTempDir("iroha-connect-mismatch-", async (rootDir) => {
    const sid = "AQID";
    const options = { rootDir, sid };
    const { snapshot, statePath } = await readConnectQueueSnapshot(options);
    const wrong = { ...snapshot, session_id_base64: "BAUG" };
    await assert.rejects(writeConnectQueueSnapshot(wrong, options), /session_id_base64/u);
    await assert.rejects(updateConnectQueueSnapshot(sid, wrong, options), /session_id_base64/u);
    await writeConnectQueueSnapshot(snapshot, options);
    for (const malformed of [wrong, { ...snapshot, schema_version: 0 }]) {
      const bytes = JSON.stringify(malformed);
      await fs.writeFile(statePath, bytes);
      const mismatch = /session_id_base64|schema_version/u;
      await assert.rejects(readConnectQueueSnapshot(options), mismatch);
      await assert.rejects(updateConnectQueueSnapshot(sid, { state: "healthy" }, options), mismatch);
      await assert.rejects(exportConnectQueueEvidence(sid, path.join(rootDir, "bundle"), options), mismatch);
      assert.equal(await fs.readFile(statePath, "utf8"), bytes);
    }
  });
});

test("a missing explicit snapshot cannot produce an invented session", async () => {
  await withTempDir("iroha-connect-missing-", async (rootDir) => {
    const snapshotPath = path.join(rootDir, "missing.json");
    await assert.rejects(readConnectQueueSnapshot({ snapshotPath }), { code: "ENOENT" });
  });
});

test("metric rows stay distinct after a file without a final newline", async () => {
  await withTempDir("iroha-connect-rows-", async (rootDir) => {
    const sid = "AQID";
    const file = await appendConnectQueueMetric(sid, { timestamp_ms: 1 }, { rootDir });
    const row = (await fs.readFile(file, "utf8")).trimEnd();
    await fs.writeFile(file, row);
    await appendConnectQueueMetric(sid, { timestamp_ms: 2 }, { rootDir });
    const lines = (await fs.readFile(file, "utf8")).trimEnd().split("\n");
    assert.equal(lines[0], row);
    assert.deepEqual(lines.map((line) => JSON.parse(line).timestamp_ms), [1, 2]);
    await assert.rejects(appendConnectQueueMetric(sid, { app_to_wallet_depth: -1 }, { rootDir }),
      /app_to_wallet_depth/u);
  });
});

test("a failed atomic replacement preserves the previous snapshot and cleans up", async (t) => {
  await withTempDir("iroha-connect-rename-", async (rootDir) => {
    const options = { rootDir, sid: "AQID" };
    const { snapshot } = await readConnectQueueSnapshot(options);
    const { statePath } = await writeConnectQueueSnapshot(snapshot, options);
    const rename = t.mock.method(fs, "rename", async () => {
      throw new Error("simulated rename failure");
    });
    try {
      await assert.rejects(updateConnectQueueSnapshot(options.sid, { state: "healthy" }, options),
        /simulated rename failure/u);
    } finally {
      rename.mock.restore();
    }
    assert.deepEqual(await fs.readdir(path.dirname(statePath)), ["state.json"]);
    assert.deepEqual((await readConnectQueueSnapshot(options)).snapshot, snapshot);
    await updateConnectQueueSnapshot(options.sid, { state: "healthy" }, options);
    assert.equal((await readConnectQueueSnapshot(options)).snapshot.state, "healthy");
  });
});

test("exports capture the original SID and refuse to mix stale or live files", async () => {
  await withTempDir("iroha-connect-evidence-", async (rootDir) => {
    const options = { rootDir, sid: "AQID" };
    const sid = Uint8Array.of(1, 2, 3);
    const live = deriveConnectSessionDirectory(options);
    const target = path.join(rootDir, "evidence");
    await updateConnectQueueSnapshot(sid, { state: "healthy" }, options);
    const metrics = await appendConnectQueueMetric(sid, { state: "healthy" }, options);
    const exporting = exportConnectQueueEvidence(sid, target, options);
    sid.fill(0);
    const { manifest } = await exporting;
    assert.equal(manifest.session_id_base64, options.sid);
    assert.equal(manifest.snapshot.state, "healthy");
    await fs.writeFile(path.join(target, "notes.txt"), "keep");
    await exportConnectQueueEvidence(options.sid, target, options);
    await assert.rejects(exportConnectQueueEvidence(options.sid, live, options), /live/u);
    await assert.rejects(exportConnectQueueEvidence("BAUG", target, options), /session/u);
    await fs.unlink(metrics);
    await assert.rejects(exportConnectQueueEvidence(options.sid, target, options), /metrics.ndjson/u);
    assert.equal(await fs.readFile(path.join(target, "notes.txt"), "utf8"), "keep");
    assert.equal(JSON.parse(await fs.readFile(path.join(target, "manifest.json"), "utf8"))
      .files.metrics_filename, "metrics.ndjson");
  });
});

test("an interrupted evidence copy leaves the previous export intact", async () => {
  await withTempDir("iroha-connect-previous-", async (rootDir) => {
    const options = { rootDir, sid: "AQID" };
    const live = deriveConnectSessionDirectory(options);
    const target = path.join(rootDir, "evidence");
    const queue = "app_to_wallet.queue";
    await updateConnectQueueSnapshot(options.sid, { state: "healthy" }, options);
    await fs.writeFile(path.join(live, queue), "original");
    await exportConnectQueueEvidence(options.sid, target, options);
    await fs.writeFile(path.join(live, queue), "changed");
    await fs.mkdir(path.join(live, "wallet_to_app.queue"));
    await assert.rejects(exportConnectQueueEvidence(options.sid, target, options));
    assert.equal(await fs.readFile(path.join(target, queue), "utf8"), "original");
    assert.deepEqual((await fs.readdir(target)).sort(), [queue, "manifest.json"]);
  });
});

test("nested writes to the same session fail without blocking later updates", async () => {
  await withTempDir("iroha-connect-nested-", async (rootDir) => {
    const options = { rootDir, sid: "AQID" };
    await assert.rejects(updateConnectQueueSnapshot(options.sid, async () => {
      await updateConnectQueueSnapshot([1, 2, 3], { state: "disabled" }, options);
    }, options), /cannot nest/u);
    const next = await updateConnectQueueSnapshot(options.sid, { state: "healthy" }, options);
    assert.equal(next.state, "healthy");
  });
});

test("a failed manifest rename rolls the published evidence files back", async (t) => {
  await withTempDir("iroha-connect-rollback-", async (rootDir) => {
    const sid = "AQID";
    const target = path.join(rootDir, "evidence");
    await appendConnectQueueMetric(sid, { state: "healthy" }, { rootDir });
    await exportConnectQueueEvidence(sid, target, { rootDir });
    const manifest = path.join(await fs.realpath(target), "manifest.json");
    const metrics = path.join(target, "metrics.ndjson");
    const previous = await Promise.all([fs.readFile(manifest), fs.readFile(metrics)]);
    await appendConnectQueueMetric(sid, { state: "disabled" }, { rootDir });
    const originalRename = fs.rename;
    const rename = t.mock.method(fs, "rename", async (source, destination) => {
      if (destination === manifest && path.basename(source) === "manifest.json") {
        throw new Error("simulated failure publishing the manifest");
      }
      return originalRename(source, destination);
    });
    try {
      await assert.rejects(exportConnectQueueEvidence(sid, target, { rootDir }), /simulated/u);
    } finally {
      rename.mock.restore();
    }
    assert.deepEqual(await Promise.all([fs.readFile(manifest), fs.readFile(metrics)]), previous);
    assert.deepEqual((await fs.readdir(target)).sort(), ["manifest.json", "metrics.ndjson"]);
  });
});

test("malformed UTF-16 cannot replace a readable snapshot or poison the metrics file", async () => {
  await withTempDir("iroha-connect-reason-", async (rootDir) => {
    const options = { rootDir, sid: "AQID" };
    const healthy = { state: "healthy", reason: "ready ✅" };
    const snapshot = await updateConnectQueueSnapshot(options.sid, healthy, options);
    const file = await appendConnectQueueMetric(options.sid, healthy, options);
    const previous = await fs.readFile(file);
    const broken = { reason: "\ud800" };
    await assert.rejects(updateConnectQueueSnapshot(options.sid, broken, options), /reason/u);
    await assert.rejects(appendConnectQueueMetric(options.sid, broken, options), /reason/u);
    assert.deepEqual((await readConnectQueueSnapshot(options)).snapshot, snapshot);
    assert.deepEqual(await fs.readFile(file), previous);
  });
});

test("only one session can claim a shared evidence destination", async () => {
  await withTempDir("iroha-connect-shared-", async (rootDir) => {
    const target = path.join(rootDir, "evidence");
    const sessions = ["AQID", "BAUG", "BwgJ", "CgsM"];
    await Promise.all(sessions.map((sid) => appendConnectQueueMetric(sid, { reason: sid }, { rootDir })));
    const results = await Promise.allSettled(sessions.map((sid) =>
      exportConnectQueueEvidence(sid, target, { rootDir })));
    assert.equal(results.filter((result) => result.status === "fulfilled").length, 1);
    for (const result of results) {
      if (result.status === "rejected") assert.match(result.reason.message, /session/u);
    }
    const { session_id_base64: id } = JSON.parse(await fs.readFile(path.join(target, "manifest.json"), "utf8"));
    assert.equal(JSON.parse(await fs.readFile(path.join(target, "metrics.ndjson"), "utf8")).reason, id);
  });
});
