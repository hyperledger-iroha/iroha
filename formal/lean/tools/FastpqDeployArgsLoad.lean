import FastpqDeployArgsTypes

/-! Read the three update arguments in call order from the mapped process.
Each source must fit the 64-bit address space and be readable throughout. -/
namespace Fastpq.Security.DeployArgs
open IteratorMapping (Process)
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open WideStack (Stack)
open PlatformBorrow (sigPtr keyPtr msgPtr)
open PlatformProcess (allow bytes)

def source (m : Process) (p n : Nat) : Option Bytes :=
  if allow m false p n then some (ImportMemory.read (bytes m) p n) else none

def load (m : Process) (p : Plan) : Option (Bytes × Bytes × Bytes) := do
  let r ← source m p.first.src p.first.len
  let k ← source m p.second.src p.second.len
  let msg ← source m p.third.src p.third.len
  return (r,k,msg)

theorem source_eq {a : Caller} {b : Stack} {m : Process} {p n : Nat} {v : Bytes}
    (stored : PlatformAccess.Stored a m b) (fit : p+n ≤ 2^64)
    (live : ∀ i, i < n → PlatformSlices.Live a (p+i))
    (read : ImportMemory.read b p n = v) : source m p n = some v := by
  rw [source,PlatformAccess.grant stored false fit live,← read]
  simp only [↓reduceIte]
  apply congrArg some
  unfold ImportMemory.read
  apply List.map_congr_left
  intro i hi
  exact PlatformProcess.bytes_at (stored _ (live i (List.mem_range.mp hi)))

theorem loaded {a : Caller} {b : Stack} {sig k msg : Bytes} {s cache : Nat} {m : Process}
    (h : DeployService.Resident a s cache b m b) (borrow : ChallengeInputs.Borrow a b sig k msg) :
    load m (expected a s) = some (sig.take 32,k,msg) := by
  have bounds := PlatformBorrow.regions borrow
  have first : source m (sigPtr a) 32 = some (sig.take 32) :=
    source_eq h.stored (Nat.le_of_lt bounds.first)
      (fun i hi => .inr (.inl (by omega))) (PlatformBorrow.prefixBytes borrow)
  have second : source m (keyPtr a) 32 = some k :=
    source_eq h.stored bounds.second (fun i hi => .inr (.inr (.inl (by omega)))) borrow.encoded
  have third : source m (msgPtr a) 32 = some msg :=
    source_eq h.stored bounds.third (fun i hi => .inr (.inr (.inr (by omega)))) borrow.message
  simp only [load,expected,borrow.length,first,second,third]
  rfl

#print axioms loaded
end Fastpq.Security.DeployArgs
