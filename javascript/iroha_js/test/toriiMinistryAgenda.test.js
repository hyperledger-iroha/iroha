//! Proposal validation runs before Torii requests or credential checks.
import assert from "node:assert/strict";
import test from "node:test";
import { ToriiClient } from "../src/toriiClient.js";
import { ValidationErrorCode } from "../src/validationError.js";

test("agenda drafts report the first invalid field, including nested array positions", async () => {
  const client = new ToriiClient("https://torii.example", { fetchImpl: assert.fail });
  const target = { label: "archive", hash_family: "example", hash_hex: "ab".repeat(16), reason: "report" };
  const source = { kind: "url", uri: "https://evidence.example" };
  const proposal = {
    version: 1, proposal_id: "AC-2026-002", submitted_at_unix_ms: 1n,
    language: "en", action: "amend-policy",
    summary: { title: "Amendment", motivation: "Report", expected_impact: "Review" },
    targets: [target], evidence: [source], submitter: { name: "Analyst", contact: "desk" },
  };
  for (const [patch, field, reason, code = ValidationErrorCode.INVALID_STRING] of [
    [{ version: 2 }, "version", "must be exactly 1", ValidationErrorCode.VALUE_OUT_OF_RANGE],
    [{ action: "edit", summary: {} }, "action", "is unsupported"],
    [{ summary: { title: " " } }, "summary.title", "must contain non-whitespace text"],
    [{ summary: { title: "Title" } }, "summary.motivation", "must contain non-whitespace text"],
    [{ tags: ["spam", "other"] }, "tags[1]", "is unsupported"],
    [{ targets: [] }, "targets", "must be a non-empty array", ValidationErrorCode.INVALID_OBJECT],
    [{ targets: [target, { ...target, hash_family: "EXAMPLE" }] }, "targets[1]",
      "duplicates an earlier target", ValidationErrorCode.INVALID_OBJECT],
    [{ evidence: [source, { kind: "other" }] }, "evidence[1].kind", "is unsupported"],
    [{ evidence: [{ ...source, kind: "attachment" }] }, "evidence[0].digest_blake3_hex",
      "is required for attachment"],
    [{ submitter: { ...proposal.submitter, organization: 1 } }, "submitter.organization", "must be a string or null"],
    [{ submitter: { ...proposal.submitter, organization: null }, duplicates: ["a", null] },
      "duplicates[1]", "must be a string"],
  ]) {
    const path = `draftMinistryAgendaProposal payload.proposal.${field}`;
    await assert.rejects(
      client.draftMinistryAgendaProposal({ proposal: { ...proposal, ...patch }, authority: "analyst" }),
      { name: "ValidationError", code, path, message: `${path} ${reason}` },
    );
  }
});
