import { spawn } from "node:child_process";
import crypto from "node:crypto";
import net from "node:net";

const SERVER_PATH = __SERVER_PATH__;
const FORWARDED_PROTO = "https";
const FORWARDED_HOST = "auth.example.internal";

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
      AUTH_CAPABILITY_MAP_JSON: JSON.stringify({ [publicKeyHex]: ["webapp.session.read"] }),
      AUTH_REQUIRE_EXTERNAL_SHARED_STATE: "0",
      PUBLIC_BASE_URL: ""
    };

    server = startServer(env);
    const port = await waitForListeningPort(server);
    await waitForHealth(port);

    const challenge = await jsonRequest(
      port,
      "POST",
      "/api/auth/challenge",
      { public_key: publicKeyHex },
      {
        "x-forwarded-proto": FORWARDED_PROTO,
        "x-forwarded-host": FORWARDED_HOST
      }
    );
    assert(challenge.status === 200, `challenge failed: ${JSON.stringify(challenge)}`);

    const signature = crypto
      .sign(null, Buffer.from(challenge.body.message, "utf8"), privateKey)
      .toString("hex");

    const mismatch = await jsonRequest(port, "POST", "/api/auth/login", {
      public_key: publicKeyHex,
      challenge_id: challenge.body.challenge_id,
      signature
    });
    assert(mismatch.status === 401, `origin mismatch should fail: ${JSON.stringify(mismatch)}`);
    assert(
      mismatch.body?.code === "AUTH_ORIGIN_MISMATCH",
      `origin mismatch code mismatch: ${JSON.stringify(mismatch.body)}`
    );

    const aligned = await jsonRequest(
      port,
      "POST",
      "/api/auth/login",
      {
        public_key: publicKeyHex,
        challenge_id: challenge.body.challenge_id,
        signature
      },
      {
        "x-forwarded-proto": FORWARDED_PROTO,
        "x-forwarded-host": FORWARDED_HOST
      }
    );
    assert(
      aligned.status === 200,
      `login with matching origin should succeed: ${JSON.stringify(aligned)}`
    );
    assert(aligned.setCookie && aligned.setCookie.includes("Secure"), "matching origin login should set Secure cookie");
    assert(aligned.setCookie.includes("HttpOnly"), "session cookie must be HttpOnly");
    assert(aligned.setCookie.includes("SameSite=Strict"), "session cookie must be SameSite=Strict");
    const sessionCookie = aligned.setCookie.split(";")[0];

    const matchingOriginPrivateState = await jsonRequest(
      port,
      "GET",
      "/api/private/state",
      undefined,
      {
        cookie: sessionCookie,
        "x-forwarded-proto": FORWARDED_PROTO,
        "x-forwarded-host": FORWARDED_HOST
      }
    );
    assert(
      matchingOriginPrivateState.status === 200,
      `private route should succeed when session/request origin match: ${JSON.stringify(matchingOriginPrivateState)}`
    );

    const mismatchedOriginPrivateState = await jsonRequest(
      port,
      "GET",
      "/api/private/state",
      undefined,
      { cookie: sessionCookie }
    );
    assert(
      mismatchedOriginPrivateState.status === 401,
      `session origin mismatch should fail on authenticated request: ${JSON.stringify(mismatchedOriginPrivateState)}`
    );
    assert(
      mismatchedOriginPrivateState.body?.code === "AUTH_REQUIRED",
      `session origin mismatch should surface AUTH_REQUIRED: ${JSON.stringify(mismatchedOriginPrivateState.body)}`
    );
  } finally {
    await stopServer(server);
  }
}

main().catch((error) => {
  console.error(error?.stack ?? String(error));
  process.exit(1);
});
