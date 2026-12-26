// Use Rust's generated schema manifest as the independent Torii advert in tests.
import { readFileSync } from "node:fs";

const manifest = JSON.parse(readFileSync(
  new URL("../../../../fixtures/norito_rpc/schema_hashes.json", import.meta.url),
  "utf8",
));
export const signedTransactionSchemaHashHex = manifest.entries
  .find((entry) => entry.alias === "SignedTransaction")
  .schema_hash.slice(2);
