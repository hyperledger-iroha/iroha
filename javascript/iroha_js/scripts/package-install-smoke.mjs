#!/usr/bin/env node
import { spawn } from "node:child_process";
import assert from "node:assert/strict";
import { npmCommand } from "./npm-command.mjs";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { nativeBuildOutputPath } from "./build-native.mjs";
import {
  readNativeBuildProvenance,
  readNativeBuildSourceState,
  sha256NativeFile,
} from "./native-build-provenance.mjs";
import { verifyNativeBinding } from "../src/native.js";

import {
  acquireDistLock,
  buildDistribution,
  directoryDigest,
  releaseDistLock,
  validateDistOutputs,
} from "./build-dist.mjs";

const SCRIPT_PATH = fileURLToPath(import.meta.url);
const SCRIPT_DIR = resolve(SCRIPT_PATH, "..");
const ROOT = resolve(SCRIPT_DIR, "..");
const ALLOWED_RECIPE_PATHS = new Set([
  "recipes/iso_bridge_builder.mjs",
  "recipes/iso_bridge_context.mjs",
  "recipes/nexus_app_transfer.mjs",
  "recipes/README.md",
]);

function run(command, args, options = {}) {
  return new Promise((resolveRun, rejectRun) => {
    const child = spawn(command, args, {
      cwd: options.cwd,
      env: options.env ?? process.env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    const stdout = [];
    const stderr = [];
    child.stdout.on("data", (chunk) => stdout.push(chunk));
    child.stderr.on("data", (chunk) => stderr.push(chunk));
    child.once("error", rejectRun);
    child.once("close", (code, signal) => {
      const output = Buffer.concat(stdout).toString("utf8");
      const errors = Buffer.concat(stderr).toString("utf8");
      if (code !== (options.expectedExitCode ?? 0) || signal !== null) {
        rejectRun(
          new Error(
            `${command} ${args.join(" ")} failed with code=${code} signal=${signal}:\n${output}\n${errors}`,
          ),
        );
        return;
      }
      resolveRun({ stdout: output, stderr: errors });
    });
  });
}

function parsePackMetadata(stdout) {
  let parsed;
  try {
    parsed = JSON.parse(stdout);
  } catch (error) {
    throw new Error(`package smoke could not parse npm pack metadata: ${error.message}`);
  }
  const metadata = Array.isArray(parsed) ? parsed.at(-1) : parsed;
  if (!metadata?.filename || !Array.isArray(metadata.files)) {
    throw new Error("package smoke received incomplete npm pack metadata");
  }
  return metadata;
}

export function validatePackPaths(metadata) {
  const paths = new Set();
  for (const entry of metadata.files) {
    const path = entry?.path;
    if (
      typeof path !== "string" ||
      path.length === 0 ||
      isAbsolute(path) ||
      path.split(/[\\/]/u).includes("..") ||
      path.includes("\0")
    ) {
      throw new Error(`package smoke rejected unsafe tar entry: ${String(path)}`);
    }
    paths.add(path.replaceAll("\\", "/"));
  }
  for (const required of [
    "package.json",
    "atomic-private-settlement.d.ts",
    "private-settlement.d.ts",
    "index.d.ts",
    "ivm-artifact.d.ts",
    "kotodama-compiler.d.ts",
    "privacy-capabilities.d.ts",
    "repo-agreement.d.ts",
    "sumeragi-typed.d.ts",
    "dist/index.js",
    "dist/atomicPrivateSettlement.js",
    "dist/privateSettlement.js",
    "dist/ivmArtifact.js",
    "dist/kotodamaCompiler/browser.js",
    "dist/kotodamaCompiler/index.js",
    "dist/nexusApp.js",
    "dist/privacyCapabilities.js",
    "dist/boundedByteSnapshot.js",
    "dist/validationFeeTrust.js",
    "dist/sorafsOrderbookPreflight.js",
    "dist/sorafsOrderbookSubmission.js",
    "dist/sorafsOrderbookSubmission.d.ts",
    "dist/smartContractDeploymentSubmit.js",
    "dist/sumeragiTyped.js",
    "dist/tairaTestnetProfile.js",
    "nexus-app.d.ts",
    "recipes/iso_bridge_builder.mjs",
    "recipes/iso_bridge_context.mjs",
    "recipes/nexus_app_transfer.mjs",
  ]) {
    if (!paths.has(required)) {
      throw new Error(`package smoke missing required tar entry: ${required}`);
    }
  }
  for (const path of paths) {
    if (/(?:^|\/)wasm(?:\/|$)|\.wasm$/iu.test(path)
      || /(?:^|\/)(?:browserCodec(?:Runtime)?\.js|browser-codec\.d\.ts)$/u.test(path)) {
      throw new Error(`package smoke found forbidden browser codec artifact: ${path}`);
    }
    if (path.startsWith("src/") || path.startsWith("scripts/")) {
      throw new Error(`package smoke found unpublished development path: ${path}`);
    }
    if (path.startsWith("recipes/") && !ALLOWED_RECIPE_PATHS.has(path)) {
      throw new Error(`package smoke found forbidden non-portable recipe: ${path}`);
    }
  }
}

/** Match the installed loader's manifest to the completed production build, including Cargo.lock. */
export function assertKotodamaProducer(source, producer, verification, publishedHash) {
  assert.equal(source.sourceTreeClean, true);
  assert.equal(verification.ok, true, `compiler producer verification failed (${verification.status})`);
  assert.equal(verification.expectedSha256, publishedHash);
  assert.equal(verification.sha256, producer.native_sha256);
  assert.equal(verification.cargoProfile, "release");
  assert.equal(producer.cargo_profile, "release");
  assert.equal(verification.sourceTreeClean, true);
  assert.equal(producer.source_tree_clean, true);
  assert.equal(verification.sourceGitRevision, source.sourceGitRevision);
  assert.equal(producer.source_git_revision, source.sourceGitRevision);
  assert.equal(verification.sourceTreeSha256, source.sourceTreeSha256);
  assert.equal(producer.source_tree_sha256, source.sourceTreeSha256);
  assert.deepEqual(verification.macosBuild, producer.macos_build);
}

function kotodamaProducer() {
  const repoRoot = resolve(ROOT, "../..");
  const sourceState = readNativeBuildSourceState(repoRoot);
  const nativePath = nativeBuildOutputPath({ repoRoot, cargoProfile: "release", sourceState });
  const producer = readNativeBuildProvenance(nativePath);
  const manifestPath = join(ROOT, "native", "iroha_js_host.checksums.json");
  const verification = verifyNativeBinding(nativePath, { manifestPath });
  const published = verifyNativeBinding(join(ROOT, "native", "iroha_js_host.node"), { manifestPath });
  assert.equal(published.status, "verified");
  assertKotodamaProducer(sourceState, producer, verification, published.sha256);
  return {
    nativePath, producer, publishedHash: published.sha256,
    manifestHash: sha256NativeFile(manifestPath),
    cargoLockSha256: sha256NativeFile(join(repoRoot, "Cargo.lock")),
  };
}

async function main() {
  const kotodama = process.argv.includes("--native-kotodama");
  const wallet = process.argv.includes("--native-wallet");
  if ((kotodama || wallet) && (process.env.NODE_OPTIONS || process.env.IROHA_JS_NATIVE_DIR)) {
    throw new Error("installed native qualification requires an unoverridden native loader");
  }
  const originalProducer = kotodama ? kotodamaProducer() : undefined;
  const tempRoot = mkdtempSync(join(tmpdir(), "iroha-js-package-install-"));
  try {
    await buildDistribution({ root: ROOT });

    let packMetadata;
    let tarball;
    const readerLock = await acquireDistLock({ root: ROOT });
    try {
      const src = join(ROOT, "src");
      const dist = join(ROOT, "dist");
      validateDistOutputs(dist);
      const sourceDigest = directoryDigest(src);
      const distDigest = directoryDigest(dist);
      if (sourceDigest !== distDigest) {
        throw new Error(
          `package smoke requires exact src/dist parity (${sourceDigest} != ${distDigest})`,
        );
      }

      const packed = await run(
        ...npmCommand(["pack", "--ignore-scripts", "--json", "--pack-destination", tempRoot]),
        { cwd: ROOT },
      );
      packMetadata = parsePackMetadata(packed.stdout);
      validatePackPaths(packMetadata);
      tarball = join(tempRoot, packMetadata.filename);
    } finally {
      releaseDistLock(readerLock);
    }

    const consumerRoot = join(tempRoot, "consumer");
    mkdirSync(consumerRoot, { recursive: true });
    writeFileSync(
      join(consumerRoot, "package.json"),
      `${JSON.stringify({ private: true, type: "module" })}\n`,
      "utf8",
    );
    await run(
      ...npmCommand([
        "install",
        "--ignore-scripts",
        "--no-audit",
        "--no-fund",
        "--no-package-lock",
        "--omit=dev",
        tarball,
      ]),
      {
        cwd: consumerRoot,
        env: { ...process.env, npm_config_ignore_scripts: "true" },
      },
    );

    const smokeProgram = [
      'import * as sdk from "@iroha/iroha-js";',
      'import * as canonical from "@iroha/iroha-js/canonical-request";',
      'import * as artifact from "@iroha/iroha-js/ivm-artifact";',
      'import * as codec from "@iroha/iroha-js/transaction-codec";',
      'import * as nexus from "@iroha/iroha-js/nexus-app";',
      'import * as compiler from "@iroha/iroha-js/kotodama-compiler";',
      'import * as privacy from "@iroha/iroha-js/privacy-capabilities";',
      'import * as sumeragi from "@iroha/iroha-js/sumeragi-typed";',
      "const checks = [",
      '  ["AccountAddress", sdk.AccountAddress],',
      '  ["ToriiClient", sdk.ToriiClient],',
      '  ["createTairaLocalSigningContext", sdk.createTairaLocalSigningContext],',
      '  ["computeIvmArtifactHashes", artifact.computeIvmArtifactHashes],',
      '  ["buildCanonicalRequestHeaders", canonical.buildCanonicalRequestHeaders],',
      '  ["buildBrowserTransferPayload", codec.buildBrowserTransferPayload],',
      '  ["NexusAppClient", nexus.NexusAppClient],',
      '  ["KotodamaCompilerClient", compiler.KotodamaCompilerClient],',
      '  ["decodePrivacyExact12CapabilityManifestV1", privacy.decodePrivacyExact12CapabilityManifestV1],',
      '  ["getPrivacyExact12CapabilityManifestV1", privacy.getPrivacyExact12CapabilityManifestV1],',
      '  ["parseSumeragiStatusPayload", sumeragi.parseSumeragiStatusPayload],',
      "];",
      "for (const [name, value] of checks) {",
      '  if (typeof value !== "function") throw new Error(`missing packed export: ${name}`);',
      "}",
      'if (JSON.stringify(sdk.supportedCryptoAlgorithms()) !== JSON.stringify(["ed25519"])) {',
      '  throw new Error("clean packed install must advertise only portable Ed25519");',
      "}",
      "try {",
      '  sdk.generateKeyPair({ algorithm: "sm2" });',
      '  throw new Error("native-only crypto unexpectedly succeeded");',
      "} catch (error) {",
      '  if (error?.code !== "ERR_IROHA_NATIVE_BINDING" || !String(error.message).includes("IROHA_JS_NATIVE_DIR")) {',
      '    throw new Error(`packed native setup error is not actionable: ${error?.message ?? error}`);',
      "  }",
      "}",
      'if (!Object.isFrozen(sdk.TAIRA_TESTNET_PROFILE) ||',
      '    sdk.TAIRA_TESTNET_PROFILE.toriiBaseUrl !== "https://taira.sora.org" ||',
      '    Object.keys(sdk.TAIRA_TESTNET_PROFILE).length !== 6 ||',
      '    sdk.TAIRA_TESTNET_PROFILE.chainId !== "fc56984b-2be7-431d-840e-21514d1883f0" ||',
      '    sdk.TAIRA_TESTNET_PROFILE.i105Discriminant !== 369 ||',
      '    sdk.TAIRA_TESTNET_PROFILE.xorAssetDefinitionId !== "6TEAJqbb8oEPmLncoNiMRbLEK6tw" ||',
      '    sdk.TAIRA_TESTNET_PROFILE.xorAssetAlias !== "xor#universal" ||',
      '    sdk.TAIRA_TESTNET_PROFILE.xorAssetScale !== 9) {',
      '  throw new Error("packed Taira profile is missing or invalid");',
      "}",
      'const tairaNetworkId = sdk.NetworkId.parse("hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0");',
      "const tairaSigningContext = sdk.createTairaLocalSigningContext(tairaNetworkId);",
      "if (tairaSigningContext.networkId !== tairaNetworkId || tairaSigningContext.chainDiscriminant !== 369) {",
      '  throw new Error("packed Taira signing context does not preserve the deployed NetworkId");',
      "}",
      "if (sdk.computeIvmArtifactHashes !== artifact.computeIvmArtifactHashes) {",
      '  throw new Error("root and ivm-artifact subpath exports differ");',
      "}",
      "for (const [name, value] of Object.entries(codec)) {",
      '  if (sdk[name] !== value) throw new Error(`root and transaction-codec subpath export differ: ${name}`);',
      "}",
      'for (const name of ["getPrivacyCapabilitiesV1", "parsePrivacyCapabilitySnapshotV1", "decodePrivacyExact12CapabilityManifestV1", "getPrivacyExact12CapabilityManifestV1"]) {',
      '  if (Object.hasOwn(sdk, name)) throw new Error(`root leaks optional privacy export: ${name}`);',
      "}",
      'if (Object.hasOwn(sdk.ToriiClient.prototype, "getPrivacyCapabilitiesV1") ||',
      '    Object.hasOwn(sdk.ToriiBrowserClient.prototype, "getPrivacyCapabilitiesV1")) {',
      '  throw new Error("base clients leak optional privacy policy methods");',
      "}",
    ].join("\n");
    await run(process.execPath, ["--input-type=module", "--eval", smokeProgram], {
      cwd: consumerRoot,
      env: {
        ...process.env,
        IROHA_JS_NATIVE_DIR: join(tempRoot, "missing-native"),
      },
    });
    await run(
      process.execPath,
      [
        "--conditions=browser",
        "--input-type=module",
        "--eval",
        [
          'import { compileKotodamaProgram, KotodamaCompilerClient } from "@iroha/iroha-js/kotodama-compiler";',
          'if (typeof compileKotodamaProgram !== "function" || typeof KotodamaCompilerClient !== "function") {',
          '  throw new Error("missing browser-conditioned Kotodama compiler exports");',
          "}",
        ].join("\n"),
      ],
      { cwd: consumerRoot },
    );

    const installedRecipe = join(
      consumerRoot,
      "node_modules",
      "@iroha",
      "iroha-js",
      "recipes",
      "nexus_app_transfer.mjs",
    );
    // This portable installation has no platform binding. The source native
    // suite checks the complete recipe and exact payload/transaction goldens.
    // Here approval must fail before requesting a signature or submitting.
    const recipe = await run(process.execPath, [
      "--input-type=module",
      "--eval",
      [
        'import assert from "node:assert/strict";',
        'import { pathToFileURL } from "node:url";',
        'await assert.rejects(() => import(pathToFileURL(process.argv[1]).href), (error) => {',
        '  assert.equal(error.phase, "validation");',
        '  assert.equal(error.submissionState, "not_submitted");',
        '  assert.equal(error.cause?.code, "ERR_IROHA_NATIVE_BINDING");',
        '  assert.equal(error.cause?.nativeStatus, "missing_file");',
        '  return true;',
        '});',
      ].join("\n"),
      installedRecipe,
    ], {
      cwd: consumerRoot,
      env: {
        ...process.env,
        IROHA_JS_NATIVE_DIR: join(tempRoot, "missing-native"),
      },
    });
    if (/payload hash:|signed transaction hash:|final status:/u.test(recipe.stdout)) {
      throw new Error("packed Nexus recipe progressed without its required native binding");
    }

    const installedIsoBuilderRecipe = join(
      consumerRoot,
      "node_modules",
      "@iroha",
      "iroha-js",
      "recipes",
      "iso_bridge_builder.mjs",
    );
    const { ISO_PAYMENT_INTENT } = await import("../test/fixtures/isoNativePayment.js");
    const isoEnvironment = { ...process.env };
    for (const name of Object.keys(isoEnvironment)) {
      if (name.startsWith("ISO_")) delete isoEnvironment[name];
    }
    delete isoEnvironment.IROHA_JS_NATIVE_DIR;
    // Supply every retained business term so the installed recipe reaches its
    // canonical account validation. A portable install must fail there before
    // emitting XML or submitting; the native ISO suite covers successful output.
    const isoBuilder = await run(process.execPath, [installedIsoBuilderRecipe], {
      cwd: consumerRoot,
      expectedExitCode: 1,
      env: {
        ...isoEnvironment,
        ISO_KIND: "pacs.008",
        ISO_SUBMIT: "0",
        ISO_DRY_RUN: "1",
        ISO_MESSAGE_ID: "package-smoke-message",
        ISO_CREATION_TIME: "2026-01-01T00:00:00.000Z",
        ISO_INSTRUCTION_ID: "package-smoke-instruction",
        ISO_CURRENCY: "EUR",
        ISO_AMOUNT: "100.00",
        ISO_INSTG_BIC: "DEUTDEFF",
        ISO_INSTD_BIC: "COBADEFF",
        ISO_UETR: ISO_PAYMENT_INTENT.uetr,
        ISO_NETWORK_ID: ISO_PAYMENT_INTENT.nexusSettlement.networkId.toString(),
        ISO_EXPIRES_AT_HEIGHT: String(ISO_PAYMENT_INTENT.nexusSettlement.expiresAtHeight),
        ISO_SOURCE_ACCOUNT_ID: ISO_PAYMENT_INTENT.nexusSettlement.sourceAccountId,
        ISO_TARGET_ACCOUNT_ID: ISO_PAYMENT_INTENT.nexusSettlement.targetAccountId,
        ISO_ASSET_DEFINITION_ID: ISO_PAYMENT_INTENT.nexusSettlement.assetDefinitionId,
      },
    });
    if (!isoBuilder.stderr.includes("ERR_IROHA_NATIVE_BINDING") ||
        !/nativeStatus: ['"]missing_file['"]/u.test(isoBuilder.stderr)) {
      throw new Error(`packed ISO builder recipe did not report its missing native binding: ${isoBuilder.stderr}`);
    }
    if (isoBuilder.stdout.trim() !== "") {
      throw new Error("packed ISO builder recipe progressed without its required native binding");
    }

    if (wallet || kotodama) {
      // The installed consumers load an external, authenticated binding. A
      // local-unit addon is never eligible for package qualification.
      const originalNative = join(ROOT, "native", "iroha_js_host.node");
      const originalManifest = join(ROOT, "native", "iroha_js_host.checksums.json");
      const digest = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");
      const nativeHash = digest(originalNative);
      const manifestHash = digest(originalManifest);
      const manifest = JSON.parse(readFileSync(originalManifest, "utf8"));
      const entry = manifest.entries?.[`${process.platform}-${process.arch}`];
      if (entry?.source_tree_clean !== true || entry?.sha256 !== nativeHash) {
        throw new Error("installed native qualification requires the normally rebuilt clean-source addon and exact checksum manifest");
      }
      const nativeDirectory = join(tempRoot, "authenticated-native");
      mkdirSync(nativeDirectory, { mode: 0o700 });
      copyFileSync(originalNative, join(nativeDirectory, "iroha_js_host.node"));
      copyFileSync(originalManifest, join(nativeDirectory, "iroha_js_host.checksums.json"));
      const consumers = [];
      if (wallet) {
        copyFileSync(join(ROOT, "test/helpers/confidentialWalletNativeCases.js"), join(consumerRoot, "wallet-cases.mjs"));
        consumers.push(["installedConfidentialWallet.mjs", "installed-confidential-wallet"]);
      }
      if (kotodama) {
        assert.equal(nativeHash, originalProducer.publishedHash);
        assert.equal(manifestHash, originalProducer.manifestHash);
        assert.equal(digest(join(consumerRoot, "node_modules/@iroha/iroha-js/native/iroha_js_host.checksums.json")), manifestHash);
        for (const file of ["current_rust_contract_artifact.ko", "current_rust_contract_artifact.json"]) {
          copyFileSync(join(ROOT, "test/fixtures", file), join(consumerRoot, file));
        }
        copyFileSync(resolve(ROOT, "../../integration_tests/tests/threshold_escrow/drain.ko"), join(consumerRoot, "drain.ko"));
        consumers.push(["installedKotodama.mjs", "installed-kotodama"]);
      }
      for (const [file, kind] of consumers) {
        const consumer = join(consumerRoot, file);
        copyFileSync(join(ROOT, "test/fixtures", file), consumer);
        let result;
        try {
          result = await run(process.execPath, [consumer, nativeHash, manifestHash], {
            cwd: consumerRoot,
            env: { ...process.env, IROHA_JS_NATIVE_DIR: nativeDirectory },
          });
        } finally {
          if (kind === "installed-kotodama") assert.deepEqual(kotodamaProducer(), originalProducer);
        }
        const receipt = JSON.parse(result.stdout.trim());
        if (receipt.kind !== kind || receipt.passed !== 2 ||
            receipt.failed !== 0 || receipt.skipped !== 0 ||
            receipt.nativeSha256 !== nativeHash || receipt.loadedImageSha256 !== nativeHash ||
            receipt.nativeManifestSha256 !== manifestHash ||
            digest(originalNative) !== nativeHash || digest(originalManifest) !== manifestHash ||
            digest(join(nativeDirectory, "iroha_js_host.node")) !== nativeHash ||
            digest(join(nativeDirectory, "iroha_js_host.checksums.json")) !== manifestHash) {
          throw new Error(`${kind} qualification lost its exact artifact binding`);
        }
        if (kind === "installed-kotodama") {
          receipt.producer = originalProducer.producer;
          receipt.cargoLockSha256 = originalProducer.cargoLockSha256;
        }
        console.log(JSON.stringify({ ...receipt, tarballSha256: digest(tarball),
          sourceGitRevision: entry.source_git_revision, sourceTreeSha256: entry.source_tree_sha256 }));
      }
    }

    const packageJson = JSON.parse(readFileSync(join(ROOT, "package.json"), "utf8"));
    if (packMetadata.name !== packageJson.name || packMetadata.version !== packageJson.version) {
      throw new Error("package smoke metadata does not match package.json identity");
    }
    console.log(
      `[package-smoke] ${packMetadata.name}@${packMetadata.version}: ${packMetadata.entryCount} files, clean install/import passed`,
    );
  } finally {
    rmSync(tempRoot, { recursive: true, force: true });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === SCRIPT_PATH) {
  main().catch((error) => {
    console.error(error);
    process.exitCode = 1;
  });
}
