// Internal browser resolution for source modules that import ./crypto.js.
// The public ./crypto browser export remains the closed crypto.browser.js surface.
export * from "./crypto.browser.js";

import { publicKeyFromPrivate } from "./crypto.browser.js";

/** @internal Expose local public-key derivation to the browser transaction codec. */
export function _createCryptoApi(_nativeRuntime) {
  return Object.freeze({ publicKeyFromPrivate });
}
