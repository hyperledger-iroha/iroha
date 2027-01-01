import FastpqDeployDigestCode

/-! The verifier supplies three 32-byte slices. Keep the initialized
part of the 128-byte buffer and its used count. No read of a spare byte
is needed on this path. An unhandled edge returns none. -/
namespace Fastpq.Security.DeployDigest
open SignatureInput.Sha (State)
open NoritoProof (Bytes)
set_option maxRecDepth 18000
set_option maxHeartbeats 1200000

structure Context where
  words : State
  count : Nat
  data : Bytes
  used : Nat

/-- Empty slices bypass the compressor. The only nonempty call on
this path supplies a single complete block. -/
def blocks (p : Graph) (c : Context) (bs : Bytes) : Option Context := do
  let some (Block.mk .empty [0] [z,k]) := p[0]? | none
  if bs.length = 0 then
    let some (Block.mk .stop [] []) := p[z]? | none
    return c
  let some (Block.mk .invoke [] [i]) := p[k]? | none
  guard (bs.length = 128)
  let w ← CompressMachine.execute CompressCode.text c.words bs SignatureInput.Sha.constants
  let some (Block.mk .increment [n] [s]) := p[i]? | none
  guard (n ≠ 0)
  let some (Block.mk .saveCount [] [r]) := p[s]? | none
  let some (Block.mk .stop [] []) := p[r]? | none
  return {c with words := w, count := min (2^64-1) (c.count + bs.length / n)}

/-- The split length is checked before the pointer offset in the rest
block. The leading copy consumes a whole short slice only if the buffer
was already in use. Otherwise the trailing copy receives that slice. -/
def walk (p q : Graph) : Nat → Nat → Context → Bytes → Nat → Nat → Option Context
  | 0, _, _, _, _, _ => none
  | f+1, pc, c, xs, len, cut => do
    match ← p[pc]? with
    | ⟨.used,[n],[i,j]⟩ => walk p q f (if c.used = n then i else j) c xs len cut
    | ⟨.multiple,[n,z,0],[i,j]⟩ =>
      guard (n ≠ 0)
      walk p q f (if len % n = z then j else i) c xs len cut
    | ⟨.jump,[],[i]⟩ => walk p q f i c xs len cut
    | ⟨.lead,[],[i]⟩ =>
      if c.used = 0 then walk p q f i c xs len cut
      else
        guard (c.used + len ≤ 128)
        walk p q f i {c with data := c.data ++ xs, used := c.used + len} [] 0 cut
    | ⟨.full,[n],[i,j]⟩ => walk p q f (if c.used = n then i else j) c xs len cut
    | ⟨.cut,[mask,z,0],[i,j]⟩ =>
      let n := len - (len &&& mask)
      walk p q f (if n < z then j else i) c xs len n
    | ⟨.inRange,[0],[i,j]⟩ => walk p q f (if cut ≤ len then j else i) c xs len cut
    | ⟨.endPtr,[0],[i,j]⟩ => walk p q f (if cut > len then j else i) c xs len cut
    | ⟨.rest,[],[i]⟩ =>
      guard (cut ≤ len)
      let d ← blocks q c (xs.take cut)
      walk p q f i d (xs.drop cut) (len-cut) 0
    | ⟨.trail,[],[i]⟩ =>
      guard (len ≤ 128 ∧ (len = 0 ∨ c.used = 0))
      let data := if len = 0 then c.data else xs
      walk p q f i {c with data, used := c.used + len} [] 0 0
    | ⟨.stop,[],[]⟩ => return c
    | _ => none

def update (c : Context) (xs : Bytes) :=
  walk Code.update Code.blocks 16 0 c xs xs.length 0

def fresh (s : State) (xs : Bytes) : Context := ⟨s,0,xs,xs.length⟩

theorem first (s : State) (x : Bytes) (len : x.length = 32) :
    update (fresh s []) x = some (fresh s x) := by
  unfold update fresh
  rw [len]
  rfl

theorem more (s : State) (x y : Bytes) (filled : x.length = 32 ∨ x.length = 64)
    (len : y.length = 32) :
    update (fresh s x) y = some (fresh s (x ++ y)) := by
  unfold update fresh
  rcases filled with h|h <;> rw [List.length_append,h,len] <;> rfl

#print axioms first
#print axioms more
end Fastpq.Security.DeployDigest
