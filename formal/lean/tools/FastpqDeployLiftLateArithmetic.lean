import FastpqDeployLiftCode

/-! The scalar register results before each store sequence. At the
two subtraction sites the bias is added before SUB, so we account for
both operations modulo 2^64. -/
namespace Fastpq.Security.DeployLiftLateArithmetic
open StrictField (Fp Limbs B)
open GuardSave (Bank CPU)
open GuardCarry (plus minus next base top)
open GuardInlineOps (State load)
open DeployLiftCode (Site prefixRun front folded slots entry start)
open DeployLiftInputs (Pending Twice recover)
open DeployRootNeg (view)
open WideStack (get)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 30000
set_option maxHeartbeats 400000

def pending (q : State) : Limbs :=
  ⟨q.r 22,q.r 19%B,next (q.r 26) (q.r 19),q.r 28,q.r 25⟩

def up (q : State) : Limbs := ⟨q.r 19,q.r 22,q.r 25,q.r 26,q.r 24⟩
def root (q : State) : Limbs := ⟨q.mem 64,q.mem 56,q.mem 72,q.mem 80,q.mem 24⟩
def twice (q : State) : Limbs := ⟨q.mem 40,q.mem 32,q.mem 48,q.mem 16,q.r 27⟩

def sub (x y : Limbs) :=
  GuardCarry.fold (GuardCarry.difference x y (minus (plus x.a base) y.a))

theorem sub_eq (x y : Fp) : sub x.raw y.raw = (GuardCarry.sub x y).raw := by
  have a := x.tight.1
  have b := y.tight.1
  have h : minus (plus x.raw.a base) y.raw.a = plus (minus x.raw.a y.raw.a) base := by
    unfold B at a b
    simp only [plus,minus,base]
    omega
  rw [sub,h]
  rfl

theorem preliminary (q : State) (fp : q.r 29 = 800) (bias : q.r 21 = base) :
    slots .up (prefixRun .up q) = sub (pending q) (load q 624) := by
  simp only [slots,prefixRun,front,GuardInlineOps.run,List.foldl_cons,List.foldl_nil,
    GuardInlineOps.step,GuardInlineOps.put,GuardInlineOps.atPair,GuardInlineOps.addr,
    fp,bias,Nat.reduceAdd,Nat.reduceMul,Nat.reduceSub,Nat.reduceEqDiff,Nat.reduceLT,↓reduceIte]
  rfl

theorem doubled (q : State) (factor : q.r 14 = 19) :
    slots .root (prefixRun .root q) = GuardCarry.doubleRaw (root q) := by
  simp only [slots,prefixRun,front,GuardInlineOps.run,List.foldl_cons,List.foldl_nil,
    GuardInlineOps.step,GuardInlineOps.put,GuardInlineOps.atPair,GuardInlineOps.addr,
    factor,Nat.reduceAdd,Nat.reduceMul,Nat.reduceEqDiff,Nat.reduceLT,↓reduceIte]
  rfl

theorem moved (q : State) : slots .copy (prefixRun .copy q) = twice q := rfl

theorem summed (q : State) (fp : q.r 29 = 800) (factor : q.r 28 = 19) :
    slots .sum (prefixRun .sum q) = GuardCarry.addRaw (up q) (load q 584) := by
  simp only [slots,prefixRun,front,folded,GuardInlineOps.run,List.foldl_cons,List.foldl_nil,
    List.cons_append,List.nil_append,GuardInlineOps.step,GuardInlineOps.put,
    GuardInlineOps.atPair,GuardInlineOps.addr,fp,factor,Nat.reduceAdd,Nat.reduceMul,
    Nat.reduceSub,Nat.reduceEqDiff,Nat.reduceLT,↓reduceIte]
  rfl

theorem difference (q : State) (fp : q.r 29 = 800) (bias : q.r 21 = base)
    (hi : q.r 23 = top) (factor : q.r 28 = 19) :
    slots .diff (prefixRun .diff q) = sub (load q 544) (load q 584) := by
  simp only [slots,prefixRun,front,folded,GuardInlineOps.run,List.foldl_cons,List.foldl_nil,
    List.cons_append,List.nil_append,GuardInlineOps.step,GuardInlineOps.put,
    GuardInlineOps.atPair,GuardInlineOps.addr,fp,bias,hi,factor,Nat.reduceAdd,Nat.reduceMul,
    Nat.reduceSub,Nat.reduceEqDiff,Nat.reduceLT,↓reduceIte]
  rfl

theorem constants (q : State) :
    (prefixRun .up q).r 14 = 19 ∧ (prefixRun .up q).r 23 = top ∧
    (prefixRun .root q).r 28 = 19 := by
  simp only [prefixRun,front,GuardInlineOps.run,List.foldl_cons,List.foldl_nil,
    GuardInlineOps.step,GuardInlineOps.put,Nat.reduceEqDiff,↓reduceIte,true_and]

def retained : Site → Nat → Prop
  | .up, i => i = 20 ∨ i = 21 ∨ i = 27 ∨ i = 29
  | .root, i => 19 ≤ i ∧ i ≠ 28
  | _, i => 19 ≤ i

theorem untouched (k : Site) (q : State) (i : Nat) (ok : retained k i) :
    (prefixRun k q).r i = q.r i := by
  have lo : 19 ≤ i := by cases k <;> simp only [retained] at ok <;> omega
  have a : i ≠ 8 := by omega
  have b : i ≠ 9 := by omega
  have c : i ≠ 10 := by omega
  have d : i ≠ 11 := by omega
  have e : i ≠ 12 := by omega
  have f : i ≠ 13 := by omega
  have g : i ≠ 14 := by omega
  cases k <;> simp only [retained] at ok
  case up =>
    simp only [prefixRun,front,GuardInlineOps.run,List.foldl_cons,List.foldl_nil,
      GuardInlineOps.step,GuardInlineOps.put,Nat.reduceEqDiff,↓reduceIte,a,b,c,d,e,f,g,
      show i ≠ 19 by omega,show i ≠ 22 by omega,show i ≠ 23 by omega,
      show i ≠ 24 by omega,show i ≠ 25 by omega,show i ≠ 26 by omega]
  case root =>
    simp only [prefixRun,front,GuardInlineOps.run,List.foldl_cons,List.foldl_nil,
      GuardInlineOps.step,GuardInlineOps.put,Nat.reduceEqDiff,↓reduceIte,a,b,c,d,e,f,ok.2]
  all_goals
    simp only [prefixRun,front,folded,GuardInlineOps.run,List.cons_append,List.nil_append,
      List.foldl_cons,List.foldl_nil,GuardInlineOps.step,GuardInlineOps.put,
      Nat.reduceEqDiff,↓reduceIte,a,b,c,d,e,f]

theorem loaded (s : CPU) (p : Nat) (x : Fp) (arg : GuardPre.read s.mem (s.sp+p) = some x) :
    load (entry s) p = x.raw := by
  have eq : load (entry s) p = GuardConstants.read (get s.mem (s.sp+p) 40) := by
    simp only [load,entry,view,start,← Nat.add_assoc]
    rfl
  rw [eq]
  simp only [GuardPre.read,GuardPre.parse] at arg
  split at arg
  · cases arg; rfl
  · contradiction

theorem spill (s : CPU) (p : Nat) :
    (ChallengeStack.word s.mem (s.sp+p)).toNat = (entry s).mem p := by
  have h := (CompactFields.write_little (get s.mem (s.sp+p) 8)).2
  rw [KeyStoreOps.width] at h
  exact GuardPowerBytes.repr h

private theorem components {a b c d e : Nat} {x : Limbs}
    (i : a = x.a) (j : b = x.b) (k : c = x.c) (l : d = x.d) (m : e = x.e) :
    Limbs.mk a b c d e = x := by rw [i,j,k,l,m]

private theorem parsed (b : NoritoProof.Bytes) (x : Fp) (ok : GuardPre.parse b = some x) :
    GuardConstants.read b = x.raw := by
  simp only [GuardPre.parse] at ok
  split at ok
  · cases ok;rfl
  · contradiction

theorem pendingAt (s : CPU) (x : Fp) (a : Pending s.reg x) : pending (entry s) = x.raw := by
  exact components (x := x.raw) a.a a.b a.c a.d a.e

theorem twiceAt (s : CPU) (x : Fp) (a : Twice s x) : twice (entry s) = x.raw := by
  rw [twice,← spill,← spill,← spill,← spill]
  exact components (x := x.raw) a.a a.b a.c a.d a.e

theorem rootAt (s : CPU) (x : Fp) (a : recover s = some x) : root (entry s) = x.raw := by
  have word (p : Nat) : little (writeLE 8 (ChallengeStack.word s.mem (s.sp+p)).toNat) =
      (entry s).mem p :=
    (CompactFields.little_write 8 _ (ChallengeStack.word s.mem (s.sp+p)).toNat_lt).trans (spill s p)
  have h : GuardConstants.read (DeployRootSpill.limbs (ReturnSave.load s.mem (s.sp+56)).swap
      (ReturnSave.load s.mem (s.sp+72)) (ChallengeStack.word s.mem (s.sp+24))) = root (entry s) := by
    let w (p : Nat) := little (writeLE 8 (ChallengeStack.word s.mem (s.sp+p)).toNat)
    change Limbs.mk (w 64) (w 56) (w 72) (w 80) (w 24) = _
    simp only [root,w,word]
  rw [← h]
  exact parsed _ x a

#print axioms sub_eq
#print axioms preliminary
#print axioms doubled
#print axioms moved
#print axioms summed
#print axioms difference
#print axioms constants
#print axioms untouched
#print axioms loaded
#print axioms pendingAt
#print axioms twiceAt
#print axioms rootAt
end Fastpq.Security.DeployLiftLateArithmetic
