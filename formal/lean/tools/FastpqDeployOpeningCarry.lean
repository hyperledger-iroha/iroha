import FastpqDeployRootNeg
import FastpqGuardInline

/-! Strict words 28–60, 66–87 and 120–152. The deployed subtraction
uses X21, adds one after SUB, and keeps its last two pre-mask values
in X19 and X23 at the second site. The offsets and assignments below
are those of the 816-byte deployed frame. -/
namespace Fastpq.Security.DeployOpeningCarry
open StrictField (Fp Limbs B)
open GuardSave (CPU)
open GuardCarry (plus minus base top umadd next)
open GuardInlineOps (Op load)
open DeployWords (strictEntry productEntry)
open DeployRootNeg (State step view bytes)
open WideStack (Stack put get)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 350000

inductive Site where
  | delta
  | denom
  | offset

def atWord : Site → Nat
  | .delta => 28
  | .denom => 66
  | .offset => 120

def count : Site → Nat
  | .denom => 22
  | _ => 33

def input : Site → Nat
  | .delta => 128
  | .denom => 336
  | .offset => 88

def dest : Site → Nat
  | .delta => 168
  | .denom => 208
  | .offset => 248

def minusFirst (p : Nat) : List Op := [
  .ldp 8 9 31 p,.ldp 10 11 31 (p+2),.ldr 12 31 (8*p+32),
  .sub 8 21 8,.inc 8 8,.lsr 13 8 51,.movTop 14,
  .sub 9 13 9,.add 9 9 14,.lsr 13 9 51,
  .sub 10 13 10,.add 10 10 14,.lsr 13 10 51,
  .sub 11 13 11,.add 11 11 14,.lsr 13 11 51,
  .sub 12 13 12,.add 12 12 14,.mask 8 8,.lsr 13 12 51]

def folded : List Op := [
  .umaddl 8 13 19 8,.mask 9 9,.right 9 9 8 51,.mask 8 8,.mask 13 9,
  .mask 10 10,.right 9 10 9 51,.mask 10 11]

def front : Site → List Op
  | .delta => minusFirst 16 ++ [.mov19 19] ++ folded
  | .denom => [
      .ldp 8 9 31 42,.inc 8 8,.ldp 10 11 31 44,.ldr 12 31 368,
      .right 9 9 8 51,.right 10 10 9 51,.right 11 11 10 51,.right 12 12 11 51,
      .mask 8 8,.lsr 13 12 51] ++ folded
  | .offset => minusFirst 11 ++ [
      .mov19 14,.umaddl 19 13 14 8,.mask 8 9,.right 23 8 19 51,
      .mask 24 19,.mask 27 23,.mask 8 10,.right 22 8 23 51,.mask 28 11]

def back : Site → List Op
  | .delta => [.stp 8 13 31 21,.mask 8 12,.stp 9 10 31 23,.str 8 31 200]
  | .denom => [.stp 8 13 31 26,.mask 8 12,.stp 9 10 31 28,.str 8 31 240]
  | .offset => [.stp 24 27 31 31,.mask 25 12,.stp 22 28 31 33,.str 25 31 280]

def code (k : Site) := front k ++ back k
def words (k : Site) := (DeployWords.strict.drop (atWord k)).take (count k)

def decode (w : Nat) : Option Op :=
  if w/1024 = 0x91000400/1024 then some (.inc (w%32) (w/32%32))
  else DeployRootNeg.decode w

theorem decoded (k : Site) : (words k).mapM decode = some (code k) := by
  cases k <;> rfl

theorem linked (k : Site) :
    words k = (code k).map GuardInlineOps.encode ∧ (code k).length = count k := by
  cases k <;> exact ⟨rfl,rfl⟩

def start (s : CPU) : State := ⟨fun i => (s.reg i).toNat,s.mem⟩

def finish (s : CPU) (n : Nat) (u : State) : CPU :=
  ⟨s.sp,s.pc+4*n,fun i => (u.r i).toUInt64,u.mem⟩

def run (k : Site) (slide : Nat) (s : CPU) : Option CPU := do
  guard (s.pc = slide+strictEntry+4*atWord k ∧ s.pc+4*count k < 2^64 ∧ s.sp+816 < 2^64)
  let ops ← (words k).mapM decode
  return finish s ops.length (ops.foldl (step s.sp) (start s))

def delta := run .delta
def denom := run .denom
def offset := run .offset

def readonly : Op → Bool
  | .ldp _ _ 31 i => decide (i < 64)
  | .ldr _ 31 _ | .movTop _ | .mov19 _ | .inc .. | .sub .. | .add ..
  | .lsr _ _ 51 | .mask .. | .right _ _ _ 51 | .umaddl .. => true
  | _ => false

private theorem allReads (k : Site) : (front k).all readonly = true := by cases k <;> rfl

private theorem advance (sp : Nat) (u : State) (o : Op) (h : readonly o = true) :
    view sp (step sp u o) = GuardInlineOps.step (view sp u) o ∧ (step sp u o).mem = u.mem := by
  cases o
  case stp => cases h
  case str => cases h
  case stur => cases h
  all_goals exact ⟨rfl,rfl⟩

private theorem advanceAll (sp : Nat) (u : State) (ops : List Op) (h : ops.all readonly = true) :
    let t := ops.foldl (step sp) u
    view sp t = GuardInlineOps.run (view sp u) ops ∧ t.mem = u.mem := by
  induction ops generalizing u with
  | nil => exact ⟨rfl,rfl⟩
  | cons o os ih =>
    simp only [List.all_cons,Bool.and_eq_true] at h
    obtain ⟨a,b⟩ := advance sp u o h.1
    obtain ⟨c,d⟩ := ih (step sp u o) h.2
    rw [a] at c
    exact ⟨c,d.trans b⟩

private theorem stores (m : Stack) (p : Nat) (x : Limbs) :
    put (put (put (put (put m p (writeLE 8 x.a)) (p+8) (writeLE 8 x.b))
      (p+16) (writeLE 8 x.c)) (p+24) (writeLE 8 x.d)) (p+32) (writeLE 8 x.e) =
    put m p (bytes x) := by
  have adj (n : Nat) (a b : NoritoProof.Bytes) (len : a.length = n) :
      put (put m p a) (p+n) b = put m p (a ++ b) := len ▸ (KeyStoreOps.adjacent m p a b).1
  rw [adj 8 _ _ (CompactFields.width ..),adj 16 _ _ (by simp only [List.length_append,CompactFields.width]),
    adj 24 _ _ (by simp only [List.length_append,CompactFields.width]),
    adj 32 _ _ (by simp only [List.length_append,CompactFields.width])]
  rfl

private theorem written (sp : Nat) (u : State) (k : Site) :
    let v := GuardInlineOps.run (view sp u) (back k)
    let t := (back k).foldl (step sp) u
    t.r = v.r ∧ t.mem = put u.mem (sp+dest k) (bytes (load v (dest k))) := by
  cases k <;> simp only [back,dest,GuardInlineOps.run,List.foldl_cons,List.foldl_nil,step,view,
    GuardInlineOps.step,GuardInlineOps.store,GuardInlineOps.put,GuardInlineOps.addr,
    GuardInlineOps.atPair,load,Nat.reduceAdd,Nat.reduceMul,Nat.reduceLT,Nat.reduceEqDiff,
    Nat.add_zero,↓reduceIte,true_and]
  · exact stores u.mem (sp+168) ⟨u.r 8,u.r 13,u.r 9,u.r 10,u.r 12 % B⟩
  · exact stores u.mem (sp+208) ⟨u.r 8,u.r 13,u.r 9,u.r 10,u.r 12 % B⟩
  · exact stores u.mem (sp+248) ⟨u.r 24,u.r 27,u.r 22,u.r 28,u.r 12 % B⟩

theorem projection (sp : Nat) (u : State) (k : Site) :
    let v := GuardInlineOps.run (view sp u) (code k)
    let t := (code k).foldl (step sp) u
    t.r = v.r ∧ t.mem = put u.mem (sp+dest k) (bytes (load v (dest k))) := by
  have eq := written sp ((front k).foldl (step sp) u) k
  have p := advanceAll sp u (front k) (allReads k)
  simp only [code,p.1,p.2,GuardInlineOps.run,List.foldl_append] at eq ⊢
  exact eq

theorem loaded (s : CPU) (k : Site) (x : Fp)
    (arg : GuardPre.read s.mem (s.sp+input k) = some x) :
    load (view s.sp (start s)) (input k) = x.raw := by
  have eq : load (view s.sp (start s)) (input k) =
      GuardConstants.read (get s.mem (s.sp+input k) 40) := by
    simp only [load,view,start,← Nat.add_assoc]
    rfl
  rw [eq]
  simp only [GuardPre.read,GuardPre.parse] at arg
  split at arg
  · cases arg;rfl
  · contradiction

def balanced (k : Site) (q : GuardInlineOps.State) :=
  match k with
  | .denom => GuardInlineOps.put q 19 19
  | _ => GuardInlineOps.put q 21 base

def required : Site → Nat
  | .denom => 19
  | _ => 21

def constant : Site → Nat
  | .denom => 19
  | _ => base

private theorem unchanged (k : Site) (q : GuardInlineOps.State)
    (h : q.r (required k) = constant k) : balanced k q = q := by
  have keep (i : Nat) (v : Nat) (e : q.r i = v) : GuardInlineOps.put q i v = q := by
    unfold GuardInlineOps.put
    congr 1
    funext j
    by_cases hj : j = i <;> simp [hj,e]
  cases k <;> exact keep _ _ h

def difference (x : Limbs) : Limbs :=
  let a := plus (minus base x.a) 1
  let b := plus (minus (a/B) x.b) top
  let c := plus (minus (b/B) x.c) top
  let d := plus (minus (c/B) x.d) top
  ⟨a,b,c,d,plus (minus (d/B) x.e) top⟩

def compute (k : Site) (x : Limbs) :=
  match k with
  | .denom => GuardInline.increment x
  | _ => GuardCarry.fold (difference x)

def field (k : Site) (x : Fp) :=
  match k with
  | .denom => GuardCarry.add GuardConstants.unit x
  | _ => GuardCarry.sub GuardConstants.unit x

theorem difference_eq (x : Fp) :
    difference x.raw = GuardCarry.reversed x.raw (base+1) := by
  have b := x.tight.1
  have e : plus (minus base x.raw.a) 1 = minus (base+1) x.raw.a := by
    simp only [plus,minus,base,B] at *
    omega
  simp only [difference,GuardCarry.reversed,e]

theorem compute_eq (x : Fp) (k : Site) : compute k x.raw = (field k x).raw := by
  have sub : GuardCarry.fold (difference x.raw) = (GuardCarry.sub GuardConstants.unit x).raw := by
    rw [difference_eq]
    exact GuardInline.reverse_eq x
  cases k with
  | delta | offset => exact sub
  | denom => exact GuardInline.increment_eq x

def exec (k : Site) (q : GuardInlineOps.State) := GuardInlineOps.run q (code k)

private theorem program (k : Site) (q : GuardInlineOps.State) :
    load (exec k (balanced k q)) (dest k) = compute k (load q (input k)) := by
  cases k <;> simp only [exec,balanced,GuardInlineOps.run,code,front,back,minusFirst,folded,
    compute,GuardInline.increment,difference,load,dest,input,List.cons_append,
    List.nil_append,List.foldl_cons,List.foldl_nil,GuardInlineOps.step,GuardInlineOps.store,
    GuardInlineOps.put,GuardInlineOps.addr,GuardInlineOps.atPair,Nat.reduceAdd,Nat.reduceMul,
    Nat.reduceEqDiff,Nat.reduceLT,↓reduceIte]
  all_goals rfl

theorem arithmetic (k : Site) (q : GuardInlineOps.State) (x : Fp)
    (h : q.r (required k) = constant k) (a : load q (input k) = x.raw) :
    load (exec k q) (dest k) = (field k x).raw := by
  have eq := program k q
  rw [unchanged k q h,a,compute_eq] at eq
  exact eq

def Keeps (k : Site) (a b : Nat → Nat) :=
  b 20 = a 20 ∧ b 21 = a 21 ∧ b 29 = a 29 ∧ (k = .delta → b 19 = 19)

theorem registers (k : Site) (q : GuardInlineOps.State) :
    Keeps k q.r (exec k q).r := by
  cases k <;> simp only [Keeps,exec,GuardInlineOps.run,code,front,back,minusFirst,folded,
    List.cons_append,
    List.nil_append,List.foldl_cons,List.foldl_nil,GuardInlineOps.step,GuardInlineOps.store,
    GuardInlineOps.put,GuardInlineOps.addr,GuardInlineOps.atPair,Nat.reduceAdd,Nat.reduceMul,
    Nat.reduceEqDiff,Nat.reduceLT,↓reduceIte,true_and,implies_true]
  all_goals intro h;cases h

def capture (v : GuardInlineOps.State) := (v.r 19,v.r 23,v.r 24,v.r 27,v.r 22,v.r 28,v.r 25)

def firstCarry (p : Limbs) := umadd (p.e/B) 19 (p.a%B)
def secondCarry (p : Limbs) := next (p.b%B) (firstCarry p)

def expected (p : Limbs) :=
  let y := GuardCarry.fold p
  (firstCarry p,secondCarry p,y.a,y.b,y.c,y.d,y.e)

private theorem programOffset (q : GuardInlineOps.State) :
    capture (exec .offset (balanced .offset q)) = expected (difference (load q 88)) := by
  simp only [capture,exec,balanced,GuardInlineOps.run,code,front,back,minusFirst,
    difference,load,List.cons_append,
    List.nil_append,List.foldl_cons,List.foldl_nil,GuardInlineOps.step,GuardInlineOps.store,
    GuardInlineOps.put,GuardInlineOps.addr,GuardInlineOps.atPair,Nat.reduceAdd,Nat.reduceMul,
    Nat.reduceEqDiff,Nat.reduceLT,↓reduceIte]
  all_goals rfl

theorem offsetRegs (q : GuardInlineOps.State) (x : Fp)
    (h : q.r 21 = base) (a : load q 88 = x.raw) :
    capture (exec .offset q) = expected (GuardCarry.reversed x.raw (base+1)) := by
  have eq := programOffset q
  rw [unchanged .offset q h,a,difference_eq] at eq
  exact eq

def entry (s : CPU) := view s.sp (start s)
def final (k : Site) (s : CPU) :=
  finish s (count k) ((code k).foldl (step s.sp) (start s))

theorem issued (k : Site) (slide : Nat) (s : CPU)
    (pos : s.pc = slide+strictEntry+4*atWord k) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) :
    run k slide s = some (final k s) := by
  have safe : s.pc+4*count k < 2^64 := by
    unfold strictEntry at pos
    unfold productEntry at valid
    cases k <;> simp only [count,atWord] at * <;> omega
  unfold run guard
  split
  · simp only [decoded,bind,pure,Option.bind_some,(linked k).2,final]
  · rename_i h
    exact False.elim (h ⟨pos,safe,room⟩)

theorem bank (s : CPU) (k : Site) (i : Nat) :
    (final k s).reg i = ((exec k (entry s)).r i).toUInt64 :=
  congrArg (fun r : Nat → Nat => (r i).toUInt64) (projection s.sp (start s) k).1

theorem image (s : CPU) (k : Site) (x : Fp)
    (live : s.reg (required k) = (constant k).toUInt64)
    (arg : GuardPre.read s.mem (s.sp+input k) = some x) :
    (final k s).mem = GuardPre.write s.mem (s.sp+dest k) (field k x) := by
  have a : (entry s).r (required k) = constant k := by
    change (s.reg (required k)).toNat = _
    rw [live]
    cases k <;> rfl
  have v := arithmetic k (entry s) x a (loaded s k x arg)
  exact (projection s.sp (start s) k).2.trans
    (congrArg (fun l => put s.mem (s.sp+dest k) (bytes l)) v)

theorem preserved (s : CPU) (k : Site) :
    (final k s).reg 20 = s.reg 20 ∧ (final k s).reg 21 = s.reg 21 ∧
    (final k s).reg 29 = s.reg 29 ∧ (k = .delta → (final k s).reg 19 = 19) := by
  obtain ⟨a,b,c,d⟩ := registers k (entry s)
  have same (i : Nat) : ((entry s).r i).toUInt64 = s.reg i := by simp [entry,view,start]
  rw [bank,bank s k 21,bank s k 29,bank s k 19,a,b,c]
  exact ⟨same 20,same 21,same 29,fun h => by rw [d h];rfl⟩

theorem subtracted (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*28) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (live : s.reg 21 = base.toUInt64)
    (arg : GuardPre.read s.mem (s.sp+128) = some x) :
    ∃ t, delta slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*61 ∧
      t.reg 20 = s.reg 20 ∧ t.reg 21 = s.reg 21 ∧ t.reg 29 = s.reg 29 ∧
      t.reg 19 = 19 ∧
      t.mem = GuardPre.write s.mem (s.sp+168) (GuardCarry.sub GuardConstants.unit x) := by
  obtain ⟨a,b,c,d⟩ := preserved s .delta
  exact ⟨final .delta s,issued .delta slide s pos room valid,rfl,
    congrArg (·+4*33) pos,a,b,c,d rfl,image s .delta x live arg⟩

theorem added (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*66) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (live : s.reg 19 = 19)
    (arg : GuardPre.read s.mem (s.sp+336) = some x) :
    ∃ t, denom slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*88 ∧
      t.reg 20 = s.reg 20 ∧ t.reg 21 = s.reg 21 ∧ t.reg 29 = s.reg 29 ∧
      t.mem = GuardPre.write s.mem (s.sp+208) (GuardCarry.add GuardConstants.unit x) := by
  obtain ⟨a,b,c,_⟩ := preserved s .denom
  exact ⟨final .denom s,issued .denom slide s pos room valid,rfl,
    congrArg (·+4*22) pos,a,b,c,image s .denom x live arg⟩

theorem offsetted (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*120) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (live : s.reg 21 = base.toUInt64)
    (arg : GuardPre.read s.mem (s.sp+88) = some x) :
    ∃ t, offset slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*153 ∧
      t.reg 20 = s.reg 20 ∧ t.reg 21 = s.reg 21 ∧ t.reg 29 = s.reg 29 ∧
      t.mem = GuardPre.write s.mem (s.sp+248) (GuardCarry.sub GuardConstants.unit x) := by
  obtain ⟨a,b,c,_⟩ := preserved s .offset
  exact ⟨final .offset s,issued .offset slide s pos room valid,rfl,
    congrArg (·+4*33) pos,a,b,c,image s .offset x live arg⟩

def Live (x : Fp) (t : CPU) : Prop :=
  let p := GuardCarry.reversed x.raw (base+1)
  let y := (GuardCarry.sub GuardConstants.unit x).raw
  t.reg 19 = (firstCarry p).toUInt64 ∧ t.reg 23 = (secondCarry p).toUInt64 ∧
    t.reg 24 = y.a.toUInt64 ∧ t.reg 27 = y.b.toUInt64 ∧ t.reg 22 = y.c.toUInt64 ∧
    t.reg 28 = y.d.toUInt64 ∧ t.reg 25 = y.e.toUInt64

private theorem captured (x : Fp) (v : GuardInlineOps.State) (t : CPU)
    (h : capture v = expected (GuardCarry.reversed x.raw (base+1)))
    (a : ∀ i, t.reg i = (v.r i).toUInt64) : Live x t := by
  have sub : GuardCarry.fold (GuardCarry.reversed x.raw (base+1)) =
      (GuardCarry.sub GuardConstants.unit x).raw := GuardInline.reverse_eq x
  simp only [capture,expected,sub,Prod.mk.injEq] at h
  obtain ⟨r,s,u,j,k,b,d⟩ := h
  simp only [Live,a,r,s,u,j,k,b,d,and_self]

theorem liveOffset (slide : Nat) (s : CPU) (x : Fp) (t : CPU)
    (pos : s.pc = slide+strictEntry+4*120) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (live : s.reg 21 = base.toUInt64)
    (arg : GuardPre.read s.mem (s.sp+88) = some x)
    (ran : offset slide s = some t) : Live x t := by
  have e : (entry s).r 21 = base := by
    change (s.reg 21).toNat = _
    rw [live];rfl
  have val := offsetRegs (entry s) x e (loaded s .offset x arg)
  have eq := Option.some.inj (ran.symm.trans (issued .offset slide s pos room valid))
  rw [eq]
  exact captured x _ _ val (bank s .offset)

#print axioms decoded
#print axioms linked
#print axioms projection
#print axioms arithmetic
#print axioms subtracted
#print axioms added
#print axioms offsetted
#print axioms liveOffset
end Fastpq.Security.DeployOpeningCarry
