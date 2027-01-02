import Interval

/-!
Homogeneous contractions for the single-point reverse scan.
The low branch of bit i has coefficient z^(2^i), the high branch one.
No denominator or restriction on the field element z is used.
-/
namespace Gap.Homogeneous
open Lean.Grind
open LowRank (h Channel kernel)
variable {K : Type} [Field K]

/-- Low bits vary fastest. Unlike affine interpolation the branch
    weights at an index need not sum to one. -/
def contract (u v : Nat → K) : Nat → (Nat → K) → K
  | 0, x => x 0
  | i+1, x => u i * contract u v i x + v i * contract u v i (fun j => x (2^i+j))

def scale (s : Nat → K) : Nat → K
  | 0 => 1
  | i+1 => s i * scale s i

theorem homogeneous (u v s x : Nat → K) (n : Nat) :
    contract (fun i => s i*u i) (fun i => s i*v i) n x =
      scale s n * contract u v n x := by
  induction n generalizing x with
  | zero => rw [contract,contract,scale]; grind
  | succ i ih => simp only [contract,scale,ih]; grind

theorem affine (b x : Nat → K) (n : Nat) :
    contract (fun i => 1-b i) b n x = mle b n x := by
  induction n generalizing x with
  | zero => rfl
  | succ i ih => rw [contract,mle,ih,ih]

def pow2 (z : K) (i : Nat) := z^(2^i : Nat)
def reverse (z : K) := contract (pow2 z) (fun _ => 1)

theorem square (z : K) (i : Nat) :
    pow2 z 0 = z ∧ pow2 z (i+1) = pow2 z i * pow2 z i := by
  simp only [pow2,Nat.pow_zero,Semiring.pow_one,Nat.mul_two,Semiring.pow_add,true_and]

theorem split (z : K) (i : Nat) (x : Nat → K) :
    reverse z (i+1) x = pow2 z i * reverse z i x +
      reverse z i (fun j => x (2^i+j)) := by
  unfold reverse
  rw [contract]
  grind

theorem reversal (z : K) (n : Nat) (x : Nat → K) :
    reverse z n x = ev (weights x (2^n)) z := by
  change reverse z n x = h x z (2^n)
  induction n generalizing x with
  | zero =>
    rw [Nat.pow_zero,LowRank.step,LowRank.start]
    change x 0 = _
    grind
  | succ i ih =>
    rw [split,ih,ih,Nat.pow_succ,Nat.mul_two,
      LowRank.split_h x (fun j => x (2^i+j)) 1 z (2^i) (2^i) (by intros; grind) _ (by omega)]
    unfold pow2
    grind

private theorem congr_rev (z : K) (n : Nat) (x y : Nat → K)
    (eq : ∀ j, j < 2^n → x j = y j) : reverse z n x = reverse z n y := by
  rw [reversal,reversal,weights,weights,reverse_eval,reverse_eval]
  apply total_congr
  intro j hj
  rw [eq j hj]

theorem linear (z a b : K) (n : Nat) (x y : Nat → K) :
    reverse z n (fun j => a*x j + b*y j) = a*reverse z n x + b*reverse z n y := by
  induction n generalizing x y with
  | zero => rfl
  | succ n ih =>
    rw [split,split,split,ih,ih (fun j => x (2^n+j)) (fun j => y (2^n+j))]
    grind

/-- Geometric kernel for a length m prefix at arbitrary z, including z=t. -/
def geom (z t : K) (m : Nat) := h (fun j => t^j) z m

theorem double (z t : K) (m : Nat) :
    geom z t (m+m) = geom z t m * (z^m+t^m) := by
  unfold geom
  rw [LowRank.split_h _ (fun j => t^j) (t^m) z m m (fun j _ => Semiring.pow_add t m j)
    m (Nat.le_refl m)]
  grind

theorem extend (z t : K) (m : Nat) :
    geom z t (m+1) = geom z t m * z + t^m := by
  unfold geom
  rw [LowRank.step]
  grind

def full (z t : K) : Nat → K
  | 0 => 1
  | i+1 => full z t i * (pow2 z i + pow2 t i)

theorem geometric (z t : K) (n : Nat) : geom z t (2^n) = full z t n := by
  induction n with
  | zero =>
    rw [Nat.pow_zero,extend,full,Semiring.pow_zero]
    unfold geom
    rw [LowRank.start]
    grind
  | succ i ih => rw [Nat.pow_succ,Nat.mul_two,double,ih,full,pow2,pow2]

def prefixValue (z t : K) (n m : Nat) := geom z t m * z^(2^n-m : Nat)

theorem prefixValue_eq (z t : K) (n m : Nat) (hm : m ≤ 2^n) :
    reverse z n (Interval.cut t m) = prefixValue z t n m := by
  rw [reversal,prefixValue,geom,h,weights,weights,reverse_eval,reverse_eval]
  have blocks := total_split (fun i => Interval.cut t m i * z^(2^n-1-i : Nat)) m (2^n-m)
  rw [Nat.add_sub_of_le hm] at blocks
  have suffix : total (fun i => Interval.cut t m (m+i) * z^(2^n-1-(m+i) : Nat)) (2^n-m) = 0 := by
    suffices ∀ d, total (fun i => Interval.cut t m (m+i) * z^(2^n-1-(m+i) : Nat)) d = 0
      from this _
    intro d
    induction d with
    | zero => rfl
    | succ j ih => rw [total,ih,Interval.cut,if_neg (by omega)]; grind
  rw [blocks,suffix]
  have mid : total (fun i => Interval.cut t m i * z^(2^n-1-i : Nat)) m =
      z^(2^n-m : Nat) * total (fun i => t^i * z^(m-1-i)) m := by
    rw [←total_scaled]
    apply total_congr
    intro i hi
    rw [Interval.cut,if_pos hi,show 2^n-1-i = (2^n-m)+(m-1-i) by omega,Semiring.pow_add]
    grind
  rw [mid]
  grind

/-- Bit-ascending prefix recurrence. Its offset is the completed low block
    multiplied by the zero branch coefficient, as in span::prefix. -/
def scan (z t : K) (m : Nat) : Nat → K
  | 0 => 0
  | i+1 =>
    if m.testBit i then scan z t m i * pow2 t i + full z t i * pow2 z i
    else scan z t m i * pow2 z i

private theorem bit (m i : Nat) :
    m % 2^(i+1) = if m.testBit i then 2^i + m % 2^i else m % 2^i := by
  rw [Nat.pow_succ,Nat.testBit_eq_decide_div_mod_eq]
  have h := Nat.mod_add_div (m % (2^i * 2)) (2^i)
  rw [Nat.mod_mod_of_dvd m (Nat.dvd_mul_right _ _),Nat.mod_mul_right_div_self] at h
  have bound := Nat.mod_lt (m / 2^i) (by decide : 0 < 2)
  by_cases e : m / 2^i % 2 = 1
  · rw [e,Nat.mul_one] at h
    simp only [e,decide_true,if_true]
    omega
  · have e' : m / 2^i % 2 = 0 := by omega
    rw [e',Nat.mul_zero,Nat.add_zero] at h
    simp [e,h]

theorem scan_eq (z t : K) (m n : Nat) :
    scan z t m n = prefixValue z t n (m % 2^n) := by
  induction n with
  | zero =>
    rw [scan,prefixValue,Nat.pow_zero,Nat.mod_one,geom,LowRank.start]
    grind
  | succ i ih =>
    rw [scan,bit,ih,prefixValue,prefixValue,←geometric,Nat.pow_succ,Nat.mul_two]
    have lt := Nat.mod_lt m (Nat.pow_pos (n := i) (by decide : 0 < 2))
    split
    · rename_i hit
      rw [Nat.add_sub_add_left]
      have formula : geom z t (2^i+m%2^i) =
          z^(m%2^i : Nat) * geom z t (2^i) + t^(2^i : Nat) * geom z t (m%2^i) :=
        LowRank.split_h _ (fun j => t^j) _ z (2^i) _ (fun j _ => Semiring.pow_add t (2^i) j)
          _ (Nat.le_of_lt lt)
      have ex : z^(m%2^i : Nat)*z^(2^i-m%2^i : Nat) = pow2 z i := by
        rw [←Semiring.pow_add,Nat.add_sub_of_le (Nat.le_of_lt lt),pow2]
      rw [formula]
      unfold pow2 at *
      grind
    · rename_i miss
      rw [show 2^i+2^i-m%2^i = (2^i-m%2^i)+2^i by omega,Semiring.pow_add,pow2]
      grind

theorem endpoint (z t : K) (m n : Nat) (hm : m ≤ 2^n) :
    (if m < 2^n then scan z t m n else full z t n) =
      reverse z n (Interval.cut t m) := by
  rw [prefixValue_eq z t n m hm]
  split
  · rename_i hlt
    rw [scan_eq,Nat.mod_eq_of_lt hlt]
  · have : m = 2^n := by omega
    rw [this,prefixValue,geometric,Nat.sub_self,Semiring.pow_zero]
    grind

private theorem join (x y : Nat → K) (z : K) (m n : Nat)
    (eq : ∀ j, j < n → x (m+j) = y j) :
    h x z (m+n) = z^n*h x z m + h y z n := by
  rw [LowRank.split_h x y 1 z m n (fun j hj => by rw [eq j hj]; grind) n (Nat.le_refl n)]
  grind

private theorem small (x y : Nat → K) (z : K) (n : Nat)
    (eq : ∀ j, j < n → x j = y j) : h x z n = h y z n := by
  unfold h weights
  rw [reverse_eval,reverse_eval]
  apply total_congr
  intro j hj
  rw [eq j hj]

private theorem delta (x y a : Nat → K) (z : K) (m d n : Nat)
    (off : ∀ j, j < m ∨ m+d ≤ j → y j = x j)
    (on : ∀ j, j < d → y (m+j) = a j) :
    h y z (m+d+n) = h x z (m+d+n) +
      z^n * (h a z d - h (fun j => x (m+j)) z d) := by
  rw [join y (fun j => x (m+d+j)) z (m+d) n (fun j _ => off _ (.inr (by omega))),
      join x (fun j => x (m+d+j)) z (m+d) n (fun j _ => rfl),
      join y a z m d on,
      join x (fun j => x (m+j)) z m d (fun j _ => rfl),
      small y x z m (fun j hj => off j (.inl hj))]
  grind

theorem replace (x a : Nat → K) (z : K) :
    reverse z 20 (Panel.put x a) = reverse z 20 x +
      pow2 z 6 * (reverse z 6 a - reverse z 6 (fun j => x (Panel.base+j))) := by
  rw [reversal,reversal,reversal,reversal]
  exact delta x (Panel.put x a) a z Panel.base 64 64
    (Panel.outside x a) (Panel.inside x a)

/-- Compact 8-entry head, 16-entry tail, and 8 pads. The skipped
    24 entries are zero. The head interleaves h[j] and ω*h[j]. -/
def panel (z ω : K) (head tail pads : Nat → K) :=
  (h head (pow2 z 1) 8 * (z+ω) * pow2 z 4 + h tail z 16) * pow2 z 5 +
  h pads z 8 * pow2 z 3 * pow2 z 4

private theorem head_pairs (z ω : K) (a head : Nat → K) (n : Nat)
    (eq : ∀ j, j < n → a (2*j) = head j ∧ a (2*j+1) = head j*ω) :
    h a z (2*n) = h head (pow2 z 1) n * (z+ω) := by
  induction n with
  | zero => rw [Nat.mul_zero,LowRank.start,LowRank.start]; grind
  | succ i ih =>
    have sq : pow2 z 1 = z*z := by rw [(square z 0).2,(square z 0).1]
    rw [Nat.mul_succ,LowRank.step,LowRank.step,(eq i (by omega)).1,(eq i (by omega)).2,
      ih (fun j hj => eq j (by omega)),LowRank.step]
    grind

theorem panel_eq (z ω : K) (a head tail pads : Nat → K)
    (head_eq : ∀ j, j < 8 → a (2*j) = head j ∧ a (2*j+1) = head j*ω)
    (tail_eq : ∀ j, j < 16 → a (16+j) = tail j)
    (pad_eq : ∀ j, j < 8 → a (32+j) = pads j)
    (blank : ∀ j, 40 ≤ j → j < 64 → a j = 0) :
    reverse z 6 a = panel z ω head tail pads := by
  have zero : ∀ n, h (fun _ => 0) z n = 0 := by
    intro n
    induction n with
    | zero => rfl
    | succ n ih => rw [LowRank.step,ih]; grind
  have last : h a z 64 = z^24*h a z 40 + h (fun _ => 0) z 24 :=
    join a _ z 40 24 (fun j hj => blank _ (by omega) (by omega))
  have middle : h a z 40 = z^8*h a z 32 + h pads z 8 := join a pads z 32 8 pad_eq
  have first : h a z 32 = z^16*h a z 16 + h tail z 16 := join a tail z 16 16 tail_eq
  have start : h a z 16 = h head (pow2 z 1) 8 * (z+ω) := head_pairs z ω a head 8 head_eq
  rw [reversal]
  change h a z 64 = _
  rw [last,zero,middle,first,start,panel,show pow2 z 3 = z^8 by rfl,
    show pow2 z 4 = z^16 by rfl, show pow2 z 5 = z^32 by rfl,
    show z^32 = z^24*z^8 from Semiring.pow_add z 24 8,
    show z^24 = z^8*z^16 from Semiring.pow_add z 8 16]
  grind

open Branch (State initial table transition)

/-- The row prepared before the reverse scan. Both coordinates depend
    on the site and r, independently of the point of evaluation. -/
def prepare (r : Nat → K) (a : Channel K) : Nat → K × K
  | 0 => (a.t,a.b)
  | i+1 =>
    let p := prepare r a i
    let carry := p.2 * (1-r i)
    (p.1*p.1, p.2*r i + carry*p.1)

theorem prepared (r : Nat → K) (a : Channel K) (i : Nat) :
    prepare r a i = (pow2 a.t i,a.b*sparse r a.t i) := by
  induction i with
  | zero => rw [prepare,(square a.t 0).1,sparse]; grind
  | succ i ih =>
    rw [prepare,ih,(square a.t i).2,sparse]
    simp only [Prod.mk.injEq,pow2]
    grind

def lane (r : Nat → K) (i : Nat) (z g l : K) (a : Channel K) :=
  let p := prepare r a i
  l*(p.1+pow2 z i) + p.2*(1-r i)*g

def step (r : Nat → K) (i : Nat) (z : K) (a b c : Channel K) (s : State K) : State K :=
  ⟨s.g*(r i+pow2 z i*(1-r i)),lane r i z s.g s.u a,
    lane r i z s.g s.v b,lane r i z s.g s.t c⟩

def mix (d : K) (s p : State K) : State K :=
  ⟨d*s.g+p.g,d*s.u+p.u,d*s.v+p.v,d*s.t+p.t⟩

theorem step_eq (r : Nat → K) (i : Nat) (z : K) (a b c : Channel K) (s : State K) :
    step r i z a b c s =
      mix (pow2 z i) (transition r i 0 a b c s) (transition r i 1 a b c s) := by
  simp only [step,lane,prepared,mix,transition,Branch.weight,Branch.advance,pow2,State.mk.injEq]
  grind

private theorem mix_table (r : Nat → K) (n : Nat) (d : K)
    (a b c : Channel K) (s p : State K) (j : Nat) :
    table r n 1 a b c (mix d s p) j =
      d * table r n 1 a b c s j + table r n 1 a b c p j := by
  simp only [table,mix,Branch.slot]
  grind

theorem step_table (r : Nat → K) (n j : Nat) (hj : j < 2^n) (z : K)
    (a b c : Channel K) (s : State K) :
    table r n 1 a b c (step r n z a b c s) j =
      pow2 z n * table r (n+1) 1 a b c s j + table r (n+1) 1 a b c s (2^n+j) := by
  rw [step_eq,mix_table,Branch.table_step r n j hj,Branch.table_step r n j hj]
  grind

def descend (r : Nat → K) (z : K) (a b c : Channel K) : Nat → State K → K
  | 0, s => s.g + s.u + s.v + s.t
  | i+1, s => descend r z a b c i (step r i z a b c s)

theorem invariant (r : Nat → K) (z : K) (a b c : Channel K) (i : Nat) (s : State K) :
    descend r z a b c i s = reverse z i (table r i 1 a b c s) := by
  induction i generalizing s with
  | zero =>
    change s.g+s.u+s.v+s.t = table r 0 1 a b c s 0
    simp only [table,Branch.slot,chi,LowRank.start,Semiring.pow_zero]
    grind
  | succ n ih =>
    rw [descend,ih]
    have eq := congr_rev z n _ _ (fun j hj => step_table r n j hj z a b c s)
    rw [eq,split z n]
    have one (x : K) : 1*x = x := by grind
    simpa only [one] using linear z (pow2 z n) 1 n (table r (n+1) 1 a b c s)
      (fun j => table r (n+1) 1 a b c s (2^n+j))

/-- A full scan of the original three channels and the shared weight. -/
theorem initial_scan (r : Nat → K) (z : K) (a b c : Channel K) (n : Nat) :
    descend r z a b c n (initial a b c) =
      ev (weights (kernel (chi r n) 1 a b c) (2^n)) z := by
  rw [invariant,Branch.initial_table,reversal]

/-- The partial high scan always includes bit 6. The second state takes
    branch 1 above bit 6 and then branch 0 at bit 6. -/
def highPath (r : Nat → K) (z : K) (a b c : Channel K) : Nat → State K → State K
  | 0, s => step r 6 z a b c s
  | i+1, s => highPath r z a b c i (step r (7+i) z a b c s)

def pinned (r : Nat → K) (a b c : Channel K) : Nat → State K → State K
  | 0, s => Merged.fixedZero r 6 s
  | i+1, s => pinned r a b c i (Merged.fixedOne r (7+i) a b c s)

theorem path (r : Nat → K) (z : K) (a b c : Channel K) (n : Nat) (s : State K) :
    descend r z a b c 6 (highPath r z a b c n s) = descend r z a b c (7+n) s := by
  induction n generalizing s with
  | zero => rfl
  | succ i ih => rw [highPath,ih]; rfl

theorem pinned_table (r : Nat → K) (a b c : Channel K) (n : Nat)
    (s : State K) (j : Nat) (hj : j < 2^6) :
    table r 6 1 a b c (pinned r a b c n s) j =
      table r (7+n) 1 a b c s (2^(7+n)-128+j) := by
  induction n generalizing s with
  | zero =>
    rw [pinned,Merged.fixed_zero r 6 a b c,Branch.table_step r 6 j hj]
    change _ = table r 7 1 a b c s (0+j)
    rw [Nat.zero_add]
    grind
  | succ i ih =>
    have lo : 128 ≤ 2^(7+i) := by
      rw [Nat.pow_add]
      have h := Nat.pow_pos (n := i) (by decide : 0 < 2)
      omega
    have lt : 2^(7+i)-128+j < 2^(7+i) := by omega
    rw [pinned,ih,Merged.fixed_one,Branch.table_step r _ _ lt,Nat.add_succ 7 i,
      Nat.pow_succ,Nat.mul_two,
      show 2^(7+i)+2^(7+i)-128+j = 2^(7+i)+(2^(7+i)-128+j) by omega]
    grind

theorem subtraction (r : Nat → K) (z d : K) (a b c : Channel K) (n : Nat)
    (s p : State K) :
    descend r z a b c n (Merged.remove d s p) =
      descend r z a b c n s - d * descend r z a b c n p := by
  have hh : Merged.remove d s p = mix (-d) p s := by
    simp only [Merged.remove,mix,State.mk.injEq]
    grind
  rw [hh,invariant,invariant,invariant]
  have eq := congr_rev z n _ _ (fun j _ => mix_table r n (-d) a b c p s j)
  rw [eq]
  have one (x : K) : 1*x = x := by grind
  have aux := linear z (-d) 1 n (table r n 1 a b c p) (table r n 1 a b c s)
  simp only [one] at aux
  rw [aux]
  grind

/-- Circuit path for the 20-bit physical kernel. Subtract the selected
    state at bit 6 before the low scan and add the new panel afterward. -/
def project (r : Nat → K) (z : K) (a b c : Channel K) (p : K) :=
  let s := initial a b c
  let old := pinned r a b c 13 s
  let cur := highPath r z a b c 13 s
  descend r z a b c 6 (Merged.remove (pow2 z 6) cur old) + p*pow2 z 6

theorem project_eq (r : Nat → K) (z : K) (a b c : Channel K) (x : Nat → K) :
    project r z a b c (reverse z 6 x) =
      reverse z 20 (Panel.put (kernel (chi r 20) 1 a b c) x) := by
  let s := initial a b c
  have held : descend r z a b c 6 (pinned r a b c 13 s) =
      reverse z 6 (fun j => kernel (chi r 20) 1 a b c (Panel.base+j)) := by
    rw [invariant]
    apply congr_rev
    intro j hj
    rw [pinned_table r a b c 13 s j hj]
    exact congrFun (Branch.initial_table r 20 1 a b c) (Panel.base+j)
  dsimp only [project]
  rw [subtraction,path,held,invariant,Branch.initial_table,replace]
  change reverse z 20 (kernel (chi r 20) 1 a b c) - _ + _ = _
  grind

theorem corrected (r : Nat → K) (z ω : K) (a b c : Channel K)
    (x head tail pads : Nat → K)
    (head_eq : ∀ j, j < 8 → x (2*j) = head j ∧ x (2*j+1) = head j*ω)
    (tail_eq : ∀ j, j < 16 → x (16+j) = tail j)
    (pad_eq : ∀ j, j < 8 → x (32+j) = pads j)
    (blank : ∀ j, 40 ≤ j → j < 64 → x j = 0) :
    project r z a b c (panel z ω head tail pads) =
      ev (weights (Panel.put (kernel (chi r 20) 1 a b c) x) (2^20)) z := by
  rw [← panel_eq z ω x head tail pads head_eq tail_eq pad_eq blank,project_eq,reversal]

private theorem scaled (z : K) (n : Nat) (b : K) (x : Nat → K) :
    reverse z n (fun i => b*x i) = b*reverse z n x := by
  induction n generalizing x with
  | zero => rfl
  | succ n ih => rw [split,split,ih,ih (fun j => x (2^n+j))]; grind

private theorem plus (z : K) (n : Nat) (x y : Nat → K) :
    reverse z n (fun i => x i + y i) = reverse z n x + reverse z n y := by
  have one (w : K) : 1*w = w := by grind
  simpa only [one] using linear z 1 1 n x y

private theorem empty (z : K) (n : Nat) :
    reverse z n (fun _ => 0) = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => rw [split,ih]; grind

theorem powers (z t : K) (n : Nat) :
    reverse z n (fun j => t^j) = full z t n := by
  rw [reversal,←geometric]
  rfl

def stop (z t : K) (n m : Nat) := if m < 2^n then scan z t m n else full z t n

theorem stop_eq (z t : K) (n m : Nat) :
    reverse z n (Interval.cut t m) = stop z t n m := by
  by_cases le : m ≤ 2^n
  · exact (endpoint z t m n le).symm
  · rw [stop,if_neg (by omega),←powers]
    apply congr_rev
    intro j hj
    rw [Interval.cut,if_pos (by omega)]

def ranges (z t : K) (n : Nat) : List (Nat × Nat) → K
  | [] => 0
  | (lo,hi)::rest =>
    (if lo ≤ hi then stop z t n hi - stop z t n lo else 0) + ranges z t n rest

theorem ranges_eq (z t : K) (n : Nat) (xs : List (Nat × Nat)) :
    reverse z n (Interval.series t xs) = ranges z t n xs := by
  induction xs with
  | nil => exact empty z n
  | cons p xs ih =>
    obtain ⟨lo,hi⟩ := p
    rw [Interval.series,plus,ih,ranges]
    split
    · have eq : Interval.band t lo hi =
          fun j => 1*Interval.cut t hi j + (-1)*Interval.cut t lo j := by
        funext j
        simp only [Interval.band,Interval.cut]
        split <;> split <;> split <;> grind
      rw [eq,linear,stop_eq,stop_eq]
      grind
    · have eq : Interval.band t lo hi = fun _ => 0 := by
        funext j
        rw [Interval.band,if_neg (by omega)]
      rw [eq,empty]

def gaps (z t : K) (first : Nat) :=
  full z t 20 - stop z t 20 first - ranges z t 20 Interval.runs

theorem complement (z t : K) (first : Nat) (hf : first ≤ 524288) :
    reverse z 20 (fun j => if Interval.exclude first j then t^j else 0) =
      gaps z t first := by
  rw [congr_rev z 20 _ (Interval.series t (Interval.forbidden first))
    (fun j hj => (Interval.physical t first j hf hj).symm),ranges_eq,gaps]
  have entire : stop z t 20 1048576 = full z t 20 := by
    rw [stop,if_neg (by decide)]
  simp only [Interval.runs,Interval.forbidden,ranges,if_pos hf,entire]
  grind

private theorem spike (z : K) (n j : Nat) (hj : j < 2^n) :
    reverse z n (Interval.atom j 1) = z^(2^n-1-j : Nat) := by
  rw [reversal,weights,reverse_eval]
  suffices ∀ k, total (fun i => Interval.atom j (1:K) i * z^(2^n-1-i : Nat)) k =
      if j < k then z^(2^n-1-j : Nat) else 0 by rw [this,if_pos hj]
  intro k
  induction k with
  | zero => simp [total]
  | succ i ih =>
    rw [total,ih,Interval.atom]
    split <;> split <;> split <;> grind

def late (z σ : K) (a b c : Channel K) :=
  (a.a*full z a.t 20 + b.a*full z b.t 20 + c.a*full z c.t 20)*σ

theorem channels (z σ ρ : K) (a b c : Channel K) :
    reverse z 20 (Stack.U σ a b c) = late z σ a b c ∧
    reverse z 20 (Stack.V σ ρ a b c) = ρ*late z σ a b c := by
  have hu : reverse z 20 (Stack.U σ a b c) = late z σ a b c := by
    unfold Stack.U late
    rw [scaled,plus,plus,scaled,scaled,scaled,powers,powers,powers]
    grind
  exact ⟨hu,by unfold Stack.V; rw [scaled,hu]⟩

/-- The shared public corrections to the three reverse evaluations.
    All endpoint weights are powers with natural exponents. -/
theorem adjusted (y : Nat → K) (z t η σ ρ : K) (a b c : Channel K)
    (first : Nat) (hf : first ≤ 524288) :
    let e := η*pow2 t 20
    let u := late z σ a b c
    let s := fun j => if Interval.exclude first j then t^j else 0
    reverse z 20 (fun j => y j + η*s j + (-(e*t))*Interval.atom 1048480 1 j) =
      reverse z 20 y + η*gaps z t first - e*t*z^(1048576-1-1048480 : Nat) ∧
    reverse z 20 (fun j => Stack.U σ a b c j + (e*t)*Interval.atom 0 1 j) =
      u + e*t*z^(1048576-1 : Nat) ∧
    reverse z 20 (fun j => Stack.V σ ρ a b c j + e*Interval.atom 1048575 1 j) =
      ρ*u + e := by
  dsimp only
  obtain ⟨hu,hv⟩ := channels z σ ρ a b c
  rw [plus,plus,scaled,scaled,complement z t first hf,spike z 20 1048480 (by decide),
    plus,hu,scaled,spike z 20 0 (by decide),plus,hv,scaled,spike z 20 1048575 (by decide),
    show 2^20-1-1048575 = 0 by decide,Semiring.pow_zero]
  grind

/-- Accumulate the binary digits of m from the most significant bit.
    The three registers are h, p, and r in the reader's geometric scan. -/
def reader (z t : K) : Nat → Nat → K × K × K
  | 0, _ => (0,1,1)
  | n+1, m =>
    let (f,p,r) := reader z t n (m/2)
    let g := f * (p+r)
    if m%2 = 1 then (g*z+r*r,p*p*z,r*r*t) else (g,p*p,r*r)

theorem reader_eq (z t : K) (n m : Nat) (hm : m < 2^n) :
    reader z t n m = (geom z t m,z^m,t^m) := by
  induction n generalizing m with
  | zero =>
    have : m = 0 := by omega
    rw [this,reader,geom,LowRank.start,Semiring.pow_zero,Semiring.pow_zero]
  | succ n ih =>
    rw [Nat.pow_succ] at hm
    rw [reader,ih _ (by omega)]
    dsimp only
    generalize hd : m/2 = d
    split
    · have : m = d+d+1 := by omega
      rw [this,extend,double,Semiring.pow_succ,Semiring.pow_succ,
        Semiring.pow_add,Semiring.pow_add]
    · have : m = d+d := by omega
      rw [this,double,Semiring.pow_add,Semiring.pow_add]

theorem reader_prefix (z t : K) (n m : Nat) (hm : m ≤ 2^n) :
    (reader z t (n+1) m).1*z^(2^n-m : Nat) = stop z t n m := by
  have lt : m < 2^(n+1) := by
    rw [Nat.pow_succ]
    have := Nat.pow_pos (n := n) (by decide : 0 < 2)
    omega
  rw [reader_eq _ _ _ _ lt,←stop_eq,prefixValue_eq z t n m hm]
  rfl

/-- The factor at the zero and pad addresses is the product of the low
    coefficients on precisely the bits that are zero. -/
def selector (z : K) (m : Nat) : Nat → K
  | 0 => 1
  | i+1 => if m.testBit i then selector z m i else selector z m i * pow2 z i

theorem selector_eq (z : K) (m n : Nat) :
    selector z m n = z^(2^n-1-m%2^n : Nat) := by
  induction n with
  | zero => rw [selector,Nat.pow_zero,Nat.mod_one,Nat.sub_self,Semiring.pow_zero]
  | succ i ih =>
    have lt := Nat.mod_lt m (Nat.pow_pos (n := i) (by decide : 0 < 2))
    rw [selector,ih,bit,Nat.pow_succ,Nat.mul_two]
    split
    · congr 1
      omega
    · rw [pow2,←Semiring.pow_add]
      congr 1
      omega

theorem ends (z : K) :
    selector z 0 20 = z^(1048576-1 : Nat) ∧
    selector z 1048480 20 = z^(1048576-1-1048480 : Nat) := by
  rw [selector_eq,selector_eq]
  exact ⟨rfl,rfl⟩

end Gap.Homogeneous

#print axioms Gap.Homogeneous.homogeneous
#print axioms Gap.Homogeneous.affine
#print axioms Gap.Homogeneous.reversal
#print axioms Gap.Homogeneous.geometric
#print axioms Gap.Homogeneous.prefixValue_eq
#print axioms Gap.Homogeneous.scan_eq
#print axioms Gap.Homogeneous.endpoint
#print axioms Gap.Homogeneous.replace
#print axioms Gap.Homogeneous.panel_eq
#print axioms Gap.Homogeneous.prepared
#print axioms Gap.Homogeneous.step_eq
#print axioms Gap.Homogeneous.invariant
#print axioms Gap.Homogeneous.initial_scan
#print axioms Gap.Homogeneous.pinned_table
#print axioms Gap.Homogeneous.project_eq
#print axioms Gap.Homogeneous.corrected
#print axioms Gap.Homogeneous.complement
#print axioms Gap.Homogeneous.channels
#print axioms Gap.Homogeneous.adjusted
#print axioms Gap.Homogeneous.reader_eq
#print axioms Gap.Homogeneous.reader_prefix
#print axioms Gap.Homogeneous.ends
