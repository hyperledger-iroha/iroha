import FastpqDeployOpeningTrace

/-! Two unscaled Q loads precede the paired store. The fifth limb
is loaded after that store. At word 241 the +255 displacement is
measured from SP+9. -/
namespace Fastpq.Security.DeployLiftCopy
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployWords (strict strictEntry productEntry)
open ChallengeStack (word)
open DecoderRefinement (writeLE)
open StrictField (Fp)
open GuardPowerSteps (Kept)
set_option maxRecDepth 16384
set_option maxHeartbeats 260000

inductive Site where
  | root
  | offset

def start : Site → Nat | .root => 187 | .offset => 239
def count : Site → Nat | .root => 5 | .offset => 6
def src : Site → Nat | .root => 344 | .offset => 248
def dst : Site → Nat | .root => 288 | .offset => 336

inductive Op where
  | ldur (d n k : Nat)
  | base (d k : Nat)
  | pair (n k : Nat)
  | load (k : Nat)
  | store (k : Nat)

def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let k := w/1024%4096
  if w/2^20 = 0x3cc ∧ w/1024%4 = 0 ∧ d < 2 then some (.ldur d n (w/4096%256))
  else if w/2^22 = 0x91000000/2^22 ∧ n = 31 ∧ d < 31 then some (.base d k)
  else if w/2^21 = 0xad000000/2^21 ∧ w/1024%32 = 1 ∧ d = 0 then
    some (.pair n (w/32768%64*16))
  else if w/2^22 = 0xf9400000/2^22 ∧ n = 31 ∧ d = 8 then some (.load (k*8))
  else if w/2^22 = 0xf9000000/2^22 ∧ n = 31 ∧ d = 8 then some (.store (k*8))
  else none

def ops : Site → List Op
  | .root => [.ldur 0 20 56,.ldur 1 20 72,.pair 20 0,.load 376,.store 320]
  | .offset => [.ldur 0 31 248,.base 8 9,.ldur 1 8 255,.pair 20 48,.load 280,.store 368]

def code (k : Site) := ((strict.drop (start k)).take (count k)).mapM decode

theorem decoded (k : Site) : code k = some (ops k) ∧ (ops k).length = count k := by
  cases k <;> exact ⟨rfl,rfl⟩

structure State where
  r : Bank
  mem : Stack
  q : Nat → NoritoProof.Bytes

def addr (sp : Nat) (r : Bank) (n i : Nat) :=
  ((if n = 31 then sp else (r n).toNat)+i).toUInt64.toNat

def step (sp : Nat) (s : State) : Op → State
  | .ldur d n k =>
    {s with q := fun j => if j = d then get s.mem (addr sp s.r n k) 16 else s.q j}
  | .base d k => {s with r := set s.r d (sp+k).toUInt64}
  | .pair n k => {s with mem := put s.mem (addr sp s.r n k) (s.q 0 ++ s.q 1)}
  | .load k => {s with r := set s.r 8 (word s.mem (addr sp s.r 31 k))}
  | .store k => {s with mem := put s.mem (addr sp s.r 31 k) (writeLE 8 (s.r 8).toNat)}

def effect (s : CPU) (xs : List Op) : CPU :=
  let t := xs.foldl (step s.sp) ⟨s.reg,s.mem,fun _ => []⟩
  ⟨s.sp,s.pc+4*xs.length,t.r,t.mem⟩

def run (k : Site) (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+strictEntry+4*start k ∧ s.pc+4*count k < 2^64 ∧ s.sp+816 < 2^64
  then (code k).map (effect s) else none

theorem join (s : Stack) (p n m : Nat) :
    get s p n ++ get s (p+n) m = get s p (n+m) := by
  unfold WideStack.get
  rw [List.range_add,List.map_append,List.map_map]
  simp only [Function.comp_def,Nat.add_assoc]

theorem lastBytes (s : Stack) (p : Nat) :
    writeLE 8 (word s p).toNat = get s p 8 := by
  have h := CompactFields.write_little (get s p 8)
  rw [KeyStoreOps.width] at h
  rw [ChallengeStack.word,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h.2,h.1]

def projected (s : CPU) (n p d : Nat) : CPU :=
  let m := put s.mem d (get s.mem p 32)
  let x := word m (p+32)
  ⟨s.sp,s.pc+4*n,set s.reg 8 x,put m (d+32) (writeLE 8 x.toNat)⟩

theorem lower (k : Site) (s : CPU) (room : s.sp+816 < 2^64)
    (base : s.reg 20 = (s.sp+288).toUInt64) :
    effect s (ops k) = projected s (count k) (s.sp+src k) (s.sp+dst k) := by
  have ix (r : Bank) (x : Nat) (h : x ≤ 800) : addr s.sp r 31 x = s.sp+x := by
    simp only [addr,↓reduceIte]
    exact GuardPowerBytes.repr (by omega)
  have bx (x : Nat) (h : x ≤ 72) : addr s.sp s.reg 20 x = s.sp+288+x := by
    simp only [addr,show (20:Nat) ≠ 31 by decide,↓reduceIte,base]
    rw [GuardPowerBytes.repr (n := s.sp+288) (by omega),GuardPowerBytes.repr (by omega)]
  have tx : addr s.sp (set s.reg 8 (s.sp+9).toUInt64) 8 255 = s.sp+264 := by
    simp only [addr,GuardSave.set,show (8:Nat) ≠ 31 by decide,↓reduceIte]
    rw [GuardPowerBytes.repr (n := s.sp+9) (by omega),GuardPowerBytes.repr (by omega)]
  have ux : addr s.sp (set s.reg 8 (s.sp+9).toUInt64) 20 48 = s.sp+336 := by
    simp only [addr,GuardSave.set,show (20:Nat) ≠ 31 by decide,show (20:Nat) ≠ 8 by decide,↓reduceIte,base]
    rw [GuardPowerBytes.repr (n := s.sp+288) (by omega),GuardPowerBytes.repr (by omega)]
  have sh (r : Bank) (a b : UInt64) : set (set r 8 a) 8 b = set r 8 b := by
    funext i
    unfold GuardSave.set
    split <;> rfl
  cases k with
  | root =>
    simp only [effect,ops,List.foldl_cons,List.foldl_nil,step,show (0:Nat) ≠ 1 by decide,
      ↓reduceIte,bx 56 (by decide),bx 72 (by decide),bx 0 (by decide),
      ix _ 376 (by decide),ix _ 320 (by decide)]
    rw [show s.sp+288+72 = s.sp+288+56+16 by omega,join]
    rfl
  | offset =>
    simp only [effect,ops,List.foldl_cons,List.foldl_nil,step,show (0:Nat) ≠ 1 by decide,
      ↓reduceIte,tx,ux,ix _ 248 (by decide),ix _ 280 (by decide),ix _ 368 (by decide),sh]
    rw [show s.sp+264 = s.sp+248+16 by omega,join]
    rfl

theorem copied (s : CPU) (n p d : Nat) (apart : d+32 ≤ p+32 ∨ p+40 ≤ d) :
    (projected s n p d).mem = put s.mem d (get s.mem p 40) := by
  have eq := AffineFrame.apart s.mem (p+32) 8 d (get s.mem p 32) (by rw [KeyStoreOps.width];omega)
  have cat := (KeyStoreOps.adjacent s.mem d (get s.mem p 32) (get s.mem (p+32) 8)).1
  rw [KeyStoreOps.width,join] at cat
  simp only [projected,lastBytes,eq]
  exact cat

theorem executed (k : Site) (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*start k) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (base : s.reg 20 = (s.sp+288).toUInt64)
    (v : GuardPre.read s.mem (s.sp+src k) = some x) :
    ∃ t, run k slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*(start k+count k) ∧
      Kept s.reg t.reg ∧ GuardPre.read t.mem (s.sp+dst k) = some x ∧
      ∀ i, i < s.sp+dst k ∨ s.sp+dst k+40 ≤ i → t.mem i = s.mem i := by
  have bound : s.pc+4*count k < 2^64 := by
    unfold productEntry at valid
    unfold strictEntry at pos
    cases k <;> simp only [start,count] at * <;> omega
  have mem := copied s (count k) (s.sp+src k) (s.sp+dst k)
    (by cases k <;> simp only [src,dst] <;> omega)
  refine ⟨projected s (count k) (s.sp+src k) (s.sp+dst k),?_,rfl,?_,?_,?_,?_⟩
  · rw [run,DeployStrictExit.selected ⟨pos,bound,room⟩,(decoded k).1,Option.map_some,lower k s room base]
  · simp only [projected,pos,Nat.mul_add,Nat.add_assoc]
  · intro i lo _
    simp only [projected,GuardSave.set,show i ≠ 8 by omega,↓reduceIte]
  · rw [mem,GuardPre.read,AffineFrame.read _ _ _ _ (KeyStoreOps.width ..)]
    exact v
  · intro i hi
    rw [mem]
    exact WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];exact hi)

#print axioms decoded
#print axioms lower
#print axioms copied
#print axioms executed
end Fastpq.Security.DeployLiftCopy
