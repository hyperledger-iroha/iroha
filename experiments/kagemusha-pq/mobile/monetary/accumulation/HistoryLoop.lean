import HistoryRoute

/-!
The arithmetic loops in histories. This assumes bit decomposition has
already returned the unique bounded slot/sequence digits, the selectors
are Boolean, and empty tests are exact. No claim about hash or signature
verification, non-arithmetic witness generation or cryptographic binding.
-/
namespace HistoryLoop
open HistoryRoute Lean.Grind
open scoped Classical
variable {K : Type} [Field K]

def bit (b : Bool) : K := if b then 1 else 0

def advance (n : Nat) (q : Nat → K) (b : Bool) (i : Nat) :=
  if i < n then q i - bit b*q i else bit b*q (i-n)

def pick (k i : Nat) : K := if i = k then 1 else 0

theorem addBit (n k : Nat) (b : Bool) (hk : k < n) :
    advance n (pick k) b = (pick (k+b.toNat*n) : Nat → K) := by
  funext i
  cases b <;>
    simp only [advance,pick, bit, Bool.toNat_true, Bool.toNat_false, Bool.false_eq_true,
               if_true, if_false, Nat.one_mul, Nat.zero_mul, Nat.add_zero] <;>
    grind

def loop : List Bool → Nat → (Nat → K) → (Nat → K)
  | [],_,q => q
  | b::bs,n,q => loop bs (n+n) (advance n q b)

def pack : List Bool → Nat → Nat → Nat
  | [],_,k => k
  | b::bs,n,k => pack bs (n+n) (k+b.toNat*n)

theorem invariant (bits : List Bool) (n k : Nat) (hk : k < n) :
    loop bits n (pick k) = (pick (pack bits n k) : Nat → K) := by
  induction bits generalizing n k with
  | nil => rfl
  | cons b bs ih =>
    rw [loop,pack,addBit _ _ _ hk]
    apply ih
    cases b <;> simp <;> omega

def index (slot : Fin 4) (seq : Fin 8) : Slots :=
  ⟨slot.val * 8 + seq.val, by omega⟩

def bits (slot : Fin 4) (seq : Fin 8) :=
  [seq.val.testBit 0, seq.val.testBit 1, seq.val.testBit 2,
   slot.val.testBit 0, slot.val.testBit 1]

theorem indexPack : ∀ slot seq,
    pack (bits slot seq) 1 0 = (index slot seq).val := by decide

def hot (slot : Fin 4) (seq : Fin 8) (i : Slots) : K :=
  loop (bits slot seq) 1 (pick 0) i.val

theorem hotExact (slot : Fin 4) (seq : Fin 8) :
    hot slot seq = (oneHot (index slot seq) : Routing K) := by
  funext i
  unfold hot
  rw [invariant _ _ _ (by decide),indexPack]
  simp [pick,oneHot,Fin.ext_iff]

noncomputable def occupied (a : Row K) : K := if a = empty then 0 else 1
noncomputable def prepare (a b : Table K) (i : Slots) : K :=
  occupied (a i) - occupied (b i)

variable {half : K} (two : 2*half=1)

include two in
theorem prepareRow (a b h : Row K) (ok : inherited a b h) :
    let t := occupied a - occupied b
    check half 0 t (t*t) a b h := by
  dsimp only
  rw [alternatives two]
  unfold occupied inherited at *
  by_cases z : h = empty
  · have : a = empty ∧ b = empty := by grind
    right; right
    rw [if_pos this.1,if_pos this.2]
    grind
  · rcases ok with ⟨a1,b1⟩ | ⟨a1,b1⟩ | ⟨a1,b1⟩
    · left
      rw [a1,b1,if_neg z,if_pos rfl]
      grind
    · right; left
      rw [a1,b1,if_pos rfl,if_neg z]
      grind
    · right; right
      rw [a1,b1,if_neg z]
      grind

include two in
theorem prepared (k : Slots) (a b h : Table K) (N : Row K)
    (good : step k a b h N) :
    rules half k a b h N (prepare a b) (fun i => prepare a b i * prepare a b i) := by
  obtain ⟨nz,head,ha,hb,other⟩ := good
  refine ⟨nz,?_,?_⟩
  · intro i
    by_cases same : i=k
    · subst i; rw [head]
    · rw [oneHot,if_neg same,zeroScale,zeroScale]
  · intro i
    by_cases same : i=k
    · subst i
      rw [oneHot,if_pos rfl,inserted]
      simp only [prepare,ha,hb]
      grind
    · rw [oneHot,if_neg same]
      exact prepareRow two (a i) (b i) (h i) (other i same)

noncomputable def zeroBit (x : K) := if x = 0 then (1 : K) else 0

noncomputable def vacancy (N : Row K) :=
  (((1 * zeroBit (N 0)) * zeroBit (N 1)) * zeroBit (N 2)) * zeroBit (N 3)

theorem newHead (N : Row K) : vacancy N = 0 ↔ N ≠ empty := by
  have all : N = empty ↔ N 0 = 0 ∧ N 1 = 0 ∧ N 2 = 0 ∧ N 3 = 0 := by
    constructor
    · intro h
      rw [h]
      exact ⟨rfl,rfl,rfl,rfl⟩
    · intro h
      funext i
      have index : ∀ i : Fin 4, i=0 ∨ i=1 ∨ i=2 ∨ i=3 := by decide
      rcases index i with rfl | rfl | rfl | rfl <;> unfold empty <;> grind
  unfold vacancy zeroBit
  grind

theorem effective (b : Bool) (w : Table K) (i : Slots) (j : Fin 4) :
    bit b * w i j = keep b w i j := by
  cases b <;> simp only [bit, keep, Bool.false_eq_true, if_false, if_true,empty] <;> grind

/-- The four residuals per branch and the two products per trit.
The actual field multiplier consumes t² as the next multiplication input. -/
def circuit (half : K) (slot : Fin 4) (seq : Fin 8) (a b h : Table K)
    (own receive : Bool) (N : Row K) (t : Routing K) :=
  vacancy N = 0 ∧
  (∀ j, sumOver (fun i => hot slot seq i * h i j) (List.finRange 32) = N j) ∧
  ∀ i, let e : K := hot slot seq i
       let u := t i * t i
       let retain := 1 - e
       t i * (u - retain) = 0 ∧
       (∀ j, (retain - half*(u-t i)) * h i j = bit own * a i j) ∧
       (∀ j, (retain - half*(u+t i)) * h i j = bit receive * b i j)

theorem loopIff (half : K) (slot : Fin 4) (seq : Fin 8) (a b h : Table K)
    (own receive : Bool) (N : Row K) (t : Routing K) :
    circuit half slot seq a b h own receive N t ↔
    rules half (index slot seq) (keep own a) (keep receive b) h N t (fun i => t i * t i) := by
  unfold circuit rules
  simp only [hotExact,newHead,lastHead,effective]
  have rewrite (e u : K) : u - (1 - e) = u + e - 1 := by grind
  simp only [check,trit,left,right,scale,funext_iff,rewrite,true_and]

include two in
theorem loopSound (slot : Fin 4) (seq : Fin 8) (a b h : Table K)
    (own receive : Bool) (N : Row K) (t : Routing K)
    (ok : circuit half slot seq a b h own receive N t) :
    step (index slot seq) (keep own a) (keep receive b) h N :=
  sound two _ _ _ _ _ _ _ ((loopIff _ _ _ _ _ _ _ _ _ _).mp ok)

include two in
theorem loopComplete (slot : Fin 4) (seq : Fin 8) (a b h : Table K)
    (own receive : Bool) (N : Row K)
    (ok : step (index slot seq) (keep own a) (keep receive b) h N) :
    circuit half slot seq a b h own receive N (prepare (keep own a) (keep receive b)) :=
  (loopIff _ _ _ _ _ _ _ _ _ _).mpr (prepared two _ _ _ _ _ ok)

#print axioms invariant
#print axioms indexPack
#print axioms hotExact
#print axioms prepared
#print axioms newHead
#print axioms loopIff
#print axioms loopSound
#print axioms loopComplete
end HistoryLoop
