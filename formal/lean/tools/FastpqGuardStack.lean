import FastpqGuardControl

/-! Bound the active, aligned SP allocations on every chain of direct
calls in the ten captured functions. External diagnostics leave this
graph after rejection. This accounts for the caller up to their entry. -/
namespace Fastpq.Security.GuardStack
open GuardText
open GuardControl (table invokes)
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

def localSize (pc : Nat) :=
  if pc = validateEntry then 400
  else if pc = strictEntry then 592
  else if pc = canonicalEntry then 32
  else if pc = preimageEntry then 304
  else if pc = rootEntry then 224
  else if pc = pow58Entry then 496
  else if pc = squareNEntry ∨ pc = productEntry then 16
  else 0

def budget (pc : Nat) :=
  if pc = validateEntry then 1808
  else if pc = strictEntry then 1408
  else if pc = preimageEntry then 816
  else if pc = rootEntry then 736
  else if pc = pow58Entry then 512
  else localSize pc

/-- SUB / ADD SP,SP,#imm and the pre/post indexed paired transfers
which change SP in these routines. -/
def change (w : Nat) : Int :=
  if w/2^22 = 0x344 ∧ w%1024 = 1023 then w/1024%4096
  else if w/2^22 = 0x244 ∧ w%1024 = 1023 then -((w/1024%4096 : Nat) : Int)
  else if w = 0xa9ba6ffc then 96
  else if w = 0xa8c66ffc then -96
  else if w = 0xadbf0be0 then 32
  else if w = 0xa9bf4ff4 then 16
  else if w = 0xa8c14ff4 then -16
  else 0

def allocations (ws : List Nat) :=
  ws.zipIdx.filterMap fun (w,i) => if change w = 0 then none else some (i,change w)

def Frames : Prop :=
    table.map (fun row => allocations row.2.1) =
    [[(0,400),(66,-400)],[(0,304),(167,-304)],
     [(0,96),(7,496),(362,-496),(368,-96)],[(2,32),(75,-32)],
     [(0,224),(106,-224)],[],[(0,496),(128,-496)],
     [(0,16),(95,-16)],[],[(0,16),(128,-16)]] ∧
    allocations BorrowedLink.borrowed = [(2,272),(44,-272)]
  deriving Decidable

theorem frames : Frames := by decide +kernel

def safe (pc : Nat) (sites : List (Nat × Nat)) :=
  localSize pc % 16 == 0 && localSize pc ≤ budget pc &&
  sites.all fun site => localSize pc + budget site.2 ≤ budget pc

theorem edges : table.all (fun row => safe row.1 row.2.2) = true := by decide +kernel

inductive Usage : Nat → Nat → Prop where
  | stop (pc : Nat) : Usage pc (localSize pc)
  | call {pc ws sites i dst n} (body : (pc,ws,sites) ∈ table)
      (branch : (i,dst) ∈ invokes pc ws) (sub : Usage dst n) :
      Usage pc (localSize pc+n)

theorem bound {pc n : Nat} (trace : Usage pc n) :
    n % 16 = 0 ∧ n ≤ budget pc := by
  induction trace with
  | stop addr =>
    simp only [budget,localSize]
    repeat' first | split | omega
  | @call pc ws sites i dst n body branch _ ih =>
    have h := List.all_eq_true.mp edges (pc,ws,sites) body
    simp only [safe,Bool.and_eq_true,beq_iff_eq,decide_eq_true_eq] at h
    have calls := List.all_eq_true.mp GuardControl.direct (pc,ws,sites) body
    have same : invokes pc ws = sites := beq_iff_eq.mp (Bool.and_eq_true _ _ |>.mp calls).2
    rw [same] at branch
    have cost : localSize pc + budget dst ≤ budget pc :=
      of_decide_eq_true (List.all_eq_true.mp h.2 (i,dst) branch)
    omega

theorem adapter {n sp : Nat} (depth : 2848 ≤ sp) (trace : Usage validateEntry n) :
    272+n ≤ 2080 ∧ 768 ≤ sp-(272+n) ∧ (sp-(272+n))%16 = sp%16 := by
  obtain ⟨aligned,hi⟩ := bound trace
  change n ≤ 1808 at hi
  omega

structure Checked : Prop where
  code : Frames
  active : ∀ pc n, Usage pc n → n % 16 = 0 ∧ n ≤ budget pc
  fits : ∀ n sp, 2848 ≤ sp → Usage validateEntry n →
    272+n ≤ 2080 ∧ 768 ≤ sp-(272+n) ∧ (sp-(272+n))%16 = sp%16

theorem checked : Checked := ⟨frames,fun _ _ => bound,fun _ _ => adapter⟩

end Fastpq.Security.GuardStack
