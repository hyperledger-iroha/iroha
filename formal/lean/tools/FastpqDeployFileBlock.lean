import FastpqDeployFileMap
import FastpqDeployMappedBlock

/-! Read instruction words from the slid mapping and constants from
the same memory. The normalized interpreter still uses preferred PCs,
including for branch targets and saved links. -/
namespace Fastpq.Security.DeployFile
open DeployMapped (Placement Constants Literals)
open DeployDalekCalls (Calls)
open DeployDalekGraph (Fn entry code)
open DeployDalekMachine (State)
open WideStack (Stack get)
set_option maxHeartbeats 1000000
set_option maxRecDepth 20000

def execute (m : Stack) (slide : Nat) (call : Calls) (pc count : Nat) (s : State) :=
  (instructions m slide (slide+pc) count).map fun ws =>
    DeployMapped.block slide m call pc ws s

variable {disk t : Stack} {slide sp : Nat}

theorem Text.strict (mem : Text disk slide t) (h : matchesFile disk = true) :
    Constants slide t := by
  exact ⟨mem.literal h (p:=DeployWords.weightsEntry) (b:=DeployWords.weights) (by decide),
    mem.literal h (p:=DeployWords.oneEntry) (b:=DeployWords.one) (by decide),
    mem.literal h (p:=DeployWords.negativeEntry) (b:=DeployWords.negative) (by decide),
    mem.literal h (p:=DeployWords.slopeEntry) (b:=DeployWords.slope) (by decide),
    mem.literal h (p:=DeployWords.unitEntry) (b:=DeployWords.unit) (by decide),
    mem.literal h (p:=DeployWords.curveEntry) (b:=DeployWords.curve) (by decide),
    mem.literal h (p:=DeployWords.zeroEntry) (b:=DeployWords.zero) (by decide),
    mem.literal h (p:=DeployWords.differenceEntry) (b:=DeployWords.difference) (by decide),
    mem.literal h (p:=DeployWords.coefficientEntry) (b:=DeployWords.coefficient) (by decide),
    mem.literal h (p:=DeployWords.correctionEntry) (b:=DeployWords.correction) (by decide)⟩

theorem Text.diagnostic (mem : Text disk slide t) (h : matchesFile disk = true) :
    Literals slide t := by
  have covered : ∀ x ∈ DeployDalekMachine.literals, x ∈ constants := by
    intro x hx
    simp only [DeployDalekMachine.literals,List.mem_cons,List.not_mem_nil,or_false] at hx
    rcases hx with rfl|rfl|rfl|rfl|rfl|rfl <;> decide
  rintro ⟨p,b⟩ hx
  exact mem.literal h (covered _ hx)

def Identical (t : Stack) (slide : Nat) : Prop :=
  ∀ f : Fn, ∀ first n, first+n ≤ (code f).length → ∀ call s,
    execute t slide call (entry f+4*first) n s =
      some (DeployDalekCalls.block call (entry f+4*first) (((code f).drop first).take n) s)

theorem Text.blocks (mem : Text disk slide t) (h : matchesFile disk = true)
    (p : Placement sp slide) : Identical t slide := by
  intro f first n cap call s
  rw [execute,← Nat.add_assoc,
    (mem.code h).program p.page p.fits (listed f) first n cap,
    (mem.diagnostic h).block_eq,Option.map_some]

#print axioms Text.strict
#print axioms Text.diagnostic
#print axioms Text.blocks
end Fastpq.Security.DeployFile
