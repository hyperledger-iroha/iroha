import FastpqGuardOps

/-! square_n on the pinned arm64 target. X1 names a mutable temporary,
X0 the destination and X2 the positive count. The model observes the
five limbs at each buffer and the saved register pair. -/
namespace Fastpq.Security.GuardSquare
open StrictField (Fp Limbs)
open GuardOps (CPU put view body encode)
open GuardRound (arm)
set_option maxRecDepth 24576
set_option maxHeartbeats 1800000

private def ldp (op d e off : Nat) := op + d + 32 + 1024*e + 32768*(off/8)
private def mov (d n : Nat) := 0x52800000 + d + n*32
private def subs := 0xf1000000 + 1024 + 2*32 + 2
private def branch := 0x54000000 + 32*(2^19-(88-6)) + 1

def code :=
  [0xa9bf4ff4,ldp 0xa9400000 11 12 0,ldp 0xa9400000 14 13 16,
    mov 8 19,mov 9 38,0xf940102a] ++ body.map encode ++
  [subs,branch,ldp 0xa9000000 11 12 0,ldp 0xa9000000 14 13 16,
    0xf900102a,0xf900100a,0xad400420,0xad000400,0xa8c14ff4,0xd65f03c0]

def Linked : Prop :=
  GuardText.squareN = code ∧ code.length = 97 ∧ body.length = 81 ∧
  88-(2^19-branch/32%2^19) = 6 ∧ branch%16 = 1

theorem sites : Linked := by unfold Linked; decide +kernel

def enter (s : CPU) (x : Limbs) :=
  let a := put (put s 11 x.a) 12 x.b
  let b := put (put a 14 x.c) 13 x.d
  put (put (put b 8 19) 9 38) 10 x.e

def raw (x : Fp) := view (GuardOps.execute arm (enter ⟨fun _ => 0,0⟩ x.raw))

theorem raw_eq (x : Fp) : raw x = StrictField.sq x.raw :=
  GuardOps.correct (enter ⟨fun _ => 0,0⟩ x.raw) rfl rfl x.tight

def once (x : Fp) : Fp := ⟨raw x,by
  rw [raw_eq]
  exact (StrictField.sqF x).tight⟩

private theorem same {a b : Fp} (h : a.raw = b.raw) : a = b := by
  cases a
  cases b
  simp only [Fp.mk.injEq]; exact h

theorem once_eq (x : Fp) : once x = FiatPoint.sq x := by
  rw [FiatPoint.sq_eq]
  exact same (raw_eq x)

/-- Zero requests no call. Entry to the native do-while loop always
uses a positive X2. -/
def run (x : Fp) : Nat → Fp
  | 0 => x
  | k+1 => once (run x k)

theorem correct (x : Fp) (n : Nat) : run x n = FiatPoint.sqN x n := by
  induction n with
  | zero => rfl
  | succ n ih => rw [run,once_eq,ih,FiatPoint.sqN]

private theorem advance (x : Fp) (n : Nat) : run (once x) n = run x (n+1) := by
  induction n with
  | zero => rfl
  | succ n ih => rw [run,ih];rfl

/-- SUBS X2,X2,#1 overwrites the arithmetic flags. Its carry is set
after every nonwrapping decrement. B.NE reads the zero flag. -/
def decrement (t : CPU) : CPU :=
  let d := WideLimbs.sbcs (t.r 2) 1 1
  { put t 2 d.1 with c := d.2 }

def tick (s : CPU) := decrement (GuardOps.execute arm s)

def loop (s : CPU) : Nat → Option CPU
  | 0 => none
  | fuel+1 =>
    let t := tick s
    if t.r 2 = 0 then some t else loop t fuel

structure Ready (s : CPU) (x : Fp) (n : Nat) : Prop where
  limbs : view s = x.raw
  count : s.r 2 = n
  nineteen : s.r 8 = 19
  double : s.r 9 = 38

private theorem dec (n : Nat) (h : n+1 < 2^32) :
    WideLimbs.sbcs (n+1) 1 1 = (n,1) := by
  simp only [WideLimbs.sbcs,WideLimbs.adcs,Prod.mk.injEq]
  omega

private theorem counted (s t : CPU) (x : Fp) (k : Nat)
    (h : Ready s x (k+1)) (small : k+1 < 2^32)
    (v : view t = raw x) (a : t.r 0 = s.r 0) (b : t.r 1 = s.r 1)
    (c : t.r 2 = s.r 2) (d : t.r 8 = s.r 8) (e : t.r 9 = s.r 9) :
    Ready (decrement t) (once x) k ∧ (decrement t).c = 1 ∧
      (decrement t).r 0 = s.r 0 ∧ (decrement t).r 1 = s.r 1 := by
  rw [decrement,c,h.count,dec _ small]
  exact ⟨⟨v,rfl,d.trans h.nineteen,e.trans h.double⟩,rfl,a,b⟩

theorem step (s : CPU) (x : Fp) (k : Nat) (h : Ready s x (k+1)) (small : k+1 < 2^32) :
    Ready (tick s) (once x) k ∧ (tick s).c = 1 ∧
      (tick s).r 0 = s.r 0 ∧ (tick s).r 1 = s.r 1 := by
  obtain ⟨a,b,c,d,e⟩ := GuardOps.preserved arm s
  refine counted s (GuardOps.execute arm s) x k h small ?_ a b c d e
  have bound : StrictField.Tight (view s) := by rw [h.limbs];exact x.tight
  exact (GuardOps.correct s h.nineteen h.double bound).trans
    ((congrArg StrictField.sq h.limbs).trans (raw_eq x).symm)

structure Done (s t : CPU) (x : Fp) : Prop where
  limbs : view t = x.raw
  count : t.r 2 = 0
  carry : t.c = 1
  dst : t.r 0 = s.r 0
  src : t.r 1 = s.r 1

/-- The first terminating fuel is the initial value in X2. One
iteration is consumed at each visit to word 6. -/
theorem exactCount (s : CPU) (x : Fp) (k : Nat)
    (h : Ready s x (k+1)) (small : k+1 < 2^32) :
    ∃ t, (∀ fuel, loop s fuel = if k+1 ≤ fuel then some t else none) ∧
      Done s t (run x (k+1)) := by
  induction k generalizing s x with
  | zero =>
    obtain ⟨u,c,a,b⟩ := step s x 0 h small
    refine ⟨tick s,?_,u.limbs,u.count,c,a,b⟩
    intro fuel
    cases fuel with
    | zero => rfl
    | succ f => rw [loop,u.count];simp
  | succ k ih =>
    obtain ⟨u,_,a,b⟩ := step s x (k+1) h small
    obtain ⟨t,halt,out⟩ := ih (tick s) (once x) u (by omega)
    rw [advance] at out
    refine ⟨t,?_,out.limbs,out.count,out.carry,out.dst.trans a,out.src.trans b⟩
    intro fuel
    cases fuel with
    | zero => rfl
    | succ f => rw [loop,u.count];simp [halt]


structure ReturnState where
  regs : CPU
  temp : Limbs
  result : Limbs

/-- Stores 89–91 update the temporary. Word 92 copies limb four
from X10, while words 93–94 copy the first four limbs via Q0:Q1.
The saved pair is restored at word 95. -/
def leave (s t : CPU) : ReturnState :=
  let tmp := view t
  let q0 := (tmp.a,tmp.b)
  let q1 := (tmp.c,tmp.d)
  let out := Limbs.mk q0.1 q0.2 q1.1 q1.2 (t.r 10)
  ⟨put (put t 20 (s.r 20)) 19 (s.r 19),tmp,out⟩

def machine (s : CPU) (x : Fp) (fuel : Nat) : Option ReturnState :=
  (loop (enter s x.raw) fuel).map (leave s)

structure Returned (s : CPU) (out : ReturnState) (y : Fp) : Prop where
  temp : out.temp = y.raw
  result : out.result = y.raw
  x0 : out.regs.r 0 = s.r 0
  x1 : out.regs.r 1 = s.r 1
  x2 : out.regs.r 2 = 0
  x19 : out.regs.r 19 = s.r 19
  x20 : out.regs.r 20 = s.r 20
  carry : out.regs.c = 1

private theorem returned (s t : CPU) (x y : Fp) (d : Done (enter s x.raw) t y) :
    Returned s (leave s t) y :=
  ⟨d.limbs,d.limbs,d.dst,d.src,d.count,rfl,rfl,d.carry⟩

theorem executed (s : CPU) (x : Fp) (n : Nat) (count : s.r 2 = n)
    (positive : 0 < n) (bound : n < 2^32) :
    ∃ out, (∀ fuel, machine s x fuel = if n ≤ fuel then some out else none) ∧
      Returned s out (FiatPoint.sqN x n) := by
  cases n with
  | zero => cases positive
  | succ k =>
    have init : Ready (enter s x.raw) x (k+1) := ⟨rfl,count,rfl,rfl⟩
    obtain ⟨t,halt,d⟩ := exactCount _ _ k init bound
    rw [correct] at d
    refine ⟨leave s t,?_,returned s t x _ d⟩
    intro fuel
    rw [machine,halt]
    split <;> rfl

structure Checked : Prop where
  linked : Linked
  step : ∀ x : Fp, once x = FiatPoint.sq x
  zero : ∀ x, run x 0 = x
  field : ∀ x n, run x n = FiatPoint.sqN x n
  native : ∀ s x n, s.r 2 = n → 0 < n → n < 2^32 →
    ∃ out, (∀ fuel, machine s x fuel = if n ≤ fuel then some out else none) ∧
      Returned s out (FiatPoint.sqN x n)

theorem checked : Checked := ⟨sites,once_eq,fun _ => rfl,correct,executed⟩

end Fastpq.Security.GuardSquare
