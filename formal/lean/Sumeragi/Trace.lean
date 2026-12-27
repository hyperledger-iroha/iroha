import Sumeragi.Durability

/-! Finite conformance oracle for the four-validator, first-height Rust rehearsal.
Every identifier is a canonical committee index. Values preserve both 256-bit
commitments. Rows follow original event order, including events at equal timestamps.
The producer authenticates the messages and extracts the applied QC's signer bitmap.
This checker verifies causal evidence and timely progress for the emitted run. -/
namespace Sumeragi.Trace

/-- The fixed virtual-clock bound of the Rust timeout and intact-restart rehearsal. -/
def deadline : Nat := 60000

inductive Action where
  | prepare (x : Value)
  | commit (x : Value)
  | timeout (reported : Option Nat)
  | learn (x : Value) (signers : Nat)
  | install (x : Value) (signers : Nat)
  | tc (high : Option Nat) (reports : List (Nat × Option Nat))
  | restart (reported : Option Nat)
  deriving DecidableEq, Repr

structure Row where
  time : Nat
  member : Nat
  height : Nat
  view : Nat
  action : Action
  deriving DecidableEq, Repr

/-- Original signer events and the verified locks effective at each signer. -/
def Row.signature (row : Row) : Option Event :=
  match row.action with
  | .prepare x => some (.prepare row.view x)
  | .commit x => some (.commit row.view x)
  | .timeout reported => some (.timeout row.view reported)
  | .learn x _ => some (.learn row.view x)
  | _ => none

def signerEvents (rows : List Row) (p : Nat) : List Event :=
  rows.filterMap (fun row => if row.member = p then row.signature else none)

private def members := List.range 4

inductive Failure where
  | header | deadline | row | integer | digest | report | context | clock | signers
  | missingShare | tcReport | justification | restore | repeatedSignature
  | signing | incomplete | duplicateInstall | silent
  deriving DecidableEq, Repr

structure Snapshot where
  time : Nat := 0
  originals : List (Nat × Event) := []
  justified : List (Nat × Nat) := []
  restored : List Nat := []
  installed : List Nat := []

private def exactMask (mask : Nat) :=
  mask < 16 && members.countP (fun i => mask.testBit i) == 3

private def checkQC (s : Snapshot) (mask : Nat) (event : Event) : Except Failure Unit := do
  unless exactMask mask do throw .signers
  for signer in members do
    if mask.testBit signer && !s.originals.contains (signer, event) then throw .missingShare

private def addSignature (s : Snapshot) (p : Nat) (e : Event) : Except Failure Snapshot := do
  if s.originals.contains (p,e) then throw .repeatedSignature
  return {s with originals := (p,e) :: s.originals}

private def step (needsRestart : Bool) (s : Snapshot) (row : Row) : Except Failure Snapshot := do
  let p := row.member
  let v := row.view
  unless row.height == 1 && p < 4 && v ≤ 1 do throw .context
  unless s.time ≤ row.time && row.time ≤ deadline do throw .clock
  let s := {s with time := row.time}
  match row.action with
  | .prepare x =>
    if v == 1 && !s.justified.contains (p, 0) then throw .justification
    addSignature s p (.prepare v x)
  | .commit x => addSignature s p (.commit v x)
  | .timeout h =>
    addSignature s p (.timeout v h)
  | .learn x mask =>
    checkQC s mask (.prepare v x)
    return s
  | .tc high reports =>
    -- In this rehearsal the view-zero timeout quorum carries no prepared block.
    unless v == 0 && high.isNone && reports.length == 3 do throw .tcReport
    let signers := reports.map Prod.fst
    unless signers.all (· < 4) && decide (signers.Pairwise (· < ·)) do throw .signers
    for (signer, h) in reports do
      unless h.isNone && s.originals.contains (signer, .timeout v h) do throw .tcReport
    return {s with justified := (p,v) :: s.justified}
  | .restart h =>
    unless v == 0 && h.isNone && s.originals.contains (p, .timeout v h) &&
      !(s.restored.contains p) && !(s.installed.contains p) &&
      !(s.justified.contains (p, 0)) do throw .restore
    return {s with restored := p :: s.restored}
  | .install x mask =>
    if needsRestart && s.restored.isEmpty then throw .restore
    unless v == 1 do throw .context
    checkQC s mask (.commit v x)
    if s.installed.contains p then throw .duplicateInstall
    return {s with installed := p :: s.installed}

private def checkSigners (rows : List Row) :=
  members.all fun p => Durability.checkSigningPrefix {} (signerEvents rows p)

def Row.installedValue (row : Row) : Option Value :=
  match row.action with
  | .install x _ => some x
  | _ => none

/-- The actual installation row observed for this peer, height and deadline. -/
def Row.installs (row : Row) (p : Nat) (x : Value) : Prop :=
  row.member = p ∧ row.height = 1 ∧ row.view = 1 ∧ row.time ≤ deadline ∧ row.installedValue = some x

instance (row : Row) (p : Nat) (x : Value) : Decidable (row.installs p x) := by
  unfold Row.installs
  infer_instance

private def completed (peers : List Nat) (rows : List Row) :=
  peers.all fun p => rows.any fun row => row.installedValue.any fun x => decide (row.installs p x)

private def transitions (peers : List Nat) (needsRestart : Bool) (rows : List Row) : Except Failure Unit := do
  let s ← rows.foldlM (step needsRestart) {}
  unless (!s.restored.isEmpty) == needsRestart &&
      peers.all (fun p => s.originals.contains (p, .timeout 0 none)) do
    throw .incomplete

private def checkRun (peers : List Nat) (needsRestart : Bool) (rows : List Row) : Except Failure Unit :=
  match transitions peers needsRestart rows with
  | .error err => .error err
  | .ok () => if !checkSigners rows then .error .signing
    else if completed peers rows then .ok () else .error .incomplete

/-- Accept only a complete intact-restart rehearsal. Both certificate phases need
their original matching shares. All four nodes must install a certified value. -/
def check := checkRun members true

private theorem finalChecks {peers needsRestart rows} (ok : checkRun peers needsRestart rows = .ok ()) :
    checkSigners rows = true ∧ completed peers rows = true := by
  unfold checkRun at ok
  split at ok
  · contradiction
  · repeat' split at ok <;> simp_all

/-- Every successful check supplies the honest-signing premise of the safety model
for every modeled validator's actual finite custody history. -/
theorem checkedSignerFollows {rows : List Row} (ok : check rows = .ok ()) {p : Nat} (hp : p < 4) :
    Signer.Follows (fun i => (signerEvents rows p)[i]?.getD .idle) := by
  apply Durability.checkedPrefixFollows
  exact List.all_eq_true.mp (finalChecks ok).1 p (List.mem_range.mpr hp)

private theorem completedProgress {peers rows} (done : completed peers rows = true) :
    ∀ p ∈ peers, ∃ x, ∃ row ∈ rows, row.installs p x := by
  intro p hp
  obtain ⟨row, mem, yes⟩ := List.any_eq_true.mp (List.all_eq_true.mp done p hp)
  cases val : row.installedValue with
  | none => simp [val] at yes
  | some x => exact ⟨x, row, mem, by simpa [val] using yes⟩

/-- Observed bounded installation at every member. Agreement is derived separately
from the certificate shares in the captured history. -/
theorem checkedProgress {rows : List Row} (ok : check rows = .ok ()) :
    ∀ p < 4, ∃ x, ∃ row ∈ rows, row.installs p x :=
  fun _ hp => completedProgress (finalChecks ok).2 _ (List.mem_range.mpr hp)

/-- The silent member is absent from event senders/recipients, each timeout report,
and both phases' exact signer masks. The silent rehearsal has no restart. -/
def Row.withoutSilent (row : Row) (silent : Nat) : Bool :=
  row.member != silent && match row.action with
    | .restart _ => false
    | .tc _ reports => reports.all (·.1 != silent)
    | .learn _ mask | .install _ mask => !mask.testBit silent
    | _ => true

private def silentPeers (silent : Nat) := members.filter (· != silent)

/-- Check the independent rehearsal with one continuously silent voter and
a live quorum of three. The Rust setup supplies the silent leader's canonical index. -/
def checkSilent (silent : Nat) (rows : List Row) : Except Failure Unit :=
  if silent < 4 && rows.all (·.withoutSilent silent) then checkRun (silentPeers silent) false rows
  else .error .silent

private theorem silentChecks {silent rows} (ok : checkSilent silent rows = .ok ()) :
    (silent < 4 ∧ rows.all (·.withoutSilent silent) = true) ∧
    checkRun (silentPeers silent) false rows = .ok () := by
  unfold checkSilent at ok
  split at ok
  · rename_i yes
    exact ⟨by simpa using yes, ok⟩
  · contradiction

/-- Every recorded share and event excludes the silent key. -/
theorem checkedSilence {silent rows} (ok : checkSilent silent rows = .ok ()) :
    silent < 4 ∧ ∀ row ∈ rows, row.withoutSilent silent = true := by
  obtain ⟨⟨range, silentRows⟩, _⟩ := silentChecks ok
  exact ⟨range, List.all_eq_true.mp silentRows⟩

theorem silentSignerFollows {silent rows} (ok : checkSilent silent rows = .ok ()) {p : Nat} (hp : p < 4) :
    Signer.Follows (fun i => (signerEvents rows p)[i]?.getD .idle) := by
  apply Durability.checkedPrefixFollows
  exact List.all_eq_true.mp (finalChecks (silentChecks ok).2).1 p (List.mem_range.mpr hp)

/-- Each of the three running members actually installed a value before
the pinned deadline, despite the absent leader. -/
theorem silentProgress {silent rows} (ok : checkSilent silent rows = .ok ()) :
    ∀ p < 4, p ≠ silent → ∃ x, ∃ row ∈ rows, row.installs p x := by
  intro p hp active
  exact completedProgress (finalChecks (silentChecks ok).2).2 p
    (List.mem_filter.mpr ⟨List.mem_range.mpr hp, by simpa using active⟩)

/-- Decimal counters and bitmaps are canonical unsigned integers. -/
private def number (token : String) : Except Failure Nat := do
  let some n := token.toNat? | throw .integer
  unless toString n == token do throw .integer
  return n

private def digest (token : String) : Except Failure Nat := do
  unless token.length == 64 do throw .digest
  let mut n := 0
  for ch in token.toList do
    let digit ← if '0' ≤ ch && ch ≤ '9' then pure (ch.toNat - '0'.toNat)
      else if 'a' ≤ ch && ch ≤ 'f' then pure (ch.toNat - 'a'.toNat + 10)
      else throw .digest
    n := 16 * n + digit
  return n

private def value (block result : String) : Except Failure Value := do
  return ⟨← digest block, ← digest result⟩

private def high (token : String) : Except Failure (Option Nat) :=
  if token == "-" then pure none else some <$> number token

private def report (token : String) : Except Failure (Nat × Option Nat) := do
  let [p,h] := token.splitOn ":" | throw .report
  return (← number p, ← high h)

private def parseAction (kind : String) (args : List String) : Except Failure Action := do
  match kind, args with
  | "prepare", [bh,r] => return .prepare (← value bh r)
  | "commit", [bh,r] => return .commit (← value bh r)
  | "learn", [bh,r,mask] => return .learn (← value bh r) (← number mask)
  | "install", [bh,r,mask] => return .install (← value bh r) (← number mask)
  | "timeout", [h] => return .timeout (← high h)
  | "restart", [h] => return .restart (← high h)
  | "tc", [h,a,b,c] => return .tc (← high h) (← [a,b,c].mapM report)
  | _, _ => throw .row

private def parseRow (tokens : List String) : Except Failure Row := do
  let t::kind::p::height::view::args := tokens | throw .row
  return ⟨← number t, ← number p, ← number height, ← number view, ← parseAction kind args⟩

private def inputBody (input : String) : Except Failure (List String) := do
  let lines := input.trimAscii.toString.splitOn "\n"
  let header :: tail := lines | throw .header
  unless header == "committee 4 1" do throw .header
  let footer :: revRows := tail.reverse | throw .deadline
  unless footer == s!"deadline {deadline}" do throw .deadline
  return revRows.reverse

/-- Decode the complete intact-restart simulator export. -/
def parse (input : String) : Except Failure (List Row) := do
  (← inputBody input).mapM (fun line => parseRow (line.splitOn " "))

/-- Decode the silent-leader export. Its second line identifies the missing key. -/
def parseSilent (input : String) : Except Failure (Nat × List Row) := do
  let label :: lines ← inputBody input | throw .header
  let ["silent", id] := label.splitOn " " | throw .header
  return (← number id, ← lines.mapM (fun line => parseRow (line.splitOn " ")))

end Sumeragi.Trace
