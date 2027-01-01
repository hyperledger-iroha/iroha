import type { CanonicalJsonRequestSignerInput } from "./canonical-request.js";
import { NetworkId } from "./index.js";
import type { NativeAccountIdentity } from "./index.js";

export { NetworkId };
export {
  ConnectDirection,
  ConnectJournalError,
  ConnectJournalRecord,
  ConnectQueueJournal,
  type ConnectJournalRecordInit,
  type ConnectQueueJournalAppendOptions,
  type ConnectQueueJournalOptions,
  type ConnectQueueJournalReadOptions,
} from "./index.js";

/** Wallet policy domain for exact Torii canonical-request message bytes. */
export const TORII_CANONICAL_REQUEST_DOMAIN_TAG: "iroha:torii:canonical-request:v1";

/** Purpose codes of the off-chain signing envelope (`specs/account_signing_keys.md`). */
export const OffchainSignaturePurposeV1: Readonly<{
  CONNECT_RAW: 1;
  TORII_CANONICAL_REQUEST: 2;
}>;

/** An account's off-chain signing key, read from Torii committed state. */
export interface AccountSigningKey {
  readonly publicKey: Uint8Array;
  readonly generation: number;
}

/** The JSON body of Torii `GET /v1/accounts/{account_id}/signing-key`, or decoded bytes. */
export type AccountSigningKeyInput =
  | { public_key: string; generation: number }
  | { publicKey: Uint8Array; generation: number };

export interface OffchainSigningMessageInput {
  purpose: 1 | 2;
  networkId: NetworkId;
  /** I105 account literal, parsed by the native codec when `accountCanonicalBytes` is absent. */
  accountId?: string;
  /** Canonical account-address bytes from a trusted source, such as a Torii native identity. */
  accountCanonicalBytes?: BrowserConnectBinaryLike;
  generation: number;
  domainTag: string;
  bytes: BrowserConnectBinaryLike;
}

/** The message an account's signing key signs off chain; never a 32-byte hash. */
export function buildOffchainSigningMessageV1(input: OffchainSigningMessageInput): Uint8Array;
/** The purpose a wallet signs a Connect raw request with `domainTag` under. */
export function offchainPurposeForConnectRawTag(domainTag: string): 1 | 2;
export function normalizeAccountSigningKey(value: AccountSigningKeyInput): AccountSigningKey;
export function verifyOffchainSignatureV1(
  input: Omit<OffchainSigningMessageInput, "generation"> & {
    signingKey: AccountSigningKeyInput;
    signature: BrowserConnectBinaryLike;
  },
): boolean;

export interface BrowserConnectKeyPair {
  publicKey: Uint8Array;
  privateKey: Uint8Array;
}

export interface BrowserConnectBinaryLikeSource {
  readonly length: number;
  [index: number]: number;
}

export type BrowserConnectBinaryLike =
  | Uint8Array
  | ArrayBuffer
  | ArrayBufferView
  | number[]
  | BrowserConnectBinaryLikeSource
  | string;

export interface BrowserConnectSessionPreviewOptions {
  networkId: NetworkId;
  node?: string | null;
  nonce?: BrowserConnectBinaryLike | null;
  appKeyPair?: {
    publicKey: BrowserConnectBinaryLike;
    privateKey: BrowserConnectBinaryLike;
  };
}

export interface BrowserConnectSessionPreview {
  networkId: NetworkId;
  node: string | null;
  sidBytes: Uint8Array;
  sidBase64Url: string;
  nonce: Uint8Array;
  appKeyPair: BrowserConnectKeyPair;
  walletUri: string;
  appUri: string;
  wsUrl: string;
  createdAt: number;
}

export interface BrowserConnectSessionResponse {
  sid: string;
  network_id: string;
  app_pk: string;
  nonce: string;
  wallet_uri: string;
  app_uri: string;
  token_app: string;
  token_wallet: string;
  token_management: string;
  token_relay: string;
  extra?: Record<string, unknown>;
  raw?: Record<string, unknown>;
}

export interface BrowserConnectFetchOptions {
  fetchImpl?: typeof fetch;
}

export interface BrowserConnectManagementOptions extends BrowserConnectFetchOptions {
  tokenManagement?: string;
  token_management?: string;
}

export interface BrowserConnectRegisterOptions extends BrowserConnectFetchOptions {
  node?: string | null;
}

export interface BrowserConnectSocketOptions {
  webSocketImpl?: typeof WebSocket;
  protocols?: string | ReadonlyArray<string>;
  allowInsecure?: boolean;
}

export interface BrowserConnectPermissions {
  methods?: ReadonlyArray<string>;
  events?: ReadonlyArray<string>;
  resources?: ReadonlyArray<string> | null;
}

export interface BrowserConnectAppMeta {
  name: string;
  url?: string | null;
  iconHash?: string | null;
  icon_hash?: string | null;
}

export interface BrowserConnectApproval {
  readonly accountId: string;
  /** Exact network the session and every off-chain envelope are bound to. */
  readonly networkId: NetworkId;
  readonly nativeIdentity?: NativeAccountIdentity;
  /**
   * The Approve frame's `account_public_key`: the key that controls `accountId`
   * (`AccountId::new(key) == accountId`) and signed the approval preimage
   * (specs/account_id_commitment.md section 6.4). Never read out of the ID.
   */
  readonly signingPublicKey: Uint8Array;
  /** ML-KEM-768 ciphertext used only for the encrypted Connect transport. */
  readonly walletCiphertext: Uint8Array;
  readonly signature: Uint8Array;
}

export interface BrowserConnectAppSessionOptions extends BrowserConnectSocketOptions {
  baseUrl: string;
  /** Required in browsers; native runtimes can use their local Rust address admission. */
  inspectAccountIdentity?: (accountId: string, options: { signal: AbortSignal }) => Promise<NativeAccountIdentity>;
  preview: BrowserConnectSessionPreview;
  session: Pick<BrowserConnectSessionResponse, "sid" | "token_app" | "token_relay">;
  permissions?: BrowserConnectPermissions | null;
  appMeta?: BrowserConnectAppMeta | null;
  /**
   * Reads the approved account's off-chain signing key from committed state;
   * resolves `null` when it has none. Defaults to Torii
   * `GET {baseUrl}/v1/accounts/{account_id}/signing-key` through `fetchImpl`.
   */
  resolveAccountSigningKey?: (
    accountId: string,
    options: { signal: AbortSignal },
  ) => Promise<AccountSigningKeyInput | null>;
  fetchImpl?: typeof fetch;
}

export interface BrowserConnectAppSession {
  readonly socket: WebSocket;
  readonly approvedAccountId: string | null;
  waitForApproval(): Promise<BrowserConnectApproval>;
  signTransaction(unsignedTxBytes: BrowserConnectBinaryLike): Promise<Uint8Array>;
  /**
   * Requires the corresponding `sign_raw` permission to be granted by the wallet.
   * Resolves only with a signature of the account's off-chain signing key over the
   * off-chain envelope of `domainTag` and `bytes`; never a transaction-key signature.
   */
  signRaw(
    domainTag: string,
    bytes: BrowserConnectBinaryLike,
  ): Promise<Uint8Array>;
  /** The approved account's off-chain signing key; rejects with `SIGNING_KEY_REQUIRED` without one. */
  accountSigningKey(): Promise<AccountSigningKey>;
  /** Ends local use immediately. Resolves on peer transport teardown or after the bounded delivery wait. */
  close(reason?: string): Promise<void>;
}

export interface BrowserConnectCanonicalRequestAuth {
  readonly authAccountId: string;
  /** The approved account's off-chain signing key, which canonical requests name. */
  readonly publicKey: Uint8Array;
  readonly nativeIdentity?: NativeAccountIdentity;
  readonly sign: (
    input: CanonicalJsonRequestSignerInput,
  ) => Promise<Uint8Array>;
}

export class ConnectApprovalRejectedError extends Error {
  readonly code: number | null;
  readonly codeId: string | null;
  readonly reason: string | null;
}

export class ConnectSessionClosedError extends Error {
  readonly code: number | null;
  readonly reason: string | null;
  readonly retryable: boolean | null;
  readonly who: number | null;
}

export class ConnectSignRequestError extends Error {
  readonly code: string | null;
}

export function toHex(bytes: Uint8Array): string;
export function toBase64Url(bytes: Uint8Array): string;
export function buildConnectWebSocketUrl(
  baseUrl: string,
  sid: string,
  role?: "app" | "wallet",
): string;
export function createConnectSessionPreview(
  options: BrowserConnectSessionPreviewOptions,
): BrowserConnectSessionPreview;
export function registerConnectSession(
  baseUrl: string,
  preview: BrowserConnectSessionPreview,
  options?: BrowserConnectRegisterOptions,
): Promise<BrowserConnectSessionResponse>;
export function deleteConnectSession(
  baseUrl: string,
  sid: string,
  options: BrowserConnectManagementOptions,
): Promise<void>;
export function buildConnectTokenProtocol(token: string): string;
export function resolveConnectLaunchUri(
  role: "app" | "wallet",
  preview?: Pick<BrowserConnectSessionPreview, "walletUri" | "appUri"> | null,
  session?: Pick<BrowserConnectSessionResponse, "wallet_uri" | "app_uri"> | null,
): string;
export function rewriteConnectUriProtocol(uri: string, protocol?: string): string;
export function resolveConnectLaunchUriForProtocol(
  role: "wallet",
  preview?: Pick<BrowserConnectSessionPreview, "walletUri"> | null,
  session?: Pick<BrowserConnectSessionResponse, "wallet_uri"> | null,
  protocol?: string,
): string;
export function resolveConnectLaunchUriForProtocol(
  role: "app",
  preview?: Pick<BrowserConnectSessionPreview, "appUri"> | null,
  session?: Pick<BrowserConnectSessionResponse, "app_uri"> | null,
  protocol?: string,
): string;
/**
 * The wallet link of a registered session for a QR code: version 2, without `app_pk`. The wallet takes the
 * key from the `Open` frame and must check it against `sid`.
 */
export function resolveConnectQrUri(
  session: Pick<BrowserConnectSessionResponse, "wallet_uri">,
): string;
export function openConnectWebSocket(
  baseUrl: string,
  sid: string,
  token: string,
  role?: "app" | "wallet",
  options?: BrowserConnectSocketOptions,
): WebSocket;
export function openConnectWebSocket(options: BrowserConnectSocketOptions & {
  baseUrl: string;
  sid: string;
  token: string;
  role?: "app" | "wallet";
}): WebSocket;
export function createConnectAppSession(
  options: BrowserConnectAppSessionOptions,
): BrowserConnectAppSession;
/** Empty-permission proof of control only. Does not inspect ledger state or grant signing access. */
export function createConnectPairingSession(
  options: Pick<BrowserConnectAppSessionOptions,
    "baseUrl" | "preview" | "session" | "webSocketImpl" | "protocols" | "appMeta"> & {
    readonly networkPrefix: number;
  },
): Readonly<{
  waitForApproval(): Promise<Omit<BrowserConnectApproval, "nativeIdentity">>;
  close(reason?: string): Promise<void>;
}>;
export function createConnectCanonicalRequestAuth(
  session: Pick<BrowserConnectAppSession, "waitForApproval" | "signRaw" | "accountSigningKey">,
): Promise<BrowserConnectCanonicalRequestAuth>;
/** Exact current binary transaction-request framing and AEAD overhead. */
export const CONNECT_SIGN_REQUEST_TX_FRAME_OVERHEAD_V1: number;
/** Checks endpoint-reported WebSocket and buffer bounds, not wallet capability or authenticated finality. */
export function validateConnectTransactionTransportStatus(status: unknown, payloadLength: number): Readonly<{ frameBytes: number; frameMaxBytes: number; sessionBufferMaxBytes: number }>;
