import { spawn } from "node:child_process";
import crypto from "node:crypto";
import net from "node:net";

const SERVER_PATH = __SERVER_PATH__;

__NODE_SNIPPET_2__

__NODE_SNIPPET_0__

__NODE_SNIPPET_6__

__NODE_SNIPPET_14__

__NODE_SNIPPET_7__

__NODE_SNIPPET_3__

__NODE_SNIPPET_10__

__NODE_SNIPPET_9__

__NODE_SNIPPET_1__

__NODE_SNIPPET_13__

async function main() {
  let server = null;
  try {
    const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
    const publicKeyHex = publicKeyHexFromSpki(
      publicKey.export({ format: "der", type: "spki" })
    );
    const env = {
      AUTH_MODE: "strict",
      NODE_ENV: "development",
      SESSION_HMAC_KEY: "0123456789abcdef0123456789abcdef0123456789abcdef",
      AUTH_SESSION_TTL_SECS: "900",
      AUTH_CHALLENGE_TTL_SECS: "120",
      AUTH_CAPABILITY_MAP_JSON: "{}",
      AUTH_REQUIRE_EXTERNAL_SHARED_STATE: "0",
      PUBLIC_BASE_URL: "http://127.0.0.1"
    };

    server = startServer(env);
    const port = await waitForListeningPort(server);
    await waitForHealth(port);

    const challenge = await jsonRequest(port, "POST", "/api/auth/challenge", {
      public_key: publicKeyHex
    });
    assert(challenge.status === 200, `challenge failed: ${JSON.stringify(challenge)}`);
    const signature = crypto
      .sign(null, Buffer.from(challenge.body.message, "utf8"), privateKey)
      .toString("hex");
    const login = await jsonRequest(port, "POST", "/api/auth/login", {
      public_key: publicKeyHex,
      challenge_id: challenge.body.challenge_id,
      signature
    });
    assert(login.status === 200, `login failed: ${JSON.stringify(login)}`);
    assert(login.setCookie && login.setCookie.includes("session="), "login must set session cookie");
    const sessionCookie = login.setCookie.split(";")[0];

    const me = await jsonRequest(port, "GET", "/api/auth/me", undefined, {
      cookie: sessionCookie
    });
    assert(me.status === 200, `auth me should still succeed: ${JSON.stringify(me)}`);

    const privateState = await jsonRequest(port, "GET", "/api/private/state", undefined, {
      cookie: sessionCookie
    });
    assert(
      privateState.status === 403,
      `private route must fail when capability map is empty: ${JSON.stringify(privateState)}`
    );
    assert(
      privateState.body?.code === "AUTH_CAPABILITY_MAP_REQUIRED",
      `capability-map-required code mismatch: ${JSON.stringify(privateState.body)}`
    );
  } finally {
    await stopServer(server);
  }
}

main().catch((error) => {
  console.error(error?.stack ?? String(error));
  process.exit(1);
});
