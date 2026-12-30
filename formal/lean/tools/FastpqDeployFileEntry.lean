import FastpqDeployFileValidator

/-! A caller may choose the placement. Exhibit one valid stack, key
buffer and initial bank as well, so that the signed case has a concrete
execution on each admitted disk for every resolver and ambient memory. -/
namespace Fastpq.Security.DeployFile
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open GuardSave (Bank)
open WideStack (Stack put)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 18000

def bank : Bank := fun i => if i = 0 then 0x200000000 else 0

def ExampleRun (k : Bytes) (x : UInt64) (disk : Stack) :=
  ∀ m resolve, ∃ t, load fileSize disk 0 m resolve = some t ∧
    Outcome k disk (put t 0x200000000 k) 0x200001000 0 bank x

theorem reaches {k : Bytes} {x : UInt64} {disk : Stack} (h : AtKey k x disk) :
    ExampleRun k x disk := by
  intro m resolve
  obtain ⟨t,run,_,_,ready⟩ := h _ _ exampleLayout.1 m resolve
  exact ⟨t,run,(ready bank exampleLayout.2).2⟩

structure Entry (raw : Bytes) (d : Evidence) : Prop extends Verified raw d where
  concrete : ∃ a, SignedWire.decode raw = some a ∧ d.tx.witness = .ed25519 a.key ∧
    ∀ disk, check fileSize disk = true → ExampleRun a.key 0xffffffffffffffff disk
  refused : ∀ {size disk slide m} {resolve : Resolver}, check size disk = false →
    load size disk slide m resolve = none

theorem entry {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Entry raw d := by
  have v := verified h
  obtain ⟨a,w,_,_,k,_,every⟩ := v.signed
  exact ⟨v,⟨a,w,k,fun disk ok => reaches (every disk ok)⟩,fun bad => rejected bad⟩

#print axioms reaches
#print axioms entry
end Fastpq.Security.DeployFile
