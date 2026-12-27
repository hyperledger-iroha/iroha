import assert from "node:assert/strict";
import test from "node:test";

import { buildCamt052Message, buildPacs008Message, buildPacs009Message } from "../src/isoBridge.js";
import { ValidationError, ValidationErrorCode } from "../src/validationError.js";
import { ISO_PAYMENT_INTENT } from "./fixtures/isoNativePayment.js";

const header = { messageId: "msg", creationDateTime: "2026-02-01T00:00:00Z" };

function report(currency, value) {
  return buildCamt052Message({
    ...header,
    reportId: "report",
    account: { otherId: "ledger" },
    entries: [{ amount: { currency, value }, creditDebitIndicator: "DBIT" }],
  });
}

test("balances and entries retain their XML layout and indexed validation paths", () => {
  const row = { amount: { currency: "USD", value: "2.5" }, indicator: "crdt" };
  const base = { ...header, reportId: "report", account: { otherId: "ledger" } };
  const xml = buildCamt052Message({
    ...base,
    balances: [row],
    entries: [{ ...row, reference: "a & b\nnext" }],
  });
  const amount = '      <Amt Ccy="USD">2.50</Amt>\n      <CdtDbtInd>CRDT</CdtDbtInd>';
  assert.ok(xml.includes(`${amount}\n    </Bal>\n    <Ntry>\n${amount}\n      <Sts>BOOK</Sts>`));
  assert.ok(xml.includes("      <AcctSvcrRef>a &amp; b\n    next</AcctSvcrRef>"));

  for (const key of ["balances", "entries"]) {
    const bad = { ...row, creditDebitIndicator: "invalid" };
    assert.throws(() => buildCamt052Message({ ...base, [key]: [row, bad] }), {
      code: ValidationErrorCode.INVALID_STRING,
      path: `${key}[1].creditDebitIndicator`,
    });
  }
});

test("amounts require one explicit numeric value and never coerce objects or arrays", () => {
  for (const value of [[1.5], { toString: () => "1.50" }, null, undefined]) {
    assert.throws(() => report("USD", value), {
      code: ValidationErrorCode.INVALID_NUMERIC,
      path: "entries[0].amount.value",
    });
  }
  for (const build of [buildPacs008Message, buildPacs009Message]) {
    for (const amount of [
      { currency: "USD", amount: "1.50" },
      { currency: "USD", amount: "1.50", value: "100.00" },
    ]) {
      assert.throws(() => build({
        ...header,
        ...ISO_PAYMENT_INTENT,
        instructionId: "instr",
        instigatingAgent: { bic: "DEUTDEFF" },
        instructedAgent: { bic: "COBADEFF" },
        amount,
      }), { code: ValidationErrorCode.INVALID_OBJECT, path: "amount.amount" });
    }
  }
});

test("payment builders reject zero and sub-cent amounts while reports allow zero", () => {
  for (const build of [buildPacs008Message, buildPacs009Message]) {
    for (const value of [0.001, 0, "0.00", "00.0"]) {
      assert.throws(
        () => build({
          ...header,
          ...ISO_PAYMENT_INTENT,
          instructionId: "instr",
          instigatingAgent: { bic: "DEUTDEFF" },
          instructedAgent: { bic: "COBADEFF" },
          amount: { currency: "USD", value },
        }),
        { name: ValidationError.name, code: ValidationErrorCode.VALUE_OUT_OF_RANGE, path: "amount.value" },
      );
    }
  }
  assert.ok(report("USD", 0).includes('<Amt Ccy="USD">0.00</Amt>'));
});

test("account reports enforce identical currency precision for numbers and decimal strings", () => {
  for (const [currency, value, expected, excess] of [
    ["JPY", 100, "100", 100.1],
    ["USD", 1250.5, "1250.50", 1.235],
    ["BHD", 1.23, "1.230", 1.2345],
    ["CLF", 0.0001, "0.0001", 0.00001],
  ]) {
    assert.ok(report(currency, value).includes(`<Amt Ccy="${currency}">${expected}</Amt>`));
    assert.equal(report(currency, value), report(currency, String(value)));
    for (const amount of [excess, String(excess)]) {
      assert.throws(() => report(currency, amount), {
        name: ValidationError.name,
        code: ValidationErrorCode.VALUE_OUT_OF_RANGE,
        path: "entries[0].amount.value",
      });
    }
  }
});

test("large ISO amounts require decimal text beyond the safe integer range", () => {
  for (const value of [Number.MAX_SAFE_INTEGER + 1, 1e21]) {
    assert.throws(() => report("USD", value), {
      name: ValidationError.name,
      code: ValidationErrorCode.VALUE_OUT_OF_RANGE,
      path: "entries[0].amount.value",
    });
  }
  assert.ok(report("USD", "9007199254740993.01").includes('<Amt Ccy="USD">9007199254740993.01</Amt>'));
});
