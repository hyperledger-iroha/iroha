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
  | missingShare | wrongValue | tcReport | justification | restore | repeatedSignature
  | signing | incomplete | duplicateInstall
  deriving DecidableEq, Repr

structure Snapshot where
  time : Nat := 0
  originals : List (Nat × Event) := []
  justified : List (Nat × Nat) := []
  restored : List Nat := []
  installed : List (Nat × Value) := []

private def exactMask (mask : Nat) :=
  mask < 16 && members.countP (fun i => mask.testBit i) == 3

private def checkQC (s : Snapshot) (mask : Nat) (event : Event) : Except Failure Unit := do
  unless exactMask mask do throw .signers
  for signer in members do
    if mask.testBit signer && !s.originals.contains (signer, event) then throw .missingShare

private def addSignature (s : Snapshot) (p : Nat) (e : Event) : Except Failure Snapshot := do
  if s.originals.contains (p,e) then throw .repeatedSignature
  return {s with originals := (p,e) :: s.originals}

private def step (s : Snapshot) (row : Row) : Except Failure Snapshot := do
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
      !(s.restored.contains p) && !(s.installed.any (·.1 == p)) &&
      !(s.justified.contains (p, 0)) do throw .restore
    return {s with restored := p :: s.restored}
  | .install x mask =>
    if s.restored.isEmpty then throw .restore
    unless v == 1 do throw .context
    checkQC s mask (.commit v x)
    if s.installed.any (·.1 == p) then throw .duplicateInstall
    unless s.installed.all (·.2 == x) do throw .wrongValue
    return {s with installed := (p,x) :: s.installed}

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

private def completed (rows : List Row) :=
  match rows.findSome? Row.installedValue with
  | none => false
  | some x => members.all fun p => rows.any fun row => decide (row.installs p x)

private def transitions (rows : List Row) : Except Failure Unit := do
  let s ← rows.foldlM step {}
  unless !s.restored.isEmpty && members.all (fun p => s.originals.contains (p, .timeout 0 none)) do
    throw .incomplete

/-- Accept only a complete finite run. Both certificate phases need their original
matching shares. Four honest nodes must install a single value after an intact restart. -/
def check (rows : List Row) : Except Failure Unit :=
  match transitions rows with
  | .error err => .error err
  | .ok () => if !checkSigners rows then .error .signing
    else if completed rows then .ok () else .error .incomplete

private theorem finalChecks {rows : List Row} (ok : check rows = .ok ()) :
    checkSigners rows = true ∧ completed rows = true := by
  unfold check at ok
  split at ok
  · contradiction
  · repeat' split at ok <;> simp_all

/-- Every successful check supplies the honest-signing premise of the safety model
for every modeled validator's actual finite custody history. -/
theorem checkedSignerFollows {rows : List Row} (ok : check rows = .ok ()) {p : Nat} (hp : p < 4) :
    Signer.Follows (fun i => (signerEvents rows p)[i]?.getD .idle) := by
  apply Durability.checkedPrefixFollows
  exact List.all_eq_true.mp (finalChecks ok).1 p (List.mem_range.mpr hp)

/-- The bounded progress claim names an observed installation of one common value
at each of the four validators in this particular input trace. -/
theorem checkedProgress {rows : List Row} (ok : check rows = .ok ()) :
    ∃ x, ∀ p < 4, ∃ row ∈ rows, row.installs p x := by
  have done := (finalChecks ok).2
  unfold completed at done
  split at done
  · contradiction
  · rename_i x _
    refine ⟨x, fun p hp => ?_⟩
    obtain ⟨row, mem, yes⟩ := List.any_eq_true.mp (List.all_eq_true.mp done p (List.mem_range.mpr hp))
    exact ⟨row, mem, of_decide_eq_true yes⟩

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

/-- Decode one complete simulator export, including its fixed context and deadline. -/
def parse (input : String) : Except Failure (List Row) := do
  let lines := input.trimAscii.toString.splitOn "\n"
  let header :: tail := lines | throw .header
  unless header == "committee 4 1" do throw .header
  let footer :: revRows := tail.reverse | throw .deadline
  unless footer == s!"deadline {deadline}" do throw .deadline
  revRows.reverse.mapM (fun line => parseRow (line.splitOn " "))

end Sumeragi.Trace
