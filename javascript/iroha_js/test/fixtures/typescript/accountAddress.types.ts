import type { AccountAddress } from "@iroha/iroha-js";
import type { AccountAddress as SubpathAccountAddress } from "@iroha/iroha-js/address";

declare const address: AccountAddress;
declare const subpathAddress: SubpathAccountAddress;
declare const Address: typeof AccountAddress;

// An account ID is its 50 canonical bytes; it carries no key or policy.
const rootBytes: Uint8Array = address.canonicalBytes();
const subpathBytes: Uint8Array = subpathAddress.canonicalBytes();
const sameType: AccountAddress = subpathAddress;
void rootBytes;
void subpathBytes;
void sameType;

const multisig: AccountAddress = Address.fromMultisigPolicy({
  threshold: 2,
  members: [
    { curve: 1, weight: 1, publicKey: new Uint8Array(32) },
    { curve: 1, weight: 1, publicKey: new Uint8Array(32).fill(1) },
  ],
});
void multisig;
// @ts-expect-error Version 1 is the only multisig policy version.
Address.fromMultisigPolicy({ version: 2, threshold: 1, members: [] });
// @ts-expect-error A member names its curve.
Address.fromMultisigPolicy({ threshold: 1, members: [{ weight: 1, publicKey: new Uint8Array(32) }] });
// @ts-expect-error The ID carries no controller to read.
address.controllerInfo();
// @ts-expect-error The obsolete property is not a public account API.
address._controller;
