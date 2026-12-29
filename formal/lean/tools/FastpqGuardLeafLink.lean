import FastpqGuardLeafFrame
import FastpqGuardProduct
import FastpqGuardSquare

/-! Connect the pinned product and repeated-square register programs
to the byte-addressed leaf frame. X19 and X20 are restored by LDP.
X21 through X30, including the live link, survive every arithmetic
instruction and every trip around the square loop. -/
namespace Fastpq.Security.GuardLeafLink
open GuardSave (Bank)
open GuardRound (ALU arm)
open StrictField (Fp Limbs)
open GuardOps (CPU)
open GuardLeafFrame (reload)
set_option maxRecDepth 32768
set_option maxHeartbeats 130000

/-- Destination of a register arithmetic instruction, including the
flag-setting form of addition. -/
def dst : GuardOps.Op → Nat
  | .mul d .. | .umulh d .. | .lsl d .. | .adds d .. | .adc d ..
  | .cinc d .. | .extr d .. | .mask d .. | .madd d .. | .shifted d .. => d

def low : GuardMulOps.Op → Bool
  | .ldp a b .. => a < 21 && b < 21
  | .ldr d .. | .mov d .. => d < 21
  | .alu op => dst op < 21
  | .save | .restore | .stp .. | .str .. | .ret => true

def code : List GuardMulOps.Op := (GuardMulOps.code.drop 1).take 127

theorem split_product : GuardMulOps.code = (.save :: code) ++ [.restore,.ret] := by rfl

theorem targets :
    GuardMulOps.code.all low = true ∧
    GuardOps.body.all (fun op => dst op < 21) = true := by decide +kernel

private theorem put (s : CPU) (d x i : Nat) (hi : 21 ≤ i) (h : d < 21) :
    (GuardOps.put s d x).r i = s.r i := by
  simp [GuardOps.put,show i ≠ d by omega]

theorem alu (u : ALU) (s : CPU) (op : GuardOps.Op) (h : dst op < 21)
    (i : Nat) (hi : 21 ≤ i) : (GuardOps.step u s op).r i = s.r i := by
  cases op <;> simp only [dst] at h <;>
    simp (disch := omega) only [GuardOps.step,put]

theorem arithmetic (u : ALU) (s : CPU) (ops : List GuardOps.Op)
    (safe : ∀ op ∈ ops, dst op < 21) (i : Nat) (hi : 21 ≤ i) :
    (ops.foldl (GuardOps.step u) s).r i = s.r i := by
  induction ops generalizing s with
  | nil => rfl
  | cons op rest ih =>
    rw [List.foldl_cons,ih _ (fun o h => safe o (List.mem_cons_of_mem _ h)),
      alu u s op (safe _ (List.mem_cons_self ..)) i hi]

theorem multiply (u : ALU) (s : GuardMulOps.CPU) (x y : Limbs) (op : GuardMulOps.Op)
    (h : low op = true) (i : Nat) (hi : 21 ≤ i) :
    (GuardMulOps.step u x y s op).cpu.r i = s.cpu.r i := by
  cases op with
  | alu op =>
    exact alu u s.cpu op (of_decide_eq_true h) i hi
  | ldp a b src off =>
    simp only [low,Bool.and_eq_true,decide_eq_true_eq] at h
    simp (disch := omega) only [GuardMulOps.step,put]
  | ldr d src off | mov d src =>
    simp only [low,decide_eq_true_eq] at h
    simp (disch := omega) only [GuardMulOps.step,put]
  | restore => simp (disch := omega) only [GuardMulOps.step,put]
  | save | ret | stp | str => rfl

theorem multiply_steps (u : ALU) (s : GuardMulOps.CPU) (x y : Limbs)
    (ops : List GuardMulOps.Op) (safe : ∀ op ∈ ops, low op = true)
    (i : Nat) (hi : 21 ≤ i) :
    (ops.foldl (GuardMulOps.step u x y) s).cpu.r i = s.cpu.r i := by
  induction ops generalizing s with
  | nil => rfl
  | cons op rest ih =>
    rw [List.foldl_cons,ih _ (fun o h => safe o (List.mem_cons_of_mem _ h)),
      multiply u s x y op (safe _ (List.mem_cons_self ..)) i hi]

/-- Every prefix of the product, including loads and result stores,
preserves each register from X21 through LR. -/
theorem product_prefix (u : ALU) (s : GuardMulOps.CPU) (x y : Limbs)
    (n i : Nat) (hi : 21 ≤ i) :
    ((GuardMulOps.code.take n).foldl (GuardMulOps.step u x y) s).cpu.r i = s.cpu.r i := by
  refine multiply_steps u s x y _ ?_ i hi
  exact fun op h => List.all_eq_true.mp targets.1 op (List.mem_of_mem_take h)

theorem square_prefix (u : ALU) (s : CPU) (n i : Nat) (hi : 21 ≤ i) :
    ((GuardOps.body.take n).foldl (GuardOps.step u) s).r i = s.r i := by
  refine arithmetic u s _ ?_ i hi
  exact fun op h => of_decide_eq_true (List.all_eq_true.mp targets.2 op (List.mem_of_mem_take h))

/-- Loads into X11, X12, X14, X13 and X10, and constants in W8 and W9. -/
theorem square_loads (s : CPU) (x : Limbs) (i : Nat) (hi : 21 ≤ i) :
    (GuardSquare.enter s x).r i = s.r i := by
  simp (disch := omega) only [GuardSquare.enter,put]

theorem square_tick (s : CPU) (i : Nat) (hi : 21 ≤ i) :
    (GuardSquare.tick s).r i = s.r i := by
  simp (disch := omega) only [GuardSquare.tick,GuardSquare.decrement,put]
  exact arithmetic arm s GuardOps.body
    (fun op h => of_decide_eq_true (List.all_eq_true.mp targets.2 op h)) i hi

theorem square_loop (s t : CPU) (fuel : Nat) (done : GuardSquare.loop s fuel = some t)
    (i : Nat) (hi : 21 ≤ i) : t.r i = s.r i := by
  induction fuel generalizing s with
  | zero => simp [GuardSquare.loop] at done
  | succ n ih =>
    rw [GuardSquare.loop] at done
    split at done
    · rw [← Option.some.inj done]
      exact square_tick s i hi
    · exact (ih _ done).trans (square_tick s i hi)

theorem square_stores (s t : CPU) (i : Nat) (hi : 21 ≤ i) :
    (GuardSquare.leave s t).regs.r i = t.r i := by
  simp (disch := omega) only [GuardSquare.leave,put]

theorem square_machine (s : CPU) (x : Fp) (fuel : Nat) (out : GuardSquare.ReturnState)
    (done : GuardSquare.machine s x fuel = some out) (i : Nat) (hi : 21 ≤ i) :
    out.regs.r i = s.r i := by
  rw [GuardSquare.machine] at done
  cases h : GuardSquare.loop (GuardSquare.enter s x.raw) fuel with
  | none => simp [h] at done
  | some t =>
    rw [h,Option.map_some] at done
    rw [← Option.some.inj done,square_stores _ _ i hi,square_loop _ _ fuel h i hi,
      square_loads _ _ i hi]

/-- Lift all caller registers, including LR, into the arithmetic CPU.
Both programs set the carry before using it. -/
def start (r : Bank) : CPU := ⟨fun i => (r i).toNat,0⟩
def project (s : CPU) : Bank := fun i => (s.r i).toUInt64

theorem project_start (r : Bank) : project (start r) = r := by
  funext i
  simp [project,start]

def input (r : Bank) : GuardMulOps.CPU := ⟨start r,fun _ => 0,0,0⟩

/-- Stop at word 128, before restoring X20 and X19. The save operation
in this projection records the pair for the comparison with the full
product register program. -/
def productState (r : Bank) (x y : Fp) :=
  (.save :: code).foldl (GuardMulOps.step arm x.raw y.raw) (input r)

def productLast (r : Bank) (x y : Fp) := project (productState r x y).cpu

theorem product_preserved (r : Bank) (x y : Fp) (i : Nat) (hi : 21 ≤ i) :
    productLast r x y i = r i := by
  have pre : GuardMulOps.code.take 128 = (.save :: code) := by rfl
  have eq := product_prefix arm (input r) x.raw y.raw 128 i hi
  rw [pre] at eq
  exact (congrArg Nat.toUInt64 eq).trans (congrFun (project_start r) i)

theorem product_lr (r : Bank) (x y : Fp) : productLast r x y 30 = r 30 :=
  product_preserved r x y _ (by decide)

theorem product_full (r : Bank) (x y : Fp) :
    GuardMulOps.execute arm x.raw y.raw (input r) =
      GuardMulOps.step arm x.raw y.raw (productState r x y) .restore := by
  rw [GuardMulOps.execute,split_product,List.foldl_append]
  rfl

theorem product_result (r : Bank) (x y : Fp) :
    GuardMulOps.output (productState r x y) = (GuardProduct.run x y).raw := by
  have eq := GuardProduct.projected x.raw y.raw (StrictField.relax x.tight)
    (StrictField.relax y.tight) (input r)
  rw [product_full] at eq
  exact eq.trans (GuardProduct.projected x.raw y.raw (StrictField.relax x.tight)
    (StrictField.relax y.tight) GuardProduct.initial).symm

private theorem reloaded (r : Bank) (t : CPU) :
    project (GuardOps.put (GuardOps.put t 20 ((r 20).toNat)) 19 ((r 19).toNat)) =
      reload (project t) r := by
  funext i
  by_cases a : i = 19
  · subst i; simp [project,GuardOps.put,GuardLeafFrame.reload,GuardSave.set]
  by_cases b : i = 20
  · subst i; simp [project,GuardOps.put,GuardLeafFrame.reload,GuardSave.set]
  simp [project,GuardOps.put,GuardLeafFrame.reload,GuardSave.set,a,b]

theorem product_registers (r : Bank) (x y : Fp) :
    project (GuardMulOps.execute arm x.raw y.raw (input r)).cpu =
      reload (productLast r x y) r := by
  have pair : (productState r x y).saved = ((r 20).toNat,(r 19).toNat) := by rfl
  rw [product_full,GuardMulOps.step,pair]
  exact reloaded r _

/-- The root calls square_n with count one. Word 87 decrements X2,
and the branch falls through to the stores at 89–94. Those stores and
the Q0:Q1 load leave all integer registers as they were at word 88. -/
def squareState (r : Bank) (x : Fp) :=
  GuardSquare.tick (GuardSquare.enter (start r) x.raw)

def squareLast (r : Bank) (x : Fp) := project (squareState r x)

theorem square_preserved (r : Bank) (x : Fp) (i : Nat) (hi : 21 ≤ i) :
    squareLast r x i = r i := by
  have eq := (square_tick (GuardSquare.enter (start r) x.raw) i hi).trans
    (square_loads _ _ i hi)
  exact (congrArg Nat.toUInt64 eq).trans (congrFun (project_start r) i)

theorem square_lr (r : Bank) (x : Fp) : squareLast r x 30 = r 30 :=
  square_preserved r x _ (by decide)

private theorem view_dec (s : CPU) :
    GuardOps.view (GuardSquare.decrement s) = GuardOps.view s := by rfl

private theorem view_enter (s : CPU) (x : Limbs) :
    GuardOps.view (GuardSquare.enter s x) = x := by rfl

private theorem first_square (x : Fp) : GuardSquare.raw x = (GuardSquare.run x 1).raw := by rfl

theorem square_result (r : Bank) (x : Fp) :
    GuardOps.view (squareState r x) = (GuardSquare.run x 1).raw := by
  let s := GuardSquare.enter (start r) x.raw
  have data : GuardOps.view s = x.raw := view_enter _ _
  have valid : StrictField.Tight (GuardOps.view s) := by rw [data];exact x.tight
  have eq := GuardOps.correct s rfl rfl valid
  rw [data] at eq
  exact (view_dec (GuardOps.execute arm s)).trans
    (eq.trans ((GuardSquare.raw_eq x).symm.trans (first_square x)))

theorem square_full (r : Bank) (x : Fp) (count : r 2 = 1) :
    GuardSquare.machine (start r) x 1 =
      some (GuardSquare.leave (start r) (squareState r x)) := by
  have ready : GuardSquare.Ready (GuardSquare.enter (start r) x.raw) x (0+1) := by
    refine ⟨rfl,?_,rfl,rfl⟩
    change (r 2).toNat = 1
    rw [count];rfl
  have zero := (GuardSquare.step _ x 0 ready (by decide)).1.count
  rw [GuardSquare.machine,GuardSquare.loop]
  simp only [zero,↓reduceIte,Option.map_some]
  rfl

theorem square_registers (r : Bank) (x : Fp) :
    project (GuardSquare.leave (start r) (squareState r x)).regs =
      reload (squareLast r x) r :=
  reloaded r _

theorem square_outputs (r : Bank) (x : Fp) :
    let out := GuardSquare.leave (start r) (squareState r x)
    out.temp = (GuardSquare.run x 1).raw ∧ out.result = (GuardSquare.run x 1).raw :=
  ⟨square_result r x,square_result r x⟩

/-- The product's projected register file supplies RET's address.
Only the bytes of the X20/X19 pair must survive the data stores. -/
theorem product_resumed (s m : WideStack.Stack) (sp slide : Nat) (r : Bank) (x y : Fp)
    (room : 16 ≤ sp)
    (intact : ∀ i, sp-16 ≤ i → i < sp → m i = GuardLeafFrame.save s sp r i) :
    GuardLeafFrame.Returned .product m sp slide r (productLast r x y) :=
  GuardLeafFrame.resumed .product s m sp slide r _ room (product_lr r x y) intact

theorem square_resumed (s m : WideStack.Stack) (sp slide : Nat) (r : Bank) (x : Fp)
    (room : 16 ≤ sp) (count : r 2 = 1)
    (intact : ∀ i, sp-16 ≤ i → i < sp → m i = GuardLeafFrame.save s sp r i) :
    GuardSquare.machine (start r) x 1 = some (GuardSquare.leave (start r) (squareState r x)) ∧
    GuardLeafFrame.Returned .squareN m sp slide r (squareLast r x) :=
  ⟨square_full r x count,
   GuardLeafFrame.resumed .squareN s m sp slide r _ room (square_lr r x) intact⟩

structure Checked : Prop where
  frame : GuardLeafFrame.Checked
  mulCode : GuardMulOps.Linked
  sqCode : GuardSquare.Linked
  productPrefix : ∀ u s x y n i, 21 ≤ i →
    ((GuardMulOps.code.take n).foldl (GuardMulOps.step u x y) s).cpu.r i = s.cpu.r i
  squarePrefix : ∀ u s n i, 21 ≤ i →
    ((GuardOps.body.take n).foldl (GuardOps.step u) s).r i = s.r i
  loop : ∀ s t fuel, GuardSquare.loop s fuel = some t → ∀ i, 21 ≤ i → t.r i = s.r i
  squareRun : ∀ s x fuel out, GuardSquare.machine s x fuel = some out →
    ∀ i, 21 ≤ i → out.regs.r i = s.r i
  productBank : ∀ r x y i, 21 ≤ i → productLast r x y i = r i
  squareBank : ∀ r x i, 21 ≤ i → squareLast r x i = r i
  productValue : ∀ r x y, GuardMulOps.output (productState r x y) = (GuardProduct.run x y).raw
  squareValue : ∀ r x, GuardOps.view (squareState r x) = (GuardSquare.run x 1).raw
  productReload : ∀ r x y,
    project (GuardMulOps.execute arm x.raw y.raw (input r)).cpu = reload (productLast r x y) r
  squareReload : ∀ r x,
    project (GuardSquare.leave (start r) (squareState r x)).regs = reload (squareLast r x) r
  productExit : ∀ s m sp slide r x y, 16 ≤ sp →
    (∀ i, sp-16 ≤ i → i < sp → m i = GuardLeafFrame.save s sp r i) →
    GuardLeafFrame.Returned .product m sp slide r (productLast r x y)
  squareExit : ∀ s m sp slide (r : Bank) x, 16 ≤ sp → r 2 = 1 →
    (∀ i, sp-16 ≤ i → i < sp → m i = GuardLeafFrame.save s sp r i) →
    GuardSquare.machine (start r) x 1 = some (GuardSquare.leave (start r) (squareState r x)) ∧
    GuardLeafFrame.Returned .squareN m sp slide r (squareLast r x)

theorem checked : Checked :=
  ⟨GuardLeafFrame.checked,GuardMulOps.sites,GuardSquare.sites,product_prefix,square_prefix,
    square_loop,square_machine,product_preserved,square_preserved,product_result,square_result,
    product_registers,square_registers,product_resumed,square_resumed⟩

end Fastpq.Security.GuardLeafLink
