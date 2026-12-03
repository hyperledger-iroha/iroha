import Lean
import ParliamentUpgrade.ReceiptRefinement

/-! Concrete Rust syntax for the receipt custody instructions interpreted in the proof.
Each Result propagation, early return and Vec mutation occupies its place in the same program. -/

open ParliamentUpgrade.ReceiptRefinement

private def statusName : Status → String
  | .Active => "Active"
  | .Certified => "Certified"
  | .Rejected => "Rejected"
  | .Enacted => "Enacted"
  | .Superseded => "Superseded"
  | .ExecutionFailed => "ExecutionFailed"

private def condition : Condition → String
  | .zeroHeight => "self.anchor.height == 0"
  | .statusOutside ss =>
    "!matches!(self.status," ++ String.intercalate " | " (ss.map fun s =>
      "GovernanceAttemptStatusV1::" ++ statusName s) ++ ")"
  | .otherBlock =>
    "receipt.anchor.height != self.height || receipt.anchor.timestamp_ms != self.timestamp_ms"
  | .outOfOrder =>
    "self.receipts.last().is_some_and(|last| receipt.anchor.position <= last.anchor.position)"
  | .repeated =>
    "self.receipts.iter().any(|held| held.governance_attempt_id == receipt.governance_attempt_id)"
  | .badSize =>
    "!u64::try_from(bytes).is_ok_and(|bytes| bytes <= RUNTIME_ENACTMENT_RECEIPT_MAX_BYTES_V1)"
  | .full => "!self.fits()"

private def failure : Failure → String
  | .zeroHeight => "RuntimeEnactmentReceiptErrorV1::ZeroHeight"
  | .nonterminal => "RuntimeEnactmentReceiptErrorV1::NonterminalOutcome"
  | .otherBlock => "Error::OtherBlock"
  | .position => "Error::Position"
  | .duplicateAttempt => "Error::DuplicateAttempt"
  | .oversized => "Error::Oversized"
  | .capacity => "Error::Capacity"
  | .allocation => "Error::Allocation"

private def command : Command → String
  | .reject cond why => "if " ++ condition cond ++ " { return Err(" ++ failure why ++ "); }"
  | .validate => "receipt.validate().map_err(Error::Receipt)?;"
  | .measure => "let bytes = norito::canonical_frame_len(&receipt).map_err(|_| Error::Oversized)?;"
  | .reserve n => s!"self.receipts.try_reserve({n}).map_err(|_| Error::Allocation)?;"
  | .push => "self.receipts.push(receipt);"

private def code (cs : List Command) := String.intercalate "\n" (cs.map command) ++ "\nOk(()) }"

def main : IO Unit := IO.println <| Lean.Json.compress <| Lean.Json.mkObj [
  ("status", "#[derive(Clone, Copy, PartialEq, Eq)] pub enum GovernanceAttemptStatusV1 {"
    ++ String.intercalate "," ([Status.Active, .Certified, .Rejected, .Enacted, .Superseded,
      .ExecutionFailed].map statusName) ++ ",}"),
  ("count", s!"pub const RUNTIME_ENACTMENT_RESULTS_PER_BLOCK_V1: u32 = {maxCount};"),
  ("frame", s!"pub const RUNTIME_ENACTMENT_RECEIPT_MAX_BYTES_V1: u64 = {maxFrame};"),
  ("fits", "#[must_use] pub fn fits(&self) -> bool { u64::try_from(self.receipts.len()).unwrap_or(u64::MAX) < u64::from(RUNTIME_ENACTMENT_RESULTS_PER_BLOCK_V1) }"),
  ("validate", "pub fn validate(&self) -> Result<(), RuntimeEnactmentReceiptErrorV1> { " ++ code validateCode),
  ("admit", "pub fn admit(&mut self, receipt: RuntimeEnactmentReceiptV1,) -> Result<(), RuntimeEnactmentResultsErrorV1> { use RuntimeEnactmentResultsErrorV1 as Error; " ++ code admitCode),
  ("new", "#[must_use] pub const fn new(height: u64, timestamp_ms: u64) -> Self { Self { height, timestamp_ms, receipts: Vec::new(), } }"),
  ("finish", "#[must_use] pub fn finish(self) -> Vec<RuntimeEnactmentReceiptV1> { self.receipts }")]
