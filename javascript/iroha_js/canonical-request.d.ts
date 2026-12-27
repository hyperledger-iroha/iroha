import type { Buffer } from "buffer";

/** Exact immutable genesis-header hash used as the canonical request domain. */
export class NetworkId {
  private constructor();
  static readonly BYTE_LENGTH: 32;
  static parse(literal: string): NetworkId;
  static fromBytes(value: ArrayBuffer | ArrayBufferView): NetworkId;
  readonly literal: string;
  toBytes(): Uint8Array;
  equals(other: unknown): other is NetworkId;
  toString(): string;
  toJSON(): string;
}

export type CanonicalRequestBytes = Buffer | ArrayBuffer | ArrayBufferView;

/** Maximum UTF-8 bytes in a canonical V1 account identity or alias. */
export const CANONICAL_REQUEST_MAX_ACCOUNT_LITERAL_BYTES_V1: 36864;
/** Maximum decoded non-empty form pairs in a canonical V1 request. */
export const CANONICAL_REQUEST_MAX_QUERY_PAIRS_V1: 64;
/** Maximum UTF-8 bytes in the raw canonical V1 query. */
export const CANONICAL_REQUEST_MAX_RAW_QUERY_BYTES_V1: 65536;
/** Maximum UTF-8 bytes in the canonical V1 HTTP method token. */
export const CANONICAL_REQUEST_MAX_METHOD_BYTES_V1: 32;
/** Maximum UTF-8 bytes in the canonical V1 percent-encoded path. */
export const CANONICAL_REQUEST_MAX_PATH_BYTES_V1: 65536;
/** Maximum detached-signature bytes accepted by canonical V1 auth. */
export const CANONICAL_REQUEST_MAX_SIGNATURE_BYTES_V1: 4627;
/** Maximum decoded bytes in a forwarded canonical V1 witness. */
export const CANONICAL_REQUEST_MAX_WITNESS_BYTES_V1: 786432;

export interface CanonicalRequestMessageInput {
  method: string;
  path: string;
  query?: string | URLSearchParams;
  body?: CanonicalRequestBytes | string;
}

export interface CanonicalRequestSignatureMessageInput
  extends CanonicalRequestMessageInput {
  /** Exact genesis-derived network identity included in the signed preimage. */
  networkId: NetworkId;
  /** Non-negative JavaScript safe integer rendered as exact unsigned decimal. */
  timestampMs: number;
  nonce: string;
}

export interface CanonicalRequestHeadersInput
  extends CanonicalRequestMessageInput {
  /** Exact canonical I105 account or structurally bounded ASCII alias header. */
  accountId: string;
  /** Exact genesis-derived network domain for every authenticated route. */
  networkId: NetworkId;
  /** Caller query prepared with WHATWG URL wire encoding before signing. */
  query?: string | URLSearchParams;
  privateKey: CanonicalRequestBytes;
  /**
   * Also send `X-Iroha-Public-Key`, the unsigned name of the signing key.
   * Set to true for Torii single-key authentication. Defaults to false here.
   * The higher-level `buildCanonicalJsonRequest` always sends the key.
   */
  includePublicKeyHeader?: boolean;
  /** Non-negative JavaScript safe integer rendered as exact unsigned decimal. */
  timestampMs?: number;
  nonce?: string;
}

export interface CanonicalRequestHeaders {
  "X-Iroha-Account": string;
  "X-Iroha-Signature": string;
  "X-Iroha-Timestamp-Ms": string;
  "X-Iroha-Nonce": string;
  /** Strict padded base64 of the canonical signing key; present only when requested. */
  "X-Iroha-Public-Key"?: string;
}

export interface CanonicalJsonRequestSignerInput {
  message: Buffer;
  messageBase64: string;
  networkId: NetworkId;
  method: string;
  path: string;
  query?: string | URLSearchParams;
  body: string;
  /** Non-negative JavaScript safe integer rendered as exact unsigned decimal. */
  timestampMs: number;
  nonce: string;
}

export type CanonicalJsonRequestSignature =
  | Buffer
  | Uint8Array
  | ArrayBuffer
  | ArrayBufferView
  | string;

export interface CanonicalJsonRequestInput {
  /** Native-inspected browser identity; requires its exact baseUrl and networkId. */
  nativeIdentity?: import("./index.js").NativeAccountIdentity;
  /** Exact canonical I105 account or structurally bounded ASCII alias header. */
  accountId: string;
  /** Exact genesis-derived network domain for the signed request. */
  networkId: NetworkId;
  method?: string;
  path: string;
  baseUrl?: string;
  query?: string | URLSearchParams;
  body?: unknown;
  /** Exact pre-serialized JSON original; cannot be combined with body. */
  bodyText?: string;
  headers?:
    | Headers
    | ReadonlyArray<readonly [string, string]>
    | Record<string, string>;
  privateKey?: CanonicalRequestBytes;
  sign?: (
    input: CanonicalJsonRequestSignerInput,
  ) => CanonicalJsonRequestSignature | Promise<CanonicalJsonRequestSignature>;
  /**
   * Canonical signing key bytes (1 to 8,258 bytes) sent as padded standard
   * base64 in `X-Iroha-Public-Key`. Required with `sign`. When using
   * `privateKey`, the helper derives the key and checks any supplied value.
   */
  publicKey?: CanonicalRequestBytes;
  /** Non-negative JavaScript safe integer rendered as exact unsigned decimal. */
  timestampMs?: number;
  nonce?: string;
}

export interface CanonicalJsonRequest {
  method: string;
  headers: Record<string, string>;
  body: string;
}

export function canonicalQueryString(
  query?: string | URLSearchParams | null,
): string;

export function canonicalRequestMessage(
  params: CanonicalRequestMessageInput,
): Buffer;

export function canonicalRequestSignatureMessage(
  params: CanonicalRequestSignatureMessageInput,
): Buffer;

export function buildCanonicalRequestHeaders(
  params: CanonicalRequestHeadersInput,
): CanonicalRequestHeaders;

export function buildCanonicalJsonRequest(
  params: CanonicalJsonRequestInput,
): Promise<CanonicalJsonRequest>;

/** Per-attempt server admission, transport and response allowance for canonical reads. */
export const CANONICAL_READ_ATTEMPT_TIMEOUT_MS: 45000;
/** Total caller-visible allowance across canonical read attempts and backoff. */
export const CANONICAL_READ_TOTAL_TIMEOUT_MS: 100000;

export interface CanonicalReadAttempt {
  /** Forward to transport; includes the caller's cancellation and the read deadline. */
  signal?: AbortSignal;
  /** Forward to transport; absent for a mutation or an unknown route. */
  timeoutMs?: number;
}

export interface CanonicalReadRetryOptions<T> {
  method: string;
  /** Exact root-relative Torii target, optionally including its query. */
  path: string;
  signal?: AbortSignal;
  /** Build and sign afresh; forward context signal/timeout to the transport. */
  operation: (attempt: number, context: CanonicalReadAttempt) => T | Promise<T>;
}

/**
 * Retry allowlisted Torii reads on typed HTTP 429 capacity/rate failures only.
 * Attempts are zero-based, with at most three retries in a 100-second total budget.
 * Each attempt has 45 seconds; another starts only when that full allowance fits.
 * Errors expose status/code and may carry retryAfter (HTTP header text),
 * retryAfterSeconds, or details.retry_after_seconds. Unknown routes, writes,
 * authentication and transport failures run once. Exhaustion rethrows the
 * original failure; Retry-After beyond the remaining window is not shortened.
 */
export function withCanonicalReadRetry<T>(
  options: CanonicalReadRetryOptions<T>,
): Promise<T>;
