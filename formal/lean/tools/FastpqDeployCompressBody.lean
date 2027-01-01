import FastpqDeployCompressRounds

/-! The working state of a single compression block and the mapped
feed-forward stores. The schedule and output stores are disjoint from
the stack area subsequently used by all six LDPs. -/
namespace Fastpq.Security.DeployCompress
open IteratorMapping (Process)
open PlatformProcess (bytes allow)
open ScalarMachine (Caller)
open DeployPadReturn (Access Space patch)
open DeployService (Resident)
open WideStack (Stack sp)
open NoritoProof (Bytes)
open SignatureInput
set_option maxRecDepth 24000
set_option maxHeartbeats 1200000

def body (ws : List Nat) (m : Process) (p : Nat) (iv : Sha.State) (block : Bytes)
    (ks : List UInt64) : Option (Process × Sha.State) := do
  let stop ← CompressMachine.setup ws block.length
  let t ← clear m p
  let (u,out) ← rounds ws (ShaGraviola.read block) p t iv 0 (CompressLoop.jump ws 43) ks
  guard (128 = stop)
  let state ← CompressMachine.store ws iv out
  return (u,state)

def working (iv : Sha.State) (block : Bytes) (ks : List UInt64) :=
  ShaGraviola.run (ShaGraviola.read block) ⟨fun _ => 0,iv⟩ 0 ks

def sum (iv : Sha.State) (block : Bytes) (ks : List UInt64) :=
  CompressMachine.sum iv (working iv block ks).state

variable {a : Caller} {b d : Stack} {s cache : Nat} {m : Process}

theorem body_eq (room : Space a s cache) (acc : Access a m) (live : Resident a s cache b m d)
    (iv : Sha.State) (block : Bytes) (ks : List UInt64) (width : block.length = 128)
    (count : ks.length = 80) :
    ∃ out, body CompressCode.text m (sp a-224) iv block ks = some (out,sum iv block ks) ∧
      Effect a s cache b m out (sp a-224) (sp a-96) ∧
      ring out (sp a-224) = (working iv block ks).block ∧
      CompressMachine.execute CompressCode.text iv block ks = some (sum iv block ks) := by
  obtain ⟨t,zero,first,init⟩ := clear_eq room acc live
  obtain ⟨_,here⟩ := first.live
  obtain ⟨out,last,post,done⟩ := rounds_eq room first.acc here (ShaGraviola.read block)
    ⟨fun _ => 0,iv⟩ init 0 ks (by omega)
  refine ⟨out,?_,first.thenDo post,done,CompressMachine.compress iv block ks width count⟩
  have setup : CompressMachine.setup CompressCode.text 128 = some 128 := rfl
  change rounds CompressCode.text _ _ _ iv 0 92 ks = some (out,(working iv block ks).state) at last
  have jump : CompressLoop.jump CompressCode.text 43 = 92 := rfl
  simp only [body,width,setup,zero,jump,last,Option.bind_eq_bind,Option.bind_some,
    guard,↓reduceIte,Option.pure_def,CompressMachine.stored,sum]

private theorem pairAway {t : Process} {p : Nat} {x y : UInt64}
    (ok : DeployWide.pair m p x y = some t)
    (i : Nat) (sep : i < p ∨ p+16 ≤ i) : t i = m i := by
  by_cases wr : allow m true p 16 = true
  · simp only [DeployWide.pair,wr,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some,Option.some.injEq] at ok
    rw [← ok,patch,DeployPhysical.otherwise (by rw [CompactFields.width]; omega),
      patch,DeployPhysical.otherwise (by rw [CompactFields.width]; omega)]
  · simp only [DeployWide.pair,guard,wr] at ok
    contradiction

private theorem writtenAway {t : Process} {p : Nat} {x : Sha.State}
    (ok : DeployWide.write m p x = some t)
    (i : Nat) (sep : i < p ∨ p+64 ≤ i) : t i = m i := by
  unfold DeployWide.write at ok
  obtain ⟨_,e1,k1⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,e2,k2⟩ := Option.bind_eq_some_iff.mp k1
  obtain ⟨_,e3,e4⟩ := Option.bind_eq_some_iff.mp k2
  rw [pairAway e4 i (by omega),pairAway e3 i (by omega),pairAway e2 i (by omega),
    pairAway e1 i (by omega)]

theorem write_eq (room : Space a s cache) (acc : Access a m) (live : Resident a s cache b m d)
    (x : Sha.State) :
    ∃ out, DeployWide.write m (sp a+304) x = some out ∧
      Effect a s cache b m out (sp a+304) (sp a+368) ∧
      DeployWide.reload out (sp a+304) = some x := by
  obtain ⟨out,wr,h,acc',_,rd⟩ := DeployWide.written room acc live x
  exact ⟨out,wr,⟨⟨_,h⟩,acc',fun i sep => writtenAway wr i (by omega)⟩,rd⟩

#print axioms body_eq
#print axioms write_eq
end Fastpq.Security.DeployCompress
