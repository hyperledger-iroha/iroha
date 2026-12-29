import crypto from "node:crypto";
import net from "node:net";

const SERVER_PATH = __SERVER_PATH__;
const CHALLENGE_LOCK_PREFIX = "/state/auth/challenges/_meta/consume_locks/";

__NODE_SNIPPET_2__

__NODE_SNIPPET_0__

function createAdapter() {
  const records = new Map();
  let blockChallengeLocks = true;
  return {
    get(key) {
      return records.has(key) ? records.get(key) : null;
    },
    put(key, value) {
      records.set(key, value);
    },
    putIfAbsent(key, value) {
      if (key.startsWith(CHALLENGE_LOCK_PREFIX) && blockChallengeLocks) {
        return false;
      }
      if (records.has(key)) {
        return false;
      }
      records.set(key, value);
      return true;
    },
    delete(key) {
      records.delete(key);
    },
    entries(prefix) {
      return Array.from(records.entries()).filter(([key]) => key.startsWith(prefix));
    },
    releaseChallengeLockBlock() {
      blockChallengeLocks = false;
    }
  };
}

async function waitForHealth(port) {
  for (let attempt = 0; attempt < 200; attempt += 1) {
    try {
      const response = await fetch(`http://127.0.0.1:${port}__HEALTH_ROUTE__`);
      if (response.status === 200) {
        return;
      }
    } catch {
      // keep retrying while process boots
    }
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error(`server failed healthcheck on port ${port}`);
}

__NODE_SNIPPET_1__

__NODE_SNIPPET_13__

async function main() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
  const publicKeyHex = publicKeyHexFromSpki(
    publicKey.export({ format: "der", type: "spki" })
  );
  const port = await freePort();

  process.env.AUTH_MODE = "strict";
  process.env.NODE_ENV = "production";
  process.env.SESSION_HMAC_KEY = "0123456789abcdef0123456789abcdef0123456789abcdef";
  process.env.AUTH_SESSION_TTL_SECS = "900";
  process.env.AUTH_CHALLENGE_TTL_SECS = "120";
  process.env.AUTH_CAPABILITY_MAP_JSON = JSON.stringify({ [publicKeyHex]: ["__CAPABILITY__"] });
  process.env.AUTH_REQUIRE_EXTERNAL_SHARED_STATE = "1";
  process.env.PUBLIC_BASE_URL = "http://127.0.0.1";

  const adapter = createAdapter();
  globalThis.__soracloudSharedStateAdapter = adapter;
  process.argv.push(`--port=${port}`);
  await import(SERVER_PATH);
  await waitForHealth(port);

  const challenge = await jsonRequest(port, "POST", "__AUTH_PREFIX__/challenge", {
    public_key: publicKeyHex
  });
  assert(challenge.status === 200, `challenge failed: ${JSON.stringify(challenge)}`);
  const signature = crypto
    .sign(null, Buffer.from(challenge.body.message, "utf8"), privateKey)
    .toString("hex");

  const { publicKey: otherPublicKey } = crypto.generateKeyPairSync("ed25519");
  const otherPublicKeyHex = publicKeyHexFromSpki(
    otherPublicKey.export({ format: "der", type: "spki" })
  );
  const principalMismatch = await jsonRequest(port, "POST", "__AUTH_PREFIX__/login", {
    public_key: otherPublicKeyHex,
    challenge_id: challenge.body.challenge_id,
    signature: "00".repeat(64)
  });
  assert(
    principalMismatch.status === 401,
    `principal mismatch should fail before challenge-lock acquisition: ${JSON.stringify(principalMismatch)}`
  );
  assert(
    principalMismatch.body?.code === "AUTH_CHALLENGE_PRINCIPAL_MISMATCH",
    `unexpected principal mismatch code: ${JSON.stringify(principalMismatch.body)}`
  );

  const blockedByLock = await jsonRequest(port, "POST", "__AUTH_PREFIX__/login", {
    public_key: publicKeyHex,
    challenge_id: challenge.body.challenge_id,
    signature
  });
  assert(
    blockedByLock.status === 401,
    `lock contention should fail closed: ${JSON.stringify(blockedByLock)}`
  );
  assert(
    blockedByLock.body?.code === "AUTH_CHALLENGE_REPLAYED",
    `unexpected lock contention code: ${JSON.stringify(blockedByLock.body)}`
  );

  adapter.releaseChallengeLockBlock();

  const login = await jsonRequest(port, "POST", "__AUTH_PREFIX__/login", {
    public_key: publicKeyHex,
    challenge_id: challenge.body.challenge_id,
    signature
  });
  assert(login.status === 200, `login should recover after lock release: ${JSON.stringify(login)}`);
  assert(login.setCookie && login.setCookie.includes("session="), "login must set session cookie");
}

main()
  .then(() => process.exit(0))
  .catch((error) => {
    console.error(error?.stack ?? String(error));
    process.exit(1);
  });
