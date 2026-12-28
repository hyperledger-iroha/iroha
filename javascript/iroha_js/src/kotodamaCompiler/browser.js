import {
  KotodamaCompilerClient,
  selectCompilerCallOptions,
  validateCompilerOptions,
} from "./client.js";

export { KotodamaCompilerClient } from "./client.js";

/** Compile through an explicitly configured canonical Rust compiler service. */
export async function compileKotodamaProgram(source, options = {}) {
  options = validateCompilerOptions(source, options);
  if (!options.compilerUrl) {
    throw new Error(
      "browser Kotodama compilation requires compilerUrl; offline compilation is unsupported",
    );
  }
  return new KotodamaCompilerClient(options.compilerUrl, {
    ...(options.fetchImpl === undefined ? {} : { fetchImpl: options.fetchImpl }),
  }).compile(
    source,
    selectCompilerCallOptions(options),
  );
}
