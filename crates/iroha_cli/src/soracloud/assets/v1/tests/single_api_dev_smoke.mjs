import { spawn } from "node:child_process";
import net from "node:net";

const SERVER_PATH = __SERVER_PATH__;

function assert(condition, message) {
  if (!condition) {
    throw new Error(message);
  }
}

async function freePort() {
  return await new Promise((resolve, reject) => {
    const probe = net.createServer();
    probe.once("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const address = probe.address();
      const port = typeof address === "object" && address ? address.port : 0;
      probe.close((closeError) => {
        if (closeError) {
          reject(closeError);
          return;
        }
        resolve(port);
      });
    });
  });
}

function startServer(port) {
  const child = spawn(process.execPath, [SERVER_PATH], {
    env: {
      ...process.env,
      PORT: String(port),
      SORACLOUD_HTTP_PORT: String(port)
    },
    stdio: ["ignore", "pipe", "pipe"]
  });
  let logs = "";
  child.stdout.on("data", (chunk) => {
    logs += chunk.toString("utf8");
  });
  child.stderr.on("data", (chunk) => {
    logs += chunk.toString("utf8");
  });
  return { child, logs: () => logs };
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitForExit(child, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (child.exitCode === null && Date.now() < deadline) {
    await sleep(25);
  }
}

async function stopServer(server) {
  if (!server || !server.child || server.child.exitCode !== null) {
    return;
  }
  server.child.kill("SIGTERM");
  await waitForExit(server.child, 800);
  if (server.child.exitCode === null) {
    server.child.kill("SIGKILL");
    await waitForExit(server.child, 1500);
  }
}

async function waitForHealth(port) {
  for (let attempt = 0; attempt < 160; attempt += 1) {
    try {
      const response = await fetch(`http://127.0.0.1:${port}/api/healthz`);
      if (response.status === 200) {
        return;
      }
    } catch {
      // keep retrying while process boots
    }
    await sleep(25);
  }
  throw new Error(`server failed healthcheck on port ${port}`);
}

// Send one request line as it stands. `fetch` would correct it. Returns the status line.
async function rawRequest(port, target) {
  return await new Promise((resolve, reject) => {
    const socket = net.connect(port, "127.0.0.1", () => {
      socket.write(`GET ${target} HTTP/1.1\r\nHost: [\r\nConnection: close\r\n\r\n`);
    });
    let answer = "";
    socket.setEncoding("utf8");
    socket.on("data", (chunk) => {
      answer += chunk;
    });
    socket.once("error", reject);
    socket.once("close", () => resolve(answer.split("\r\n")[0]));
  });
}

// No request may end the server, whatever its target and Host header are.
async function assertMalformedRequestsAreAnswered(port, healthPath) {
  for (const [target, status] of [
    ["//", "404"],
    ["http://[/", "400"],
    ["*", "400"],
    [healthPath, "200"]
  ]) {
    const answer = await rawRequest(port, target);
    assert(answer.includes(` ${status} `), `${target} was answered with "${answer}"`);
  }
}

async function main() {
  let server = null;
  try {
    const port = await freePort();
    server = startServer(port);
    await waitForHealth(port);

    await assertMalformedRequestsAreAnswered(port, "/api/healthz");

    const response = await fetch(`http://127.0.0.1:${port}/api/healthz`);
    const payload = await response.json();
    assert(response.status === 200, `healthz failed: ${JSON.stringify(payload)}`);
    assert(payload.route === "/api/healthz", "healthz route mismatch");
    assert(payload.runtime === "local_dev_shim", "healthz runtime mismatch");
  } finally {
    await stopServer(server);
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
