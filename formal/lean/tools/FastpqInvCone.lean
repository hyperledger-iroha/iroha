import FastpqInvSteps

/-! A certificate for half-delta divsteps. Start at doubled delta one.
After r halvings, a swap and r non-swaps, the counter returns to one.
The maximum of the forms a*f+b*g after this block is at most
(463/625)^(2r+1) times its initial value. Both signs occur.

The block equations are g = 2^r*f' and 2^(r+1)*g' = k*f'−f for
1 ≤ k < 2^(r+1). Multiplying a*f'+b*g' by 16·2^r gives
−8*b*f + (16*a + c*b)*g with c = 8*k/2^r. The endpoint values
of c are integral through r = 3. Starting at r = 4 the larger
interval [0,16] works for every remaining block length. -/
namespace Fastpq.Security.InvCone
set_option maxRecDepth 8192
set_option maxHeartbeats 1800000

abbrev V := Int × Int

/-- The candidate rows came from iterating the convex hull of the
signed unit vectors and their normalized images, rounding the resulting
vertices to millionths. The integer tests below check each inclusion
directly, independently of how the candidate was found. -/
def rows : List V := [
  (-1051499,423017), (-1000000,0), (-857575,-452003), (-766434,-638695),
  (-698490,-756697), (-521769,-926649), (-260238,-1163635), (0,-1350074),
  (392922,-1532397), (465517,-1557690), (570070,-1497085), (715863,-1393989),
  (830559,-1245839), (942723,-930637), (958284,-864658), (1034425,-503950),
  (1051499,-423017), (1000000,0), (857575,452003), (766434,638695),
  (698490,756697), (521769,926649), (260238,1163635), (0,1350074),
  (-392922,1532397), (-465517,1557690), (-570070,1497085), (-715863,1393989),
  (-830559,1245839), (-942723,930637), (-958284,864658), (-1034425,503950)]

def edges := rows.zip (rows.drop 1 ++ rows.take 1)
def det (p q : V) := p.1*q.2 - p.2*q.1
def dot (p : V) (f g : Int) := p.1*f + p.2*g

def check (w : V) (d : Int) (edge : V × V) :=
  let u := edge.1
  let v := edge.2
  let a := det w v
  let b := det u w
  decide (0 < det u v ∧ 0 ≤ a ∧ 0 ≤ b ∧ a+b ≤ d * det u v)

def q (r : Nat) : Int := 625^(2*r+1)
def divisor (r : Nat) : Int := 16*2^r*463^(2*r+1)
def image (r : Nat) (c : Int) (w : V) : V :=
  (q r * (-8*w.2), q r * (16*w.1 + c*w.2))
def low (r : Nat) : Int := match r with
  | 0 => 8
  | 1 => 4
  | 2 => 2
  | 3 => 1
  | _ => 0

def checkedAt (r : Nat) : Bool :=
  rows.all fun w =>
    edges.any (check (image r (low r) w) (divisor r)) &&
    edges.any (check (image r (16-low r) w) (divisor r))

theorem verified : ∀ r : Fin 5, checkedAt r.val = true := by
  decide +kernel

def Hull (f g B : Int) := ∀ w ∈ rows, dot w f g ≤ B

/-- Cramer's rule gives nonnegative coefficients on two previously
bounded forms. Their sum is bounded by d after cancellation. -/
theorem covered {f g B : Int} (hb : 0 ≤ B) (h : Hull f g B)
    (w : V) (d : Int) (ok : edges.any (check w d) = true) : dot w f g ≤ d*B := by
  obtain ⟨⟨u,v⟩,uv,test⟩ := List.any_eq_true.mp ok
  obtain ⟨hu,hv⟩ := List.of_mem_zip uv
  have hv' := (List.mem_append.mp hv).elim List.mem_of_mem_drop List.mem_of_mem_take
  unfold check at test
  obtain ⟨positive,lo,hi,sum⟩ := of_decide_eq_true test
  have eq : det u v * dot w f g =
      det w v * dot u f g + det u w * dot v f g := by
    unfold det dot
    grind
  apply Int.le_of_mul_le_mul_left _ positive
  calc
    _ = _ := eq
    _ ≤ det w v * B + det u w * B := Int.add_le_add
      (Int.mul_le_mul_of_nonneg_left (h u hu) lo) (Int.mul_le_mul_of_nonneg_left (h v hv') hi)
    _ = (det w v + det u w)*B := (Int.add_mul ..).symm
    _ ≤ d * det u v * B := Int.mul_le_mul_of_nonneg_right sum hb
    _ = det u v * (d * B) := by rw [Int.mul_comm d,Int.mul_assoc]

def linear (w : V) (c f g : Int) := (-8*w.2)*f + (16*w.1+c*w.2)*g

private theorem base {f g B : Int} (hb : 0 ≤ B) (h : Hull f g B)
    (r : Nat) (hr : r ≤ 4) (w : V) (hw : w ∈ rows) (c : Int)
    (hc : c = low r ∨ c = 16-low r) : q r * linear w c f g ≤ divisor r * B := by
  have ok := Bool.and_eq_true _ _ |>.mp (List.all_eq_true.mp (verified ⟨r,by omega⟩) w hw)
  have tested : edges.any (check (image r c w) (divisor r)) = true := by
    rcases hc with rfl|rfl
    · exact ok.1
    · exact ok.2
  have eq : q r * linear w c f g = dot (image r c w) f g := by
    simp only [linear,image,dot]
    grind
  rw [eq]
  exact covered hb h _ _ tested

private theorem large (r : Nat) (hr : 4 ≤ r) : low r = 0 := by
  unfold low
  split <;> first | rfl | omega

/-- For r≥4 the interval has already widened to its limiting endpoints.
Increasing r multiplies the numerator by 625² and the denominator by
2·463². The latter grows strictly faster. -/
theorem endpoint {f g B : Int} (hb : 0 ≤ B) (h : Hull f g B)
    (r : Nat) (w : V) (hw : w ∈ rows) (c : Int)
    (hc : c = low r ∨ c = 16-low r) : q r * linear w c f g ≤ divisor r * B := by
  induction r with
  | zero => exact base hb h 0 (by decide) w hw c hc
  | succ r ih =>
    by_cases small : r+1 ≤ 4
    · exact base hb h _ small w hw c hc
    have same : low (r+1) = low r := by rw [large _ (by omega),large _ (by omega)]
    rw [same] at hc
    have step : 2*(r+1)+1 = 2*r+1+2 := by omega
    have eq : q (r+1) = 625^2*q r := by
      unfold q
      rw [step,Int.pow_add,Int.mul_comm]
    have deq : divisor (r+1) = (2*463^2)*divisor r := by
      unfold divisor
      rw [step,Int.pow_add,Int.pow_succ 2]
      grind
    have pos : 0 ≤ divisor r := Int.mul_nonneg
      (Int.mul_nonneg (by decide) (Int.pow_nonneg (by decide))) (Int.pow_nonneg (by decide))
    rw [eq,deq,Int.mul_assoc,Int.mul_assoc]
    exact Int.le_trans (Int.mul_le_mul_of_nonneg_left (ih hc) (by decide))
      (Int.mul_le_mul_of_nonneg_right (by decide) (Int.mul_nonneg pos hb))

private theorem interval (r : Nat) (k : Int) (lk : 1 ≤ k) (hk : k ≤ 2*2^r - 1) :
    low r * (2:Int)^r ≤ 8*k ∧ 8*k ≤ (16-low r)*2^r := by
  by_cases big : 4 ≤ r
  · rw [large r big]
    omega
  have : r = 0 ∨ r = 1 ∨ r = 2 ∨ r = 3 := by omega
  rcases this with rfl|rfl|rfl|rfl <;> simp only [low] <;> omega

/-- A single choice of endpoint bounds the image of a form, determined
by the sign of its second coefficient times the new first coordinate. -/
private theorem project (w : V) (r : Nat) (k a f g : Int)
    (lk : 1 ≤ k) (hk : k ≤ 2*2^r - 1) (eq : 2*2^r*g = k*a - f) :
    ∃ c, (c = low r ∨ c = 16-low r) ∧
      16*2^r * dot w a g ≤ linear w c f (2^r*a) := by
  obtain ⟨lo,hi⟩ := interval r k lk hk
  have diff (c : Int) : 16*2^r * dot w a g - linear w c f (2^r*a) =
      (8*k-c*2^r)*(w.2*a) := by
    have e := congrArg (fun z : Int => 8*w.2*z) eq
    unfold dot linear
    grind
  by_cases pos : 0 ≤ w.2*a
  · refine ⟨16-low r,Or.inr rfl,?_⟩
    have b := Int.mul_le_mul_of_nonneg_right hi pos
    have d := diff (16-low r)
    rw [Int.sub_mul] at d
    omega
  · refine ⟨low r,Or.inl rfl,?_⟩
    have b := Int.mul_le_mul_of_nonpos_right lo (by omega : w.2*a ≤ 0)
    have d := diff (low r)
    rw [Int.sub_mul] at d
    omega

theorem contract {f B : Int} (hb : 0 ≤ B) (r : Nat) (k a g : Int)
    (h : Hull f (2^r*a) B) (lk : 1 ≤ k) (hk : k ≤ 2*2^r - 1)
    (eq : 2*2^r*g = k*a - f) (w : V) (hw : w ∈ rows) :
    q r * dot w a g ≤ 463^(2*r+1)*B := by
  obtain ⟨c,hc,m⟩ := project w r k a f g lk hk eq
  have b := Int.le_trans (Int.mul_le_mul_of_nonneg_left m
    (show 0 ≤ q r from Int.pow_nonneg (by decide))) (endpoint hb h r w hw c hc)
  apply Int.le_of_mul_le_mul_left _ (show 0 < 16*(2:Int)^r from
    Int.mul_pos (by decide) (Int.pow_pos (by decide)))
  rw [Int.mul_left_comm (16*2^r),← Int.mul_assoc (16*2^r) (463^(2*r+1))]
  exact b

end Fastpq.Security.InvCone
