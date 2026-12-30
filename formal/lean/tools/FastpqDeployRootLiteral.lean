import FastpqDeployPackSites

/-! Strict words 168–177. The two vector loads precede the paired
store, even when the source aliases the destination. The fifth word
comes from four immediate writes, independent of the image bytes. -/
namespace Fastpq.Security.DeployRootLiteral
open DeployWords (strictEntry negativeEntry)
open GuardSave (CPU set)
open WideStack (Stack get put)
open DecoderRefinement (writeLE)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 280000

def Mapped (slide : Nat) (m : Stack) : Prop :=
  get m (slide+negativeEntry) 32 = DeployWords.negative

inductive Op where
  | page (k : Nat)
  | load (q off : Nat)
  | pair (off : Nat)
  | movz (v : Nat)
  | movk (v shift : Nat)
  | store (off : Nat)

/-- Require X8 for the page and all immediate writes, Q0 followed by
Q1 for the pair, X20 as its base, and a negative STUR through X29. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let k := w/32768%128
  let i := w/4096%512
  let imm := w/32%65536
  if w/2^22 = 0x3dc00000/2^22 ∧ n = 8 ∧ d < 2 then
    some (.load d (16*(w/1024%4096)))
  else if w/2^22 = 0xad000000/2^22 ∧ n = 20 ∧ d = 0 ∧ w/1024%32 = 1 ∧ k < 64 then
    some (.pair (16*k))
  else if w/2^21 = 0xd2800000/2^21 ∧ d = 8 then some (.movz imm)
  else if w/2^23 = 0xf2800000/2^23 ∧ d = 8 then some (.movk imm (16*(w/2^21%4)))
  else if w/2^21 = 0xf8000000/2^21 ∧ w/1024%4 = 0 ∧ i ≥ 256 ∧ n = 29 ∧ d = 8 then
    some (.store (512-i))
  else match DeployPackSites.decode w with
    | some (.adrp 8 delta) => some (.page delta)
    | _ => none

def words := (DeployWords.strict.drop 168).take 10
def body : List Op :=
  [.page 50615,.load 0 368,.page 50615,.load 1 384,.pair 336,
   .movz 0xb6ff,.movk 0xcee2 16,.movk 0x2036 32,.movk 5 48,.store 144]

theorem decoded : words.mapM decode = some body := by rfl

def replace (w : UInt64) (v shift : Nat) : UInt64 :=
  let low := w.toNat % 2^shift
  let high := w.toNat / 2^(shift+16)
  (low + v*2^shift + high*2^(shift+16)).toUInt64

def final := replace (replace (replace 0xb6ff 0xcee2 16) 0x2036 32) 5 48

theorem literal : final.toNat = GuardConstants.finalWord ∧
    DeployWords.negative ++ writeLE 8 final.toNat = GuardPre.bytes GuardConstants.negative :=
  ⟨rfl,rfl⟩

structure State where
  cpu : CPU
  q0 : Bytes
  q1 : Bytes

def step (u : State) (o : Op) : State :=
  let s := u.cpu
  let t := {s with pc := s.pc+4}
  match o with
  | .page k => {u with cpu := {t with reg := set s.reg 8 ((s.pc/4096+k)*4096).toUInt64}}
  | .load q off =>
    let b := get s.mem ((s.reg 8).toNat+off) 16
    if q = 0 then ⟨t,b,u.q1⟩ else ⟨t,u.q0,b⟩
  | .pair off =>
    let p := (s.reg 20).toNat+off
    {u with cpu := {t with mem := put (put s.mem p u.q0) (p+16) u.q1}}
  | .movz v => {u with cpu := {t with reg := set s.reg 8 v.toUInt64}}
  | .movk v sh => {u with cpu := {t with reg := set s.reg 8 (replace (s.reg 8) v sh)}}
  | .store off =>
    {u with cpu := {t with mem := put s.mem ((s.reg 29).toNat-off) (writeLE 8 (s.reg 8).toNat)}}

def run (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+strictEntry+4*168 then
    (words.mapM decode).map fun ops => (ops.foldl step ⟨s,[],[]⟩).cpu
  else none

def page (pc : Nat) := ((pc/4096+50615)*4096).toUInt64

def stores (m : Stack) (a b d e : Nat) : Stack :=
  put (put (put m d (get m a 16)) (d+16) (get m b 16)) e (writeLE 8 final.toNat)

private theorem overwrite (r : GuardSave.Bank) (a b : UInt64) :
    set (set r 8 a) 8 b = set r 8 b := by
  funext i
  by_cases h : i = 8 <;> simp [GuardSave.set,h]

theorem executed (s : CPU) (a b : Bytes) :
    (body.foldl step ⟨s,a,b⟩).cpu =
      ⟨s.sp,s.pc+40,set s.reg 8 final,
        stores s.mem ((page s.pc).toNat+368) ((page (s.pc+8)).toNat+384)
          ((s.reg 20).toNat+336) ((s.reg 29).toNat-144)⟩ := by
  have x (v : UInt64) : set s.reg 8 v 8 = v := rfl
  have y (v : UInt64) : set s.reg 8 v 20 = s.reg 20 := rfl
  have z (v : UInt64) : set s.reg 8 v 29 = s.reg 29 := rfl
  simp only [body,List.foldl_cons,List.foldl_nil,step,↓reduceIte,Nat.reduceEqDiff,
    overwrite,x,y,z,Nat.add_assoc,Nat.reduceAdd,page,stores,final]
  rfl

theorem locations (slide : Nat) (s : CPU) (pos : s.pc = slide+strictEntry+4*168)
    (room : s.sp+816 < 2^64) (pages : slide%4096 = 0)
    (safe : slide+negativeEntry+32 ≤ 2^64)
    (base : s.reg 20 = (s.sp+288).toUInt64) (fp : s.reg 29 = (s.sp+800).toUInt64) :
    (page s.pc).toNat+368 = slide+negativeEntry ∧
    (page (s.pc+8)).toNat+384 = slide+negativeEntry+16 ∧
    (s.reg 20).toNat+336 = s.sp+624 ∧ (s.reg 29).toNat-144 = s.sp+624+32 ∧
    s.pc+40 = slide+strictEntry+4*178 ∧ s.pc+40 < 2^64 := by
  rw [base,fp,pos]
  unfold page
  unfold strictEntry at *
  unfold negativeEntry at *
  simp (disch := omega) only [GuardPowerBytes.repr,true_and]
  omega

private theorem written (m : Stack) (p d : Nat) (img : get m p 32 = DeployWords.negative) :
    stores m p (p+16) d (d+32) = GuardPre.write m d GuardConstants.negative := by
  have adj := (KeyStoreOps.adjacent m d DeployWords.negative (writeLE 8 final.toNat)).1
  rw [show DeployWords.negative.length = 32 by rfl,literal.2] at adj
  rw [stores,(KeyStoreOps.halves m m p d).1,img]
  exact adj

theorem loaded (slide : Nat) (s : CPU) (pos : s.pc = slide+strictEntry+4*168)
    (room : s.sp+816 < 2^64) (pages : slide%4096 = 0)
    (safe : slide+negativeEntry+32 ≤ 2^64)
    (base : s.reg 20 = (s.sp+288).toUInt64) (fp : s.reg 29 = (s.sp+800).toUInt64)
    (img : Mapped slide s.mem) :
    ∃ t, run slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*178 ∧
      GuardPowerSteps.Kept s.reg t.reg ∧
      t.mem = GuardPre.write s.mem (s.sp+624) GuardConstants.negative := by
  obtain ⟨a,b,d,e,p,_⟩ := locations slide s pos room pages safe base fp
  have h : run slide s = some ⟨s.sp,slide+strictEntry+4*178,set s.reg 8 final,
      GuardPre.write s.mem (s.sp+624) GuardConstants.negative⟩ := by
    rw [run]
    split
    · rw [decoded,Option.map_some,executed,a,b,d,e,p,
        written _ _ _ img]
    · contradiction
  refine ⟨_,h,rfl,rfl,?_,rfl⟩
  intro i hi _
  simp [GuardSave.set,show i ≠ 8 by omega]

#print axioms decoded
#print axioms literal
#print axioms executed
#print axioms locations
#print axioms loaded
end Fastpq.Security.DeployRootLiteral
