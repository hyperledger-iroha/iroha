import FastpqDeployDigestUpdate

/-! Follow the one-block finish path. The length conversion writes
16 big-endian bytes. The zip loop copies eight bytes per iteration
and returns only after exhausting both iterators. -/
namespace Fastpq.Security.DeployDigest
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open SignatureInput
set_option maxHeartbeats 1800000
set_option maxRecDepth 24000

def padded (p : Graph) (c : Context) : Option (Bytes × Nat) := do
  let some (Block.mk .bitLength [n,m] [i]) := p[0]? | none
  let bits := (c.count * n + c.used * m) % 2^128
  let trailer := (writeLE 16 bits).reverse
  let some (Block.mk .pad [] [j]) := p[i]? | none
  guard (c.used + 1 + trailer.length ≤ 128)
  let data := c.data ++ ([128] ++ List.replicate (128-c.used-trailer.length-1) 0 ++ trailer)
  let some (Block.mk .select [0,1] [k,_,_]) := p[j]? | none
  let some (Block.mk .one [] [next]) := p[k]? | none
  let some (Block.mk .compress [] [out]) := p[next]? | none
  return (data,out)

theorem padding (xs : Bytes) (len : xs.length = 96) :
    padded Code.finish (fresh Sha.iv xs) = some (Sha.pad xs,2) := by
  unfold fresh
  rw [len,Sha.pad,List.append_assoc,List.append_assoc]
  change some (xs ++ ([128] ++ List.replicate 15 0 ++ (writeLE 16 768).reverse),2) = _
  have eq : ([128] ++ List.replicate 15 0 ++ (writeLE 16 768).reverse) =
      [128] ++ (List.replicate 29 0 ++ [3,0]) := by decide +kernel
  rw [eq]

def copyWords (p : Graph) (slots pc : Nat) : List UInt64 → Option Bytes
  | [] => do
    let some (Block.mk .advance [] [i]) := p[pc]? | none
    let some (Block.mk .nextTag [0,1] [z,_,_]) := p[i]? | none
    guard (slots = 0)
    let some (Block.mk .output [] []) := p[z]? | none
    return []
  | x::tail => do
    let some (Block.mk .advance [] [i]) := p[pc]? | none
    let some (Block.mk .nextTag [0,1] [_,j,_]) := p[i]? | none
    guard (slots > 0)
    let some (Block.mk .swap [] [k]) := p[j]? | none
    let some (Block.mk .copyOut [] [l]) := p[k]? | none
    let some (Block.mk .jump [] [next]) := p[l]? | none
    let rest ← copyWords p (slots-1) next tail
    return (writeLE 8 x.toNat).reverse ++ rest

def exportWords (p : Graph) (pc : Nat) (w : Sha.State) : Option Bytes := do
  let some (Block.mk .chunks [0] [i]) := p[pc]? | none
  let some (Block.mk .zip [n] [j]) := p[i]? | none
  guard (n = 8)
  let some (Block.mk .jump [] [k]) := p[j]? | none
  copyWords p (64 / 8) k [w.a,w.b,w.c,w.d,w.e,w.f,w.g,w.h]

theorem serialized (w : Sha.State) :
    exportWords Code.finish 2 w = some (WideStack.lanes w) := by
  rw [WideStack.serialized]
  rfl

theorem single (xs : Bytes) (len : xs.length = 128) (buf : Bytes) :
    blocks Code.blocks ⟨Sha.iv,0,buf,0⟩ xs =
      some ⟨DeployNegate.state xs,1,buf,0⟩ := by
  simp only [blocks,Code.blocks,List.getElem?_cons_zero,List.getElem?_cons_succ,
    ↓reduceIte,len,guard,Option.bind_some,bind,
    CompressMachine.compress Sha.iv xs Sha.constants len (by rfl),pure]
  rfl

def finish (c : Context) : Option Bytes := do
  let (bs,next) ← padded Code.finish c
  let t ← blocks Code.blocks {c with data := bs, used := 0} bs
  exportWords Code.finish next t.words

theorem finished (xs : Bytes) (len : xs.length = 96) :
    finish (fresh Sha.iv xs) = some (WideStack.lanes (DeployNegate.state (Sha.pad xs))) := by
  rw [finish,padding xs len]
  change (blocks Code.blocks ⟨Sha.iv,0,Sha.pad xs,0⟩ (Sha.pad xs)).bind _ = _
  rw [single _ (Sha.padded xs len).1,Option.bind_some]
  exact serialized _

#print axioms padding
#print axioms serialized
#print axioms single
#print axioms finished
end Fastpq.Security.DeployDigest
