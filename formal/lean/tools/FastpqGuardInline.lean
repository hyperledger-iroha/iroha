import FastpqGuardInlineOps

/-! Each slice is parameterized by its entry limb memory. The frame
pointer is SP+288 in preimage and SP+576 in the strict predicate.
The slice interface names the live registers crossing intervening calls.
GuardWiring proves the subtraction and packed BFI slices.
TODO: prove frame preservation between adjacent calls. -/
namespace Fastpq.Security.GuardInline
open StrictField (Fp Limbs B Tight)
open GuardInlineOps (State run put load)
open GuardCarry (fold base plus minus next)
set_option maxHeartbeats 2600000
set_option maxRecDepth 24000

private theorem constant (s : State) (ops : List GuardInlineOps.Op) :
    run s (.negImm 8 38 :: .movk 8 :: ops) =
      run (put (put s 8 (2^64-38)) 8 base) ops := by
  have eq : (2^64-38)%2^48 + 15*2^48 = base := by decide +kernel
  rw [← eq]
  rfl

def bias (s : State) := put (put s 20 (2^64-37)) 20 (base+1)

theorem initialized (s : State) : run s GuardInlineOps.balance = bias s := by
  have eq : (2^64-37)%2^48 + 15*2^48 = base+1 := by decide +kernel
  rw [bias,← eq]
  rfl

theorem saved (s : State) : (bias s).r 20 = base+1 := by rfl

theorem initialDouble (s : State) :
    load (run (put s 29 288) GuardInlineOps.twiceE) 160 =
      GuardCarry.doubleRaw (load s (s.r 2)) := by rfl

def pre (s : State) := put s 22 19

theorem added (s : State) :
    load (run (pre s) GuardInlineOps.addition) 120 =
      GuardCarry.addRaw (load s (s.r 21)) (load s 80) := by rfl

def reverse (x : Limbs) := fold (GuardCarry.reversed x (base+1))

theorem reverse_eq (x : Fp) : reverse x.raw = (GuardCarry.sub StrictField.oneF x).raw := by
  have eq : GuardCarry.reversed x.raw (base+1) =
      StrictField.chain (StrictField.sub StrictField.oneF.raw x.raw) :=
    GuardCarry.reversed_eq _ x.tight 1 (by decide)
  change reverse x.raw = GuardCarry.subRaw StrictField.oneF.raw x.raw
  rw [reverse,eq,GuardCarry.subRaw_eq _ _ StrictField.oneF.tight x.tight]
  exact GuardCarry.folded _ (StrictField.sub_safe StrictField.oneF.tight x.tight).1

def increment (x : Limbs) :=
  fold (GuardCarry.propagate ⟨plus x.a 1,x.b,x.c,x.d,x.e⟩)

theorem incremented (s : State) :
    load (run (put s 19 19) GuardInlineOps.unit) 176 = increment (load s 304) := by rfl

theorem increment_eq (x : Fp) : increment x.raw = (GuardCarry.add StrictField.oneF x).raw := by
  have b : ∀ y : Nat, y ≤ B → plus y 0 = y := by
    intro y h
    unfold B at h
    exact Nat.mod_eq_of_lt (by omega)
  have e : GuardCarry.joined StrictField.one x.raw =
      ⟨plus x.raw.a 1,x.raw.b,x.raw.c,x.raw.d,x.raw.e⟩ := by
    obtain ⟨_,b₁,b₂,b₃,b₄⟩ := x.tight
    simp only [GuardCarry.joined,StrictField.one,b _ b₁,b _ b₂,b _ b₃,b _ b₄]
  change increment x.raw = GuardCarry.addRaw StrictField.one x.raw
  rw [GuardCarry.addRaw,e]
  rfl

def temporary (s : State) : Limbs := ⟨s.r 24,s.r 25,s.r 26,s.r 27,s.r 28⟩

theorem doubledU (s : State) :
    temporary (run (put (put s 29 576) 14 19) GuardInlineOps.twiceU) =
      GuardCarry.doubleRaw (load s 440) := by rfl

def rootInput (s : State) : Limbs := ⟨s.mem 32,s.mem 24,s.mem 40,s.mem 48,s.mem 16⟩

theorem doubledRoot (s : State) :
    load (run (put s 19 19) GuardInlineOps.twiceRoot) 304 =
      GuardCarry.doubleRaw (rootInput s) := by rfl

/-- The last carry into limb two is delayed until word 304. -/
def pending (s : State) : Limbs :=
  ⟨s.r 24,s.r 25,next (s.r 26) (s.r 21),s.r 27,s.r 28⟩

private def mixed (x y : Limbs) : Limbs :=
  ⟨plus y.a x.a,plus x.b y.b,plus x.c y.c,plus y.d x.d,plus y.e x.e⟩

theorem addedU (s : State) :
    pending (run s GuardInlineOps.plusU) = GuardCarry.addRaw (temporary s) (load s 304) := by
  have e : pending (run s GuardInlineOps.plusU) =
      fold (GuardCarry.propagate (mixed (temporary s) (load s 304))) := by rfl
  have eq (x y : Limbs) : mixed x y = GuardCarry.joined x y := by
    simp only [mixed,GuardCarry.joined,plus,Nat.add_comm]
  rw [e,eq]
  rfl

def special (x y : Limbs) :=
  let z := plus (base+1) x.a
  let a := plus (2^64-1-y.a) z
  let low := (B-1) &&& (2^64-1-minus y.a z)
  GuardCarry.normalize (GuardCarry.difference x y a) low

def beforeSub (s : State) := put (put (bias s) 19 19) 29 576

/-- MVN with the extra unit in X20 supplies the full first limb.
BIC with the low 51-bit mask reconstructs its residue after X10
has been reused for the next pair of loads. -/
theorem special_eq (x y : Limbs) (hx : Tight x) (hy : Tight y) :
    special x y = GuardCarry.subRaw x y := by
  have a := hx.1
  have b := hy.1
  unfold B at a b
  let z := plus (base+1) x.a
  have high : plus (2^64-1-y.a) z = plus (minus x.a y.a) base := by
    simp only [z,base,plus,minus]
    omega
  have low : (B-1) &&& (2^64-1-minus y.a z) = plus (minus x.a y.a) base%B := by
    rw [Nat.and_comm,B,Nat.and_two_pow_sub_one_eq_mod]
    simp only [z,base,plus,minus]
    omega
  unfold special
  dsimp only
  change GuardCarry.normalize (GuardCarry.difference x y (plus (2^64-1-y.a) z))
    ((B-1) &&& (2^64-1-minus y.a z)) = _
  rw [high,low]
  rfl


structure Checked : Prop where
  sites : GuardInlineOps.Linked
  arithmetic : GuardCarry.Checked
  doubling : ∀ s, load (run (put s 29 288) GuardInlineOps.twiceE) 160 =
    GuardCarry.doubleRaw (load s (s.r 2))
  summing : ∀ s, load (run (pre s) GuardInlineOps.addition) 120 =
    GuardCarry.addRaw (load s (s.r 21)) (load s 80)
  last : ∀ s, load (run (put s 19 19) GuardInlineOps.twiceRoot) 304 =
    GuardCarry.doubleRaw (rootInput s)
  bias : ∀ x y, Tight x → Tight y → special x y = GuardCarry.subRaw x y

theorem checked : Checked :=
  ⟨GuardInlineOps.sites,GuardCarry.checked,initialDouble,added,doubledRoot,special_eq⟩

end Fastpq.Security.GuardInline
