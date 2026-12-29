// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

// Kept out of the public API. Only the verified, immutable review produced in
// the wallet is displayed. No transaction bytes, keys or signing API enter the DOM.
const styles = `
:host { all: initial; color-scheme: light; }
* { box-sizing: border-box; }
dialog {
  width: min(720px, 94vw); max-width: none; max-height: 94dvh; margin: auto;
  padding: 0; border: 1px solid #dce3eb; border-radius: 20px; color: #162638;
  background: #fff; box-shadow: 0 24px 84px #05152538; overflow: hidden;
  font: 15px/1.42 system-ui, sans-serif; text-align: left; font-variant-numeric: tabular-nums;
}
dialog[open] { display: flex; flex-direction: column; }
dialog::backdrop { background: #071727b5; }
header, footer { flex-shrink: 0; padding: 20px 26px; }
header { border-bottom: 1px solid #dde4ec; }
h1, h2, p, dl, dd { margin: 0; }
h1 { font-size: 26px; font-weight: 680; letter-spacing: -.6px; }
h2 { font-size: 17px; margin: 20px 0 8px; }
p { color: #46596d; }
.status { display: flex; flex-wrap: wrap; align-items: center; gap: 5px 12px; margin: 0 0 8px; }
.verified { background: #e5f5ee; color: #046144; border-radius: 6px; padding: 4px 8px; font-size: 13px; font-weight: 650; }
.suite { color: #495e72; font-size: 13px; }
main { padding: 0 26px 18px; overflow-y: auto; overscroll-behavior: contain; }
dt, th { color: #45586e; font-size: 13px; font-weight: 600; }
dd { margin: 2px 0 10px; }
code, td, dd, strong { overflow-wrap: anywhere; white-space: normal; }
code { font: 13px/1.5 ui-monospace, monospace; }
.fee { background: #f0f5fc; padding: 14px 16px; border-radius: 12px; margin: 18px 0 14px;
  display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 8px 14px; }
.fee div:last-child { grid-column: 1 / -1; }
.fee strong { font-size: 22px; display: block; margin: 2px 0 4px; }
.fee dd { margin: 0; }
table { width: 100%; table-layout: fixed; border-collapse: collapse; }
th, td { text-align: left; padding: 9px 0; vertical-align: top; border-bottom: 1px solid #dde4ec; }
th:first-child { width: 44px; }
th:last-child, td:last-child { width: 24%; padding-left: 12px; text-align: right; }
td:last-child { font-weight: 620; }
.winner { display: block; color: #066249; font-size: 13px; font-weight: 650; }
details { margin-top: 16px; }
summary { cursor: pointer; font-weight: 600; padding: 4px 0 12px; }
footer { display: flex; gap: 10px; align-items: center; border-top: 1px solid #dde4ec; }
time { color: #4a5c70; font-size: 14px; margin-right: auto; }
button { font: inherit; font-weight: 600; cursor: pointer; padding: 11px 17px;
  background: white; border: 1px solid #c2cedb; border-radius: 10px; color: #22394e; min-height: 44px; }
.approve { background: #0949a1; border-color: #0949a1; color: white; }
button:hover { background: #edf4fb; }
.approve:hover { background: #073b83; }
:focus-visible { outline: 3px solid #487fce; outline-offset: 3px; }
@media (max-width: 540px), (max-height: 560px) {
  header, footer { padding: 12px 15px; }
  main { padding: 0 15px 12px; }
  h1 { font-size: 21px; }
  .fee strong { font-size: 18px; }
  footer { flex-wrap: wrap; }
  time { width: 100%; }
  button { flex: 1; padding-inline: 10px; }
  th:first-child { width: 34px; }
}
`;

function node(name, text, className) {
  const element = document.createElement(name);
  if (text !== undefined) element.textContent = text;
  if (className) element.className = className;
  return element;
}

function field(list, label, value) {
  const description = node("dd");
  description.append(node("code", value));
  list.append(node("dt", label), description);
}

function renderAwards(main, review) {
  const paid = review.payoutPolicy === "equal_winners_or_refund";
  const awardTitle = paid ? (review.refund ? "Refunds" : "Awards") : "Result without payouts";
  main.append(node("h2", awardTitle));
  if (paid) {
    main.append(node("p", `${review.pool} XOR from existing stakes · ${review.stake} XOR per entrant`));
  }
  main.append(node("p", `Result fixed at tick ${review.terminalTick} · History through tick ${review.acceptedThroughTick}`));
  const table = node("table");
  table.setAttribute("aria-label", "Original slots and amounts payable");
  const labels = node("tr");
  for (const title of ["Slot", "Entrant account", "XOR"]) {
    const label = node("th", title);
    label.scope = "col";
    labels.append(label);
  }
  const tableHead = node("thead");
  tableHead.append(labels);
  const rows = node("tbody");
  for (const entrant of review.entrants) {
    const row = node("tr");
    const account = node("td");
    account.append(node("code", entrant.account));
    if (entrant.winner) account.append(node("span", "Winner", "winner"));
    row.append(node("td", String(entrant.slot)), account, node("td", entrant.amount));
    rows.append(row);
  }
  table.append(tableHead, rows);
  main.append(table);
}

function renderReview(review) {
  const claim = review.operation === "ClaimGamePayoutV1";
  const host = node("div");
  const root = host.attachShadow({ mode: "closed" });
  const dialog = node("dialog");
  const heading = node("h1", claim ? "Approve Stock payout" : "Approve Stock settlement");
  heading.id = "stock-title";
  dialog.setAttribute("aria-labelledby", heading.id);
  const header = node("header");
  const status = node("div", undefined, "status");
  status.append(node("span", claim ? "✓ Award verified" : "✓ Replay verified", "verified"), node("span", "ML-DSA-65", "suite"));
  header.append(status, heading);

  const main = node("main");
  main.tabIndex = 0;
  main.setAttribute("aria-label", claim ? "Verified payout details" : "Verified settlement details");
  const fee = node("dl", undefined, "fee");
  const cost = node("div");
  const maximum = node("dd");
  maximum.append(node("strong", `${review.maxFee} XOR`));
  cost.append(node("dt", review.feeSponsor ? "Fee limit, paid by a sponsor" : "Your fee limit"), maximum);
  const pool = node("div");
  const total = node("dd");
  total.append(node("strong", `${claim ? review.amount : review.pool} XOR`));
  pool.append(node("dt", claim ? "Owner receives" : "Stake pool"), total);
  const asset = node("div");
  field(asset, "XOR asset", review.feeAssetDefinitionId);
  fee.append(cost, pool, asset);
  const binding = node("dl");
  if (claim) {
    field(binding, `Recipient · original slot ${review.slot}`, review.owner);
  } else {
    const winners = review.entrants.filter(entry => entry.winner).map(entry => entry.slot);
    const result = review.refund ? "All stakes refunded" : winners.length > 0
      ? `Winning ${winners.length === 1 ? "slot" : "slots"} ${winners.join(", ")}`
      : "No winners";
    field(binding, "Verified result", `${result} · ${review.entrants.length} entrants`);
  }
  field(binding, "Your signing account", review.authority);
  if (review.feeSponsor) {
    field(binding, "Fee sponsor", `${review.feeSponsor.programId} · revision ${review.feeSponsor.programRevision}`);
  }
  field(binding, "Network", review.networkId);
  field(binding, "Session", review.sessionId);
  field(binding, "Finalized revision", review.revision);
  main.append(fee, binding);

  if (claim) {
    const receipt = node("dl");
    field(receipt, "Original award", `${review.award} XOR`);
    field(receipt, "Outstanding session liability", `${review.liability} XOR`);
    field(receipt, "Settled at block", review.terminalHeight);
    main.append(node("h2", "Full remaining payout to the original owner"), receipt);
  } else {
    renderAwards(main, review);
  }
  const details = node("details");
  const commitments = node("dl");
  for (const [label, value] of [
    ["Application", review.applicationId], ["Execution profile", review.profileId],
    ["Finalized session digest", review.sourceDigestHex],
    ...(claim ? [] : [
      ["Manifest", review.manifestHash], ["Roster", review.rosterHash],
      ["Transcript", review.transcriptRoot], ["Dispute history", review.disputeRoot],
      ["Outcome", review.outcomeHash],
    ]),
    ["Transaction signing hash", review.payloadHashHex],
    ["Expires at", new Date(Number(review.expiresAtMs)).toISOString()],
  ]) field(commitments, label, value);
  details.append(node("summary", "Proof and transaction details"), commitments);
  main.append(details);

  const footer = node("footer");
  const timer = node("time");
  timer.dateTime = new Date(Number(review.expiresAtMs)).toISOString();
  const cancel = node("button", "Cancel");
  const approve = node("button", "Approve", "approve");
  cancel.type = approve.type = "button";
  cancel.autofocus = true;
  footer.append(timer, cancel, approve);
  dialog.append(header, main, footer);
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(styles);
  root.adoptedStyleSheets = [sheet];
  root.append(dialog);
  return { host, dialog, cancel, approve, timer };
}

let promptOpen = false;

/** Run only inside the wallet's own local top-level secure renderer. */
export async function requestStockConsent(review, isCurrent, signal) {
  if (typeof window === "undefined" || !window.isSecureContext || window.top !== window
      || !document.body || promptOpen) return false;
  promptOpen = true;
  try {
    const { host, dialog, cancel, approve, timer } = renderReview(review);
    if (typeof dialog.showModal !== "function") return false;
    const events = new AbortController();
    const options = { signal: events.signal };
    let interval;
    try {
      document.body.append(host);
      dialog.showModal();
      cancel.focus({ preventScroll: true });
      return await new Promise(resolve => {
        const reject = () => resolve(false);
        function current() {
          const remaining = Number(review.expiresAtMs) - Date.now();
          timer.textContent = `Expires in ${Math.max(0, Math.ceil(remaining / 1000))}s`;
          try {
            return remaining > 0 && !signal?.aborted && document.visibilityState === "visible"
              && dialog.isConnected && dialog.open && isCurrent() === true;
          } catch {
            return false;
          }
        }
        function tick() {
          if (!current()) reject();
        }
        cancel.addEventListener("click", reject, options);
        dialog.addEventListener("cancel", reject, options);
        dialog.addEventListener("close", reject, options);
        window.addEventListener("pagehide", reject, options);
        document.addEventListener("visibilitychange", tick, options);
        signal?.addEventListener("abort", reject, options);
        approve.addEventListener("click", event => {
          resolve(event.isTrusted && document.hasFocus() && current());
        }, options);
        interval = window.setInterval(tick, 250);
        tick();
      });
    } finally {
      window.clearInterval(interval);
      events.abort();
      if (dialog.open) dialog.close();
      host.remove();
    }
  } finally {
    promptOpen = false;
  }
}
