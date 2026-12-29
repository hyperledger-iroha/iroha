import FastpqGuardWiring
import FastpqGuardField

/-! Live data of the arm64 strict-key field slices. Memory offsets count
bytes above the strict frame's SP. Each input state sets just the registers
and stack cells read by its slice. The results retain the five actual output
limbs, including a possible unpropagated carry in limb two. -/
namespace Fastpq.Security.GuardLive
open StrictField (Fp Limbs B Tight)
open GuardInlineOps (State run put load)
set_option maxHeartbeats 1200000
set_option maxRecDepth 16384

/-- Register and stack entries outside a slice's live inputs are unused. -/
def blank : State := ⟨fun _ => 0, fun _ => 0⟩

def place (s : State) (p : Nat) (x : Limbs) : State :=
  {s with mem := fun i =>
    if i = p then x.a else if i = p+8 then x.b else if i = p+16 then x.c
    else if i = p+24 then x.d else if i = p+32 then x.e else s.mem i}

theorem placed (s : State) (p : Nat) (x : Limbs) : load (place s p x) p = x := by
  simp [load,place]

private def field (raw : Limbs) {expected : Fp} (h : raw = expected.raw) : Fp :=
  ⟨raw, h.symm ▸ expected.tight⟩

private theorem done (raw : Limbs) {expected : Fp} (h : raw = expected.raw) :
    field raw h = expected := by
  unfold field
  subst raw
  rfl

/-- Words 12–13 generate the bias used at 31 and 122. -/
def balanced (s : State) := run s GuardInlineOps.balance

theorem balanced_eq (s : State) : balanced s = GuardInline.bias s :=
  GuardInline.initialized s

def deltaAt (s : State) := load (run (balanced s) GuardInlineOps.delta) 136

theorem delta_raw (s : State) (x : Fp) (a : load s 96 = x.raw) :
    deltaAt s = (GuardCarry.sub GuardConstants.unit x).raw := by
  rw [deltaAt,balanced_eq,GuardWiring.first,a,GuardInline.reverse_eq]
  rfl

def delta (x : Fp) : Fp :=
  field (deltaAt (place blank 96 x.raw)) (delta_raw _ x (placed ..))

theorem delta_eq (x : Fp) : delta x = GuardCarry.sub GuardConstants.unit x :=
  done _ (delta_raw _ x (placed ..))

def incrAt (s : State) := load (run (put s 19 19) GuardInlineOps.unit) 176

theorem incr_raw (s : State) (x : Fp) (a : load s 304 = x.raw) :
    incrAt s = (GuardCarry.add GuardConstants.unit x).raw := by
  rw [incrAt,GuardInline.incremented,a,GuardInline.increment_eq]
  rfl

def incr (x : Fp) : Fp :=
  field (incrAt (place blank 304 x.raw)) (incr_raw _ x (placed ..))

theorem incr_eq (x : Fp) : incr x = GuardCarry.add GuardConstants.unit x :=
  done _ (incr_raw _ x (placed ..))

def offsetState (s : State) := run (balanced s) GuardInlineOps.offset

theorem offset_raw (s : State) (x : Fp) (a : load s 56 = x.raw) :
    load (offsetState s) 216 = (GuardCarry.sub GuardConstants.unit x).raw := by
  rw [offsetState,balanced_eq,GuardWiring.second,a,GuardInline.reverse_eq]
  rfl

def offset (x : Fp) : Fp :=
  field (load (offsetState (place blank 56 x.raw)) 216) (offset_raw _ x (placed ..))

theorem offset_eq (x : Fp) : offset x = GuardCarry.sub GuardConstants.unit x :=
  done _ (offset_raw _ x (placed ..))

/-- X29 points to SP+576. Word 201 supplies W14 = 19. -/
def twiceState (s : State) :=
  run (put (put s 29 576) 14 19) GuardInlineOps.twiceU

theorem twiceU_raw (s : State) (x : Fp) (a : load s 440 = x.raw) :
    GuardInline.temporary (twiceState s) = (GuardCarry.double x).raw := by
  rw [twiceState,GuardInline.doubledU,a]
  rfl

def twiceU (x : Fp) : Fp :=
  field (GuardInline.temporary (twiceState (place blank 440 x.raw))) (twiceU_raw _ x (placed ..))

theorem twiceU_eq (x : Fp) : twiceU x = GuardCarry.double x :=
  done _ (twiceU_raw _ x (placed ..))

/-- The first root is spilled in reversed pair order at 24 and 32.
Its last word remains live in X25 until word 225 stores it at 16. -/
def rootSlots (s : State) (x : Limbs) : State :=
  {s with mem := fun i =>
    if i = 32 then x.a else if i = 24 then x.b else if i = 40 then x.c
    else if i = 48 then x.d else if i = 16 then x.e else s.mem i}

theorem spilled (s : State) (x : Limbs) :
    GuardInline.rootInput (rootSlots s x) = x := by rfl

def rootAt (s : State) := load (run (put s 19 19) GuardInlineOps.twiceRoot) 304

theorem twiceRoot_raw (s : State) (x : Fp) (a : GuardInline.rootInput s = x.raw) :
    rootAt s = (GuardCarry.double x).raw := by
  rw [rootAt,GuardInline.doubledRoot,a]
  rfl

def twiceRoot (x : Fp) : Fp :=
  field (rootAt (rootSlots blank x.raw)) (twiceRoot_raw _ x (spilled ..))

theorem twiceRoot_eq (x : Fp) : twiceRoot x = GuardCarry.double x :=
  done _ (twiceRoot_raw _ x (spilled ..))

def temp (s : State) (x : Limbs) : State :=
  put (put (put (put (put s 24 x.a) 25 x.b) 26 x.c) 27 x.d) 28 x.e

theorem temp_eq (s : State) (x : Limbs) : GuardInline.temporary (temp s x) = x := by rfl

def sumState (s : State) := run s GuardInlineOps.plusU

theorem plusU_raw (s : State) (x y : Fp) (a : GuardInline.temporary s = x.raw)
    (b : load s 304 = y.raw) :
    GuardInline.pending (sumState s) = (GuardCarry.add x y).raw := by
  rw [sumState,GuardInline.addedU,a,b]
  rfl

def plusU (x y : Fp) : Fp :=
  field (GuardInline.pending (sumState (temp (place blank 304 y.raw) x.raw)))
    (plusU_raw (temp (place blank 304 y.raw) x.raw) x y (temp_eq ..) (placed blank 304 y.raw))

theorem plusU_eq (x y : Fp) : plusU x y = GuardCarry.add x y :=
  done _ (plusU_raw (temp (place blank 304 y.raw) x.raw) x y (temp_eq ..) (placed blank 304 y.raw))

/-- At the subtraction boundary the live value of limb two includes X21's
carry. This representation records the low part in X26. -/
def diffAt (s : State) :=
  load (run (GuardInline.beforeSub s) GuardInlineOps.subtract) 360

theorem minusU_raw (s : State) (x y : Fp) (a : GuardInline.pending s = x.raw)
    (b : load s 400 = y.raw) :
    diffAt s = (GuardCarry.sub x y).raw := by
  have hx : Tight (GuardInline.pending s) := by rw [a];exact x.tight
  have hy : Tight (load s 400) := by rw [b];exact y.tight
  rw [diffAt,GuardWiring.strictDifference _ hx hy,a,b]
  rfl

def carryState (s : State) (x : Limbs) :=
  put (put (temp s x) 26 (x.c-x.c/B)) 21 (x.b%B + x.c/B*B)

theorem carry_eq (s : State) (x : Fp) :
    GuardInline.pending (carryState s x.raw) = x.raw := by
  have h := x.tight.2.2.1
  change Limbs.mk x.raw.a x.raw.b (GuardCarry.next (x.raw.c-x.raw.c/B) (x.raw.b%B + x.raw.c/B*B))
    x.raw.d x.raw.e = x.raw
  have step : GuardCarry.next (x.raw.c-x.raw.c/B) (x.raw.b%B + x.raw.c/B*B) = x.raw.c := by
    simp only [GuardCarry.next,GuardCarry.plus,B] at *
    omega
  rw [step]

def minusU (x y : Fp) : Fp :=
  field (diffAt (carryState (place blank 400 y.raw) x.raw))
    (minusU_raw (carryState (place blank 400 y.raw) x.raw) x y (carry_eq ..) (placed blank 400 y.raw))

theorem minusU_eq (x y : Fp) : minusU x y = GuardCarry.sub x y :=
  done _ (minusU_raw (carryState (place blank 400 y.raw) x.raw) x y (carry_eq ..) (placed blank 400 y.raw))

/-- Registers 23,22,27,28,24 carry the field element also saved at SP+216.
X23 and X22 can retain high bits. Only their masked versions are stored. -/
theorem offset_registers (s : State) :
    GuardWiring.inputA (offsetState s) = load (offsetState s) 216 ∧
    (offsetState s).r 19 = (offsetState s).r 23%B ∧
    (offsetState s).r 26 = (offsetState s).r 22%B := by
  simp only [offsetState,GuardWiring.inputA,load,run,GuardInlineOps.offset,
    List.foldl_cons,List.foldl_nil,GuardInlineOps.step,put,GuardInlineOps.store,
    GuardInlineOps.atPair,GuardInlineOps.addr,↓reduceIte,Nat.reduceAdd,Nat.reduceMul,
    Nat.reduceEqDiff,Nat.reduceLT,and_self]

def Low (x : Fp) := x.raw.a < B ∧ x.raw.b < B

theorem offset_low (x : Fp) : Low (offset x) := by
  let s := offsetState (place blank 56 x.raw)
  change (load s 216).a < B ∧ (load s 216).b < B
  rw [← (offset_registers (place blank 56 x.raw)).1]
  exact ⟨Nat.mod_lt _ (by decide : 0 < B),Nat.mod_lt _ (by decide : 0 < B)⟩

def packedState (s : State) (x : Limbs) :=
  put (put (put (put (put s 23 x.a) 22 x.b) 27 x.c) 28 x.d) 24 x.e

theorem packed_input (s : State) (x : Fp) (h : Low x) :
    GuardWiring.inputA (packedState s x.raw) = x.raw := by
  change Limbs.mk (x.raw.a%B) (x.raw.b%B) x.raw.c x.raw.d x.raw.e = x.raw
  rw [Nat.mod_eq_of_lt h.1,Nat.mod_eq_of_lt h.2]

def first (s : State) := run (GuardWiring.beforeA s) GuardInlineOps.packA
def second (s : State) := run (put s 14 19) GuardInlineOps.packB

theorem first_raw (s : State) (x : Fp) (a : GuardWiring.inputA s = x.raw) :
    GuardWiring.between (first s) = (GuardCarry.double x).raw := by
  have h : Tight (GuardWiring.inputA s) := by rw [a];exact x.tight
  rw [first,GuardWiring.firstRaw _ h,a]
  rfl

theorem second_raw (s : State) (x : Fp) (a : GuardWiring.between s = x.raw) :
    load (second s) 304 = (GuardCarry.double x).raw := by
  have h : Tight (GuardWiring.between s) := by rw [a];exact x.tight
  rw [second,GuardWiring.secondRaw _ h,a]
  rfl

def quadAt (s : State) := load (second (first s)) 304

theorem quad_raw (s : State) (x : Fp) (a : GuardWiring.inputA s = x.raw) :
    quadAt s = (GuardCarry.double (GuardCarry.double x)).raw :=
  second_raw _ _ (first_raw s x a)

/-- Outside the range of the offset instructions, extend the function to
tight limbs with the unpacked doubling instructions. The actual execution
always uses the two packed slices by offset_low. -/
def quad (x : Fp) : Fp :=
  if h : x.raw.a < B ∧ x.raw.b < B then
    field (quadAt (packedState blank x.raw)) (quad_raw _ x (packed_input blank x h))
  else twiceU (twiceU x)

theorem quad_eq (x : Fp) : quad x = GuardCarry.double (GuardCarry.double x) := by
  unfold quad
  split
  · rename_i h
    exact done _ (quad_raw _ x (packed_input blank x h))
  · rw [twiceU_eq,twiceU_eq]

/-- The actual unmasked live registers of the subtraction can be consumed
directly by the two double slices. This execution uses the packed arm. -/
theorem quad_offset (x : Fp) :
    (quad (offset x)).raw = quadAt (offsetState (place blank 56 x.raw)) := by
  have source : GuardWiring.inputA (offsetState (place blank 56 x.raw)) = (offset x).raw :=
    (offset_registers _).1
  have low : (offset x).raw.a < B ∧ (offset x).raw.b < B := offset_low x
  simp only [quad,low,quad_raw _ _ source]
  exact quad_raw _ _ (packed_input blank _ low)

/-- The second doubling at words 268–289 leaves the pending carry
untouched. In particular X21 is still read by word 304. -/
theorem pending_after_pack (s : State) :
    GuardInline.pending (second s) = GuardInline.pending s := by
  simp only [second,GuardInline.pending,run,GuardInlineOps.packB,
    List.foldl_cons,List.foldl_nil,GuardInlineOps.step,put,GuardInlineOps.store,
    ↓reduceIte,Nat.reduceEqDiff]

theorem placed_pending (s : State) (p : Nat) (z : Limbs) :
    GuardInline.pending (place s p z) = GuardInline.pending s := by rfl

theorem minus_sum (x y z : Fp) :
    (minusU (plusU x y) z).raw = diffAt
      (place (second (sumState (temp (place blank 304 y.raw) x.raw))) 400 z.raw) := by
  let a := sumState (temp (place blank 304 y.raw) x.raw)
  have live : GuardInline.pending (place (second a) 400 z.raw) = (plusU x y).raw :=
    (placed_pending (second a) 400 z.raw).trans (pending_after_pack a)
  exact (congrArg Fp.raw (minusU_eq (plusU x y) z)).trans
    (minusU_raw (place (second a) 400 z.raw) (plusU x y) z live (placed ..)).symm

/-- At word 190 the first root's top limb still lives in X25. -/
def rootBefore (s : State) : Limbs :=
  ⟨s.mem 32,s.mem 24,s.mem 40,s.mem 48,s.r 25⟩

open GuardInlineOps (step store atPair addr)

theorem first_keeps (s : State) :
    load (first s) 440 = load s 440 ∧ rootBefore (first s) = rootBefore s := by
  simp only [load,rootBefore,first,GuardWiring.beforeA,run,GuardInlineOps.packA,
    List.foldl_cons,List.foldl_nil,step,put,store,addr,
    ↓reduceIte,Nat.reduceAdd,Nat.reduceEqDiff,and_self]

theorem twice_keeps (s : State) :
    GuardWiring.between (twiceState s) = GuardWiring.between s ∧
    GuardInline.rootInput (twiceState s) = rootBefore s := by
  simp only [GuardWiring.between,GuardInline.rootInput,rootBefore,twiceState,
    run,GuardInlineOps.twiceU,List.foldl_cons,List.foldl_nil,step,put,store,addr,
    ↓reduceIte,Nat.reduceAdd,Nat.reduceEqDiff,and_self]

theorem sum_keeps (s : State) :
    GuardWiring.between (sumState s) = GuardWiring.between s ∧
    GuardInline.rootInput (sumState s) = GuardInline.rootInput s := by
  simp only [GuardWiring.between,GuardInline.rootInput,sumState,run,GuardInlineOps.plusU,
    List.foldl_cons,List.foldl_nil,step,put,↓reduceIte,Nat.reduceEqDiff,and_self]

theorem second_keeps (s : State) :
    GuardInline.rootInput (second s) = GuardInline.rootInput s := by
  simp only [GuardInline.rootInput,second,run,GuardInlineOps.packB,
    List.foldl_cons,List.foldl_nil,step,put,store,atPair,addr,
    ↓reduceIte,Nat.reduceAdd,Nat.reduceEqDiff,Nat.reduceMul,Nat.reduceLT]

def subState (s : State) := run (GuardInline.beforeSub s) GuardInlineOps.subtract

theorem sub_keeps (s : State) :
    GuardInline.rootInput (subState s) = GuardInline.rootInput s := by
  simp only [GuardInline.rootInput,subState,GuardInline.beforeSub,GuardInline.bias,
    run,GuardInlineOps.subtract,List.foldl_cons,List.foldl_nil,step,put,store,atPair,addr,
    ↓reduceIte,Nat.reduceAdd,Nat.reduceSub,Nat.reduceEqDiff,Nat.reduceMul,Nat.reduceLT]

theorem keep304 (s : State) (c : Limbs) :
    GuardWiring.between (place s 304 c) = GuardWiring.between s ∧
    GuardInline.rootInput (place s 304 c) = GuardInline.rootInput s := by
  exact ⟨rfl,rfl⟩

theorem keep400 (s : State) (p : Limbs) :
    GuardInline.rootInput (place s 400 p) = GuardInline.rootInput s := by rfl

/-- The first product call returns c at SP+304, the second returns p
at SP+400. Model their writes on the caller's live frame. The inlined
calculations before and after each call share one register/limb state. -/
def middle (s : State) (c : Fp) :=
  sumState (place (twiceState (first s)) 304 c.raw)

def finish (s : State) (c p : Fp) := subState (place (second (middle s c)) 400 p.raw)

theorem middle_keeps (s : State) (c : Fp) :
    GuardWiring.between (middle s c) = GuardWiring.between (first s) ∧
    GuardInline.rootInput (middle s c) = rootBefore s := by
  have sum := sum_keeps (place (twiceState (first s)) 304 c.raw)
  have args := keep304 (twiceState (first s)) c.raw
  have twice := twice_keeps (first s)
  exact ⟨sum.1.trans (args.1.trans twice.1),
    sum.2.trans (args.2.trans (twice.2.trans (first_keeps s).2))⟩

theorem placed_temp (s : State) (p : Nat) (x : Limbs) :
    GuardInline.temporary (place s p x) = GuardInline.temporary s := by rfl

theorem middle_sum (s : State) (u c : Fp) (h : load s 440 = u.raw) :
    GuardInline.pending (middle s c) = (GuardCarry.add (GuardCarry.double u) c).raw := by
  have a := twiceU_raw (first s) u ((first_keeps s).1.trans h)
  exact plusU_raw (place (twiceState (first s)) 304 c.raw) (GuardCarry.double u) c
    ((placed_temp (twiceState (first s)) 304 c.raw).trans a)
    (placed (twiceState (first s)) 304 c.raw)

theorem finish_root (s : State) (c p : Fp) :
    GuardInline.rootInput (finish s c p) = rootBefore s := by
  have k := keep400 (second (middle s c)) p.raw
  exact (sub_keeps (place (second (middle s c)) 400 p.raw)).trans
    (k.trans ((second_keeps (middle s c)).trans (middle_keeps s c).2))

/-- All three results survive the interleaving of the two packed doubles
with 2u, the sum, the subtraction and the spill of the first root. -/
theorem joined (s : State) (e u r c p : Fp)
    (ha : GuardWiring.inputA s = e.raw) (hu : load s 440 = u.raw)
    (hr : rootBefore s = r.raw) :
    load (second (middle s c)) 304 = (GuardCarry.double (GuardCarry.double e)).raw ∧
    load (finish s c p) 360 = (GuardCarry.sub (GuardCarry.add (GuardCarry.double u) c) p).raw ∧
    rootAt (finish s c p) = (GuardCarry.double r).raw := by
  have h := ((middle_keeps s c).1).trans (first_raw s e ha)
  have carry := (pending_after_pack (middle s c)).trans (middle_sum s u c hu)
  have live := (placed_pending (second (middle s c)) 400 p.raw).trans carry
  have diff := minusU_raw (place (second (middle s c)) 400 p.raw)
    (GuardCarry.add (GuardCarry.double u) c) p live (placed (second (middle s c)) 400 p.raw)
  exact ⟨second_raw (middle s c) (GuardCarry.double e) h, diff,
    twiceRoot_raw (finish s c p) r ((finish_root s c p).trans hr)⟩

structure Checked : Prop where
  sites : GuardInlineOps.Linked
  delta : ∀ x, GuardLive.delta x = GuardCarry.sub GuardConstants.unit x
  incr : ∀ x, GuardLive.incr x = GuardCarry.add GuardConstants.unit x
  offset : ∀ x, GuardLive.offset x = GuardCarry.sub GuardConstants.unit x
  twiceU : ∀ x, GuardLive.twiceU x = GuardCarry.double x
  twiceRoot : ∀ x, GuardLive.twiceRoot x = GuardCarry.double x
  plusU : ∀ x y, GuardLive.plusU x y = GuardCarry.add x y
  minusU : ∀ x y, GuardLive.minusU x y = GuardCarry.sub x y
  quad : ∀ x, GuardLive.quad x = GuardCarry.double (GuardCarry.double x)
  bounds : ∀ x, Low (GuardLive.offset x)
  packed : ∀ x, (GuardLive.quad (GuardLive.offset x)).raw =
    quadAt (offsetState (place blank 56 x.raw))
  delayed : ∀ x y z, (GuardLive.minusU (GuardLive.plusU x y) z).raw = diffAt
    (place (second (sumState (temp (place blank 304 y.raw) x.raw))) 400 z.raw)
  registerFlow : ∀ (s : State) (e u r c p : Fp),
    GuardWiring.inputA s = e.raw → load s 440 = u.raw → rootBefore s = r.raw →
    load (second (middle s c)) 304 = (GuardCarry.double (GuardCarry.double e)).raw ∧
    load (finish s c p) 360 = (GuardCarry.sub (GuardCarry.add (GuardCarry.double u) c) p).raw ∧
    rootAt (finish s c p) = (GuardCarry.double r).raw

theorem checked : Checked :=
  ⟨GuardInlineOps.sites,delta_eq,incr_eq,offset_eq,twiceU_eq,twiceRoot_eq,plusU_eq,
    minusU_eq,quad_eq,offset_low,quad_offset,minus_sum,joined⟩

end Fastpq.Security.GuardLive
