import FastpqDeployDalekSquareHelper
import FastpqDeployDalekGraph
import FastpqDeployDalekReturn

/-! Read the loop count and follow the BL at all eight powLast call
sites. The data-dependent premises concern the input limbs and storage.
The caller does not have to supply the iteration count in W1. -/
namespace Fastpq.Security.DeployDalekCount
open DeployDalekMachine (State half size)
open DeployDalekDecode (decode reg)
open DeployDalekCalls (next leaves fields preserved squares)
open DeployDalekGraph (Fn code entry counts)
open DeployDalekSquareHelper (Bounds Read Result)
open DeployDalekReturn (sized other changed)
open StrictField (Limbs Loose)
set_option maxRecDepth 35000
set_option maxHeartbeats 3000000

def pc (f : Fn) (i : Nat) := entry f + 4*i
def word (f : Fn) (i : Nat) := (code f)[i]!
def caller (f : Fn) := if f = .pow then leaves else fields
def imm (w : Nat) := ((w >>> 5)%65536) <<< (16*((w >>> 21)%4))

def mov (w : Nat) := match decode w with | .literal => true | _ => false
def bl (w : Nat) := match decode w with | .bl => true | _ => false

def site (f : Fn) (i n : Nat) :=
  let a := word f (i-1)
  let b := word f i
  0 < i && i < (code f).length && (f = .pow ∨ f = .sqrtRatio) &&
    mov a && reg a 0 == 1 && imm a == n && 0 < n && n ≤ 100 &&
    bl b && b >>> 26 == 37 && GuardControl.target (pc f i) b == entry .powLast

theorem sites : counts.all (fun (f,i,n) => site f i n) = true := by decide +kernel

def frame (f : Fn) (i n : Nat) (s : State) :=
  (s.base 1 n).base 30 (pc f i+4)

def run (f : Fn) (i : Nat) (s : State) :=
  let t := next (caller f) (pc f (i-1)) (word f (i-1)) s
  next (caller f) (pc f i) (word f i) t

theorem loaded (s : State) (f : Fn) (p w n : Nat)
    (move : mov w = true) (d : reg w 0 = 1) (eq : imm w = n) :
    next (caller f) p w s = s.base 1 n := by
  have k : decode w = .literal := by unfold mov at move;cases h : decode w <;> simp [h] at move ⊢
  simp only [next,k,DeployDalekMachine.op,d,← eq,imm,State.put,Nat.reduceEqDiff,↓reduceIte]

theorem linked (s : State) (f : Fn) (p w : Nat)
    (link : bl w = true) (mode : w >>> 26 = 37) (to : GuardControl.target p w = entry .powLast) :
    let t := s.base 30 (p+4)
    next (caller f) p w s = (squares t).check (preserved t (squares t)) := by
  have k : decode w = .bl := by unfold bl at link;cases h : decode w <;> simp [h] at link ⊢
  simp only [next,k,DeployDalekCalls.invoke,mode,beq_self_eq_true,↓reduceIte,to]
  unfold caller
  split <;> rfl

variable {f : Fn} {i n : Nat}

theorem issued (h : (f,i,n) ∈ counts) (s : State) :
    let t := frame f i n s
    0 < n ∧ n ≤ 100 ∧ run f i s = (squares t).check (preserved t (squares t)) := by
  have test := List.all_eq_true.mp sites (f,i,n) h
  simp only [site,Bool.and_eq_true,decide_eq_true_eq,beq_iff_eq] at test
  obtain ⟨⟨⟨⟨⟨⟨⟨⟨_,move⟩,d⟩,eq⟩,pos⟩,small⟩,link⟩,mode⟩,dst⟩ := test
  refine ⟨pos,small,?_⟩
  unfold run
  rw [loaded _ _ _ _ _ move d eq]
  exact linked _ _ _ _ link mode dst

theorem unchanged (s : State) (j : Nat) (one : 1 ≠ j) (lr : 30 ≠ j) :
    (frame f i n s).raw j = s.raw j := by
  rw [frame,other _ _ _ _ lr,other _ _ _ _ one]

theorem setup (s : State) (b : Bounds s) (small : n ≤ 100) :
    Bounds (frame f i n s) ∧ (frame f i n s).x 1%half = n := by
  have sp : (frame f i n s).sp = s.sp := unchanged _ 31 (by decide) (by decide)
  have x (j : Nat) (h : 1 ≠ j) (l : 30 ≠ j) : (frame f i n s).x j = s.x j := by
    simp only [State.x,unchanged s j h l]
  constructor
  · have width : (frame f i n s).g.size = 32 := by rw [frame,sized,sized,b.width]
    refine ⟨width,?_,?_,?_,?_,?_,?_,?_,?_,?_,?_⟩ <;>
      simp only [sp,x 0 (by decide) (by decide),x 8 (by decide) (by decide),
        x 19 (by decide) (by decide),x 20 (by decide) (by decide)] <;>
      first | exact b.stack | exact b.sp | exact b.room | exact b.src | exact b.dst |
        exact b.space | exact b.input | exact b.output | exact b.x19 | exact b.x20
  · change (frame f i n s).raw 1%half = n
    rw [frame,other _ _ _ _ (by decide),changed _ _ _ (by rw [b.width];decide)]
    rw [Nat.mod_eq_of_lt (show n < size by unfold size;omega),Nat.mod_eq_of_lt (show n < half by unfold half;omega)]

theorem safe {s t : State} {x : Limbs} (r : Result s x n t) (align : s.sp%16 = 0) :
    preserved s t = true := by
  simp only [preserved,r.sp,align,Bool.and_eq_true,beq_iff_eq,List.all_eq_true]
  refine ⟨⟨trivial,trivial⟩,?_⟩
  intro j hj
  have := List.mem_range.mp hj
  simp only [State.x,r.kept (18+j) (by omega) (by omega)]

theorem executed (h : (f,i,n) ∈ counts) (s : State) (x : Limbs) (b : Bounds s)
    (align : s.sp%16 = 0) (arg : Read s.mem (s.x 0) x) (loose : Loose x) :
    let t := frame f i n s
    DeployDalekLoop.Trace (DeployDalekLoop.start t) n (DeployDalekLoop.finish t) ∧
    Result t x n (run f i s) ∧ (run f i s).ok = s.ok := by
  obtain ⟨pos,small,e⟩ := issued h s
  obtain ⟨bound,count⟩ := setup (f:=f) (i:=i) s b small
  have read : Read (frame f i n s).mem ((frame f i n s).x 0) x := by
    change Read s.mem ((frame f i n s).raw 0) x
    rw [unchanged _ _ (by decide) (by decide)]
    exact arg
  have r := DeployDalekSquareHelper.helper _ x n bound read loose count pos
  have sp : (frame f i n s).sp = s.sp := unchanged _ 31 (by decide) (by decide)
  have p := safe r (by rw [sp];exact align)
  have id (u : State) : u.check true = u := by simp [State.check]
  rw [e,p,id]
  refine ⟨(DeployDalekSquareHelper.loop _ _ _ bound read loose count pos).1,r,?_⟩
  rw [r.ok]
  simp only [small,decide_true,Bool.and_true]
  rfl

#print axioms sites
#print axioms issued
#print axioms setup
#print axioms executed
end Fastpq.Security.DeployDalekCount
