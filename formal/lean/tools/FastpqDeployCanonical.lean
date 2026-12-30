import FastpqDeployCanonicalRows

/-! The 77 words of the node's canonical-encoding check. Only the two
literal address instructions differ from the GuardCanonical template.
The projection retains the integer registers, stack effects and PC. -/
namespace Fastpq.Security.DeployCanonical
open NoritoProof (Bytes)
open GuardSave (Bank CPU)
open DeployWords (canonical canonicalEntry oneEntry)
open DeployCanonicalRows
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

def pageDelta := oneEntry/4096 - (canonicalEntry+4*44)/4096
def adrp := 0x90000008 + (pageDelta%4)*2^29 + (pageDelta/4)*32
def ldr := 0x3dc00000 + 2 + 8*32 + (oneEntry%4096/16)*1024
def code := GuardCanonical.code.take 44 ++ [adrp,ldr] ++ GuardCanonical.code.drop 46

theorem sites : canonical = code ∧ canonical.length = 77 ∧
    DeployPackSites.decode adrp = some (.adrp 8 47421) ∧
    ldr/2^22 = 0xf7 ∧ ldr%32 = 2 ∧ ldr/32%32 = 8 ∧ (ldr/1024%4096)*16 = 1456 :=
  ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

def address (entry : Nat) :=
  ((entry+4*44)/4096+(adrp/2^29%4+4*(adrp/32%2^19)))*4096+(ldr/1024%4096)*16

theorem literal (slide : Nat) (pages : slide%4096 = 0) :
    address (slide+canonicalEntry) = slide+oneEntry := by
  unfold address
  rw [sites.2.2.2.2.2.2,show adrp/2^29%4+4*(adrp/32%2^19) = 47421 by rfl]
  unfold canonicalEntry oneEntry
  omega

structure Result where
  w0 : Bool
  x8 : Nat
  x9 : Nat
  x10 : Nat
  x11 : Nat

def finish (z : Scan) (saved : Bytes) (load : Unit → Bytes) : Result :=
  let direct := fun b => Result.mk b z.w8 z.w9.toNat z.w10.toNat z.w11.toNat
  let more := fun (_ : Unit) =>
    let (a,b,c,d,zero) := checkMinus saved
    Result.mk (!zero) a b c d
  if !z.eq then
    if signed z then
      let (a,b,c,eq) := checkOne z (load ())
      if eq then ⟨false,a.toNat,b.toNat,c,z.w11.toNat⟩ else more ()
    else direct true
  else
    let w0 := !(z.w9 == 127)
    if !signed z then direct w0 else if w0 then more () else direct w0

theorem result (z : Scan) (saved : Bytes) (load : Unit → Bytes) :
    (finish z saved load).w0 =
    GuardCanonical.branch z.eq (signed z) (z.w9 == 127)
      (checkOne z (load ())).2.2.2 (checkMinus saved).2.2.2.2 := by
  simp only [finish,GuardCanonical.branch]
  split <;> split <;> try rfl
  all_goals split <;> rfl

theorem decision (k : Bytes) (w : k.length = 32) (load : Unit → Bytes)
    (lit : load () = DeployWords.one) :
    (finish (scan k (GuardScalar.stack k)) (GuardScalar.stack k) load).w0 =
      GuardCanonical.run k := by
  have hi : (scan k (GuardScalar.stack k)).w9 = GuardRows.high k := top k w
  rw [result,lit,maximum k w,hi,one k w,minus]
  rfl

def regs (r : Bank) (z : Scan) (out : Result) : Bank := fun i =>
  if i = 0 then (if out.w0 then 1 else 0)
  else if i = 8 then out.x8.toUInt64
  else if i = 9 then out.x9.toUInt64
  else if i = 10 then out.x10.toUInt64
  else if i = 11 then out.x11.toUInt64
  else if i = 12 then z.w12.toUInt64
  else if i = 13 then z.w13.toUInt64
  else if i = 14 then z.w14.toUInt64
  else if i = 15 then z.w15.toUInt64
  else if i = 16 then z.w16.toUInt64
  else if i = 17 then z.x17.toUInt64
  else r i

theorem kept (r : Bank) (z : Scan) (out : Result) (i : Nat) (h : 19 ≤ i) :
    regs r z out i = r i := by
  unfold regs
  repeat' first | omega | split | rfl

def process (s : CPU) (k : Bytes) : CPU :=
  let p := s.sp-32
  let m := spill s.mem p k
  let saved := WideStack.get m p 32
  let z := scan k saved
  let out := finish z saved (fun _ => WideStack.get m (address s.pc) 16)
  ⟨p+32,(s.reg 30).toNat,regs s.reg z out,m⟩

def run (slide : Nat) (s : CPU) :=
  if canonical = code ∧ s.pc = slide+canonicalEntry ∧ 32 ≤ s.sp ∧
    (s.reg 0).toNat+32 ≤ 2^64 then
    some (process s (WideStack.get s.mem (s.reg 0).toNat 32))
  else none

theorem executed (slide : Nat) (s : CPU) (key : Bytes) (w : key.length = 32)
    (pos : s.pc = slide+canonicalEntry) (low : 32 ≤ s.sp)
    (fit : (s.reg 0).toNat+32 ≤ 2^64) (pages : slide%4096 = 0)
    (sep : slide+oneEntry+16 ≤ s.sp-32 ∨ s.sp ≤ slide+oneEntry)
    (img : WideStack.get s.mem (slide+oneEntry) 16 = DeployWords.one)
    (arg : WideStack.get s.mem (s.reg 0).toNat 32 = key) :
    ∃ u, run slide s = some u ∧ u.sp = s.sp ∧ u.pc = (s.reg 30).toNat ∧
      u.reg 0 = (if GuardCanonical.run key then 1 else 0) ∧
      (∀ i, 19 ≤ i → u.reg i = s.reg i) ∧
      ∀ i, i < s.sp-32 ∨ s.sp ≤ i → u.mem i = s.mem i := by
  have eq (i : Nat) (h : i < s.sp-32 ∨ s.sp ≤ i) :=
    outside s.mem (s.sp-32) key w i (by omega)
  have lit : WideStack.get (spill s.mem (s.sp-32) key) (address s.pc) 16 = DeployWords.one := by
    rw [pos,literal slide pages]
    refine Eq.trans ?_ img
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact eq _ (by omega)
  refine ⟨process s key,?_,Nat.sub_add_cancel low,rfl,?_,kept _ _ _,eq⟩
  · simp only [run,sites.1,pos,low,fit,arg,↓reduceIte,and_self]
  · simp only [process,stored _ _ _ w,regs,↓reduceIte]
    rw [decision key w _ lit]

#print axioms sites
#print axioms literal
#print axioms decision
#print axioms executed
end Fastpq.Security.DeployCanonical
