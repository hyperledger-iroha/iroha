import FastpqGroupPath

/-! V2371–2576. Check both final product sites against the fetched group
words. Read X12 through X15 just before each pair of stores and carry the
first block's register and carry state into the second. Inputs still use
the group limb stack. The destination writes are modeled separately. -/
namespace Fastpq.Security.DeployGroup
open GroupScan (Field unpack)
open GroupLookup (Stack)
open GroupVariable (field)
open GroupOps (State read run step)
open GroupBlocks (canonical canonical_eq)
set_option maxRecDepth 30000
set_option maxHeartbeats 400000

structure Products where
  x : Field
  y : Field

def Products.point (v : Products) := SignatureInput.affine (unpack v.x) (unpack v.y)

/-- The 98 arithmetic and load operations end immediately before
STP X12,X13,[X22] and STP X14,X15,[X22,#16]. -/
theorem Products.stores :
    canonical.drop 98 = [.store 12 13 false,.store 14 15 true] := by rfl

/-- Capture the source registers before executing the STPs in the
arithmetic model. Their only effect there is to update State.out. -/
def Products.block (regs : State) (a b : Field) : Field × State :=
  let before := (canonical.take 98).foldl (step a b) regs
  let source := ((read before 12,read before 13),(read before 14,read before 15))
  (source,(canonical.drop 98).foldl (step a b) before)

private theorem stp_sources (s : State) (a b : Field) :
    ((read s 12,read s 13),(read s 14,read s 15)) =
      ((canonical.drop 98).foldl (step a b) s).out := by
  rw [Products.stores]
  rfl

theorem Products.block_eq (regs : State) (a b : Field) :
    (block regs a b).1 = run canonical regs a b ∧
    (block regs a b).2 = canonical.foldl (step a b) regs := by
  have cut : canonical.foldl (step a b) regs =
      (canonical.drop 98).foldl (step a b) ((canonical.take 98).foldl (step a b) regs) := by
    rw [← List.foldl_append,List.take_append_drop]
  rw [run,cut]
  exact ⟨stp_sources ((canonical.take 98).foldl (step a b) regs) a b,rfl⟩

/-- Each block has its own load of the shared reciprocal. -/
def multiplyFields (regs : State) (x rx y ry : Field) : Products :=
  let first := Products.block regs x rx
  let second := Products.block first.2 y ry
  ⟨first.1,second.1⟩

private def bothProducts (regs : State) (out : Stack) : Products :=
  multiplyFields regs (field out 160) (field out 288) (field out 192) (field out 288)

/-- X22 receives X25 then X25+32. X23 addresses the two input coordinates
at SP+160 and SP+192. X24 addresses SP+288 for both blocks. -/
def productWords : List Nat :=
  let add := fun (d n k : Nat) => 0x91000000 + k*1024 + n*32 + d
  let ops := canonical.map (GroupOps.word ⟨⟨22,0⟩,⟨23,0⟩,⟨24,0⟩⟩)
  [0xaa000000 + 25*65536 + 31*32 + 22,add 23 31 160,add 24 31 288] ++ ops ++
    [add 22 25 32,add 23 31 192,add 24 31 288] ++ ops

theorem productWords_eq : productWords = GroupSites.finish := by rfl

def products (ws : List Nat) (regs : State) (out : Stack) : Option Products := do
  guard ((ws.drop 2126).take 206 = productWords)
  return bothProducts regs out

variable {ws : List Nat} {regs : State} {out : Stack} {v : Products}

private theorem accepted (ok : products ws regs out = some v) :
    (ws.drop 2126).take 206 = GroupSites.finish ∧ v = bothProducts regs out := by
  by_cases code : (ws.drop 2126).take 206 = productWords
  · simp only [products,code,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some,Option.some.injEq] at ok
    exact ⟨code.trans productWords_eq,ok.symm⟩
  · simp only [products,guard,code,↓reduceIte] at ok
    contradiction

theorem products_code (ok : products ws regs out = some v) :
    (ws.drop 2126).take 206 = GroupSites.finish := (accepted ok).1

/-- The second block consumes the first block's final state. Its result
is independent of that incoming state by the canonical product proof. -/
theorem products_fields (ok : products ws regs out = some v) :
    v.x = run canonical regs (field out 160) (field out 288) ∧
    v.y = run canonical regs (field out 192) (field out 288) := by
  rw [(accepted ok).2]
  let next := (Products.block regs (field out 160) (field out 288)).2
  refine ⟨(Products.block_eq regs (field out 160) (field out 288)).1,?_⟩
  exact (Products.block_eq next (field out 192) (field out 288)).1.trans
    ((canonical_eq next _ _).trans (canonical_eq regs _ _).symm)

theorem products_eq (regs : State) (out : Stack) :
    (products GroupText.text regs out).map Products.point = some (InvMachine.products regs out) := by
  have ok : products GroupText.text regs out = some (bothProducts regs out) := by
    simp only [products,productWords_eq,GroupSites.exact_words.last,guard,↓reduceIte,Option.pure_def,
      Option.bind_eq_bind,Option.bind_some]
  obtain ⟨x,y⟩ := products_fields ok
  rw [ok,Option.map_some,Products.point,x,y]
  rfl

#print axioms Products.block_eq
#print axioms productWords_eq
#print axioms products_code
#print axioms products_fields
#print axioms products_eq
end Fastpq.Security.DeployGroup
