import FastpqInvOperands

/-! Graviola arm64 inversion, words 1147–1368, 1384–1397 and 2029–2102.
The two matrix rows are interleaved. Each uses the same pair of source
words but its own coefficient masks, low result and carry register.
Only the top column can have a negative high half. -/
namespace Fastpq.Security.InvLinear
open InvOperands
set_option maxRecDepth 8192
set_option maxHeartbeats 1500000

def Word (x : Int) := 0 ≤ x ∧ x < 2^64
def Small (x : Int) := 0 ≤ x ∧ x ≤ 2^59

def adds (x y : Int) : Int × Int := ((x+y)%2^64,(x+y)/2^64)
def adc (x y c : Int) := (x+y+c)%2^64

/-- The two full products enter as MUL and UMULH halves. NEG and SUB
apply the sign corrections to the running high half before each ADC. -/
def column (c u v fixA fixB : Int) : Int × Int :=
  let a := adds c (u%2^64)
  let h := adc ((-fixA)%2^64) (u/2^64) a.2
  let b := adds a.1 (v%2^64)
  let k := adc ((h-fixB)%2^64) (v/2^64) b.2
  (b.1,k)

private theorem productBound (a x : Int) (ha : Small a) (hx : Word x) :
    0 ≤ a*x ∧ a*x < 2^123 := by
  obtain ⟨a0,a1⟩ := ha
  obtain ⟨x0,x1⟩ := hx
  have cap := Int.mul_le_mul_of_nonneg_right a1 x0
  exact ⟨Int.mul_nonneg a0 x0,by omega⟩

private theorem add_word (x y : Int) (hx : Word x) :
    Word (adds x (y%2^64)).1 ∧ 0 ≤ (adds x (y%2^64)).2 ∧
    (adds x (y%2^64)).2 ≤ 1 ∧
    (adds x (y%2^64)).1 + 2^64*(adds x (y%2^64)).2 = x+y%2^64 := by
  unfold Word at hx ⊢
  simp only [adds]
  omega

private theorem high (a b x y u v : Int) :
    adc ((adc ((-a)%2^64) x u-b)%2^64) y v = (x+u+y+v-a-b)%2^64 := by
  unfold adc
  omega

theorem column_eq (c u v a b : Int) (hc : Word c)
    (hu : 0 ≤ u ∧ u < 2^123) (hv : 0 ≤ v ∧ v < 2^123) (ha : Small a) (hb : Small b) :
    let w := column c u v a b
    Word w.1 ∧ Word w.2 ∧
    w.1 + 2^64*w.2.bmod (2^64) = c+u+v-2^64*(a+b) ∧
    (a = 0 → b = 0 → w.2.bmod (2^64) = w.2) := by
  obtain ⟨l,ca,da,ea⟩ := add_word c u hc
  obtain ⟨m,cb,db,eb⟩ := add_word _ v l
  let hi := u/2^64+(adds c (u%2^64)).2+v/2^64+
    (adds (adds c (u%2^64)).1 (v%2^64)).2-a-b
  have eq : (column c u v a b).2 = hi%2^64 := high _ _ _ _ _ _
  have scale : -2^63 ≤ hi ∧ hi < 2^63 := by unfold hi; unfold Small at ha hb; omega
  have signed : (hi%2^64).bmod (2^64) = hi := by
    rw [Int.bmod_def]
    split <;> omega
  refine ⟨m,?_,?_,?_⟩
  · rw [eq]
    unfold Word
    omega
  · rw [eq,signed]
    change (adds (adds c (u%2^64)).1 (v%2^64)).1 + 2^64*hi = _
    unfold hi
    omega
  · intro za zb
    rw [eq,signed]
    unfold hi
    omega

private theorem ordinary (c a b x y : Int) (hc : Word c)
    (ha : Small a) (hb : Small b) (hx : Word x) (hy : Word y) :
    let w := column c (a*x) (b*y) 0 0
    Word w.1 ∧ Word w.2 ∧ w.1+2^64*w.2 = c+a*x+b*y := by
  have z : Small 0 := by unfold Small; decide
  obtain ⟨lo,hi,eq,nonneg⟩ := column_eq c _ _ 0 0 hc
    (productBound a x ha hx) (productBound b y hb hy) z z
  rw [nonneg rfl rfl,Int.add_zero,Int.mul_zero,Int.sub_zero] at eq
  exact ⟨lo,hi,eq⟩

structure Result where
  low : Words
  top : Int

def decode (r : Result) := unpack r.low + 2^256*r.top.bmod (2^64)

def body (c a b : Int) (x y : Words) (fixA fixB : Int) : Result :=
  let l := column c (a*x.w0) (b*y.w0) 0 0
  let m := column l.2 (a*x.w1) (b*y.w1) 0 0
  let n := column m.2 (a*x.w2) (b*y.w2) 0 0
  let t := column n.2 (a*x.w3) (b*y.w3) fixA fixB
  ⟨⟨l.1,m.1,n.1,t.1⟩,t.2⟩

private theorem distribute (a : Int) (x : Words) :
    a*unpack x = a*x.w0 + 2^64*(a*x.w1 + 2^64*(a*x.w2 + 2^64*(a*x.w3))) := by
  simp only [unpack,Int.mul_add]
  grind

theorem body_eq (c a b : Int) (x y : Words) (fixA fixB : Int)
    (hc : Word c) (ha : Small a) (hb : Small b) (hx : Fits x) (hy : Fits y)
    (ac : Small fixA) (bc : Small fixB) :
    let w := body c a b x y fixA fixB
    Fits w.low ∧ Word w.top ∧
    decode w = c+a*unpack x+b*unpack y-2^256*(fixA+fixB) := by
  obtain ⟨l,c0,e0⟩ := ordinary c a b _ _ hc ha hb hx.1 hy.1
  obtain ⟨m,c1,e1⟩ := ordinary _ a b _ _ c0 ha hb hx.2.1 hy.2.1
  obtain ⟨n,c2,e2⟩ := ordinary _ a b _ _ c1 ha hb hx.2.2.1 hy.2.2.1
  obtain ⟨t,c3,e3,_⟩ := column_eq _ (a*x.w3) (b*y.w3) _ _ c2
    (productBound _ _ ha hx.2.2.2) (productBound _ _ hb hy.2.2.2) ac bc
  refine ⟨⟨l,m,n,t⟩,c3,?_⟩
  rw [distribute,distribute]
  simp only [decode,body,unpack]
  omega

def evaluate (signed : Bool) (a b : Coeff) (x y : Int) : Result :=
  let p := input a x
  let q := input b y
  body ((carry a+carry b)%2^64) a.size b.size p q
    (correction signed a p) (correction signed b q)

theorem evaluated (signed : Bool) (a b : Coeff) (x y : Int)
    (ha : Valid a) (hb : Valid b) (hx : Range signed x) (hy : Range signed y) :
    let r := evaluate signed a b x y
    Fits r.low ∧ Word r.top ∧ decode r = value a*x + value b*y := by
  have ca := carry_bound a ha
  have cb := carry_bound b hb
  have sum : (carry a + carry b)%2^64 = carry a + carry b := by omega
  have hc : Word ((carry a + carry b)%2^64) := by unfold Word; omega
  have am : Small a.size := ⟨ha.1,ha.2.1⟩
  have bm : Small b.size := ⟨hb.1,hb.2.1⟩
  obtain ⟨lo,top,eq⟩ := body_eq _ a.size b.size (input a x) (input b y)
    (correction signed a (input a x)) (correction signed b (input b y)) hc am bm
    (masked a ha x).1 (masked b hb y).1
    (correction_bound signed a ha _) (correction_bound signed b hb _)
  refine ⟨lo,top,eq.trans ?_⟩
  rw [sum,← contribution signed a ha x hx,← contribution signed b hb y hy]
  omega

def raw (signed flip : Bool) (a b x y : Int) :=
  evaluate signed (prepare flip a) (prepare flip b) x y

/-- The last iteration flips both sign masks together when its terminal
test is negative. This also treats a zero coefficient correctly. -/
theorem raw_eq (signed flip : Bool) (a b x y : Int) (h : a.natAbs + b.natAbs ≤ 2^59)
    (hx : Range signed x) (hy : Range signed y) :
    let r := raw signed flip a b x y
    Fits r.low ∧ Word r.top ∧ decode r = if flip then -(a*x+b*y) else a*x+b*y := by
  obtain ⟨ha,ea⟩ := prepared flip a (by omega)
  obtain ⟨hb,eb⟩ := prepared flip b (by omega)
  obtain ⟨lo,top,eq⟩ := evaluated signed _ _ x y ha hb hx hy
  refine ⟨lo,top,eq.trans ?_⟩
  rw [ea,eb]
  split
  · rw [Int.neg_mul,Int.neg_mul]; omega
  · rfl

def combine (signed : Bool) (a b x y : Int) := decode (raw signed false a b x y)

theorem exact_sum (signed : Bool) (a b x y : Int) (h : a.natAbs + b.natAbs ≤ 2^59)
    (hx : if signed then -2^255 ≤ x ∧ x < 2^255 else 0 ≤ x ∧ x < 2^256)
    (hy : if signed then -2^255 ≤ y ∧ y < 2^255 else 0 ≤ y ∧ y < 2^256) :
    combine signed a b x y = a*x+b*y :=
  (raw_eq signed false a b x y h hx hy).2.2

def Checked : Prop :=
  (∀ signed flip a b x y, Int.natAbs a + Int.natAbs b ≤ 2^59 →
    Range signed x → Range signed y →
    let r := raw signed flip a b x y
    Fits r.low ∧ Word r.top ∧ decode r = if flip then -(a*x+b*y) else a*x+b*y) ∧
  (∀ signed a b x y, Int.natAbs a + Int.natAbs b ≤ 2^59 →
    Range signed x → Range signed y → combine signed a b x y = a*x+b*y)

theorem checked : Checked := ⟨raw_eq,exact_sum⟩

end Fastpq.Security.InvLinear
