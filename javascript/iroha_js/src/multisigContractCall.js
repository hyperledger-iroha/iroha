import { defaultNativeRuntime, resolveNativeRuntimeBinding } from "./nativeRuntime.js";
import { requireNetworkPrefix } from "./networkPrefix.js";

/** Build current exact native contract-multisig material from independently reviewed inputs.
 * This is a pure codec. It does not authenticate a contract deployment or finality.
 */
export function buildCanonicalMultisigContractCall(input, networkPrefix) {
  requireNetworkPrefix(networkPrefix, "networkPrefix");
  if (input === null || typeof input !== "object" || Array.isArray(input)) {
    throw new TypeError("exact contract-multisig input object required");
  }
  if ("arguments_hex" in input) {
    throw new TypeError("arguments_hex is removed; callback payload is supplied by ExecuteTrigger");
  }
  const encoded = JSON.stringify(input);
  if (typeof encoded !== "string" || encoded.length > 4 * 1024 * 1024) {
    throw new TypeError("bounded exact contract-multisig input required");
  }
  // A custom toJSON must not reintroduce the retired fixed-argument input.
  const snapshot = JSON.parse(encoded);
  if (snapshot === null || typeof snapshot !== "object" || Array.isArray(snapshot)) {
    throw new TypeError("exact contract-multisig input object required");
  }
  if ("arguments_hex" in snapshot) {
    throw new TypeError("arguments_hex is removed; callback payload is supplied by ExecuteTrigger");
  }
  const native = resolveNativeRuntimeBinding(defaultNativeRuntime);
  if (typeof native?.buildCanonicalMultisigContractCallJson !== "function") {
    throw new Error("current native contract-multisig constructor is unavailable");
  }
  return JSON.parse(native.buildCanonicalMultisigContractCallJson(encoded, networkPrefix));
}
