import FastpqGroupLookup

/-! Graviola's two signed-window streams in edwards25519_scalarmuldouble.
For both canonical scalar inputs the comparison against 2^63 selects
the ordinary bias. Each low nibble contributes its unsigned value minus
eight. The unadjusted top nibble is at most one.
GroupWindows.history proves that all helper calls preserve both scalar
streams in the slot model. GroupEquation consumes the recovered digits.
TODO: derive preservation of X19 and these slots in byte-addressed memory. -/
namespace Fastpq.Security.GroupRecode
open IteratorMapping (Process)
open SignatureInput (order)
open GroupText (entry text)
open GroupScan (Field)
open GroupLookup (Stack index negative)
open WideLimbs (adcs)
set_option maxRecDepth 16384
set_option maxHeartbeats 1300000

/-- MOVZ and MOVK in X4 and X5, then MOV, SUB and AND in X7, X6 and X8. -/
def x4 := 0xe920 + 2^16*0xa0d9 + 2^32*0x6fb5 + 2^48*0xc7f5
def x5 := 0xa1d5 + 2^16*0x70cb + 2^32*0xb993 + 2^48*0xe190
def x7 := 0x8888888888888888
def x6 := x7 - 1
def x8 := x7 &&& 0x0fffffffffffffff

def lower : Field := ((x7,x7),(x7,x8))
def upper : Field := ((x4,x5),(x6,x7))
def bias := GroupScan.unpack lower

/-- The alternate bias uses eight times the order. The comment above the
assembly mentions subtracting the order once. Neither canonical input
uses this alternate constant. -/
theorem constants :
    bias = 0x0888888888888888888888888888888888888888888888888888888888888888 ∧
    GroupScan.unpack upper = bias+2^256-8*order := by decide +kernel

def limbs (n : Nat) : Field :=
  ((n%2^64,n/2^64%2^64),(n/2^128%2^64,n/2^192%2^64))

/-- CMP X3,X13 followed by four CSEL HS, then ADDS, ADCS, ADCS, ADC. -/
def recode (x : Field) : Field :=
  let y := if x.2.2 ≤ 2^63 then lower else upper
  let a := adcs x.1.1 y.1.1 0
  let b := adcs x.1.2 y.1.2 a.2
  let c := adcs x.2.1 y.2.1 b.2
  let d := adcs x.2.2 y.2.2 c.2
  ((a.1,b.1),(c.1,d.1))

theorem encoded (n : Nat) (small : n < order) :
    recode (limbs n) = limbs (n+bias) ∧ n+bias < 2*16^63 := by
  unfold order at small
  have high : n/2^192%2^64 ≤ 2^63 := by omega
  have top : x8 = 0x0888888888888888 := by decide +kernel
  simp only [recode,limbs,high,↓reduceIte,lower,adcs,constants.1,top,x7,Prod.mk.injEq]
  omega

def correction : Nat → Nat
  | 0 => 0
  | j+1 => 16 * correction j + 8

theorem correction_eq : correction 63 = bias := by decide +kernel

def limb (n i : Nat) := n / 2^(64*i)%2^64

def cell (x : Field) : Nat → Nat
  | 0 => x.1.1
  | 1 => x.1.2
  | 2 => x.2.1
  | _ => x.2.2

theorem cell_eq (n j : Nat) (ok : j < 4) : cell (limbs n) j = limb n j := by
  obtain h|h|h|h : j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 := by omega
  · rw [h,limb,Nat.mul_zero,Nat.pow_zero,Nat.div_one]; rfl
  all_goals rw [h]; rfl

/-- X3 points at the base scalar S. Its two pairs are stored at SP + 32.
X1 points at the reduced challenge. The last two STPs use SP + 0. -/
def spill (s : Stack) (k t : Field) : Stack := fun i =>
  if i%8 ≠ 0 then s i
  else if i < 32 then cell k (i/8)
  else if i < 64 then cell t ((i-32)/8)
  else s i

def offset (base : Bool) := if base then 32 else 0

theorem access (s : Stack) (k t : Field) (base : Bool) (j : Nat) (bound : j < 4) :
    spill s k t (offset base+8*j) = cell (if base then t else k) j := by
  cases base <;> simp only [spill,offset,Bool.false_eq_true,↓reduceIte]
  all_goals
    split
    · omega
    split
    · first | omega | congr 1; omega
    split
    · first | omega | congr 1; omega
    · omega

def nibble (n i : Nat) := n / 16^i % 16

theorem bits (n i : Nat) :
    limb n (4*i/64) / 2^(4*i%64)%16 = nibble n i := by
  have remain : 4*i%64 + 4 ≤ 64 := by omega
  have divided : 2^(4*i%64)*2^(64-4*i%64) = (2^64 : Nat) := by
    rw [← Nat.pow_add,show 4*i%64 + (64-4*i%64) = 64 by omega]
  have divides : 16 ∣ 2^(64-4*i%64) := by
    refine ⟨2^(64-4*i%64-4),?_⟩
    change _ = 2^4*2^(64-4*i%64-4)
    rw [← Nat.pow_add,show 4+(64-4*i%64-4) = 64-4*i%64 by omega]
  rw [limb,← divided,Nat.mod_mul_right_div_self,Nat.mod_mod_of_dvd _ divides,
    Nat.div_div_eq_div_mul,← Nat.pow_add,show 64*(4*i/64)+4*i%64 = 4*i by omega,Nat.pow_mul]
  rfl


/-- LSR by six selects one of four u64s. The register shift uses only the
low six bits. LSR #60 on the top iteration needs no mask. -/
def digit (s : Stack) (base : Bool) (i : Nat) :=
  if i = 63 then s (offset base+24) / 2^60
  else s (offset base+8*(4*i/64)) / 2^(4*i%64) % 16

def packed (s : Stack) (k t : Nat) :=
  spill s (recode (limbs k)) (recode (limbs t))

theorem read (s : Stack) (k t : Nat) (hk : k < order) (ht : t < order) (base : Bool)
    (i : Nat) (bound : i < 64) :
    digit (packed s k t) base i = nibble ((if base then t else k)+bias) i := by
  rw [packed,(encoded k hk).1,(encoded t ht).1,digit]
  have same : (if base then limbs (t+bias) else limbs (k+bias)) =
      limbs ((if base then t else k)+bias) := by cases base <;> rfl
  split
  · rename_i top
    subst i
    rw [show 24 = 8*3 by decide,access _ _ _ _ _ (by decide),same,cell_eq _ _ (by decide)]
    rw [← bits]
    change limb _ 3 / 2^60 = limb _ 3 / 2^60 % 16
    unfold limb
    omega
  · have j : 4*i/64 < 4 := by omega
    rw [access _ _ _ _ _ j,same,cell_eq _ _ j,bits]

def loop (i : Nat) := decide (i < 63)
def signed (i d : Nat) : Int :=
  let m : Int := index (loop i) d
  if negative (loop i) d then -m else m

theorem signed_low (i d : Nat) (small : i < 63) : signed i d = (d : Int)-8 := by
  simp only [signed,loop,small,decide_true,index,negative,↓reduceIte,Bool.true_and,
    decide_eq_true_eq]
  split <;> omega

theorem signed_top (d : Nat) : signed 63 d = d := by rfl

/-- Horner reconstruction from the high nibble downwards. -/
def rebuild (stream : Nat → Nat) : Nat → Int
  | 0 => signed 63 (stream 63)
  | j+1 => 16 * rebuild stream j + signed (62-j) (stream (62-j))

theorem recover (stream : Nat → Nat) (n : Nat) (top : n < 2*16^63)
    (same : ∀ i, i < 64 → stream i = nibble n i) (j : Nat) (range : j ≤ 63) :
    rebuild stream j + correction j = (n / 16^(63-j) : Nat) := by
  induction j with
  | zero =>
    rw [rebuild,signed_top,same 63 (by decide),correction,nibble]
    omega
  | succ j ih =>
    have prev := ih (by omega)
    rw [rebuild,correction,signed_low _ _ (by omega),same _ (by omega),nibble]
    rw [show 63-j = (62-j)+1 by omega,Nat.pow_succ,← Nat.div_div_eq_div_mul] at prev
    rw [show 63-(j+1) = 62-j by omega]
    omega

def Stream (s : Stack) (base : Bool) (n : Nat) : Prop :=
  rebuild (digit s base) 63 = (n : Int) ∧
  ∀ i, i < 64 → GroupLookup.Valid (loop i) (digit s base i)

theorem stream (s : Stack) (k t : Nat) (hk : k < order) (ht : t < order) (base : Bool) :
    Stream (packed s k t) base (if base then t else k) := by
  have small : (if base then t else k) < order := by split <;> assumption
  have top := (encoded _ small).2
  have same := read s k t hk ht base
  constructor
  · have h := recover _ _ top same 63 (by decide)
    rw [correction_eq,Nat.sub_self,Nat.pow_zero,Nat.div_one] at h
    omega
  · intro i bound
    rw [same _ bound,GroupLookup.Valid,loop,nibble]
    by_cases below : i < 63
    · simp only [below,decide_true,↓reduceIte]
      exact Nat.mod_lt _ (by decide)
    · have hi : i = 63 := by omega
      rw [hi]
      change (_ / 16^63 % 16 : Nat) < 9
      omega


def setup : List Nat := [
  0xd29d2404,0xf2b41b24,0xf2cdf6a4,0xf2f8fea4,0xd2943aa5,0xf2ae1965,
  0xf2d73265,0xf2fc3205,0xb201e3e7,0xd10004e6,0x9240ece8]

/-- The two LDPs use X3 and X1 respectively. The store displacements
count eight-byte slots from the group SP. -/
def block (base : Bool) : List Nat :=
  let src := if base then 3 else 1
  let off := offset base/8
  [0xa9402c0a + src*32,0xa941340c + src*32,0xd2f00003,0xeb0d007f,
    0x9a8420ee,0x9a8520ef,0x9a8620f0,0x9a872111,0xab0e014a,0xba0f016b,
    0xba10018c,0x9a1101ad,0xa9002fea + off*32768,0xa90137ec + off*32768]

def wide (i : Nat) :=
  let w := fun j => (setup[i+j]?.getD 0)/32%65536
  w 0 + 2^16*w 1 + 2^32*w 2 + 2^48*w 3

theorem materialized : wide 0 = x4 ∧ wide 4 = x5 ∧
    x7 = 8*((2^64-1)/15) ∧ x8 = x7%2^60 := by decide +kernel

def Code (ws : List Nat) : Prop :=
  (ws.drop 6).take 39 = setup ++ block true ++ block false ∧
  (ws.drop 193).take 3 = [0xd2801f93,0xf9401fe0,0xd37cfc14] ∧
  (ws.drop 375).take 2 = [0xf9400fe0,0xd37cfc14] ∧
  ws[613]? = some 0xd1001273 ∧
  (ws.drop 617).take 5 = [0xd346fe60,0x910083e1,0xf8607822,0x9ad32443,0x92400c60] ∧
  (ws.drop 823).take 7 =
    [0xd346fe60,0xf8607be1,0x9ad32422,0x92400c40,0xf1002014,0xda942694,0xda9f23f5] ∧
  ws[1097]? = some 0xb5ffc393
  deriving Decidable

theorem sites : Code text := by exact ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

def execute (m : Process) (slide : Nat) (s : Stack) (k t : Nat) : Option Stack := do
  let ws ← ContextLink.words m (slide+entry) 5546
  guard (Code ws)
  return packed s k t

theorem fetch {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (s : Stack) (k t : Nat) :
    execute m slide s k t = some (packed s k t) := by
  simp only [execute,GroupLink.group h v,bind,Option.bind_some,guard,sites,↓reduceIte,pure]

/-- A fixed-base selection writes only its precomputed triple. Both digit
streams survive in the two disjoint slots below it. -/
theorem stable (s u : Stack) (same : ∀ j, j < 64 → u j = s j) (base : Bool) (i : Nat)
    (hi : i < 64) : digit u base i = digit s base i := by
  have off : offset base ≤ 32 := by cases base <;> decide
  rw [digit,digit,same _ (by omega),same _ (by omega)]

def Window (m : Process) (slide : Nat) (s : Stack) (i : Nat) : Prop :=
  let d := digit s true i
  ∃ t, GroupLookup.execute m slide (loop i) d s = some t ∧
    (∀ base j, j < 64 → digit t base j = digit s base j) ∧
    GroupBase.Represents (GroupLookup.reduced (GroupScan.triple (GroupLookup.loaded t)))
      (GroupLookup.sign (negative (loop i) d)
        (SignatureInput.scale (index (loop i) d) SignatureInput.basePoint))

def Checked : Prop :=
  ∀ m slide, GroupLink.Mapped m slide → ScalarLink.Valid slide →
  ∀ s k t, k < order → t < order →
  ∃ u, execute m slide s k t = some u ∧ (∀ j, 64 ≤ j → u j = s j) ∧
    Stream u false k ∧ Stream u true t ∧ (∀ i, i < 64 → Window m slide u i)

theorem checked : Checked := by
  intro m slide h v s k t hk ht
  have base : Stream (packed s k t) true t := stream s k t hk ht true
  refine ⟨_,fetch h v s k t,?_,stream s k t hk ht false,base,?_⟩
  · intro j hi
    unfold packed spill
    split <;> first | rfl | split <;> first | omega | split <;> first | omega | rfl
  · intro i bound
    obtain ⟨u,run,other,_,rep⟩ := GroupLookup.checked m slide h v _ _ (base.2 i bound) (packed s k t)
    exact ⟨u,run,stable _ _ (fun j small => other j (.inl small)),rep⟩

end Fastpq.Security.GroupRecode
