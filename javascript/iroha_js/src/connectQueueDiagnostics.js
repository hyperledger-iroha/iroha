import { AsyncLocalStorage } from "node:async_hooks";
import { createHash, randomUUID } from "node:crypto";
import fs from "node:fs/promises";
import path from "node:path";
import os from "node:os";
import { parseStrictLosslessJson } from "./strictLosslessJson.js";

const SCHEMA_VERSION = 1;
const CONNECT_QUEUE_ROOT_ENV = "IROHA_CONNECT_QUEUE_ROOT";
const DEFAULT_CONNECT_QUEUE_ROOT = path.join(os.homedir(), ".iroha", "connect");

function bufferFromSessionId(sessionId) {
  if (sessionId instanceof Uint8Array) {
    return ensureNonEmptyBytes(Buffer.from(sessionId), "Connect session id");
  }
  if (ArrayBuffer.isView(sessionId)) {
    const view = new Uint8Array(sessionId.buffer, sessionId.byteOffset, sessionId.byteLength);
    return ensureNonEmptyBytes(Buffer.from(view), "Connect session id");
  }
  if (sessionId instanceof ArrayBuffer) {
    const view = new Uint8Array(sessionId);
    return ensureNonEmptyBytes(Buffer.from(view), "Connect session id");
  }
  if (Array.isArray(sessionId)) {
    return normalizeByteArray(sessionId, "Connect session id");
  }
  if (typeof sessionId === "string") {
    const trimmed = sessionId.trim();
    if (!trimmed) {
      throw new TypeError("Connect session id must be non-empty");
    }
    const decoded = tryDecodeBase64Url(trimmed);
    return decoded ?? Buffer.from(trimmed, "utf8");
  }
  if (sessionId && typeof sessionId.length === "number") {
    return normalizeByteArray(sessionId, "Connect session id");
  }
  throw new TypeError("Connect session id must be a string or byte array");
}

function ensureNonEmptyBytes(bytes, context) {
  if (bytes.length === 0) {
    throw new TypeError(`${context} must be non-empty`);
  }
  return bytes;
}

function normalizeByteArray(value, context) {
  const bytes = Array.from(value);
  if (bytes.length === 0) {
    throw new TypeError(`${context} must be non-empty`);
  }
  const normalized = bytes.map((entry, index) => {
    if (!Number.isInteger(entry) || entry < 0 || entry > 0xff) {
      throw new TypeError(`${context}[${index}] must be a byte`);
    }
    return entry;
  });
  return Buffer.from(normalized);
}

function tryDecodeBase64Url(value) {
  const normalized = value.replace(/-/g, "+").replace(/_/g, "/");
  let padded = normalized;
  const paddingIndex = normalized.indexOf("=");
  if (paddingIndex !== -1) {
    const head = normalized.slice(0, paddingIndex);
    const padding = normalized.slice(paddingIndex);
    if (!/^[0-9A-Za-z+/]*$/.test(head) || !/^={1,2}$/.test(padding)) {
      return null;
    }
    if (normalized.length % 4 !== 0) {
      return null;
    }
  } else {
    if (!/^[0-9A-Za-z+/]+$/.test(normalized) || normalized.length % 4 === 1) {
      return null;
    }
    const padLength = (4 - (normalized.length % 4)) % 4;
    padded = normalized + "=".repeat(padLength);
  }
  const decoded = Buffer.from(padded, "base64");
  if (decoded.toString("base64") !== padded) {
    return null;
  }
  return decoded;
}

function toBase64Url(buffer) {
  return Buffer.from(buffer)
    .toString("base64")
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/u, "");
}

function allowEnvOverride(options) {
  return Boolean(options?.allowEnvOverride);
}

function connectQueueRootFromConfig(connectConfig) {
  if (!connectConfig) {
    return null;
  }
  if (typeof connectConfig === "string") {
    const trimmed = connectConfig.trim();
    return trimmed.length > 0 ? path.resolve(trimmed) : null;
  }
  if (typeof connectConfig !== "object") {
    return null;
  }
  const candidate =
    connectConfig.connect?.queue?.root ??
    connectConfig.connect?.queue?.queue_root ??
    connectConfig.connect?.queue_root ??
    connectConfig.connect?.queueRoot ??
    connectConfig.connect_queue_root ??
    connectConfig.connectQueueRoot;
  if (typeof candidate === "string" && candidate.trim().length > 0) {
    return path.resolve(candidate);
  }
  return null;
}

function envConnectQueueRoot(allowEnv) {
  if (!allowEnv) {
    return null;
  }
  const override = process.env[CONNECT_QUEUE_ROOT_ENV];
  if (!override) {
    return null;
  }
  const trimmed = override.trim();
  return trimmed.length > 0 ? path.resolve(trimmed) : null;
}

function resolveConnectQueueRoot(options = {}) {
  if (options.rootDir) {
    return path.resolve(options.rootDir);
  }
  const configRoot = connectQueueRootFromConfig(options.connectConfig);
  if (configRoot) {
    return configRoot;
  }
  const envRoot = envConnectQueueRoot(allowEnvOverride(options));
  if (envRoot) {
    return envRoot;
  }
  return DEFAULT_CONNECT_QUEUE_ROOT;
}

export function defaultConnectQueueRoot(options = {}) {
  return resolveConnectQueueRoot(options);
}

function sessionPaths(sid, options) {
  const bytes = bufferFromSessionId(sid);
  const key = createHash("sha256").update(bytes).digest("hex");
  const directory = path.join(resolveConnectQueueRoot(options), key);
  return { id: toBase64Url(bytes), directory, statePath: path.join(directory, "state.json") };
}

export function deriveConnectSessionDirectory(options) {
  return sessionPaths(options.sid, options).directory;
}

function createDefaultSnapshot(id, options) {
  return {
    schema_version: SCHEMA_VERSION,
    session_id_base64: id,
    state: "disabled",
    reason: null,
    warning_watermark: options.warningWatermark ?? 0.6,
    drop_watermark: options.dropWatermark ?? 0.85,
    last_updated_ms: Date.now(),
    app_to_wallet: {
      depth: 0,
      bytes: 0,
      oldest_sequence: null,
      newest_sequence: null,
      oldest_timestamp_ms: null,
      newest_timestamp_ms: null,
    },
    wallet_to_app: {
      depth: 0,
      bytes: 0,
      oldest_sequence: null,
      newest_sequence: null,
      oldest_timestamp_ms: null,
      newest_timestamp_ms: null,
    },
  };
}

const pendingWrites = new Map();
const activeWrites = new AsyncLocalStorage();
const queueStates = new Set(["healthy", "throttled", "quarantined", "disabled"]);
const U64_MAX = (1n << 64n) - 1n;
const I64_MAX = (1n << 63n) - 1n;

// Serialize the complete read/modify/write cycle in this process. Use the
// canonical SID so different byte views and paths to the same root agree.
async function serializeWrite(key, action) {
  const parent = activeWrites.getStore();
  for (let current = parent; current; current = current.parent) {
    if (current.active && current.key === key) {
      throw new TypeError("cannot nest a Connect queue write for the same session");
    }
  }
  const previous = pendingWrites.get(key) ?? Promise.resolve();
  const scope = { key, parent, active: true };
  const result = previous.then(() => activeWrites.run(scope, action));
  const tail = result.then(() => {}, () => {});
  pendingWrites.set(key, tail);
  try {
    return await result;
  } finally {
    scope.active = false;
    if (pendingWrites.get(key) === tail) pendingWrites.delete(key);
  }
}

function checkInteger(value, field, max = U64_MAX) {
  if ((!Number.isSafeInteger(value) && typeof value !== "bigint") || value < 0 || value > max) {
    throw new RangeError(`invalid Connect queue ${field}`);
  }
}

function checkState({ state, reason }) {
  if (!queueStates.has(state) ||
      (reason !== null && (typeof reason !== "string" || !reason.isWellFormed()))) {
    throw new TypeError("invalid Connect queue state or reason");
  }
}

function checkSnapshot(snapshot, expectedId) {
  if (snapshot?.schema_version !== SCHEMA_VERSION) {
    throw new TypeError("invalid Connect queue schema_version");
  }
  const id = snapshot.session_id_base64;
  const bytes = typeof id === "string" && tryDecodeBase64Url(id);
  if (!bytes || toBase64Url(bytes) !== id || (expectedId !== undefined && expectedId !== id)) {
    throw new TypeError("invalid or mismatched Connect queue session_id_base64");
  }
  checkState(snapshot);
  checkInteger(snapshot.last_updated_ms, "last_updated_ms");
  for (const key of ["warning_watermark", "drop_watermark"]) {
    if (!Number.isFinite(snapshot[key])) throw new TypeError(`invalid Connect queue ${key}`);
  }
  for (const key of ["app_to_wallet", "wallet_to_app"]) {
    const stats = snapshot[key];
    checkInteger(stats?.depth, `${key}.depth`, I64_MAX);
    checkInteger(stats?.bytes, `${key}.bytes`, I64_MAX);
    for (const field of ["oldest_sequence", "newest_sequence", "oldest_timestamp_ms", "newest_timestamp_ms"]) {
      if (stats[field] !== null) checkInteger(stats[field], `${key}.${field}`);
    }
  }
  return snapshot;
}

function encodeDiagnostics(value, indent) {
  return JSON.stringify(value, (_, field) =>
    typeof field === "bigint" ? JSON.rawJSON(field.toString()) : field, indent);
}

async function loadSnapshot(statePath, id, options) {
  let content;
  try {
    content = await fs.readFile(statePath, "utf8");
  } catch (error) {
    if (error.code !== "ENOENT" || id === undefined) throw error;
    return checkSnapshot(createDefaultSnapshot(id, options), id);
  }
  const snapshot = parseStrictLosslessJson(content, "Connect queue snapshot", {
    floatingPointPaths: [["warning_watermark"], ["drop_watermark"]],
  });
  return structuredClone(checkSnapshot(snapshot, id));
}

export async function readConnectQueueSnapshot(options) {
  const session = options.sid === undefined ? undefined : sessionPaths(options.sid, options);
  const statePath = options.snapshotPath ?? session?.statePath;
  if (!statePath) throw new TypeError("Connect diagnostics require sid or snapshotPath");
  return { snapshot: await loadSnapshot(statePath, session?.id, options), statePath };
}

// Publish a complete file by renaming within its directory. An interrupted
// write must leave the previous snapshot available to independent readers.
async function replaceFile(destination, content) {
  const temporary = `${destination}.${randomUUID()}.tmp`;
  const handle = await fs.open(temporary, "wx", 0o600);
  try {
    try {
      await handle.writeFile(content);
      await handle.sync();
    } finally {
      await handle.close();
    }
    await fs.rename(temporary, destination);
  } catch (error) {
    await fs.unlink(temporary).catch(() => {});
    throw error;
  }
}

async function saveSnapshot(session, snapshot) {
  const bytes = encodeDiagnostics(checkSnapshot(snapshot, session.id), 2);
  await fs.mkdir(session.directory, { recursive: true });
  await replaceFile(session.statePath, bytes);
}

export async function writeConnectQueueSnapshot(snapshot, options = {}) {
  const session = sessionPaths(options.sid ?? snapshot.session_id_base64, options);
  const payload = structuredClone({
    ...snapshot,
    session_id_base64: snapshot.session_id_base64 ?? session.id,
    schema_version: snapshot.schema_version ?? SCHEMA_VERSION,
    last_updated_ms: snapshot.last_updated_ms ?? Date.now(),
  });
  await serializeWrite(session.id, () => saveSnapshot(session, payload));
  return { snapshot: payload, statePath: session.statePath };
}

export async function updateConnectQueueSnapshot(sid, updater, options = {}) {
  const session = sessionPaths(sid, options);
  const update = typeof updater === "function" ? updater : structuredClone(updater);
  return serializeWrite(session.id, async () => {
    const draft = await loadSnapshot(session.statePath, session.id, options);
    const result = typeof update === "function" ? await update(draft) : { ...draft, ...update };
    const snapshot = { ...(result === undefined ? draft : result), last_updated_ms: Date.now() };
    await saveSnapshot(session, snapshot);
    return snapshot;
  });
}

export async function appendConnectQueueMetric(sid, sample, options = {}) {
  const session = sessionPaths(sid, options);
  const metricsPath = path.join(session.directory, "metrics.ndjson");
  const payload = {
    timestamp_ms: sample.timestamp_ms ?? Date.now(),
    state: sample.state ?? "disabled",
    app_to_wallet_depth: sample.app_to_wallet_depth ?? 0,
    wallet_to_app_depth: sample.wallet_to_app_depth ?? 0,
    reason: sample.reason ?? null,
  };
  checkState(payload);
  checkInteger(payload.timestamp_ms, "timestamp_ms");
  checkInteger(payload.app_to_wallet_depth, "app_to_wallet_depth", I64_MAX);
  checkInteger(payload.wallet_to_app_depth, "wallet_to_app_depth", I64_MAX);
  return serializeWrite(session.id, async () => {
    await fs.mkdir(session.directory, { recursive: true });
    const handle = await fs.open(metricsPath, "a+", 0o600);
    try {
      const { size } = await handle.stat();
      const last = Buffer.alloc(1);
      if (size > 0) await handle.read(last, 0, 1, size - 1);
      const separator = size > 0 && last[0] !== 0x0a ? "\n" : "";
      await handle.appendFile(`${separator}${encodeDiagnostics(payload)}\n`);
    } finally {
      await handle.close();
    }
    return metricsPath;
  });
}

const evidenceMembers = {
  app_queue_filename: "app_to_wallet.queue",
  wallet_queue_filename: "wallet_to_app.queue",
  metrics_filename: "metrics.ndjson",
};

async function existingFile(directory, name) {
  try {
    const stat = await fs.lstat(path.join(directory, name));
    if (!stat.isFile()) throw new TypeError(`expected a regular file for ${name}`);
    return true;
  } catch (error) {
    if (error.code === "ENOENT") return false;
    throw error;
  }
}

async function checkDestination(target, id, files) {
  if (await existingFile(target, "state.json")) {
    throw new Error("cannot export evidence over a live Connect queue");
  }
  let previous;
  if (await existingFile(target, "manifest.json")) {
    previous = parseStrictLosslessJson(
      await fs.readFile(path.join(target, "manifest.json"), "utf8"),
      "Connect queue manifest",
      { floatingPointPaths: [["snapshot", "warning_watermark"], ["snapshot", "drop_watermark"]] },
    );
    if (previous?.schema_version !== SCHEMA_VERSION || previous.session_id_base64 !== id) {
      throw new Error("evidence destination does not belong to this Connect session");
    }
    checkSnapshot(previous.snapshot, id);
    checkInteger(previous.created_at_ms, "created_at_ms");
    if (!previous.files || typeof previous.files !== "object" || Array.isArray(previous.files)) {
      throw new Error("invalid Connect queue evidence file list");
    }
  }
  const existing = [];
  if (previous) existing.push("manifest.json");
  for (const [key, name] of Object.entries(evidenceMembers)) {
    if (await existingFile(target, name)) {
      if (previous?.files[key] !== name || files[key] !== name) {
        throw new Error(`refusing stale or unrelated evidence file ${name}`);
      }
      existing.push(name);
    }
  }
  return existing;
}

// Finish every copy before replacing any part of a previous export. Publish
// the manifest last, and restore prior files if a rename fails.
async function publishEvidence(session, target, manifest) {
  const existing = await checkDestination(target, session.id, manifest.files);
  const stage = await fs.mkdtemp(path.join(target, ".connect-"));
  const members = Object.values(manifest.files);
  const moved = [];
  const published = [];
  try {
    for (const name of members) {
      await fs.copyFile(path.join(session.directory, name), path.join(stage, name));
    }
    await fs.writeFile(path.join(stage, "manifest.json"), encodeDiagnostics(manifest, 2));
    for (const name of existing) {
      await fs.rename(path.join(target, name), path.join(stage, `previous-${name}`));
      moved.push(name);
    }
    for (const name of [...members, "manifest.json"]) {
      await fs.rename(path.join(stage, name), path.join(target, name));
      published.push(name);
    }
  } catch (error) {
    // Keep the backup directory if restoration itself cannot complete.
    for (const name of published.reverse()) await fs.unlink(path.join(target, name));
    for (const name of moved.reverse()) {
      await fs.rename(path.join(stage, `previous-${name}`), path.join(target, name));
    }
    await fs.rm(stage, { recursive: true, force: true });
    throw error;
  }
  await fs.rm(stage, { recursive: true, force: true });
}

export async function exportConnectQueueEvidence(sid, targetDir, options = {}) {
  const session = sessionPaths(sid, options);
  const destination = path.resolve(targetDir);
  return serializeWrite(session.id, async () => {
    const snapshot = await loadSnapshot(session.statePath, session.id, options);
    await fs.mkdir(destination, { recursive: true });
    const target = await fs.realpath(destination);
    const live = await fs.realpath(session.directory).catch((error) => {
      if (error.code === "ENOENT") return undefined;
      throw error;
    });
    if (target === live) throw new Error("cannot export evidence over a live Connect queue");
    return serializeWrite(`export:${target}`, async () => {
      const files = {};
      for (const [key, name] of Object.entries(evidenceMembers)) {
        if (await existingFile(session.directory, name)) files[key] = name;
      }
      const manifest = {
        schema_version: SCHEMA_VERSION,
        session_id_base64: session.id,
        created_at_ms: Date.now(),
        snapshot,
        files,
      };
      await publishEvidence(session, target, manifest);
      return { manifest, targetDir };
    });
  });
}
