import { Buffer } from "buffer";
import { assertValidEd25519PublicKey } from "./ed25519Strict.js";

const admissions = new WeakMap();

/** Native-admitted account identity, pinned to one exact genesis and address prefix. */
export class AdmittedBrowserAccount {
  constructor(token, info) {
    if (token !== admissions) throw new TypeError("use ToriiBrowserCodec.admitAccounts");
    admissions.set(this, info);
    Object.freeze(this);
  }
  get accountId() { return admissions.get(this).accountId; }
  get publicKeyHex() { return admissions.get(this).publicKeyHex; }
  get networkId() { return admissions.get(this).networkId; }
  get networkPrefix() { return admissions.get(this).networkPrefix; }
  canonicalBytes() { return Buffer.from(this.canonicalHex().slice(2), "hex"); }
  canonicalHex() { return admissions.get(this).canonicalHex; }
  toI105(prefix = this.networkPrefix) {
    if (prefix !== this.networkPrefix) throw new TypeError("admitted account network prefix mismatch");
    return this.accountId;
  }
  controllerInfo() {
    if (this.publicKeyHex === null) throw new TypeError("controllerInfo requires a single Ed25519 admitted account");
    return Object.freeze({ tag: 0, curve: 1, publicKey: Buffer.from(this.publicKeyHex, "hex") });
  }
  toString() { return this.accountId; }
}

/** @internal Construct only after validating a bounded native admission response. */
export function _createAdmittedBrowserAccount(info) {
  if (info.publicKeyHex !== null) assertValidEd25519PublicKey(Buffer.from(info.publicKeyHex, "hex"));
  if (typeof info.canonicalHex !== "string" || !/^0x[0-9a-f]+$/u.test(info.canonicalHex)
      || info.canonicalHex.length > 16386 || info.canonicalHex.length % 2 !== 0
      || (info.publicKeyHex !== null && info.canonicalHex !== `0x02000120${info.publicKeyHex}`)) throw new Error("native account controller mismatch");
  return new AdmittedBrowserAccount(admissions, Object.freeze({ ...info }));
}

/** @internal Recognize an authentic admission without a string-keyed shared cache. */
export function _admittedBrowserAccountInfo(value) { return admissions.get(value) ?? null; }

/** @internal Prevent admitted identities from crossing network signing boundaries. */
export function _assertAdmittedBrowserAccountNetwork(account, networkId) {
  const info = admissions.get(account);
  if (info && !info.networkId.equals(networkId)) throw new TypeError("admitted account belongs to another network");
}
