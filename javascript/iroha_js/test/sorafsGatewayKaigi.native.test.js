import assert from "node:assert/strict";
import test from "node:test";

import {
  _admitDirectGatewayOptions,
  normaliseGatewayProvider,
  sorafsGatewayFetch,
} from "../src/sorafs.js";
import { makeNativeTest, nativeBinding } from "./helpers/native.js";

const nativeTest = makeNativeTest(test, { require: ["sorafsGatewayFetch"] });

nativeTest("Kaigi bridge policy reaches the native gateway before plan parsing", () => {
  const providers = ["aa", "bb"].map((name) => ({
    name,
    providerIdHex: name.repeat(32),
    gatewayPublicKeyHex: "cc".repeat(32),
    baseUrl: `https://${name}.test/`,
    streamTokenB64: "dG9rZW4=",
  }));
  const options = {
    transportPolicy: "direct-only",
    localProxy: {
      proxyMode: "bridge",
      kaigiBridge: { spoolDir: "kaigi", roomPolicy: "public" },
    },
  };
  // A malformed plan stops even the admitted case before any network or file I/O.
  const args = ["dd".repeat(32), "sorafs.sf1@1.0.0", "{"];
  assert.throws(
    () => sorafsGatewayFetch(...args, providers, options),
    /failed to parse plan JSON/,
  );

  // Exercise Rust validation directly so JS preflight cannot mask a dropped field.
  const descriptors = providers.map(normaliseGatewayProvider);
  const admitted = _admitDirectGatewayOptions(options);
  const bridge = admitted.local_proxy.kaigi_bridge;
  const fetch = () => nativeBinding.sorafsGatewayFetch(...args, descriptors, admitted);
  bridge.spool_dir = " ";
  assert.throws(fetch, /localProxy\.kaigiBridge\.spoolDir must not be empty/);
  bridge.spool_dir = "kaigi";
  bridge.room_policy = "authenticated";
  assert.throws(fetch, /localProxy\.kaigiBridge\.roomPolicy must be `public`/);
  delete bridge.room_policy;
  assert.throws(fetch, /localProxy\.kaigiBridge\.roomPolicy must be `public`/);
});
