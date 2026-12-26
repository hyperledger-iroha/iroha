const CATEGORY = Object.freeze({
  TRANSPORT: "transport",
  CODEC: "codec",
  AUTHORIZATION: "authorization",
  TIMEOUT: "timeout",
  QUEUE_OVERFLOW: "queueOverflow",
  INTERNAL: "internal",
});

const DEFAULT_CODE = "unknown_error";
const TRANSPORT_CODES = new Set([
  "aborted",
  "ECONNREFUSED",
  "ECONNABORTED",
  "EPIPE",
  "ENETUNREACH",
  "EHOSTUNREACH",
  "ENOTFOUND",
  "UND_ERR_CONNECT_TIMEOUT",
  "UND_ERR_HEADERS_TIMEOUT",
]);
const TIMEOUT_CODES = new Set([
  "ETIMEDOUT",
  "ETIME",
  "ESOCKETTIMEDOUT",
  "UND_ERR_BODY_TIMEOUT",
]);
const TLS_CODES = new Set([
  "ERR_TLS_CERT_ALTNAME_INVALID",
  "ERR_TLS_CERT_SIGNATURE_ALGORITHM_UNSUPPORTED",
  "ERR_TLS_CERT_REQUIRED",
  "ERR_TLS_CERT_VALIDATION",
  "ERR_TLS_DH_PARAM_SIZE",
  "ERR_TLS_HANDSHAKE_TIMEOUT",
  "ERR_TLS_RENEGOTIATION_FAILED",
  "ERR_TLS_CERTIFICATE_REQUIRED",
  "ERR_TLS_CERTIFICATE_UNKNOWN",
  "ERR_TLS_INVALID_PROTOCOL_VERSION",
  "ERR_TLS_PROTOCOL_VERSION_CONFLICT",
  "ERR_SSL_PROTOCOL_ERROR",
  "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
  "CERT_SIGNATURE_FAILURE",
  "CERT_NOT_YET_VALID",
  "CERT_HAS_EXPIRED",
  "DEPTH_ZERO_SELF_SIGNED_CERT",
]);

const HTTP_AUTH_STATUS = new Set([401, 403, 407]);
const HTTP_TIMEOUT_STATUS = 408;
const HTTP_RATE_LIMIT_STATUS = 429;

function normalizeFatal(value) {
  return value === true;
}

function normalizeHttpStatus(value) {
  if (value === undefined || value === null) {
    return undefined;
  }
  const num = Number(value);
  // eslint-disable-next-line no-restricted-globals
  return Number.isFinite(num) ? num : undefined;
}

function formatUnderlying(input) {
  if (typeof input === "string") {
    return input;
  }
  if (input && typeof input === "object") {
    if (typeof input.stack === "string" && input.stack.trim().length > 0) {
      return input.stack;
    }
    if (typeof input.message === "string" && input.message.trim().length > 0) {
      return input.message;
    }
    if (typeof input.code === "string") {
      return input.code;
    }
  }
  if (input === undefined || input === null) {
    return undefined;
  }
  try {
    return JSON.stringify(input);
  } catch {
    return String(input);
  }
}

export class ConnectError extends Error {
  constructor({
    category,
    code,
    message,
    fatal = false,
    httpStatus,
    underlying,
    cause,
  }) {
    super(message ?? code ?? DEFAULT_CODE);
    this.name = "ConnectError";
    this.category = category ?? CATEGORY.INTERNAL;
    this.code = code ?? DEFAULT_CODE;
    this.fatal = normalizeFatal(fatal);
    this.httpStatus = normalizeHttpStatus(httpStatus);
    this.underlying = underlying ?? formatUnderlying(cause);
    if (cause !== undefined) {
      this.cause = cause;
    }
  }

  telemetryAttributes(options = {}) {
    const fatal =
      options.fatal !== undefined ? normalizeFatal(options.fatal) : this.fatal;
    const httpStatus =
      normalizeHttpStatus(options.httpStatus) ?? this.httpStatus;
    const underlying = options.underlying ?? this.underlying;
    const attrs = {
      category: this.category,
      code: this.code,
      fatal: String(fatal),
    };
    if (httpStatus !== undefined) {
      attrs.http_status = String(httpStatus);
    }
    if (underlying) {
      attrs.underlying = underlying;
    }
    return attrs;
  }
}

export const ConnectErrorCategory = CATEGORY;

export class ConnectQueueError extends Error {
  static KIND = Object.freeze({
    OVERFLOW: "overflow",
    EXPIRED: "expired",
  });

  constructor(kind, { limit, ttlMs } = {}) {
    const message =
      kind === ConnectQueueError.KIND.EXPIRED
        ? "Connect queue entry expired before transmission"
        : "Connect queue overflow";
    super(message);
    this.name = "ConnectQueueError";
    this.kind = kind ?? ConnectQueueError.KIND.OVERFLOW;
    this.limit = typeof limit === "number" ? limit : undefined;
    this.ttlMs = typeof ttlMs === "number" ? ttlMs : undefined;
  }

  static overflow(limit) {
    return new ConnectQueueError(ConnectQueueError.KIND.OVERFLOW, { limit });
  }

  static expired(ttlMs) {
    return new ConnectQueueError(ConnectQueueError.KIND.EXPIRED, { ttlMs });
  }

  toConnectError() {
    const expired = this.kind === ConnectQueueError.KIND.EXPIRED;
    const key = expired ? "ttlMs" : "limit";
    const value = this[key];
    return new ConnectError({
      category: expired ? CATEGORY.TIMEOUT : CATEGORY.QUEUE_OVERFLOW,
      code: expired ? "queue.expired" : "queue.overflow",
      message: this.message,
      underlying: value === undefined ? undefined : `${key}=${value}`,
      cause: this,
    });
  }
}

function httpErrorDetails({ status, statusText }) {
  const message = typeof statusText === "string" ? statusText : `HTTP ${status}`;
  let category = CATEGORY.TRANSPORT;
  let code = "http.other";
  if (status === HTTP_TIMEOUT_STATUS) {
    category = CATEGORY.TIMEOUT;
    code = "http.timeout";
  } else if (status === HTTP_RATE_LIMIT_STATUS) {
    code = "http.rate_limited";
  } else if (HTTP_AUTH_STATUS.has(status)) {
    category = CATEGORY.AUTHORIZATION;
    code = "http.forbidden";
  } else if (status >= 500) {
    code = "http.server_error";
  } else if (status >= 400) {
    code = "http.client_error";
  }
  return { category, code, message, httpStatus: status };
}

function lowercase(value) {
  return typeof value === "string" ? value.toLowerCase() : "";
}

function mapErrorDetails(error) {
  // Prefer the HTTP response over lower-level symptoms such as socket timeouts.
  const isObject = error !== null && typeof error === "object";
  if (isObject) {
    if (typeof error.status === "number") return httpErrorDetails(error);
    const response = error.response;
    if (typeof response?.status === "number") return httpErrorDetails(response);
  }

  const code = error?.code;
  const name = error?.name;
  const normalizedName = lowercase(name);
  const message = error?.message;
  const text = lowercase(message);
  if (isObject && (TLS_CODES.has(code) || normalizedName.includes("security") || text.includes("certificate"))) {
    return { category: CATEGORY.AUTHORIZATION, code: "network.tls_failure", message };
  }
  if (normalizedName.includes("timeout") || TIMEOUT_CODES.has(code)) {
    return { category: CATEGORY.TIMEOUT, code: "network.timeout", message };
  }
  if (code === "ECONNRESET") {
    return { category: CATEGORY.TRANSPORT, code: "client.closed", message };
  }
  if (TRANSPORT_CODES.has(code)) {
    return { category: CATEGORY.TRANSPORT, code: "network.socket_failure", message };
  }
  if (name === "AbortError") {
    return {
      category: CATEGORY.TRANSPORT,
      code: "client.aborted",
      message: message ?? "The connection was aborted",
    };
  }
  if (text.includes("websocket")) {
    return { category: CATEGORY.TRANSPORT, code: "network.websocket_failure", message };
  }
  if (error instanceof SyntaxError) {
    return { category: CATEGORY.CODEC, code: "codec.syntax_error", message };
  }
  if (normalizedName.includes("decode")) {
    return { category: CATEGORY.CODEC, code: "codec.decode_failure", message };
  }
  return {
    category: CATEGORY.INTERNAL,
    code: DEFAULT_CODE,
    message: typeof message === "string" ? message : "Unknown Connect error",
  };
}

export function connectErrorFrom(error, options = {}) {
  if (error instanceof ConnectError) {
    return error;
  }
  if (error && typeof error.toConnectError === "function") {
    const converted = error.toConnectError();
    if (converted instanceof ConnectError) {
      return converted;
    }
  }
  const details = mapErrorDetails(error);
  return new ConnectError({
    ...details,
    fatal: options.fatal,
    httpStatus: normalizeHttpStatus(options.httpStatus) ?? details.httpStatus,
    underlying: formatUnderlying(error),
    cause: error instanceof Error ? error : undefined,
  });
}
