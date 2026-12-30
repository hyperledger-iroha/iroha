import FastpqDeployStrictExit
import FastpqDeployStrictBranches
import FastpqGuardCanonical

/-! Deployed strict words 8–10. MOV retains the key pointer in X19.
BL installs the address of CBZ W0 in X30. The caller consumes the
callee's Boolean and branches directly to strict's epilogue on zero.
The canonical subroutine's behavior is a separate contract. -/
namespace Fastpq.Security.DeployOpeningGate
open GuardSave (CPU Bank set)
open NoritoProof (Bytes)
open DeployWords (strict strictEntry canonicalEntry productEntry)
open DeployStrictExit (selected branch holds test)
set_option maxRecDepth 16384
set_option maxHeartbeats 300000

def code := (strict.drop 8).take 2

theorem sites : code.mapM GuardSave.decode = some [.mov 19 0,.call 1968] ∧
    strict[10]?.bind DeployStrictExit.decode = some (.cbzW 0,483) := ⟨rfl,rfl⟩

def issue (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+strictEntry+4*8 then GuardSave.run s code else none

def args (slide : Nat) (r : Bank) :=
  set (set r 19 (r 0)) 30 (slide+strictEntry+4*10).toUInt64

theorem issued (slide : Nat) (s : CPU) (pos : s.pc = slide+strictEntry+4*8) :
    issue slide s = some ⟨s.sp,slide+canonicalEntry,args slide s.reg,s.mem⟩ := by
  rw [issue,selected pos,GuardSave.run,sites.1]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,GuardSave.step,pos]
  rfl

theorem link (slide : Nat) (r : Bank) (valid : slide+productEntry+520 < 2^64) :
    (args slide r 30).toNat = slide+strictEntry+4*10 := by
  have h : slide+strictEntry+4*10 < 2^64 := by
    unfold strictEntry; unfold productEntry at valid; omega
  change (slide+strictEntry+4*10).toUInt64.toNat = _
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h]

theorem continued (slide : Nat) (u : CPU) (ok : Bool)
    (pc : u.pc = slide+strictEntry+4*10) (status : u.reg 0 = (if ok then 1 else 0)) :
    branch .w10 slide false u =
      some {u with pc := slide+strictEntry+4*(if ok then 11 else 493)} := by
  cases ok with
  | false =>
    have take : holds false u.reg (test .w10) = true := by
      simp only [test,holds,status]; rfl
    exact DeployStrictExit.taken .w10 slide false u pc take
  | true =>
    have pass : holds false u.reg (test .w10) = false := by
      simp only [test,holds,status]; rfl
    rw [DeployStrictExit.fallthrough .w10 slide false u pc pass,pc]
    rfl

def run (callee : Nat → CPU → Option CPU) (slide : Nat) (s : CPU) : Option CPU :=
  ((issue slide s).bind (callee slide)).bind (branch .w10 slide false)

def Contract (callee : Nat → CPU → Option CPU) (slide : Nat) (s : CPU) (key : Bytes) : Prop :=
  ∀ t : CPU, t.sp = s.sp → t.pc = slide+canonicalEntry →
    t.reg 30 = (slide+strictEntry+4*10).toUInt64 → t.reg 0 = s.reg 0 → t.mem = s.mem →
    ∃ u, callee slide t = some u ∧ u.sp = t.sp ∧ u.pc = (t.reg 30).toNat ∧
      u.reg 0 = (if GuardCanonical.run key then 1 else 0) ∧
      (∀ i, 19 ≤ i → u.reg i = t.reg i) ∧
      ∀ i, i < t.sp-32 ∨ t.sp ≤ i → u.mem i = t.mem i

theorem executed (callee : Nat → CPU → Option CPU) (slide : Nat) (s : CPU) (key : Bytes)
    (pos : s.pc = slide+strictEntry+4*8) (valid : slide+productEntry+520 < 2^64)
    (call : Contract callee slide s key) :
    ∃ t, run callee slide s = some t ∧ t.sp = s.sp ∧
      t.pc = slide+strictEntry+4*(if GuardCanonical.run key then 11 else 493) ∧
      t.reg 0 = (if GuardCanonical.run key then 1 else 0) ∧
      t.reg 19 = s.reg 0 ∧ t.reg 29 = s.reg 29 ∧
      ∀ i, i < s.sp-32 ∨ s.sp ≤ i → t.mem i = s.mem i := by
  obtain ⟨u,done,stk,pc,status,high,mem⟩ := call
    ⟨s.sp,slide+canonicalEntry,args slide s.reg,s.mem⟩ rfl rfl rfl rfl rfl
  have next := continued slide u (GuardCanonical.run key)
    (pc.trans (link slide s.reg valid)) status
  rw [run,issued slide s pos,Option.bind_some,done,Option.bind_some]
  exact ⟨_,next,stk,rfl,status,high 19 (by decide),high 29 (by decide),mem⟩

#print axioms sites
#print axioms issued
#print axioms link
#print axioms continued
#print axioms executed
end Fastpq.Security.DeployOpeningGate
