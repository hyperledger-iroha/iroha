import FastpqDeployScalarCall
import FastpqDeployRelinkFetch

/-! Instruction-level loads for the inline scalar comparison. Data
addresses are byte offsets in the same mapped process as the fetched
words. A missing or unreadable byte fails its load. X1 and X3 remain
constant across the inline assembly. -/
namespace Fastpq.Security.DeployScalar.Memory
open PlatformProcess (allow bytes)
open WideStack (get)
open ScalarMachine (CPU)
open ScalarWords (load)
open IteratorMapping (Process)
open NoritoProof (Bytes)
open DecoderRefinement (little)
set_option maxRecDepth 26000
set_option maxHeartbeats 1400000

def limb (m : Process) (ptr i : Nat) : Option UInt64 := do
  guard (i < 4)
  let addr := ptr + 8*i
  guard (allow m false addr 8)
  return (little (get (bytes m) addr 8)).toUInt64

theorem slot (bs : Bytes) (n i : Nat) :
    (load n bs)[i]? =
      if i < n then some (little ((bs.drop (8*i)).take 8)).toUInt64 else none := by
  induction n generalizing bs i with
  | zero => simp [ScalarWords.load]
  | succ n ih =>
    cases i with
    | zero => simp [ScalarWords.load]
    | succ i =>
      rw [ScalarWords.load,List.getElem?_cons_succ,ih,List.drop_drop]
      simp only [Nat.succ_lt_succ_iff,show 8+8*i = 8*(i+1) by omega]

variable {m : Process} {p q : Nat}

theorem limb_read (canRead : allow m false p 32 = true) (i : Nat) :
    limb m p i = (load 4 (get (bytes m) p 32))[i]? := by
  rw [slot]
  by_cases hi : i < 4
  · obtain ⟨fit,cells⟩ := PlatformProcess.allow_iff.mp canRead
    have perm : allow m false (p+8*i) 8 = true := by
      refine PlatformProcess.allowed (by omega) ?_
      intro k hk
      rw [Nat.add_assoc]
      exact cells _ (by omega)
    have len : (get (bytes m) p 32).length = 32 := by simp [WideStack.get]
    have part := DeployFile.slice (m:=bytes m) (a:=p) (b:=get (bytes m) p 32)
      (by rw [len]) (8*i) 8 (by rw [len]; omega)
    simp only [limb,hi,perm,part,guard,↓reduceIte]
    rfl
  · simp [limb,guard,hi]

def step (m : Process) (p q : Nat) (r : CPU) (op : Nat) : Option CPU :=
  if op = 0xf8647825 then
    (limb m p r.i).map fun x => {r with pc := r.pc+1, x5 := x}
  else if op = 0xf8647866 then
    (limb m q r.i).map fun x => {r with pc := r.pc+1, x6 := x}
  else ScalarMachine.step [] [] r op

theorem step_eq (src : allow m false p 32 = true) (ord : allow m false q 32 = true)
    (r : CPU) (op : Nat) :
    step m p q r op = ScalarMachine.step (load 4 (get (bytes m) p 32))
      (load 4 (get (bytes m) q 32)) r op := by
  rw [step]
  split
  · rename_i h
    rw [h,limb_read src]
    rfl
  split
  · rename_i h
    rw [h,limb_read ord]
    rfl
  unfold ScalarMachine.step
  split <;> first | rfl | contradiction

def run (ws : List Nat) (m : Process) (p q : Nat) (r : CPU) : Nat → Option CPU
  | 0 => some r
  | n+1 => ws[r.pc]?.bind fun w =>
    (step m p q r w).bind fun u => run ws m p q u n

theorem run_eq (src : allow m false p 32 = true) (ord : allow m false q 32 = true)
    (ws : List Nat) (r : CPU) (fuel : Nat) :
    run ws m p q r fuel = ScalarMachine.run ws (load 4 (get (bytes m) p 32))
      (load 4 (get (bytes m) q 32)) r fuel := by
  induction fuel generalizing r with
  | zero => rfl
  | succ n ih =>
    rw [run,ScalarMachine.run]
    simp only [step_eq src ord,ih]

structure Setup where
  p : Nat
  q : Nat
  r : CPU

/-- V13-V17 establish X3 from the positive page displacement and
the low 12 bits, X1 from SP, and the lengths in W0 and W2. -/
def setup (base pc : Nat) (head : List Nat) : Option Setup := do
  let [hi,lo,stack,a,b] := head | none
  guard (hi &&& 0x9f80001f = 0x90000003 ∧ hi < 2^32)
  guard (lo &&& 0xffc003ff = 0x91000063 ∧ lo < 2^32)
  guard (stack &&& 0xffc003ff = 0x910003e1 ∧ stack < 2^32)
  let r ← ScalarMachine.step [] [] {pc := 16} a
  let t ← ScalarMachine.step [] [] r b
  guard (t.pc = 18)
  return ⟨base + stack/1024%4096,ScalarLink.address pc hi lo,{t with pc := 0}⟩

def code := (DeployReloc.body.drop 13).take 39

theorem layout :
    code.take 5 = [0xd009a203,0x91300063,0x910183e1,0x52800080,0x52800082] ∧
    (code.drop 5).take 33 = (ScalarLink.linked.drop 18).take 33 ∧ code[38]? = some 0xb402d060 :=
  by decide +kernel

theorem start {s : Nat} (page : s % 16384 = 0) (base : Nat) :
    setup base (s+DeployReloc.entry+4*13) (code.take 5) =
      some ⟨base+96,s+0x113695c00,{pc := 0,m := 4,n := 4}⟩ := by
  have addr : ScalarLink.address (s+DeployReloc.entry+4*13) 0xd009a203 0x91300063 =
      s+0x113695c00 := by
    change (s+0x100253d9c)/4096*4096 + 78914*4096 + 3072 = _
    omega
  rw [layout.1,← addr]
  rfl

/-- Fetch the whole interval with execute permission, read the two
64-bit operands at each LDR and execute the outgoing branch at V51.
The exit PC is a word index relative to the original verifier entry. -/
def gate (m : Process) (base pc : Nat) : Option (Nat × Nat × Nat × Nat) := do
  let ws ← ContextLink.words m pc 39
  let cfg ← setup base pc (ws.take 5)
  let r ← run ((ws.drop 5).take 33) m cfg.p cfg.q cfg.r 31
  guard (r.pc = 33)
  let cbz ← ws[38]?
  let out ← ScalarMachine.step [] [] {r with pc := r.pc+18} cbz
  return regs out

theorem decision {s base : Nat} {bs : Bytes}
    (page : s % 16384 = 0)
    (fetch : ContextLink.words m (s+DeployReloc.entry+4*13) 39 = some code)
    (src : allow m false (base+96) 32 = true)
    (ord : allow m false (s+0x113695c00) 32 = true)
    (tail : get (bytes m) (base+96) 32 = bs)
    (promote : load 4 (get (bytes m) (s+0x113695c00) 32) = promoted) :
    gate m base (s+DeployReloc.entry+4*13) =
      some (ScalarMachine.exitAt (decide (little bs < SignatureInput.order))) := by
  have size : bs.length = 32 := by rw [← tail]; simp [WideStack.get]
  have endState := (compares bs size).2
  obtain ⟨r,stop,fields⟩ := Option.map_eq_some_iff.mp endState
  obtain ⟨pos,w,n,i⟩ := (show r.pc = 33 ∧ r.m = (decide (little bs < SignatureInput.order)).toNat ∧
      r.n = 0 ∧ r.i = 4 from by simpa only [regs,Prod.mk.injEq] using fields)
  simp only [gate,fetch,Option.bind_eq_bind,Option.bind_some,start page,layout.2.1,layout.2.2,
    run_eq src ord,tail,promote,stop,pos,guard,↓reduceIte,Option.pure_def]
  change (some (if r.m = 0 then 5814 else 52,r.m,r.n,r.i)) = _
  rw [w,n,i]
  rfl

#print axioms slot
#print axioms limb_read
#print axioms step_eq
#print axioms run_eq
#print axioms layout
#print axioms start
#print axioms decision
end Fastpq.Security.DeployScalar.Memory
