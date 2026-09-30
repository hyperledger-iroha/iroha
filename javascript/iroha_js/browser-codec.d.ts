import type { NetworkId } from "./index.js";
import type {
  BrowserFeePayment, BrowserTransferInput, ValidatedBrowserTransactionSignable,
  BrowserTransactionBytes, BrowserFinalizedSignedTransaction,
} from "./transaction-codec.js";

/** Native-admitted canonical account pinned to one genesis and prefix. */
export class AdmittedBrowserAccount {
  private constructor();
  readonly accountId: string;
  readonly publicKeyHex: string | null;
  readonly networkId: NetworkId;
  readonly networkPrefix: number;
  canonicalHex(): string;
  canonicalBytes(): Uint8Array;
  /** Exact native compact AccountId value for binding instruction authorities and filters. */
  accountArchiveBytes(): Uint8Array;
  toI105(prefix?: number): string;
  controllerInfo(): Readonly<{ tag: 0; curve: 1; publicKey: Uint8Array }>;
  toString(): string;
}

export interface NativeBrowserTransferInput extends Omit<BrowserTransferInput,
  "quantity" | "feePayment" | "sourceAssetId" | "creationTimeMs" | "ttlMs"> {
  authorityPublicKeyHex: string;
  destinationPublicKeyHex: string;
  sourceAssetHoldingId: string;
  quantity: string;
  feePayment: BrowserFeePayment;
  /** Required exactly when feePayment.payer is sponsor. */
  sponsorPublicKeyHex?: string;
  creationTimeMs: bigint | number | string;
  ttlMs: bigint | number | string;
}

export class PreparedBrowserTransfer {
  private constructor();
  /** Defensive copies of the complete independently validated signing intent. */
  readonly signable: ValidatedBrowserTransactionSignable;
  finalize(signature: BrowserTransactionBytes | string): BrowserFinalizedSignedTransaction;
  sign(sign: (payloadHash: Uint8Array, signable: ValidatedBrowserTransactionSignable) =>
    BrowserTransactionBytes | string | Promise<BrowserTransactionBytes | string>): Promise<BrowserFinalizedSignedTransaction>;
}

/** Direct native Torii codecs; all signatures and private keys stay in the browser. */
export class ToriiBrowserCodec {
  constructor(baseUrl: string, options?: { fetch?: typeof globalThis.fetch; apiToken?: string; allowInsecure?: boolean });
  admitAccounts(input: {
    networkId: NetworkId;
    networkPrefix: number;
    accounts: readonly { accountId?: string; publicKeyHex?: string }[];
  }, options?: { signal?: AbortSignal }): Promise<readonly AdmittedBrowserAccount[]>;
  /** Frame/schema checks do not approve an instruction's semantic intent; bind it in the operation verifier. */
  encodeInstructions(input: { networkId: NetworkId; networkPrefix: number; instructions: readonly object[] },
    options?: { signal?: AbortSignal }): Promise<readonly Uint8Array[]>;
  /** Native codec admission bound to the independently hashed complete compiled artifact and reviewed JSON. */
  decodeInstructions(input: { networkId: NetworkId; networkPrefix: number; instructionFrames: readonly Uint8Array[] }, options?: { signal?: AbortSignal }): Promise<readonly Readonly<Record<string, unknown>>[]>;
  encodeContractArguments(input: { networkId: NetworkId; networkPrefix: number; artifact: Uint8Array;
    codeHashHex: string; entrypoint: string; payload: Readonly<Record<string, unknown>> | null }, options?: { signal?: AbortSignal }):
    Promise<Readonly<{ codeHashHex: string; entrypoint: string; payloadJson: string; argumentRecordBytes: Uint8Array | null; argumentSchemaBytes: Uint8Array | null }>>;
  prepareTransfer(input: NativeBrowserTransferInput, options?: { signal?: AbortSignal }): Promise<PreparedBrowserTransfer>;
}
