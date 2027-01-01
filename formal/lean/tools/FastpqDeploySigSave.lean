import FastpqDeployWideFetch
import FastpqDeployPadReturnAccess
import FastpqDeployPadReturnWrite

/-! The second copy starts only at the fall-through PC. The scalar
comparison and the second load both read the same process returned
by the first store. -/
namespace Fastpq.Security.DeploySig
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open DeployMach (fileSize)
open DeployReloc (entry body)
open PlatformProcess (allow bytes)
open DeployService (Resident)
open DeployPadReturn (Space Access patch patch_allow patch_live patch_read patch_away)
set_option maxRecDepth 26000
set_option maxHeartbeats 1100000

/-- Q-register pair in signed-offset mode. Both sites use the nonnegative
half of the seven-bit immediate, scaled by the vector width. -/
private def offset (word opcode base d e : Nat) : Option Nat := do
  guard (word < 2^32 ∧ word &&& 0xffc00000 = opcode)
  guard (word/32%32 = base ∧ word%32 = d ∧ word/1024%32 = e)
  let imm := word/32768%128
  guard (imm < 64)
  return 16*imm

private def operands (code : List Nat) (rn d e src dst : Nat) : Option (Nat × Nat) := do
  let [ld,st] := code | none
  let r ← offset ld 0xad400000 rn d e
  let w ← offset st 0xad000000 31 d e
  guard (r = src ∧ w = dst)
  return (r,w)

private theorem first :
    operands ((body.drop 11).take 2) 1 0 1 32 96 = some (32,96) := by decide +kernel

private theorem second :
    operands AffineLink.saved 31 1 0 96 0 = some (96,0) := by decide +kernel

private def copy (m : Process) (src dst : Nat) : Option Process := do
  guard (allow m false src 32)
  let regs := get (bytes m) src 32
  guard (allow m true dst 32)
  return patch m dst regs

/-- Execute V11–12 before the scalar comparison. -/
def stage (s : Nat) (a : Caller) (m : Process) : Option Process := do
  let code ← ContextLink.words m (s+entry+4*11) 2
  let (r,w) ← operands code 1 0 1 32 96
  copy m ((a.reg 1).toNat+r) (sp a+w)

/-- Execute V52–53 from the temporary slot on fall-through. -/
def save (s : Nat) (a : Caller) (mid : Process) : Option Process := do
  let next ← ContextLink.words mid (s+entry+4*52) 2
  let (u,v) ← operands next 31 1 0 96 0
  copy mid (sp a+u) (sp a+v)

variable {disk b : Stack} {height s cache : Nat} {a : Caller} {m : Process}

private theorem copied {p q : Nat} (rd : allow m false p 32 = true)
    (wr : allow m true q 32 = true) :
    copy m p q = some (patch m q (get (bytes m) p 32)) := by
  simp only [copy,rd,wr,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]

private theorem chain {α β : Type} {x : Option α} {v : α} {f : α → Option β} {y : Option β}
    (left : x = some v) (rest : f v = y) : (x >>= f) = y := by rw [left]; exact rest

private theorem path {mid out : Process}
    (fetch : ContextLink.words m (s+entry+4*11) 2 = some ((body.drop 11).take 2))
    (c1 : copy m ((a.reg 1).toNat+32) (sp a+96) = some mid)
    (again : ContextLink.words mid (s+entry+4*52) 2 = some AffineLink.saved)
    (c2 : copy mid (sp a+96) (sp a) = some out) :
    stage s a m = some mid ∧ save s a mid = some out := by
  constructor
  · unfold stage
    refine chain fetch ?_
    exact chain first c1
  unfold save
  refine chain again ?_
  refine chain second ?_
  exact c2

theorem saved (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check fileSize disk = true) (room : Space a s cache)
    (acc : Access a m) (h : Resident a s cache b m b)
    (rd : allow m false ((a.reg 1).toNat+32) 32 = true)
    (data : get (bytes m) ((a.reg 1).toNat+32) 32 = get b ((a.reg 1).toNat+32) 32) :
    ∃ mid tmp out d, stage s a m = some mid ∧ Resident a s cache b mid tmp ∧ Access a mid ∧
      get (bytes mid) (sp a+96) 32 = get b ((a.reg 1).toNat+32) 32 ∧
      save s a mid = some out ∧ Resident a s cache b out d ∧ Access a out ∧
      (∀ p, PlatformBorrow.Apart a p → get d p 32 = get b p 32) ∧
      get d (sp a) 32 = get b ((a.reg 1).toNat+32) 32 ∧
      (∀ p, p+64 ≤ sp a-80 ∨ sp a+641 ≤ p →
        get (bytes out) p 64 = get (bytes m) p 64) ∧ allow out = allow m := by
  let scalar := get b ((a.reg 1).toNat+32) 32
  have size : scalar.length = 32 := by simp [scalar,WideStack.get]
  have fetch := DeployWide.span img ok h 11 2 (by rw [DeployReloc.sizes.1]; decide)
  have wr := acc true (sp a+96) 32 (by omega) (by omega)
  have c1 : copy m ((a.reg 1).toNat+32) (sp a+96) = some (patch m (sp a+96) scalar) := by
    rw [copied rd wr,data]
  have live := patch_live room h (sp a+96) scalar (by omega) (by omega)
  have perm := acc.same (patch_allow m (sp a+96) scalar)
  have reload : get (bytes (patch m (sp a+96) scalar)) (sp a+96) 32 = scalar := by
    have eq := patch_read (m:=m) (p:=sp a+96) (v:=scalar) (by rwa [size])
    rwa [size] at eq
  let mid := patch m (sp a+96) scalar
  have c2 : copy mid (sp a+96) (sp a) = some (patch mid (sp a) scalar) := by
    rw [copied (perm false (sp a+96) 32 (by omega) (by omega))
      (perm true (sp a) 32 (by omega) (by omega)),reload]
  have last := patch_live room live (sp a) scalar (by omega) (by omega)
  have same := patch_allow mid (sp a) scalar
  obtain ⟨firstCopy,lastCopy⟩ := path fetch c1 (DeployWide.saved img ok live) c2
  refine ⟨mid,_,_,_,firstCopy,live,perm,reload,lastCopy,last,perm.same same,?_,AffineFrame.read _ _ _ _ size,?_,
    same.trans (patch_allow ..)⟩
  · intro p apart
    unfold PlatformBorrow.Apart at apart
    rw [AffineFrame.apart _ _ _ _ _ (by omega),AffineFrame.apart _ _ _ _ _ (by omega)]
  · intro p sep
    rw [patch_away _ _ _ _ _ (by omega),patch_away _ _ _ _ _ (by omega)]

#print axioms saved
end Fastpq.Security.DeploySig
