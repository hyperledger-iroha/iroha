// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import { win32 } from "node:path";

// Windows npm.cmd needs a command interpreter. Keep paths and registry arguments
// out of shell syntax by running npm's JavaScript CLI with the current Node.
export function npmCommand(args, { platform, execPath, env } = process) {
  if (platform !== "win32") return ["npm", args];
  const cli = env.npm_execpath ?? win32.join(win32.dirname(execPath), "node_modules/npm/bin/npm-cli.js");
  if (!win32.isAbsolute(cli) || win32.basename(cli).toLowerCase() !== "npm-cli.js") {
    throw new Error("Windows npm tasks require an absolute npm-cli.js entry point");
  }
  return [execPath, [cli, ...args]];
}
