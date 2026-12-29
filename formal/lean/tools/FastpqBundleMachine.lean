import FastpqBundleCall

/-! Run the retained ABI instructions through the file-backed reader,
including the error return. The typed closure still interprets verifier
work. The external call effects are those of Codegen.externalCall. -/
namespace Fastpq.Security.BundleMachine
open Native Link
open Codegen (Owner)
set_option maxRecDepth 16384
set_option maxHeartbeats 3000000

def instruction (offset : UInt64) (s : Slot) (i : Nat) : Option UInt32 :=
  if i < (Link.words s).length then
    BundleLoad.fetchAt BundleLoad.fileByte offset (LoadedImage.pc offset s i)
  else none

theorem fetch (offset : UInt64) (ok : NativeLoading.placement offset) (s : Slot) (i : Nat) :
    instruction offset s i = LoadedImage.instruction offset s i := by
  rw [LoadedImage.instruction_eq,instruction]
  split
  · rename_i h
    have hit := List.getElem?_eq_getElem h
    rw [hit,BundleLoad.retained offset ok s hit]
    rfl
  · rename_i h
    rw [List.getElem?_eq_none (Nat.le_of_not_lt h)]
    rfl

def run (r : Abi.Relation) (offset : UInt64) (err : Bool) :
    Nat → Owner → Nat → List Codegen.Return → Abi.State → Option Abi.State
  | 0,_,_,_,_ => none
  | n+1,o,i,rs,s => do
    let word ← instruction offset (Link.slot r o) i
    if clean word.toNat == 0xd65f03c0 then
      match rs with
      | [] =>
        guard (s.r 31 == .sp 4096 && [27,28,29,30].all (fun j => s.r j == .arg j))
        return s
      | ret::rest =>
        guard (s.r 30 == Codegen.link ret.owner ret.pc && s.r 31 == ret.sp)
        return ← run r offset err n ret.owner ret.pc rest s
    if clean word.toNat == 0x94000000 then
      let (tag,child) ← LoadedImage.dispatch r offset (LoadedImage.pc offset (Link.slot r o) i) word
      if let some callee := child then
        let ret := { owner := o, pc := i+1, sp := s.r 31 : Codegen.Return }
        return ← run r offset err n callee 0 (ret::rs) (Abi.put s 30 (Codegen.link o (i+1)))
      return ← run r offset err n o (i+1) rs (← Codegen.externalCall err s tag)
    let (j,t) ← Codegen.localStep ⟨[],[]⟩ i (clean word.toNat) s
    run r offset err n o j rs t

theorem step (r : Abi.Relation) (offset : UInt64) (ok : NativeLoading.placement offset)
    (err : Bool) (n : Nat) (o : Owner) (i : Nat) (rs : List Codegen.Return) (s : Abi.State) :
    run r offset err n o i rs s = LoadedImage.run r offset err n o i rs s := by
  induction n generalizing o i rs s with
  | zero => rfl
  | succ n ih =>
    simp only [run,LoadedImage.run,fetch offset ok,ih]
    rfl

def trace (r : Abi.Relation) (offset : UInt64) (err : Bool) : Option Codegen.Trace := do
  let t ← run r offset err 320 .frame 0 [] {}
  return ⟨t.log.reverse.filter Codegen.visible, Abi.words t (.arg 8) 14⟩

theorem traced (r : Abi.Relation) (offset : UInt64) (ok : NativeLoading.placement offset)
    (err : Bool) : trace r offset err = LoadedImage.trace r offset err := by
  rw [trace,step r offset ok]
  rfl

variable {E σ : Type}

def execute (r : Abi.Relation) (offset : UInt64) (l : Codegen.Segment)
    (body : VerifierPolicy.Limits → Codegen.Outcome E) (raw : E → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) : Option (List Nat × σ) := do
  let ⟨(.body,args)::_,_⟩ ← trace r offset false | none
  let limit ← Codegen.decodeInputs l args
  let value := body limit
  let slots := Codegen.pack raw value
  let ⟨[(.body,again),(.observe,report)],result⟩ ← trace r offset value.toOption.isNone | none
  guard (args == again)
  let observed ← Codegen.event slots report
  let returned ← result.mapM (Codegen.resolve slots)
  return (returned,f observed)

theorem result (r : Abi.Relation) (offset : UInt64) (ok : NativeLoading.placement offset)
    (l : Codegen.Segment) (body : VerifierPolicy.Limits → Codegen.Outcome E)
    (raw : E → Fin 13 → Nat) (f : VerifierReport.Event → σ) :
    execute r offset l body raw f =
      some (Codegen.pack raw (body (Codegen.policy l)),f (Codegen.report (body (Codegen.policy l)))) := by
  rw [← LoadedImage.returned r offset l body raw f]
  simp only [execute,LoadedImage.execute,traced r offset ok]
  rfl

open FieldRealization FixedAirInputs
noncomputable section
variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ) (r : Abi.Relation) (offset : UInt64)

def accepts : Bool :=
  let value := execute r offset l (Codegen.closure v p h a log) raw f
  ((value.map fun z => (Codegen.unpack z.1,z.2)).bind Prod.fst).isSome

theorem decision (ok : NativeLoading.placement offset) :
    accepts v p h a log l raw f r offset =
      (Implementation.decision v p h (Codegen.submitted a l) log).isSome := by
  rw [← Codegen.mir_eq,← LoadedImage.mir_agreement v p h a log l raw f r offset]
  simp only [accepts,LoadedImage.accepts,execute,LoadedImage.execute,traced r offset ok]
  rfl

end
end Fastpq.Security.BundleMachine
