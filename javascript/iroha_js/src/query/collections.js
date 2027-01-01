/**
 * One surface for every Torii collection.
 *
 * Each collection is a `ToriiCollection` with three methods:
 *
 * - `list(query?, options?)` fetches one page (`{items, nextCursor, total}`);
 * - `pages(query?, options?)` iterates pages, following `nextCursor`;
 * - `iterate(query?, options?)` iterates every item of every page.
 *
 * Requests use `POST <collection>/query` with the canonical JSON body. The
 * executor that performs the request (transport, signing, error decoding) is
 * supplied by the client that owns the collection.
 *
 * Transaction, contract, account history and asset movement collections: rows come newest first by
 * block position, and `sort`, `includeTotal` and `aggregate` are rejected. A
 * page may hold fewer than `limit` items (even none) and still carry a
 * `nextCursor`; the iterators keep following it. Explorer feeds use the same
 * bounded controls with their fixed server order.
 */
import { ListQueryError, ToriiError } from "../toriiErrors.js";
import { ListQuery } from "./listQuery.js";

/** Collection paths that take no path parameter. */
export const TORII_COLLECTION_PATHS = Object.freeze({
  domains: "/v1/domains",
  accounts: "/v1/accounts",
  assetDefinitions: "/v1/assets/definitions",
  nfts: "/v1/nfts",
  rwas: "/v1/rwas",
  repoAgreements: "/v1/repo/agreements",
  transactions: "/v1/transactions",
  subscriptionPlans: "/v1/subscriptions/plans",
  subscriptions: "/v1/subscriptions",
  contractActivity: "/v1/contracts/activity",
  contractEvents: "/v1/contracts/events",
  explorerAccounts: "/v1/explorer/accounts",
  explorerDomains: "/v1/explorer/domains",
  explorerAssetDefinitions: "/v1/explorer/asset-definitions",
  explorerAssets: "/v1/explorer/assets",
  explorerNfts: "/v1/explorer/nfts",
  explorerRwas: "/v1/explorer/rwas",
  explorerBlocks: "/v1/explorer/blocks",
  explorerTransactions: "/v1/explorer/transactions",
  explorerLatestTransactions: "/v1/explorer/transactions/latest",
  explorerInstructions: "/v1/explorer/instructions",
  explorerLatestInstructions: "/v1/explorer/instructions/latest",
});

/** Collections read in history order (newest first), without sort, total or aggregates. */
const HISTORY_COLLECTIONS = new Set(["transactions", "contractActivity", "contractEvents"]);

function abortReason(signal) {
  if (signal.reason !== undefined) return signal.reason;
  const error = new Error("The operation was aborted");
  error.name = "AbortError";
  return error;
}

function throwIfAborted(signal) {
  if (signal?.aborted) throw abortReason(signal);
}

function pathSegment(value, name) {
  if (typeof value !== "string" || value.length === 0 || value.trim() !== value) {
    throw new TypeError(`${name} must be a non-empty string without surrounding whitespace`);
  }
  return encodeURIComponent(value);
}

function signalOf(options) {
  if (options === undefined || options === null || typeof options !== "object") {
    return undefined;
  }
  return options.signal ?? undefined;
}

async function* paginate(execute, path, query, options) {
  const signal = signalOf(options);
  let current = query;
  for (;;) {
    throwIfAborted(signal);
    const page = await execute(path, current, options);
    throwIfAborted(signal);
    // The caller owns the yielded page. Keep the server's continuation separately.
    const { nextCursor } = page;
    if (nextCursor !== null && nextCursor === current.cursor) {
      throw new ToriiError(
        `${path} returned the cursor it was given; refusing to repeat the same page`,
        { code: "invalid_response", details: { field: "next_cursor" } },
      );
    }
    yield page;
    if (nextCursor === null) return;
    current = current.withCursor(nextCursor);
  }
}

async function* pageItems(pages, signal) {
  for await (const page of pages) {
    for (const item of page.items) {
      throwIfAborted(signal);
      yield item;
    }
  }
}

function historyQuery(query) {
  if (query.sort.length > 0) {
    throw new ListQueryError(
      "sort",
      "this collection uses a fixed order and cannot be sorted",
    );
  }
  if (query.includeTotal) {
    throw new ListQueryError(
      "include_total",
      "history has no total; counting would scan the whole history",
    );
  }
  if (query.aggregate !== undefined) {
    throw new ListQueryError("aggregate", "history cannot be aggregated");
  }
  return query;
}

/** A queryable Torii collection such as `client.assetDefinitions`. */
export class ToriiCollection {
  #path;
  #execute;
  #history;

  /**
   * @param {string} path collection path such as `/v1/assets/definitions`
   * @param {(path: string, query: ListQuery, options: unknown) => Promise<object>} execute
   * @param {{history?: boolean, decode?: (row: unknown) => unknown}} [options] `history`
   *   marks a history collection; `decode` checks each complete row after the page checks
   */
  constructor(path, execute, { history = false, decode = undefined } = {}) {
    if (typeof execute !== "function") {
      throw new TypeError("ToriiCollection requires an executor function");
    }
    this.#path = path;
    this.#history = history === true;
    this.#execute = async (target, query, options) => {
      const page = await execute(target, query, options);
      if (query.limit !== undefined && page.items.length > query.limit) {
        throw new ToriiError(`${target} returned more items than the requested limit`, {
          code: "invalid_response", details: { field: "items" },
        });
      }
      if (this.#history && page.total !== undefined) {
        throw new ToriiError(`${target} must omit total for a bounded collection`, {
          code: "invalid_response", details: { field: "total" },
        });
      }
      // Projected/aggregate rows have the selected shape, not the complete row schema.
      return decode === undefined || query.select !== undefined || query.aggregate !== undefined
        ? page
        : { ...page, items: page.items.map(decode) };
    };
    Object.freeze(this);
  }

  /** The collection path, e.g. `/v1/assets/definitions`. */
  get path() {
    return this.#path;
  }

  /** Whether this is a bounded collection (fixed order; no sort, total or aggregate). */
  get history() {
    return this.#history;
  }

  #query(input) {
    const query = ListQuery.from(input);
    return this.#history ? historyQuery(query) : query;
  }

  /**
   * Fetch one page. Pass the previous page's `nextCursor` as `cursor` to
   * continue.
   */
  async list(query, options) {
    return this.#execute(this.#path, this.#query(query), options);
  }

  /**
   * Iterate pages until `nextCursor` is `null`. The query is validated before
   * the first request; abort with `options.signal` or by leaving the loop.
   * A page that returns the cursor sent with its request fails before delivery.
   * Editing a delivered page leaves the iterator's continuation unchanged.
   */
  pages(query, options) {
    return paginate(this.#execute, this.#path, this.#query(query), options);
  }

  /** Iterate matching items. Aborting stops delivery even within a buffered page. */
  iterate(query, options) {
    return pageItems(this.pages(query, options), signalOf(options));
  }
}

/** Expose exactly the fixed collection paths as read-only getters on both clients. */
export function defineCollectionGetters(prototype, collectionsOf) {
  for (const name of Object.keys(TORII_COLLECTION_PATHS)) {
    // A computed accessor keeps the native getter name. Class getters are non-enumerable.
    const accessor = {
      get [name]() {
        return collectionsOf(this)[name];
      },
    };
    Object.defineProperty(prototype, name, {
      ...Object.getOwnPropertyDescriptor(accessor, name),
      enumerable: false,
    });
  }
}

/**
 * Build the collection accessors for a client.
 *
 * @param {(path: string, query: ListQuery, options: unknown) => Promise<{items: unknown[], nextCursor: string | null, total?: number}>} execute
 */
export function createToriiCollections(execute, decoders = {}) {
  const collection = (path, history = false, decode = undefined) =>
    new ToriiCollection(path, execute, { history, decode });
  const fixed = {};
  for (const [name, path] of Object.entries(TORII_COLLECTION_PATHS)) {
    fixed[name] = collection(path, HISTORY_COLLECTIONS.has(name) || name.startsWith("explorer"), decoders[name]);
  }
  return Object.freeze({
    ...fixed,
    accountAssets: (accountId) =>
      collection(`/v1/accounts/${pathSegment(accountId, "accountId")}/assets`),
    accountHistory: (accountId) =>
      collection(`/v1/accounts/${pathSegment(accountId, "accountId")}/history`, true),
    accountPermissions: (accountId) =>
      collection(`/v1/accounts/${pathSegment(accountId, "accountId")}/permissions`, false, decoders.accountPermission),
    uaidManifests: (uaid) =>
      collection(`/v1/space-directory/uaids/${pathSegment(uaid, "uaid")}/manifests`, false,
        decoders.uaidManifest === undefined ? undefined : (row) => decoders.uaidManifest(row, uaid)),
    assetHolders: (assetDefinitionId) =>
      collection(`/v1/assets/${pathSegment(assetDefinitionId, "assetDefinitionId")}/holders`),
    assetMovements: (assetDefinitionId) =>
      collection(
        `/v1/assets/${pathSegment(assetDefinitionId, "assetDefinitionId")}/movements`,
        true,
        decoders.assetMovement,
      ),
    accountTransactions: (accountId) =>
      collection(`/v1/accounts/${pathSegment(accountId, "accountId")}/transactions`, true),
  });
}
