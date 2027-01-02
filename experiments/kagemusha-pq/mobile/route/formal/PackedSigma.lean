import Source

/-!
Packed SHA-384 sigma rows. The model groups pairs of operand addresses in
first-use order. Each group drives two rows with opposite 32-bit halves.
Boolean input bits are little endian within x, y and z, with a sentinel
for zero-fill. This is an arithmetic and wiring model of the two gates.
No hash security or executable refinement is assumed.
-/
namespace Route.PackedSigma
open Source

def order : List Nat :=
  [2,30,16,23,24,1,11,3,12,10,4,21,29,0,9,28,31,15,7,22,8,6,18,5,14,17,
   19,25,27,20,26,13]

def rep (m t : Nat) :=
  match m with
  | 0 => order.getD t 0
  | 1 => 23*t % 64
  | _ => 25*t % 64

def positions (m p : Nat) :=
  (List.range (if p = 2 then 10 else 11)).map (fun j => rep m (11*p+j))

/-- The six bit selections of one original output, before deduplication.
    Each logical shift uses 192 at the high end instead of wrapping. -/
def operand (m i k : Nat) :=
  match m, k with
  | 0, 0 => (i+1)%64
  | 0, 1 => (i+8)%64
  | 0, 2 => if i+7 < 64 then i+7 else 192
  | 0, 3 => 64+(i+19)%64
  | 0, 4 => 64+(i+61)%64
  | 0, _ => if i+6 < 64 then 64+i+6 else 192
  | 1, 0 => (i+14)%64
  | 1, 1 => (i+18)%64
  | 1, 2 => (i+41)%64
  | _, 0 => (i+28)%64
  | _, 1 => (i+34)%64
  | _, 2 => (i+39)%64
  | _, 3 => i
  | _, 4 => 64+i
  | _, _ => 128+i

def pair (m i k : Nat) := (operand m i k, operand m (i ^^^ 32) k)

def inputs (m p : Nat) :=
  ((positions m p).flatMap fun i => (List.range 6).map (pair m i)).eraseDups

def widths (m : Nat) := [0,1,2].map fun p => (inputs m p).length

set_option maxHeartbeats 2000000 in
theorem exact_widths :
    widths 0 = [47,47,47] ∧ widths 1 = [46,46,42] ∧ widths 2 = [47,47,44] := by
  decide +kernel

theorem capacity (m p : Nat) (hm : m < 3) (hp : p < 3) : (inputs m p).length ≤ 47 := by
  have wid : widths m = [47,47,47] ∨ widths m = [46,46,42] ∨ widths m = [47,47,44] := by
    obtain ⟨a,b,c⟩ := exact_widths
    rcases (show m = 0 ∨ m = 1 ∨ m = 2 by omega) with rfl|rfl|rfl
    · exact .inl a
    · exact .inr (.inl b)
    · exact .inr (.inr c)
  have mem : (inputs m p).length ∈ widths m :=
    List.mem_map.mpr ⟨p,by simp; omega,rfl⟩
  rcases wid with h|h|h <;> rw [h] at mem <;> simp at mem <;> omega

def index (m p i k : Nat) := (inputs m p).idxOf (pair m i k)

def source (m p h j : Nat) :=
  let s := (inputs m p).getD j (192,192)
  if h = 0 then s.1 else s.2

private theorem lookup {a : Nat × Nat} {xs : List (Nat × Nat)} (h : a ∈ xs) :
    xs.getD (xs.idxOf a) (192,192) = a := by
  induction xs with
  | nil => simp at h
  | cons b xs ih =>
    by_cases e : a = b
    · subst b
      rw [List.idxOf_cons_self]
      rfl
    · rw [List.idxOf_cons,beq_eq_false_iff_ne.mpr (Ne.symm e),Bool.cond_false,List.getD_cons_succ]
      exact ih ((List.mem_cons.mp h).resolve_left e)

theorem wiring (m p i k : Nat) (hm : m < 3) (hp : p < 3)
    (hi : i ∈ positions m p) (hk : k < 6) :
    index m p i k < 47 ∧
    source m p 0 (index m p i k) = operand m i k ∧
    source m p 1 (index m p i k) = operand m (i ^^^ 32) k := by
  have mem : pair m i k ∈ inputs m p := List.mem_eraseDups.mpr
    (List.mem_flatMap.mpr ⟨i,hi,List.mem_map.mpr ⟨k,List.mem_range.mpr hk,rfl⟩⟩)
  refine ⟨Nat.lt_of_lt_of_le (List.idxOf_lt_length_iff.mpr mem) (capacity m p hm hp),?_⟩
  simp only [source, index, lookup mem, if_true, if_false, Nat.one_ne_zero]
  exact ⟨rfl,rfl⟩

theorem padding (m p h j : Nat) (hj : (inputs m p).length ≤ j) :
    source m p h j = 192 := by
  simp [source,List.getD_eq_getElem?_getD,List.getElem?_eq_none hj]

def half (i h : Nat) := if h = 0 then i else i ^^^ 32
def rows : List (Nat × Nat) := [(0,0),(0,1),(1,0),(1,1),(2,0),(2,1)]
def pieces (m : Nat) (r : Nat × Nat) := (positions m r.1).map fun i => half i r.2
def packedOrder (m : Nat) := rows.flatMap (pieces m)

set_option maxHeartbeats 2000000 in
theorem covers (m : Nat) (hm : m < 3) : (packedOrder m).Perm (List.range 64) := by
  rcases (show m = 0 ∨ m = 1 ∨ m = 2 by omega) with rfl|rfl|rfl <;> decide +kernel

/-- The original little-endian bit number and output lane of each term. -/
theorem exchange (i h s : Nat) (hh : h < 2) :
    half i h % 32 = i % 32 ∧ (half i h / 32 = s ↔ i / 32 = s ^^^ h) := by
  rcases (show h = 0 ∨ h = 1 by omega) with rfl|rfl
  · simp [half]
  · change (i ^^^ 2^5) % 2^5 = i % 2^5 ∧
      ((i ^^^ 2^5) / 2^5 = s ↔ i / 2^5 = s ^^^ 1)
    rw [Nat.xor_mod_two_pow,Nat.xor_div_two_pow,Nat.mod_self,Nat.xor_zero]
    refine ⟨rfl,?_⟩
    change (i/32 ^^^ 1 = s ↔ i/32 = s ^^^ 1)
    constructor
    · intro e
      rw [← e,Nat.xor_assoc,Nat.xor_self,Nat.xor_zero]
    · intro e
      rw [e,Nat.xor_assoc,Nat.xor_self,Nat.xor_zero]

/-- The old pair of bit functions before any limb or byte weights. -/
def first (w : Fin 6 → Bool) := w 0 ^^ w 1 ^^ w 2

def second (m : Nat) (w : Fin 6 → Bool) :=
  if m = 0 then w 3 ^^ w 4 ^^ w 5 else
  if m = 1 then (if w 3 then w 4 else w 5) else
    (w 3 && w 4) || (w 3 && w 5) || (w 4 && w 5)

def value (m : Nat) (w : Fin 6 → Bool) := (first w).toNat + (second m w).toNat

theorem gate (m : Nat) (w : Fin 6 → Bool) :
    parity (parity (w 0).toNat (w 1).toNat) (w 2).toNat +
    (if m = 0 then parity (parity (w 3).toNat (w 4).toNat) (w 5).toNat else
     if m = 1 then choose (w 3).toNat (w 4).toNat (w 5).toNat else
       maj (w 3).toNat (w 4).toNat (w 5).toNat) = (value m w : Int) := by
  obtain ⟨h,e,f⟩ := modes (w 3) (w 4) (w 5)
  rw [(modes (w 0) (w 1) (w 2)).1,h,e,f]
  unfold value first second
  split <;> first | rfl | (split <;> rfl)

def read (x : Nat → Bool) (i : Nat) := if i = 192 then false else x i

def original (x : Nat → Bool) (m i : Nat) :=
  value m (fun k => read x (operand m i k))

def projected (x : Nat → Bool) (m p h i : Nat) :=
  value m (fun k => read x (source m p h (index m p i k)))

theorem fetched (x : Nat → Bool) (m p h i : Nat)
    (hm : m < 3) (hp : p < 3) (hh : h < 2) (hi : i ∈ positions m p) :
    projected x m p h i = original x m (half i h) := by
  unfold projected original
  apply congrArg (value m)
  funext k
  obtain ⟨_,a,b⟩ := wiring m p i k hm hp hi k.isLt
  rcases (show h = 0 ∨ h = 1 by omega) with rfl|rfl
  · rw [a]; rfl
  · rw [b]; rfl

/-- One output of a packed row. source.rs takes output s xor h for limb s. -/
def contribution (lane i v : Nat) := if i / 32 = lane then 2^(i%32) * v else 0

def out (x : Nat → Bool) (m p h lane : Nat) :=
  ((positions m p).map (fun i => contribution lane i (projected x m p h i))).sum

def packed (x : Nat → Bool) (m s : Nat) :=
  (rows.map fun r => out x m r.1 r.2 (s ^^^ r.2)).sum

/-- Original weight from the inner byte and outer four-byte folds. -/
def legacy (x : Nat → Bool) (m s : Nat) :=
  ((List.range 64).map fun i =>
    if i/32 = s then 256^(i%32/8)*2^(i%8)*original x m i else 0).sum

private theorem perm_sum {a b : List Nat} (h : a.Perm b) : a.sum = b.sum := by
  induction h with
  | nil => rfl
  | cons _ _ ih => rw [List.sum_cons,List.sum_cons,ih]
  | swap => simp only [List.sum_cons]; omega
  | trans _ _ e f => exact e.trans f

private theorem collect {A : Type} (xs : List A) (f : A → List Nat) (g : Nat → Nat) :
    ((xs.flatMap f).map g).sum = (xs.map (fun j => ((f j).map g).sum)).sum := by
  induction xs with
  | nil => rfl
  | cons a xs ih =>
    rw [List.flatMap_cons,List.map_append,List.sum_append,ih,List.map_cons,List.sum_cons]

private theorem allowed (r : Nat × Nat) (hr : r ∈ rows) : r.1 < 3 ∧ r.2 < 2 := by
  simp [rows] at hr
  rcases hr with rfl|rfl|rfl|rfl|rfl|rfl <;> decide

theorem weight (i : Nat) : 256^(i%32/8)*2^(i%8) = 2^(i%32) := by
  rw [show (256:Nat) = 2^8 by decide, ←Nat.pow_mul,←Nat.pow_add]
  congr 1
  omega

/-- For every input, the sum of six packed contributions equals the
    old four-byte shift-add, separately for both output limbs. -/
theorem equivalent (x : Nat → Bool) (m s : Nat) (hm : m < 3) :
    packed x m s = legacy x m s := by
  let g := fun i => contribution s i (original x m i)
  have h := perm_sum ((covers m hm).map g)
  rw [packedOrder,collect] at h
  have eq : legacy x m s = ((List.range 64).map g).sum := by
    simp only [legacy,g,contribution,weight]
  rw [eq,←h,packed]
  apply congrArg List.sum
  apply List.map_congr_left
  intro r hr
  obtain ⟨hp,hh⟩ := allowed r hr
  unfold pieces out
  rw [List.map_map]
  apply congrArg List.sum
  apply List.map_congr_left
  intro i hi
  obtain ⟨hw,hs⟩ := exchange i r.2 s hh
  simp only [Function.comp_apply,g,contribution,fetched x m r.1 r.2 i hm hp hh hi,hw,hs]

private theorem monotone (xs : List Nat) (f g : Nat → Nat) (h : ∀ i, f i ≤ g i) :
    (xs.map f).sum ≤ (xs.map g).sum := by
  induction xs with
  | nil => exact Nat.le_refl _
  | cons i xs ih =>
    simp only [List.map_cons,List.sum_cons]
    exact Nat.add_le_add (h i) ih

theorem bound (x : Nat → Bool) (m s : Nat) (hm : m < 3) (hs : s < 2) :
    packed x m s ≤ 2*(base-1) := by
  rw [equivalent x m s hm,legacy]
  apply Nat.le_trans (m := ((List.range 64).map (fun i =>
      if i/32 = s then 2^(i%32)*2 else 0)).sum)
  · apply monotone
    intro i
    rw [weight]
    split
    · apply Nat.mul_le_mul_left
      unfold original value
      exact Nat.add_le_add (Bool.toNat_le _) (Bool.toNat_le _)
    · exact Nat.le_refl _
  · rcases (show s = 0 ∨ s = 1 by omega) with rfl|rfl <;> decide +kernel

private theorem address (m i k : Nat) (hm : m < 3) (hi : i < 64) (hk : k < 6) :
    operand m i k ≤ 192 := by
  rcases (show m=0 ∨ m=1 ∨ m=2 by omega) with rfl|rfl|rfl <;>
    rcases (show k=0 ∨ k=1 ∨ k=2 ∨ k=3 ∨ k=4 ∨ k=5 by omega) with
      rfl|rfl|rfl|rfl|rfl|rfl <;> simp only [operand] <;> first | omega | (split <;> omega)

theorem valid_source (m p h j : Nat) (hm : m < 3) (hp : p < 3) :
    source m p h j ≤ 192 := by
  by_cases pad : (inputs m p).length ≤ j
  · rw [padding m p h j pad]
    exact Nat.le_refl _
  have lt : j < (inputs m p).length := by omega
  have mem : (inputs m p)[j] ∈ (positions m p).flatMap (fun i =>
      (List.range 6).map (pair m i)) := List.mem_eraseDups.mp (List.getElem_mem lt)
  obtain ⟨i,hi,row⟩ := List.mem_flatMap.mp mem
  obtain ⟨k,hk,e⟩ := List.mem_map.mp row
  have ib : i < 64 := by
    apply List.mem_range.mp
    apply (covers m hm).mem_iff.mp
    apply List.mem_flatMap.mpr
    exact ⟨(p,0),by simp [rows]; omega,List.mem_map.mpr ⟨i,hi,rfl⟩⟩
  have ib' : i ^^^ 32 < 64 := Nat.xor_lt_two_pow (n := 6) ib (by decide)
  have entry : (inputs m p)[j] = pair m i k := e.symm
  rw [source,List.getD_eq_getElem?_getD,List.getElem?_eq_getElem lt,entry]
  dsimp only [Option.getD,pair]
  split
  · exact address m i k hm ib (List.mem_range.mp hk)
  · exact address m _ k hm ib' (List.mem_range.mp hk)

theorem limb_bound (x : Nat → Bool) (m s w u v c k : Nat)
    (hm : m < 3) (hs : s < 2) (hw : w < base) (hu : u < base)
    (hv : v < base) (hc : c < 8) (hk : k < base) :
    packed x m s + w + u + v + c + k < 8*base ∧
    packed x m s + w + u + c + (base-1-v) < 8*base ∧ 8*base < prime :=
  carry _ _ _ _ _ _ (bound x m s hm hs) hw hu hv hc hk

def sigmaPerWord := 3*2
def gatesPerBlock := (64 + 2*80)*(sigmaPerWord + 2) + 8*2
def limbWires := 6 + 3 + 1 + 32 + 1 + 1 + 3
def sigmaWires := 47 + 2
def sigmaConstraints := 47 + 2 + 2

theorem count :
    sigmaPerWord = 6 ∧ gatesPerBlock = 1808 ∧
    2 * blocks (7+45*8) * gatesPerBlock = 10848 ∧
    2 * blocks (7+45*8) * (Source.gatesPerBlock - gatesPerBlock) = 2688 ∧
    limbWires = 47 ∧ limbWires ≤ 49 ∧ Source.limbConstraints = 39 ∧
    sigmaWires = 49 ∧ sigmaConstraints = 51 ∧
    2*(65537+262145)*gatesPerBlock = 1184898112 ∧
    2*(65537+262145+2*(2+3))*gatesPerBlock = 1184934272 := by decide +kernel

section Field
open Lean.Grind
variable {K : Type} [Field K]

def ternary (x : K) :=
  let y := x*x-x
  x*y - (y+y)

def twice (x : K) (f : Nat → K) :=
  let d := f 1 - f 0
  let e := f 2 - f 1
  let a := x*d + f 0
  (x*x-x)*(e-d) + (a+a)

def interpolate (x y : K) (f : Nat → Nat → K) :=
  twice x (fun m => twice y (f m))

private theorem cancel {a b : K} (ne : a ≠ 0) (eq : a*b = 0) : b = 0 := by
  have := Field.mul_inv_cancel ne
  grind

theorem selector (x : K) : ternary x = 0 ↔ x = 0 ∨ x = 1 ∨ x = 2 := by
  unfold ternary
  constructor
  · intro eq
    by_cases a : x = 0
    · exact .inl a
    by_cases b : x = 1
    · exact .inr (.inl b)
    have h := cancel a (show x*((x-1)*(x-2)) = 0 by grind)
    have := cancel (show x-1 ≠ 0 by grind) h
    grind
  · grind

def control (i : Nat) : K := if i = 0 then 0 else if i = 1 then 1 else 2

theorem twice_eq (f : Nat → K) (i : Nat) (hi : i < 3) :
    twice (control i) f = 2*f i := by
  rcases (show i=0 ∨ i=1 ∨ i=2 by omega) with rfl|rfl|rfl <;> unfold twice control <;> grind

/-- The two interpolations produce exactly four times the selected
    output. Nonvanishing of four is the only field condition needed. -/
theorem selected (m p : Nat) (hm : m < 3) (hp : p < 3) (f : Nat → Nat → K)
    (claim : K) (four : (4:K) ≠ 0) :
    interpolate (control m) (control p) f - ((claim+claim)+(claim+claim)) = 0 ↔ claim = f m p := by
  rw [interpolate,twice_eq _ _ hm,twice_eq _ _ hp]
  constructor
  · intro e
    have := cancel four (show 4*(f m p - claim) = 0 by grind)
    grind
  · grind
end Field

end Route.PackedSigma

#print axioms Route.PackedSigma.exact_widths
#print axioms Route.PackedSigma.capacity
#print axioms Route.PackedSigma.wiring
#print axioms Route.PackedSigma.padding
#print axioms Route.PackedSigma.covers
#print axioms Route.PackedSigma.exchange
#print axioms Route.PackedSigma.gate
#print axioms Route.PackedSigma.fetched
#print axioms Route.PackedSigma.weight
#print axioms Route.PackedSigma.equivalent
#print axioms Route.PackedSigma.bound
#print axioms Route.PackedSigma.valid_source
#print axioms Route.PackedSigma.limb_bound
#print axioms Route.PackedSigma.count
#print axioms Route.PackedSigma.selector
#print axioms Route.PackedSigma.twice_eq
#print axioms Route.PackedSigma.selected
