import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { test as baseTest } from "node:test";
import assert from "node:assert/strict";

import {
  _createSorafsGatewayApi,
  SorafsGatewayFetchError,
  sorafsGatewayFetch as defaultSorafsGatewayFetch,
} from "../src/sorafs.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
const test = baseTest;

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);

const MANIFEST_HEX = "aa".repeat(32);
const MANIFEST_CID_HEX = "01711f20" + "ab".repeat(32);
const PROVIDER_ID_HEX = "bb".repeat(32);
const SECOND_PROVIDER_ID_HEX = "cc".repeat(32);
const GATEWAY_PUBLIC_KEY_HEX = "dd".repeat(32);

function sorafsGatewayFetchWithBinding(
  binding,
  manifestIdHex,
  chunkerHandle,
  planJson,
  providers,
  options = {},
) {
  return _createSorafsGatewayApi(createNativeRuntime(binding))
    .sorafsGatewayFetch(
      manifestIdHex,
      chunkerHandle,
      planJson,
      providers,
      options,
    );
}

function sorafsGatewayFetch(
  manifestIdHex,
  chunkerHandle,
  planJson,
  providers,
  options = {},
) {
  if (
    options !== null &&
    typeof options === "object" &&
    Object.prototype.hasOwnProperty.call(options, "__nativeBinding")
  ) {
    const { __nativeBinding, ...publicOptions } = options;
    return sorafsGatewayFetchWithBinding(
      __nativeBinding,
      manifestIdHex,
      chunkerHandle,
      planJson,
      providers,
      publicOptions,
    );
  }
  return defaultSorafsGatewayFetch(
    manifestIdHex,
    chunkerHandle,
    planJson,
    providers,
    options,
  );
}

function createStubResult() {
  return {
    manifest_id_hex: MANIFEST_HEX,
    chunker_handle: "sorafs.sf1@1.0.0",
    chunk_count: 2,
    assembled_bytes: 512n,
    payload: Buffer.from([1, 2, 3, 4]),
    telemetry_region: "ci-region",
    anonymity_policy: "anon-guard-pq",
    anonymity_status: "met",
    anonymity_reason: "none",
    anonymity_soranet_selected: 2,
    anonymity_pq_selected: 2,
    anonymity_classical_selected: 0,
    anonymity_classical_ratio: 0,
    anonymity_pq_ratio: 1,
    anonymity_candidate_ratio: 1,
    anonymity_deficit_ratio: 0,
    anonymity_supply_delta: 0,
    anonymity_brownout: false,
    anonymity_brownout_effective: false,
    anonymity_uses_classical: false,
    provider_reports: [
      { provider: "alpha", successes: 1, failures: 0, disabled: false },
    ],
    chunk_receipts: [
      { chunk_index: 0, provider: "alpha", attempts: 1, latency_ms: 12.5, bytes: 256 },
    ],
    local_proxy_manifest_json: JSON.stringify({ authority: "127.0.0.1:9000", proxy_mode: "bridge" }),
    car_verification: {
      manifest_digest_hex: "DEADBEEF",
      manifest_payload_digest_hex: "FEEDFACE",
      manifest_car_digest_hex: "CAFEBABE",
      manifest_content_length: 1024n,
      manifest_chunk_count: 4n,
      manifest_chunk_profile_handle: "sorafs.sf1@1.0.0",
      manifest_governance: {
        council_signatures: [
          { signer_hex: "AA", signature_hex: "BB" },
          { signer_hex: "CC", signature_hex: "DD" },
        ],
      },
      car_archive: {
        size: 2048n,
        payload_digest_hex: "AA",
        archive_digest_hex: "BB",
        cid_hex: "CC",
        root_cids_hex: ["11"],
        verified: true,
        por_leaf_count: 8n,
      },
    },
    metadata: {
      provider_count: 0n,
      gateway_provider_count: 2n,
      provider_mix: "gateway-only",
      transport_policy: "soranet-first",
      transport_policy_override: false,
      transport_policy_override_label: null,
      anonymity_policy: "anon-guard-pq",
      anonymity_policy_override: false,
      anonymity_policy_override_label: null,
      max_parallel: null,
      max_peers: null,
      retry_budget: null,
      provider_failure_threshold: 1n,
      assume_now_unix: 1_700_000_000n,
      telemetry_source_label: "ci-fixture",
      telemetry_region: "iad-prod",
      gateway_manifest_provided: true,
      gateway_manifest_id: MANIFEST_HEX,
      gateway_manifest_cid: MANIFEST_CID_HEX,
      write_mode: "read-only",
      write_mode_enforces_pq: false,
      allow_implicit_metadata: false,
    },
  };
}

test("sorafsGatewayFetch normalises native gateway bindings", (_t) => {
  const calls = [];
  const stubResult = createStubResult();
  const stubBinding = {
    sorafsGatewayFetch: (...args) => {
      calls.push(args);
      return stubResult;
    },
  };

  const providers = [
    {
      name: "alpha",
      providerIdHex: PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://gateway.test/",
      streamTokenB64: "dG9rZW4=",
      privacyEventsUrl: "https://gateway.test/privacy/events",
    },
    {
      name: "beta",
      providerIdHex: SECOND_PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://beta-gateway.test/",
      streamTokenB64: "bWV0cmljc19hY2Nlc3M=",
    },
  ];

  const options = {
    // A full 64 KiB approval header must reach the native verifier unchanged.
    manifestEnvelopeB64: Buffer.alloc(48 * 1024, 0x41).toString("base64"),
    manifestCidHex: MANIFEST_CID_HEX,
    clientId: "ci-client",
    telemetryRegion: "ci-region",
    maxPeers: 4,
    retryBudget: 5,
    transportPolicy: "soranet-first",
    anonymityPolicy: "anon-guard-pq",
    writeMode: "read-only",
    policyOverride: {
      transportPolicy: "direct-only",
      anonymityPolicy: "anon-strict-pq",
    },
    localProxy: {
      bindAddr: "127.0.0.1:0",
      telemetryLabel: "proxy-ci",
      emitBrowserManifest: true,
      proxyMode: "bridge",
      prewarmCircuits: true,
      maxStreamsPerCircuit: 4,
      circuitTtlHintSecs: 300,
      noritoBridge: { spoolDir: "/tmp/norito", extension: "norito" },
      carBridge: { cacheDir: "/tmp/car", extension: "car", allowZst: false },
      kaigiBridge: { spoolDir: "/tmp/kaigi", extension: "norito", roomPolicy: "public" },
    },
    scoreboardOutPath: "/tmp/scoreboard.json",
    scoreboardNowUnixSecs: 1_700_000_000n,
    scoreboardTelemetryLabel: "ci-fixture",
    scoreboardAllowImplicitMetadata: true,
  };

  for (const roomPolicy of [undefined, "", "authenticated"]) {
    const kaigiBridge = { ...options.localProxy.kaigiBridge, roomPolicy };
    assert.throws(
      () => sorafsGatewayFetch(MANIFEST_HEX, "sorafs.sf1@1.0.0", "[]", providers, {
        ...options,
        localProxy: { ...options.localProxy, kaigiBridge },
        __nativeBinding: stubBinding,
      }),
      /roomPolicy must be `public`/,
    );
  }
  const result = sorafsGatewayFetch(MANIFEST_HEX, "sorafs.sf1@1.0.0", "[]", providers, { ...options, __nativeBinding: stubBinding });

  assert.equal(result.manifestIdHex, MANIFEST_HEX);
  assert.equal(result.chunkerHandle, "sorafs.sf1@1.0.0");
  assert.equal(result.chunkCount, 2);
  assert.equal(result.assembledBytes, 512);
  assert.deepEqual(result.payload, stubResult.payload);
  assert.equal(result.telemetryRegion, "ci-region");
  assert.equal(result.anonymity.policy, "anon-guard-pq");
  assert.equal(result.anonymity.status, "met");
  assert.equal(result.anonymity.reason, "none");
  assert.equal(result.anonymity.soranetSelected, 2);
  assert.equal(result.anonymity.pqSelected, 2);
  assert.equal(result.providerReports.length, 1);
  assert.equal(result.chunkReceipts.length, 1);
  assert.equal(result.localProxyManifest.authority, "127.0.0.1:9000");
  assert(result.carVerification);
  assert.equal(result.carVerification?.carArchive.size, 2048);
  assert.equal(
    result.carVerification?.manifestGovernance.councilSignatures.length,
    2,
  );
  assert.equal(
    result.carVerification?.manifestGovernance.councilSignatures[0].signerHex,
    "AA",
  );
  assert.equal(result.metadata.providerCount, 0);
  assert.equal(result.metadata.gatewayProviderCount, 2);
  assert.equal(result.metadata.providerMix, "gateway-only");
  assert.equal(result.metadata.gatewayManifestId, MANIFEST_HEX);
  assert.equal(result.metadata.gatewayManifestCid, MANIFEST_CID_HEX);
  assert.equal(result.metadata.transportPolicy, "soranet-first");
  assert.equal(result.metadata.anonymityPolicy, "anon-guard-pq");
  assert.equal(result.metadata.writeMode, "read-only");
  assert.equal(result.metadata.writeModeEnforcesPq, false);
  assert.equal(result.metadata.telemetrySourceLabel, "ci-fixture");
  assert.equal(result.metadata.telemetryRegion, "iad-prod");

  assert.equal(calls.length, 1);
  const [manifestArg, handleArg, planArg, providerArgs, optionArg] = calls[0];
  assert.equal(manifestArg, MANIFEST_HEX);
  assert.equal(handleArg, "sorafs.sf1@1.0.0");
  assert.equal(planArg, "[]");
  assert.equal(providerArgs.length, 2);
  assert.equal(providerArgs[0].provider_id_hex, PROVIDER_ID_HEX);
  assert.equal(providerArgs[0].gateway_public_key_hex, GATEWAY_PUBLIC_KEY_HEX);
  assert.equal(providerArgs[0].privacy_events_url, "https://gateway.test/privacy/events");
  assert.equal(providerArgs[1].provider_id_hex, SECOND_PROVIDER_ID_HEX);
  assert.equal(optionArg.telemetry_region, "ci-region");
  assert.equal(optionArg.manifest_cid_hex, MANIFEST_CID_HEX);
  assert.equal(optionArg.manifest_envelope_b64, options.manifestEnvelopeB64);
  assert(optionArg.local_proxy);
  assert.equal(optionArg.local_proxy.kaigi_bridge.spool_dir, "/tmp/kaigi");
  assert.equal(optionArg.local_proxy.kaigi_bridge.room_policy, "public");
  assert.equal(optionArg.scoreboard_out_path, "/tmp/scoreboard.json");
  assert.equal(optionArg.scoreboard_now_unix_secs, 1_700_000_000n);
  assert.equal(optionArg.scoreboard_telemetry_label, "ci-fixture");
  assert.equal(optionArg.scoreboard_allow_implicit_metadata, true);
  assert.equal(optionArg.write_mode, "read-only");
  const policyFixturePath = path.join(
    __dirname,
    "../../..",
    "fixtures",
    "sorafs_gateway",
    "policy_override",
    "override.json",
  );
  const policyFixture = JSON.parse(fs.readFileSync(policyFixturePath, "utf8"));
  assert.deepEqual(optionArg.policy_override, {
    ...policyFixture.policy_override,
    transport_policy: "direct-only",
  });
  assert.equal(optionArg.policy_override.anonymity_policy, "anon-strict-pq");
  for (const required of [
    { transportPolicy: "soranet-strict", policyOverride: { transportPolicy: "direct-only" } },
    { policyOverride: { transportPolicy: policyFixture.policy_override.transport_policy } },
    { writeMode: "upload-pq-only" },
  ]) {
    assert.throws(
      () => sorafsGatewayFetchWithBinding(stubBinding, MANIFEST_HEX, "sorafs.sf1@1.0.0", "[]", providers, required),
      /requires an established SoraNet route/,
    );
  }
  assert.equal(calls.length, 1);
});

test("sorafsGatewayFetch rejects noncanonical root CIDs before native dispatch", () => {
  let calls = 0;
  const stubBinding = { sorafsGatewayFetch: () => { calls += 1; return createStubResult(); } };
  const providers = [PROVIDER_ID_HEX, SECOND_PROVIDER_ID_HEX].map((providerIdHex, i) => ({
    name: `provider-${i}`, providerIdHex, gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
    baseUrl: "https://gateway.test/", streamTokenB64: "dG9rZW4=",
  }));
  for (const manifestCidHex of [
    MANIFEST_HEX, "", null, 7, MANIFEST_CID_HEX.toUpperCase(),
    ` ${MANIFEST_CID_HEX}`, `${MANIFEST_CID_HEX} `, `0x${MANIFEST_CID_HEX}`,
    "00711f20" + "ab".repeat(32), "01551f20" + "ab".repeat(32),
    "01711220" + "ab".repeat(32), "01711f1f" + "ab".repeat(32),
    "01711f20" + "00".repeat(32), MANIFEST_CID_HEX + "00",
    "8100711f20" + "ab".repeat(32),
  ]) {
    assert.throws(() => sorafsGatewayFetch(
      MANIFEST_HEX, "sorafs.sf1@1.0.0", "[]", providers,
      { manifestCidHex, __nativeBinding: stubBinding },
    ), /manifestCidHex must be a canonical 36-byte CIDv1/);
  }
  assert.equal(calls, 0);
});

test("sorafsGatewayFetch rejects policy aliases before native dispatch", () => {
  let calls = 0;
  const stubBinding = {
    sorafsGatewayFetch: () => {
      calls += 1;
      return createStubResult();
    },
  };
  const providers = [
    {
      name: "alpha",
      providerIdHex: PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://gateway.test/",
      streamTokenB64: "dG9rZW4=",
    },
    {
      name: "beta",
      providerIdHex: SECOND_PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://beta-gateway.test/",
      streamTokenB64: "bWV0cmljc19hY2Nlc3M=",
    },
  ];
  const invoke = (options) =>
    sorafsGatewayFetch(
      MANIFEST_HEX,
      "sorafs.sf1@1.0.0",
      "[]",
      providers,
      { ...options, __nativeBinding: stubBinding },
    );

  for (const [field, aliases] of [
    [
      "rolloutPhase",
      ["stage-b", "RAMP", " ramp", "ramp ", "ramp_stage", "", null, 1],
    ],
    [
      "transportPolicy",
      [
        "soranet_first",
        "soranet-only",
        "SORANET-FIRST",
        " soranet-first",
        "soranet-first ",
        "",
        null,
        1,
      ],
    ],
    [
      "anonymityPolicy",
      [
        "anon_guard_pq",
        "stage-a",
        "stage_b",
        "stagec",
        "ANON-GUARD-PQ",
        " anon-guard-pq",
        "anon-guard-pq ",
        "",
        null,
        1,
      ],
    ],
    [
      "writeMode",
      [
        "read_only",
        "upload_pq_only",
        "UPLOAD-PQ-ONLY",
        " read-only",
        "read-only ",
        "",
        null,
        1,
      ],
    ],
  ]) {
    for (const alias of aliases) {
      assert.throws(
        () => invoke({ [field]: alias }),
        new RegExp(`${field} must be one of`),
        `${field} accepted ${alias}`,
      );
    }
  }
  for (const [field, value] of [
    ["transportPolicy", "soranet_first"],
    ["anonymityPolicy", "stage-a"],
  ]) {
    assert.throws(
      () => invoke({ policyOverride: { [field]: value } }),
      new RegExp(`policyOverride\\.${field} must be one of`),
      `policyOverride.${field} accepted ${value}`,
    );
  }
  assert.equal(calls, 0);
});

test("sorafsGatewayFetch rejects non-hex provider ids", () => {
  let calls = 0;
  const stubBinding = {
    sorafsGatewayFetch: () => {
      calls += 1;
      return createStubResult();
    },
  };
  const providers = [
    {
      name: "alpha",
      providerIdHex: "zz".repeat(32),
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://gateway.test/",
      streamTokenB64: "dG9rZW4=",
    },
  ];
  assert.throws(
    () =>
      sorafsGatewayFetch(
        MANIFEST_HEX,
        "sorafs.sf1@1.0.0",
        "[]",
        providers,
        { __nativeBinding: stubBinding },
      ),
    /provider\.providerIdHex must be non-zero canonical lowercase 32-byte hex/,
  );
  assert.equal(calls, 0);
});

baseTest("sorafsGatewayFetch requires a canonical gateway trust key", () => {
  const stubBinding = {
    sorafsGatewayFetch: () => {
      throw new Error("native binding must not be called");
    },
  };
  const provider = {
    name: "alpha",
    providerIdHex: PROVIDER_ID_HEX,
    gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
    baseUrl: "https://gateway.test/",
    streamTokenB64: "dG9rZW4=",
  };
  for (const gatewayPublicKeyHex of [
    undefined,
    "00".repeat(32),
    "DD".repeat(32),
    `0x${GATEWAY_PUBLIC_KEY_HEX}`,
    ` ${GATEWAY_PUBLIC_KEY_HEX}`,
    GATEWAY_PUBLIC_KEY_HEX.slice(2),
  ]) {
    assert.throws(
      () =>
        sorafsGatewayFetch(
          MANIFEST_HEX,
          "sorafs.sf1@1.0.0",
          "[]",
          [{ ...provider, gatewayPublicKeyHex }],
          { __nativeBinding: stubBinding },
        ),
      /gatewayPublicKeyHex must be non-zero canonical lowercase 32-byte hex/,
    );
  }
});

baseTest("sorafsGatewayFetch rejects noncanonical and non-public gateway URLs", () => {
  const stubBinding = {
    sorafsGatewayFetch: () => {
      throw new Error("native binding must not be called");
    },
  };
  const provider = {
    name: "alpha",
    providerIdHex: PROVIDER_ID_HEX,
    gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
    baseUrl: "https://gateway.test/",
    streamTokenB64: "dG9rZW4=",
  };
  for (const baseUrl of [
    "http://gateway.test/",
    "https://user@gateway.test/",
    "https://gateway.test:443/",
    "https://gateway.test:444/",
    "https://gateway.test/path",
    "https://gateway.test/?query=1",
    "https://gateway.test/#fragment",
    "https://localhost/",
    "https://node.localhost/",
    "https://node.local/",
    "https://node.internal/",
    "https://node.lan/",
    "https://127.0.0.1/",
    "https://10.0.0.1/",
    "https://192.0.2.1/",
    "https://[::1]/",
    "https://[2001:db8::1]/",
  ]) {
    assert.throws(
      () =>
        sorafsGatewayFetch(
          MANIFEST_HEX,
          "sorafs.sf1@1.0.0",
          "[]",
          [{ ...provider, baseUrl }],
          { __nativeBinding: stubBinding },
        ),
      /provider\.baseUrl must be/,
      baseUrl,
    );
  }
});

test("sorafsGatewayFetch rejects invalid manifest ids", () => {
  let calls = 0;
  const stubBinding = {
    sorafsGatewayFetch: () => {
      calls += 1;
      return createStubResult();
    },
  };
  const providers = [
    {
      name: "alpha",
      providerIdHex: PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://gateway.test/",
      streamTokenB64: "dG9rZW4=",
    },
  ];
  assert.throws(
    () =>
      sorafsGatewayFetch(
        "zz",
        "sorafs.sf1@1.0.0",
        "[]",
        providers,
        { __nativeBinding: stubBinding },
      ),
    /manifestIdHex must be a 32-byte hex string/,
  );
  assert.equal(calls, 0);
});

test("sorafsGatewayFetch rejects invalid manifest envelopes", () => {
  let calls = 0;
  const stubBinding = {
    sorafsGatewayFetch: () => {
      calls += 1;
      return createStubResult();
    },
  };
  const providers = [
    {
      name: "alpha",
      providerIdHex: PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://gateway.test/",
      streamTokenB64: "dG9rZW4=",
    },
    {
      name: "beta",
      providerIdHex: SECOND_PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://beta-gateway.test/",
      streamTokenB64: "bWV0cmljc19hY2Nlc3M=",
    },
  ];
  for (const manifestEnvelopeB64 of [
    null, 7, false, "", " ", "not*base64", " YQ==", "YQ== ", "Y Q==", "YQ", "YR==",
    "A".repeat(64 * 1024 + 4),
  ]) {
    assert.throws(
      () =>
        sorafsGatewayFetch(
          MANIFEST_HEX,
          "sorafs.sf1@1.0.0",
          "[]",
          providers,
          { manifestEnvelopeB64, __nativeBinding: stubBinding },
        ),
      /manifestEnvelopeB64 must be canonical standard base64/,
    );
  }
  assert.equal(calls, 0);
});

test("sorafsGatewayFetch rejects fractional maxPeers", () => {
  let calls = 0;
  const stubBinding = {
    sorafsGatewayFetch: () => {
      calls += 1;
      return createStubResult();
    },
  };
  const providers = [
    {
      name: "alpha",
      providerIdHex: PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://gateway.test/",
      streamTokenB64: "dG9rZW4=",
    },
    {
      name: "beta",
      providerIdHex: SECOND_PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://beta-gateway.test/",
      streamTokenB64: "bWV0cmljc19hY2Nlc3M=",
    },
  ];
  assert.throws(
    () =>
      sorafsGatewayFetch(
        MANIFEST_HEX,
        "sorafs.sf1@1.0.0",
        "[]",
        providers,
        { maxPeers: 1.5, __nativeBinding: stubBinding },
      ),
    /maxPeers must be a positive safe integer/,
  );
  assert.equal(calls, 0);
});

test("sorafsGatewayFetch rejects invalid or oversized stream tokens", () => {
  let calls = 0;
  const stubBinding = {
    sorafsGatewayFetch: () => {
      calls += 1;
      return createStubResult();
    },
  };
  for (const streamTokenB64 of [
    "not-base64!!",
    "A".repeat(4 * 1024 + 1),
    Buffer.alloc(2 * 1024 + 1).toString("base64"),
  ]) {
    const providers = [
      {
        name: "alpha",
        providerIdHex: PROVIDER_ID_HEX,
        gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
        baseUrl: "https://gateway.test/",
        streamTokenB64,
      },
    ];
    assert.throws(
      () =>
        sorafsGatewayFetch(
          MANIFEST_HEX,
          "sorafs.sf1@1.0.0",
          "[]",
          providers,
          { __nativeBinding: stubBinding },
        ),
      /streamTokenB64 must be exact canonical standard base64/i,
    );
  }
  assert.equal(calls, 0);
});

test("sorafsGatewayFetch accepts the exact stream-token wire ceiling", () => {
  let calls = 0;
  const providers = [PROVIDER_ID_HEX, SECOND_PROVIDER_ID_HEX].map(
    (providerIdHex, index) => ({
      name: `provider-${index}`,
      providerIdHex,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: `https://gateway-${index}.test/`,
      streamTokenB64: Buffer.alloc(2 * 1024).toString("base64"),
    }),
  );
  sorafsGatewayFetch(
    MANIFEST_HEX,
    "sorafs.sf1@1.0.0",
    "[]",
    providers,
    { __nativeBinding: { sorafsGatewayFetch: () => { calls += 1; return createStubResult(); } } },
  );
  assert.equal(calls, 1);
});

test("sorafsGatewayFetch rejects provider lists above the protocol ceiling", () => {
  const provider = {
    name: "alpha",
    providerIdHex: PROVIDER_ID_HEX,
    gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
    baseUrl: "https://gateway.test/",
    streamTokenB64: "dG9rZW4=",
  };
  assert.throws(
    () =>
      sorafsGatewayFetch(
        MANIFEST_HEX,
        "sorafs.sf1@1.0.0",
        "[]",
        Array.from({ length: 257 }, () => provider),
        { __nativeBinding: { sorafsGatewayFetch: () => createStubResult() } },
      ),
    /at most 256 entries/,
  );
});

test("sorafsGatewayFetch rejects fractional scoreboardNowUnixSecs", () => {
  let calls = 0;
  const stubBinding = {
    sorafsGatewayFetch: () => {
      calls += 1;
      return createStubResult();
    },
  };
  const providers = [
    {
      name: "alpha",
      providerIdHex: PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://gateway.test/",
      streamTokenB64: "dG9rZW4=",
    },
    {
      name: "beta",
      providerIdHex: SECOND_PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://beta-gateway.test/",
      streamTokenB64: "bWV0cmljc19hY2Nlc3M=",
    },
  ];
  assert.throws(
    () =>
      sorafsGatewayFetch(
        MANIFEST_HEX,
        "sorafs.sf1@1.0.0",
        "[]",
        providers,
        { scoreboardNowUnixSecs: 1.5, __nativeBinding: stubBinding },
      ),
    /scoreboardNowUnixSecs must be an integer/i,
  );
  assert.equal(calls, 0);
});

test("sorafsGatewayFetch forwards retryBudget zero to disable cap", () => {
  const calls = [];
  const stubResult = createStubResult();
  const stubBinding = {
    sorafsGatewayFetch: (...args) => {
      calls.push(args);
      return stubResult;
    },
  };
  const providers = [
    {
      name: "alpha",
      providerIdHex: PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://gateway.test/",
      streamTokenB64: "dG9rZW4=",
    },
    {
      name: "beta",
      providerIdHex: SECOND_PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://beta-gateway.test/",
      streamTokenB64: "YmltZXRyaWNz",
    },
  ];

  sorafsGatewayFetch(MANIFEST_HEX, "sorafs.sf1@1.0.0", "[]", providers, {
    retryBudget: 0,
    __nativeBinding: stubBinding,
  });

  assert.equal(calls.length, 1);
  const [, , , , nativeOptions] = calls[0];
  assert.ok(nativeOptions);
  assert.equal(nativeOptions.retry_budget, 0);
});

test("sorafsGatewayFetch surfaces structured multi-source errors", () => {
  const payload = {
    kind: "multi_source",
    code: "no_providers",
    message: "no providers available for multi-source fetch",
    retryable: false,
  };
  const stubBinding = {
    sorafsGatewayFetch: () => {
      throw new Error(JSON.stringify(payload));
    },
  };
  const providers = [
    {
      name: "alpha",
      providerIdHex: PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://gateway.test/",
      streamTokenB64: "dG9rZW4=",
    },
    {
      name: "beta",
      providerIdHex: SECOND_PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://beta-gateway.test/",
      streamTokenB64: "Y2hhbm5lbA==",
    },
  ];

  assert.throws(
    () =>
      sorafsGatewayFetch(MANIFEST_HEX, "sorafs.sf1@1.0.0", "[]", providers, {
        __nativeBinding: stubBinding,
      }),
    (error) => {
      assert.ok(error instanceof SorafsGatewayFetchError);
      assert.equal(error.code, "no_providers");
      assert.equal(error.retryable, false);
      assert.equal(error.chunkIndex, null);
      assert.equal(error.original?.message, JSON.stringify(payload));
      return true;
    },
  );
});

test("sorafsGatewayFetch rejects single-provider sessions without override", () => {
  const stubBinding = {
    sorafsGatewayFetch: () => createStubResult(),
  };
  assert.throws(
    () =>
      sorafsGatewayFetch(
        MANIFEST_HEX,
        "sorafs.sf1@1.0.0",
        "[]",
        [
          {
            name: "alpha",
            providerIdHex: PROVIDER_ID_HEX,
            gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
            baseUrl: "https://gateway.test/",
            streamTokenB64: "dG9rZW4=",
          },
        ],
        { __nativeBinding: stubBinding },
      ),
    /at least two gateway providers/,
  );
});

test("sorafsGatewayFetch validates option types", () => {
  const providers = [
    {
      name: "alpha",
      providerIdHex: PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://gateway.test/",
      streamTokenB64: "dG9rZW4=",
    },
    {
      name: "beta",
      providerIdHex: SECOND_PROVIDER_ID_HEX,
      gatewayPublicKeyHex: GATEWAY_PUBLIC_KEY_HEX,
      baseUrl: "https://beta-gateway.test/",
      streamTokenB64: "bWV0YQ==",
    },
  ];
  assert.throws(
    () =>
      sorafsGatewayFetch(
        MANIFEST_HEX,
        "sorafs.sf1@1.0.0",
        "[]",
        providers,
        "not-an-object",
      ),
    /options must be a plain object/i,
  );
});
