import FastpqDeployDigestFinish

/-! Recover the context initializer, the three moved arguments and
normal call order before interpreting update and finish. -/
namespace Fastpq.Security.DeployDigest
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput
set_option maxHeartbeats 1600000
set_option maxRecDepth 24000

structure Plan where
  seed : Sha.State
  first : Bytes
  second : Bytes
  third : Bytes

def input (r k m : Bytes) : Nat → Option Bytes
  | 1 => some r
  | 2 => some k
  | 3 => some m
  | _ => none

def prepare (p : Graph) (r k m : Bytes) : Option Plan := do
  let some (Block.mk .start [a,b,c,d,e,f,g,h,0,0,0,x] [i]) := p[0]? | none
  let first ← input r k m x
  let some (Block.mk .feed [y] [j]) := p[i]? | none
  guard (x ≠ y)
  let second ← input r k m y
  let some (Block.mk .feed [z] [l]) := p[j]? | none
  guard (x ≠ z ∧ y ≠ z)
  let third ← input r k m z
  let some (Block.mk .consume [] [donePC]) := p[l]? | none
  let some (Block.mk .cleanup [] []) := p[donePC]? | none
  return ⟨⟨a.toUInt64,b.toUInt64,c.toUInt64,d.toUInt64,
    e.toUInt64,f.toUInt64,g.toUInt64,h.toUInt64⟩,first,second,third⟩

theorem prepared (r k m : Bytes) :
    prepare Code.entry r k m = some ⟨Sha.iv,r,k,m⟩ := by rfl

def call (r k : Bytes) (m : Hash) : Option Bytes := do
  let p ← prepare Code.entry r k m.toList
  let a ← update (fresh p.seed []) p.first
  let b ← update a p.second
  let c ← update b p.third
  finish c

theorem reached {r k : Bytes} (hr : r.length = 32) (hk : k.length = 32) (m : Hash) :
    call r k m = some (WideStack.lanes
      (DeployNegate.state (Sha.pad (r ++ k ++ m.toList)))) := by
  have h : (r ++ k).length = 64 := by rw [List.length_append,hr,hk]
  have n : m.toList.length = 32 := by simp
  have width : (r ++ k ++ m.toList).length = 96 := by rw [List.length_append,h,n]
  simp only [call,prepared,bind,Option.bind_some,first Sha.iv r hr,more Sha.iv r k (.inl hr) hk,
    more Sha.iv (r ++ k) m.toList (.inr h) n,finished _ width]

theorem result {r k : Bytes} (hr : r.length = 32) (hk : k.length = 32) (m : Hash) :
    call r k m = DeployMir.values.digest r k m := by
  let raw := r ++ k ++ m.toList
  have len : raw.length = 96 := by simp [raw,hr,hk]
  have size := (Sha.padded raw len).1
  have eq := CompressMachine.digest (Sha.pad raw) size
  rw [CompressMachine.compress _ _ _ size (by rfl),Option.map_some,
    (ShaGraviola.digest_eq raw len).2] at eq
  exact (reached hr hk m).trans eq

#print axioms prepared
#print axioms reached
#print axioms result
end Fastpq.Security.DeployDigest
