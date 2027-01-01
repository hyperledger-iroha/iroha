import FastpqDeployReloc

/-! Link the retained verifier object at two supplied arm64 Mach-O layouts.
The input is the sequence of object instructions and external relocation
rows, in section order for the words and file order for the rows. The
linker handles the zero-addend forms used here. It does not select the
object file, place sections or derive the symbol layout. -/
namespace Fastpq.Security.DeployRelink
set_option maxRecDepth 40000
set_option maxHeartbeats 4800000

/-- The two-word scalar copy and the 31-word exit are relocation-free.
The other inputs are the original object arrays, including both parts
of the group routine that contain unresolved instructions. -/
def object : List Nat :=
  ScalarLink.object ++ AffineLink.saved ++ ChallengeLink.object ++
  WideLink.object ++ AffineLink.object ++ GroupText.object.flatten ++ GroupText.exitCode

def records : List (Nat × Nat) :=
  GroupText.records ++ ChallengeLink.records ++ ScalarLink.records

/-- Offsets are relative to the start of the object text section. -/
def index (r : Nat × Nat) := (r.1 - ScalarLink.source) / 4

theorem extent :
    ScalarLink.source = 0x5940 ∧
    AffineLink.saveSource = ScalarLink.source + 4 * ScalarLink.object.length ∧
    ChallengeLink.source = AffineLink.saveSource + 4 * AffineLink.saved.length ∧
    WideLink.source = ChallengeLink.source + 4 * ChallengeLink.object.length ∧
    AffineLink.source = WideLink.source + 4 * WideLink.object.length ∧
    GroupText.source = AffineLink.source + 4 * AffineLink.object.length ∧
    GroupText.source + 4 * GroupText.object.flatten.length = ScalarLink.source + 4 * 5791 ∧
    GroupText.exitCode.length = 31 ∧ object.length = 5822 ∧ records.length = 19 := by
  decide +kernel

theorem sites : records.map index =
    [871,870,442,441,119,111,81,77,73,67,66,65,64,62,61,60,59,14,13] := by rfl

/-- Placement of the retained object's nine symbols in the daemon layout.
Only the last three initial-value vectors remain contiguous. -/
def resolve : Nat → Option Nat
  | 16 => some 0x113695be0
  | 17 => some 0x11362dea0
  | 18 => some 0x11362deb0
  | 19 => some 0x11362dec0
  | 20 => some 0x113695c00
  | 72 => some 0x100259860
  | 73 => some DeployReloc.updateEntry
  | 79 => some 0x113695c30
  | 80 => some 0x100259ad8
  | _ => none

def reference : Nat → Option Nat
  | 20 => some ScalarLink.target
  | 79 => some GroupText.table
  | n => ChallengeLink.resolve n

/-- The high byte of a Mach-O row carries type, external flag, width
and PC-relative flag. Require a matching PAGE21 and PAGEOFF12 for each
literal, and distinct descending addresses as in this object. -/
private def paired (rows : List (Nat × Nat)) (r : Nat × Nat) : Bool :=
  let sym := r.2 % 2^24
  match r.2 / 2^24 with
  | 0x3d => rows.contains (r.1 + 4, 0x4c * 2^24 + sym)
  | 0x4c => rows.any fun t => t.1 + 4 == r.1 && t.2 == 0x3d * 2^24 + sym
  | 0x2d => true
  | _ => false

/-- Encode the immediate from the supplied addresses. Checking the whole
unrelocated word verifies the register fields and excludes inline addends.
The only literal users in this object are ADD X3, ADD X14 and LDR Q0/Q1. -/
def encode (pc dst kind sym w : Nat) : Option Nat := do
  guard (pc % 4 = 0 ∧ pc < 2^64 ∧ dst < 2^64)
  if kind = 0x2d then
    guard (sym = 72 ∨ sym = 73 ∨ sym = 80)
    guard (w = 0x94000000 ∧ dst % 4 = 0 ∧ pc ≤ dst + 2^27 ∧ dst < pc + 2^27)
    return w + ((dst + 2^28 - pc) / 4) % 2^26
  let vector := 16 ≤ sym ∧ sym ≤ 19
  guard (vector ∨ sym = 20 ∨ sym = 79)
  if kind = 0x3d then
    let rd := if vector then 8 else if sym = 20 then 3 else 14
    guard (w = 0x90000000 + rd)
    let fromPage := pc / 4096
    let toPage := dst / 4096
    guard (fromPage ≤ toPage + 2^20 ∧ toPage < fromPage + 2^20)
    let pages := (toPage + 2^21 - fromPage) % 2^21
    return w + pages % 4 * 2^29 + pages / 4 * 32
  guard (kind = 0x4c)
  if vector then
    guard (w = 0x3dc00100 + sym % 2 ∧ dst % 16 = 0)
    return w + (dst % 4096) / 16 * 1024
  guard (w = if sym = 20 then 0x91000063 else 0x910001ce)
  return w + dst % 4096 * 1024

def patch (entry : Nat) (targets : Nat → Option Nat) (ws : List Nat)
    (r : Nat × Nat) : Option (List Nat) := do
  guard (ScalarLink.source ≤ r.1 ∧ r.1 < 2^31 ∧ r.1 % 4 = 0)
  let old ← ws[index r]?
  let sym := r.2 % 2^24
  let dst ← targets sym
  let w ← encode (entry + 4 * index r) dst (r.2 / 2^24) sym old
  return ws.set (index r) w

def linkAt (entry : Nat) (targets : Nat → Option Nat) (ws : List Nat)
    (rows : List (Nat × Nat)) : Option (List Nat) := do
  guard (ws.length = 5822 ∧ rows.length = 19 ∧ entry + 4 * ws.length ≤ 2^64)
  guard (ws.all fun w => w < 2^32)
  guard (rows.Pairwise fun r t => r.1 > t.1)
  guard (rows.all (paired rows))
  rows.foldlM (patch entry targets) ws

def link (ws : List Nat) (rows : List (Nat × Nat)) :=
  linkAt DeployReloc.entry resolve ws rows

private theorem other {entry : Nat} {targets : Nat → Option Nat} {ws out : List Nat}
    {rows : List (Nat × Nat)} {i : Nat}
    (done : rows.foldlM (patch entry targets) ws = some out)
    (skip : i ∉ rows.map index) : out[i]? = ws[i]? := by
  induction rows generalizing ws with
  | nil =>
    change some ws = some out at done
    rw [Option.some.inj done]
  | cons r rs ih =>
    simp only [List.map_cons,List.mem_cons,not_or] at skip
    rw [List.foldlM_cons] at done
    obtain ⟨t,step,next⟩ := Option.bind_eq_some_iff.mp done
    rw [ih next skip.2]
    simp only [patch,bind,Option.bind_eq_some_iff,pure,Option.some.injEq] at step
    obtain ⟨_,_,_,_,_,_,w,_,rfl⟩ := step
    exact List.getElem?_set_ne (Ne.symm skip.1)

/-- For any layout that links, each word outside a relocation is
identical to the one retained at the same object index. -/
theorem untouched {entry : Nat} {targets : Nat → Option Nat} {ws out : List Nat}
    {rows : List (Nat × Nat)} {i : Nat}
    (done : linkAt entry targets ws rows = some out)
    (skip : i ∉ rows.map index) : out[i]? = ws[i]? := by
  simp only [linkAt,bind,Option.bind_eq_some_iff] at done
  obtain ⟨_,_,_,_,_,_,_,_,e⟩ := done
  exact other e skip

theorem original : linkAt ScalarLink.entry reference object records = some GroupLink.body := by
  rfl

theorem linked : link object records = some DeployReloc.body := by
  rfl

#print axioms extent
#print axioms sites
#print axioms untouched
#print axioms original
#print axioms linked
end Fastpq.Security.DeployRelink
