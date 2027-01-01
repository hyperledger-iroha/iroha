import FastpqDeployChallengeService

/-! The two affine products in the returned process determine the bytes
written over X at SP + 512 and the status word. The comparison uses
the signature address restored in X19. -/
namespace Fastpq.Security.DeployPoint
open SignatureInput
open DeployGroup (Products Output ValidOutput)
open ScalarMachine (Caller)
open PlatformProcess (allow bytes)
open WideStack (Stack get sp)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 26000
set_option maxHeartbeats 1400000

def packed (p : Point) : Bytes := writeLE 32 (p.y%2^255 + p.x%2*2^255)

theorem packed_eq {p : Products} (h : p.Valid) :
    packed p.point = compress p.point := by
  have inv : invert 1 = 1 := by rw [invert_eq,Nat.one_pow]; decide
  have same (x : Nat) (hx : x < prime) : mul x (invert 1) = x := by
    rw [mul,inv,Nat.mul_one,Nat.mod_eq_of_lt hx]
  simp only [packed,compress,Products.point,affine,same _ h.xLt,same _ h.yLt,
    Nat.mod_eq_of_lt (Nat.lt_trans h.yLt (by decide : prime < 2^255))]

def Written (s : Nat) (a : Caller) (sig : Bytes) (q : Output) : Prop :=
  let ptr := q.restored.x19_20.1.toNat
  ∃ out w,
    (ContextLink.words q.mem (s+DeployReloc.entry+4*5791) 31).map (List.take 23) =
      some ReturnPoint.text ∧
    ptr = (a.reg 1).toNat ∧ get (bytes q.mem) ptr 32 = sig.take 32 ∧
    DeployReturn.compareXY ReturnPoint.text a q.mem ptr = some (out,w) ∧
    get (bytes out) (sp a+512) 32 = packed q.point ∧
    DeployReturn.judge a q.mem q.restored ReturnPoint.text = some w ∧
    w = (if compress q.point = sig.take 32 then 0xffffffff else 5) ∧
    allow out = allow q.mem

theorem written {a : Caller} {disk b : Stack} {height s cache : Nat}
    {sig k msg : Bytes} {lr : UInt64} {q : Output}
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat)
    (result : ValidOutput a s cache b sig lr q) :
    Written s a sig q := by
  obtain ⟨_,h⟩ := result.live
  have width : sig.length = 64 := by rw [← borrow.signature]; simp [WideStack.get]
  have live (i : Nat) (hi : i < 32) : PlatformSlices.Live a ((a.reg 1).toNat+i) :=
    .inr (.inl (by unfold PlatformBorrow.sigPtr; omega))
  have rd := PlatformAccess.grant h.stored false (Nat.le_of_lt (PlatformBorrow.regions borrow).first) live
  obtain ⟨out,w,run,_,stored,status,perm⟩ := DeployReturn.comparedXY (ptr:=(a.reg 1).toNat) result.acc width rd
    result.head (by unfold ReturnFrame.groupSP at sep; omega) result.xy
  have ptr : q.restored.x19_20.1.toNat = (a.reg 1).toNat := by rw [result.restored]; rfl
  unfold Written
  dsimp only
  rw [ptr]
  refine ⟨out,w,?_,rfl,result.head,run,stored,?_,?_,perm⟩
  · rw [DeployGroup.returned img ok h,Option.map_some]
    rfl
  · rw [DeployReturn.judge,ptr,run,Option.map_some]
  · rw [DeployGroup.Output.point,← packed_eq result.valid]
    exact status

#print axioms packed_eq
#print axioms written
end Fastpq.Security.DeployPoint
