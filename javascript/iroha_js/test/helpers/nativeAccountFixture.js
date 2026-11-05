import { readFileSync } from "node:fs";

const fixture = (name) => JSON.parse(readFileSync(new URL(`../fixtures/${name}`, import.meta.url)));
const projections = fixture("native_account_fixture_keys.json").rows;
const archives = fixture("native_account_inspection_archive_capture_v1.json");

export function nativeFixtureAccount(name) {
  const row = projections.find(({ purpose }) => purpose === name) ?? archives[name];
  if (!row) throw new Error(`Missing captured native test account ${name}`);
  return row;
}

export function nativeFixtureInspection(body, account) {
  const request = JSON.parse(body);
  if (request.account_id !== account.account_id) throw new Error("foreign account in native inspection test request");
  return {
    ...request,
    canonical_hex: account.canonical_hex,
    account_id_norito_base64: account.account_id_norito_base64,
    controller: { ...account.controller },
  };
}
