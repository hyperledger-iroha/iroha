import FastpqDeployArgsMachine
import FastpqDeployArgsFetch

/-! Set up the first call from the verifier's MOV instructions. On return,
issue the next call from the bank restored by the update callee. Only
X19–X22 are live in the argument blocks. X30 identifies the next PC. -/
namespace Fastpq.Security.DeployUpdate
open ScalarMachine (Caller)
open WideStack (Stack sp)
open IteratorMapping (Process)
open DeployArgs (Args Op File issue saved saves blocks expected)
open DeployService (Resident)
open DeployReloc (entry)
open ContextUpdate (Saved)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

structure Code where
  before : List Op
  calls : List Op

def decode (s : Nat) (m : Process) : Option Code := do
  let (xs,ys) ← DeployArgs.fetch s m
  let before ← xs.mapM DeployArgs.decode
  let calls ← ys.mapM DeployArgs.decode
  return ⟨before,calls⟩

def bank (a : Caller) (s : Nat) (v : Nat → Nat) (before : List Op) : Option Saved := do
  let t ← saved a before
  let x19 ← t 19
  let x20 ← t 20
  let x21 ← t 21
  let x22 ← t 22
  return {x19,x20,x21,x22, x23 := v 23, x24 := v 24, x29 := v 29, x30 := s+entry+4*70}

def startBank (a : Caller) (s : Nat) (v : Nat → Nat) : Saved :=
  ⟨(a.reg 1).toNat,(a.reg 0).toNat,(a.reg 3).toNat,(a.reg 2).toNat,
    v 23,v 24,v 29,s+entry+4*70⟩

def file (r : Saved) : File
  | 19 => some r.x19
  | 20 => some r.x20
  | 21 => some r.x21
  | 22 => some r.x22
  | _ => none

def issueAt (s base : Nat) (r : Saved) (code : List Op) :=
  issue s base r.x30 (file r) code

theorem bank_eq (a : Caller) (s : Nat) (v : Nat → Nat) :
    bank a s v saves = some (startBank a s v) := by
  rw [bank,DeployArgs.beginEq]
  rfl

theorem decoded {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d) :
    decode s m = some ⟨saves,blocks⟩ := by
  simp only [decode,DeployArgs.fetched img ok h,DeployArgs.decoded.1,DeployArgs.decoded.2,
    Option.bind_eq_bind,Option.bind_some,Option.pure_def]

private theorem file_eq (a : Caller) (s : Nat) (v : Nat → Nat) (pc : Nat) :
    file {startBank a s v with x30 := pc} = DeployArgs.regs a := by
  funext i
  by_cases h : 19 ≤ i ∧ i ≤ 22
  · have : i = 19 ∨ i = 20 ∨ i = 21 ∨ i = 22 := by omega
    rcases this with rfl|rfl|rfl|rfl <;> rfl
  · have no : file {startBank a s v with x30 := pc} i = none := by
      rw [file]
      all_goals omega
    rw [no,DeployArgs.regs,DeployArgs.retain]
    simp only [h,↓reduceIte]

private theorem expand {a : Caller} {s : Nat} {before calls : List Op}
    {t : File} {p : DeployArgs.Plan} (ready : saved a before = some t)
    (n : calls.length = 12) (plan : DeployArgs.run a s before calls = some p) :
    issue s (sp a) (s+entry+4*70) t calls = some p.first ∧
    issue s (sp a) p.first.link t (calls.drop 4) = some p.second ∧
    issue s (sp a) p.second.link t (calls.drop 8) = some p.third := by
  simp only [DeployArgs.run,ready,Option.bind_eq_bind,Option.bind_some,
    n,guard,↓reduceIte,Option.pure_def] at plan
  obtain ⟨x,hx,rest⟩ := Option.bind_eq_some_iff.mp plan
  obtain ⟨y,hy,rest⟩ := Option.bind_eq_some_iff.mp rest
  obtain ⟨z,hz,endPlan⟩ := Option.bind_eq_some_iff.mp rest
  have same : DeployArgs.Plan.mk x y z = p := Option.some.inj endPlan
  have one := congrArg DeployArgs.Plan.first same
  have two := congrArg DeployArgs.Plan.second same
  have three := congrArg DeployArgs.Plan.third same
  dsimp only at one two three
  rw [one] at hx hy
  rw [two] at hy hz
  rw [three] at hz
  exact ⟨hx,hy,hz⟩

/-- The plan is used only to prove the values of instructions as they are
issued. Each later use requires the restored link and argument registers. -/
theorem issued {a : Caller} {s : Nat} (v : Nat → Nat)
    (plan : DeployArgs.run a s saves blocks = some (expected a s)) :
    let p := expected a s
    let r := startBank a s v
    issueAt s (sp a) r blocks = some p.first ∧
    issueAt s (sp a) {r with x30 := p.first.link} (blocks.drop 4) = some p.second ∧
    issueAt s (sp a) {r with x30 := p.second.link} (blocks.drop 8) = some p.third := by
  intro p r
  have init : file r = DeployArgs.regs a := file_eq a s v (s+entry+4*70)
  unfold issueAt
  rw [init,show r = startBank a s v by rfl,file_eq,file_eq]
  exact expand (DeployArgs.beginEq a) rfl plan

#print axioms decoded
#print axioms bank_eq
#print axioms issued
end Fastpq.Security.DeployUpdate
