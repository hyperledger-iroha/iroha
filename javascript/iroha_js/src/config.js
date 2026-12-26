import { normalizeAccountId } from "./normalizers.js";

const DEFAULT_TORII_CLIENT_CONFIG = Object.freeze({
  timeoutMs: 30_000,
  maxRetries: 3,
  backoffInitialMs: 500,
  backoffMultiplier: 2,
  maxBackoffMs: 5_000,
  retryStatuses: Object.freeze([429, 502, 503, 504]),
  retryMethods: Object.freeze(["GET", "HEAD", "OPTIONS"]),
  defaultHeaders: Object.freeze({ Accept: "application/json" }),
  authToken: null,
  apiToken: null,
  retryTelemetryHook: null,
  insecureTransportTelemetryHook: null,
});

const DEFAULT_RETRY_PROFILE_PIPELINE = Object.freeze({
  maxRetries: 5,
  backoffInitialMs: 250,
  backoffMultiplier: 1.8,
  maxBackoffMs: 8_000,
  retryStatuses: Object.freeze([408, 425, 429, 500, 502, 503, 504]),
  retryMethods: Object.freeze(["GET", "POST", "HEAD"]),
});

const DEFAULT_RETRY_PROFILE_STREAMING = Object.freeze({
  maxRetries: 6,
  backoffInitialMs: 500,
  backoffMultiplier: 1.5,
  maxBackoffMs: 12_000,
  retryStatuses: Object.freeze([408, 425, 429, 500, 502, 503, 504]),
  retryMethods: Object.freeze(["GET"]),
});

const ENV_KEYS = Object.freeze({
  timeoutMs: "IROHA_TORII_TIMEOUT_MS",
  maxRetries: "IROHA_TORII_MAX_RETRIES",
  backoffInitialMs: "IROHA_TORII_BACKOFF_INITIAL_MS",
  backoffMultiplier: "IROHA_TORII_BACKOFF_MULTIPLIER",
  maxBackoffMs: "IROHA_TORII_MAX_BACKOFF_MS",
  retryStatuses: "IROHA_TORII_RETRY_STATUSES",
  retryMethods: "IROHA_TORII_RETRY_METHODS",
  apiToken: "IROHA_TORII_API_TOKEN",
  authToken: "IROHA_TORII_AUTH_TOKEN",
});

function coerceNumber(value, name) {
  if (value === null || value === undefined || value === "") {
    return null;
  }
  const coerced = Number(value);
  if (!Number.isFinite(coerced)) {
    throw new TypeError(`${name} must be a finite number`);
  }
  return coerced;
}

function coerceNonNegativeInt(value, name) {
  const number = coerceNumber(value, name);
  if (number === null) {
    return null;
  }
  if (!Number.isInteger(number)) {
    throw new TypeError(`${name} must be an integer`);
  }
  if (!Number.isSafeInteger(number)) {
    throw new RangeError(`${name} must be a safe integer`);
  }
  if (number < 0) {
    throw new TypeError(`${name} must be non-negative`);
  }
  return number;
}

function parseList(value, transform) {
  if (value === null || value === undefined) {
    return [];
  }
  if (typeof value === "string") {
    if (value.trim().length === 0) {
      return [];
    }
    return value
      .split(",")
      .map((entry) => transform(entry.trim()))
      .filter((entry) => entry !== null && entry !== undefined);
  }
  if (Array.isArray(value)) {
    return value.map(transform);
  }
  if (typeof value[Symbol.iterator] === "function") {
    const result = [];
    for (const entry of value) {
      const transformed = transform(entry);
      if (transformed !== null && transformed !== undefined) {
        result.push(transformed);
      }
    }
    return result;
  }
  return [transform(value)];
}

function normalizeHeaders(headers) {
  const normalized = {};
  if (headers && typeof headers === "object") {
    for (const [key, value] of Object.entries(headers)) {
      if (typeof value === "undefined" || value === null) {
        continue;
      }
      normalized[String(key)] = String(value);
    }
  }
  if (!Object.keys(normalized).some((key) => key.toLowerCase() === "accept")) {
    normalized.Accept = "application/json";
  }
  return normalized;
}

function extractToriiClientSource(config) {
  if (!config || typeof config !== "object") {
    return {};
  }
  if (config.toriiClient && typeof config.toriiClient === "object") {
    return config.toriiClient;
  }
  return config;
}

function pickApiToken(config) {
  if (!config || typeof config !== "object") {
    return null;
  }
  const torii = config.torii;
  if (!torii || typeof torii !== "object") {
    return null;
  }
  const tokens = torii.apiTokens;
  if (Array.isArray(tokens) && tokens.length === 1) {
    return String(tokens[0]);
  }
  return null;
}

const RETRY_FIELDS = [
  "maxRetries",
  "backoffInitialMs",
  "backoffMultiplier",
  "maxBackoffMs",
  "retryStatuses",
  "retryMethods",
];
const CLIENT_RETRY_FIELDS = ["timeoutMs", ...RETRY_FIELDS];

function applyRetryOption(target, key, value, { profile = false, label = key } = {}) {
  if (value === undefined) return;
  const name = profile ? `retryProfiles.${key}` : label;
  if (key === "retryStatuses") {
    target.retryStatuses = new Set(parseList(value, (entry) => coerceNonNegativeInt(entry, name)));
  } else if (key === "retryMethods") {
    target.retryMethods = new Set(
      parseList(value, (entry) => (entry ? String(entry).toUpperCase() : null)),
    );
  } else if (key === "backoffMultiplier") {
    const multiplier = coerceNumber(value, name);
    if (multiplier === null) return;
    if (multiplier < 1) {
      // Profiles keep the inherited multiplier. Client settings reject it.
      if (profile) return;
      throw new RangeError(`${name} must be at least 1`);
    }
    target.backoffMultiplier = multiplier;
  } else {
    target[key] = coerceNonNegativeInt(value, name) ?? target[key];
  }
}

function buildRetryProfile(base, ...patches) {
  const profile = {
    maxRetries: base.maxRetries,
    backoffInitialMs: base.backoffInitialMs,
    backoffMultiplier: base.backoffMultiplier,
    maxBackoffMs: base.maxBackoffMs,
    retryStatuses: new Set(base.retryStatuses),
    retryMethods: new Set([...base.retryMethods].map((method) => method.toUpperCase())),
  };
  for (const patch of patches) {
    if (!patch) continue;
    for (const key of RETRY_FIELDS) {
      applyRetryOption(profile, key, patch[key], { profile: true });
    }
  }
  return profile;
}

/**
 * Resolve Torii client configuration by merging defaults, an optional
 * environment fallback, a config object, and explicit options. Environment
 * values are opt-in and never override config or explicit options.
 * @param {{
 *   config?: Record<string, unknown>;
 *   env?: Record<string, string | undefined>;
 *   overrides?: Record<string, unknown>;
 * }} [input]
 * @returns {{
 *   timeoutMs: number;
 *   maxRetries: number;
 *   backoffInitialMs: number;
 *   backoffMultiplier: number;
 *   maxBackoffMs: number;
 *   retryStatuses: Set<number>;
 *   retryMethods: Set<string>;
 *   defaultHeaders: Record<string, string>;
 *   authToken: string | null;
 *   apiToken: string | null;
 *   retryProfiles: Record<string, {
 *     maxRetries: number;
 *     backoffInitialMs: number;
 *     backoffMultiplier: number;
 *     maxBackoffMs: number;
 *     retryStatuses: Set<number>;
 *     retryMethods: Set<string>;
 *   }>;
 * }}
 */
export function resolveToriiClientConfig(input = {}) {
  const { config, env = {}, overrides = {} } = input;
  const result = {
    ...DEFAULT_TORII_CLIENT_CONFIG,
    ...buildRetryProfile(DEFAULT_TORII_CLIENT_CONFIG),
    defaultHeaders: { ...DEFAULT_TORII_CLIENT_CONFIG.defaultHeaders },
    apiToken: pickApiToken(config),
  };

  const sources = [extractToriiClientSource(config), overrides];
  const hasSourceOption = (name) =>
    sources.some(
      (source) =>
        source &&
        typeof source === "object" &&
        Object.prototype.hasOwnProperty.call(source, name),
    );
  const profileOverrides = new Map();

  const collectProfileOverrides = (container) => {
    const rawProfiles = container.retryProfiles;
    if (!rawProfiles || typeof rawProfiles !== "object") {
      return;
    }
    for (const [profileName, patch] of Object.entries(rawProfiles)) {
      if (!profileName || !patch || typeof patch !== "object") {
        continue;
      }
      const previous = profileOverrides.get(profileName) ?? {};
      profileOverrides.set(profileName, { ...previous, ...patch });
    }
  };

  for (const source of sources) {
    if (!source || typeof source !== "object") {
      continue;
    }
    for (const removedOption of ["transactionStatusScope", "statusEndpoints"]) {
      if (Object.prototype.hasOwnProperty.call(source, removedOption)) {
        throw new TypeError(`${removedOption} is no longer supported`);
      }
    }
    collectProfileOverrides(source);
    for (const key of CLIENT_RETRY_FIELDS) {
      applyRetryOption(result, key, source[key]);
    }
    if (source.defaultHeaders) {
      result.defaultHeaders = normalizeHeaders(source.defaultHeaders);
    }
    if (source.authToken) {
      result.authToken = String(source.authToken);
    }
    if (source.apiToken) {
      result.apiToken = String(source.apiToken);
    }
    if (typeof source.retryTelemetryHook === "function") {
      result.retryTelemetryHook = source.retryTelemetryHook;
    }
    if (typeof source.insecureTransportTelemetryHook === "function") {
      result.insecureTransportTelemetryHook = source.insecureTransportTelemetryHook;
    }
  }

  for (const key of CLIENT_RETRY_FIELDS) {
    const label = ENV_KEYS[key];
    if (!hasSourceOption(key) && label in env && env[label]) {
      applyRetryOption(result, key, env[label], { label });
    }
  }
  if (
    !hasSourceOption("apiToken") &&
    pickApiToken(config) === null &&
    ENV_KEYS.apiToken in env &&
    env[ENV_KEYS.apiToken]
  ) {
    result.apiToken = env[ENV_KEYS.apiToken] || null;
  }
  if (!hasSourceOption("authToken") && ENV_KEYS.authToken in env && env[ENV_KEYS.authToken]) {
    result.authToken = env[ENV_KEYS.authToken] || null;
  }
  const resolvedProfiles = Object.create(null);
  const base = buildRetryProfile(result, profileOverrides.get("default"));
  resolvedProfiles.default = base;
  resolvedProfiles.pipeline = buildRetryProfile(
    base, DEFAULT_RETRY_PROFILE_PIPELINE, profileOverrides.get("pipeline"),
  );
  resolvedProfiles.streaming = buildRetryProfile(
    base, DEFAULT_RETRY_PROFILE_STREAMING, profileOverrides.get("streaming"),
  );
  for (const [name, patch] of profileOverrides) {
    if (!(name in resolvedProfiles)) {
      resolvedProfiles[name] = buildRetryProfile(base, patch);
    }
  }
  result.retryProfiles = resolvedProfiles;

  return result;
}

export {
  DEFAULT_TORII_CLIENT_CONFIG,
  DEFAULT_RETRY_PROFILE_PIPELINE,
  DEFAULT_RETRY_PROFILE_STREAMING,
};

/**
 * Extract feature configuration snapshots (ISO bridge and Connect)
 * from an `iroha_config`-like object.
 * @param {{ config?: Record<string, unknown> } & Record<string, unknown>} [input]
 * @returns {{
 *   isoBridge: {
 *     enabled: boolean;
 *     dedupeTtlSecs: number;
 *     defaultProfile: string | null;
 *     profiles: Array<Record<string, unknown>>;
 *     storeDir: string | null;
 *     embeddedSignaturePolicy: string | null;
 *     signer: { accountId: string; privateKey?: string | null } | null;
 *     accountAliases: Array<{ iban: string; accountId: string }>;
 *     currencyAssets: Array<{ currency: string; assetDefinition: string; maxAmount: string }>;
 *   } | null;
 *   connect: {
 *     enabled: boolean;
 *     wsMaxSessions: number;
 *     wsPerIpMaxSessions: number;
 *     wsRatePerIpPerMin: number;
 *     sessionTtlMs: number;
 *     frameMaxBytes: number;
 *     sessionBufferMaxBytes: number;
 *     dedupeTtlMs: number;
 *     dedupeCap: number;
 *     relayEnabled: boolean;
 *     relayStrategy: string;
 *     p2pTtlHops: number;
 *   } | null;
 * }}
 */
export function extractToriiFeatureConfig(input = {}) {
  const sourceRoot = getObject(input.config) ?? getObject(input);
  const toriiSource = getObject(sourceRoot?.torii);
  const connectSource = getObject(sourceRoot?.connect);
  return {
    isoBridge: normalizeIsoBridgeConfig(
      getObject(toriiSource?.iso_bridge),
    ),
    connect: normalizeConnectConfig(connectSource),
  };
}

/**
 * Extract confidential gas schedule from an `iroha_config`-like object.
 * @param {{ config?: Record<string, unknown> } & Record<string, unknown>} [input]
 * @returns {{
 *   proofBase: number;
 *   perPublicInput: number;
 *   perProofByte: number;
 *   perNullifier: number;
 *   perCommitment: number;
 * } | null}
 */
export function extractConfidentialGasConfig(input = {}) {
  const sourceRoot = getObject(input.config) ?? getObject(input);
  const confidential = getObject(sourceRoot?.confidential);
  const gas = getObject(confidential?.gas) ?? getObject(sourceRoot?.confidential_gas);
  if (!gas) return null;

  const read = (key) => coerceNumber(gas[key], `confidential.gas.${key}`);
  const schedule = {
    proofBase: read("proof_base"),
    perPublicInput: read("per_public_input"),
    perProofByte: read("per_proof_byte"),
    perNullifier: read("per_nullifier"),
    perCommitment: read("per_commitment"),
  };
  return Object.values(schedule).includes(null) ? null : schedule;
}

function normalizeIsoBridgeConfig(section) {
  if (!section) {
    return null;
  }
  const accountAliases = Array.isArray(section.account_aliases)
    ? section.account_aliases
        .map((entry, index) => {
          const obj = getObject(entry);
          if (!obj) {
            return null;
          }
          const iban = requireString(obj.iban);
          const accountIdRaw = requireString(obj.account_id);
          if (!iban || !accountIdRaw) {
            return null;
          }
          return {
            iban,
            accountId: normalizeAccountId(
              accountIdRaw,
              `isoBridge.accountAliases[${index}].accountId`,
            ),
          };
        })
        .filter(Boolean)
    : [];
  const currencyAssets = Array.isArray(section.currency_assets)
    ? section.currency_assets
        .map((entry) => {
          const obj = getObject(entry);
          if (!obj) {
            return null;
          }
          const currency = requireString(obj.currency);
          const assetDefinition = requireString(obj.asset_definition);
          const maxAmount = requireString(obj.max_amount);
          if (!currency || !assetDefinition || !maxAmount) {
            return null;
          }
          return { currency, assetDefinition, maxAmount };
        })
        .filter(Boolean)
    : [];
  return {
    enabled: Boolean(section.enabled),
    dedupeTtlSecs: coerceNumber(section.dedupe_ttl_secs, "IsoBridge.dedupe_ttl_secs") ?? 0,
    defaultProfile: requireString(section.default_profile),
    profiles: Array.isArray(section.profiles)
      ? section.profiles.filter((entry) => getObject(entry)).map((entry) => ({ ...entry }))
      : [],
    storeDir: requireString(section.store_dir),
    embeddedSignaturePolicy: requireString(section.embedded_signature_policy),
    signer: normalizeIsoBridgeSigner(section.signer),
    accountAliases,
    currencyAssets,
  };
}

function normalizeIsoBridgeSigner(raw) {
  const signer = getObject(raw);
  if (!signer) {
    return null;
  }
  const accountIdSource = signer.account_id;
  if (!accountIdSource) {
    return null;
  }
  const accountId = normalizeAccountId(
    requireString(accountIdSource, "isoBridge.signer.accountId"),
    "isoBridge.signer.accountId",
  );
  const snapshot = { accountId };
  if (signer.private_key) {
    snapshot.privateKey = String(signer.private_key);
  }
  return snapshot;
}

function normalizeConnectConfig(section) {
  if (!section) {
    return null;
  }
  const read = (key) => coerceNumber(section[key], `connect.${key}`) ?? 0;
  return {
    enabled: Boolean(section.enabled),
    wsMaxSessions: read("ws_max_sessions"),
    wsPerIpMaxSessions: read("ws_per_ip_max_sessions"),
    wsRatePerIpPerMin: read("ws_rate_per_ip_per_min"),
    sessionTtlMs: read("session_ttl_ms"),
    frameMaxBytes: read("frame_max_bytes"),
    sessionBufferMaxBytes: read("session_buffer_max_bytes"),
    pingIntervalMs: read("ping_interval_ms"),
    pingMissTolerance: read("ping_miss_tolerance"),
    pingMinIntervalMs: read("ping_min_interval_ms"),
    dedupeTtlMs: read("dedupe_ttl_ms"),
    dedupeCap: read("dedupe_cap"),
    relayEnabled: Boolean(section.relay_enabled),
    relayStrategy: String(section.relay_strategy ?? ""),
    p2pTtlHops: read("p2p_ttl_hops"),
  };
}

function getObject(value) {
  if (!value || typeof value !== "object") {
    return null;
  }
  return value;
}

function requireString(value, _name) {
  if (value === null || value === undefined) {
    return null;
  }
  const trimmed = String(value).trim();
  if (!trimmed) {
    return null;
  }
  return trimmed;
}
