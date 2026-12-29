import FastpqGuardOpeningCode

/-! Live strict-key bytes and registers through the product at word 155.
The key is the borrowed 32-byte slice. Helper calls use the previously
checked argument and return projections. Scratch below SP, discarded
volatile registers, and the saved-register area are outside this view. -/
namespace Fastpq.Security.GuardOpening
open StrictField (Fp Limbs B)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open GuardPre (read write bytes)
open GuardInlineOps (State load run)
open GuardText (curveEntry zeroEntry differenceEntry)
set_option maxRecDepth 32768
set_option maxHeartbeats 2300000

abbrev Reg := Nat → Nat
abbrev Machine := Stack × Reg

def delta (y : Fp) := GuardLive.delta (GuardField.once y)
def denom (y : Fp) :=
  GuardLive.incr (GuardProduct.run GuardConstants.curve (GuardField.once y))
def u (y : Fp) := GuardProduct.run GuardConstants.difference (delta y)
def e (y : Fp) := GuardLive.offset y

def accepted (key : Bytes) (y : Fp) :=
  GuardCanonical.run key && !(GuardCompare.run (delta y) GuardConstants.zero) &&
    !(GuardCompare.run y GuardConstants.zero)

structure Ready (s : Stack) (reg : Reg) (y : Fp) : Prop where
  denominator : get s 480 40 = bytes (denom y)
  offset : get s 520 40 = bytes (e y)
  element : get s 744 40 = bytes (u y)
  registers : GuardWiring.inputA ⟨reg,fun _ => 0⟩ = (e y).raw
  low : reg 19 = reg 23 % B ∧ reg 26 = reg 22 % B
  base : reg 21 = 560 ∧ reg 29 = 880
  bias : reg 20 = GuardCarry.base+1

/-- An inline LDP reads two separate little-endian words. The signed
immediates in words 12–13 construct X20 before either subtraction. -/
def view (s : Stack) (r : Reg) : State :=
  ⟨r,fun p => little (get s (304+p) 8)⟩

def encode (x : Limbs) : Bytes :=
  writeLE 8 x.a ++ writeLE 8 x.b ++ writeLE 8 x.c ++ writeLE 8 x.d ++ writeLE 8 x.e

def store (s : Stack) (t : State) (p : Nat) : Machine :=
  (put s (304+p) (encode (load t p)), t.r)

def start (s : Stack) (r : Reg) (fp x21 : Nat) :=
  GuardLive.balanced (GuardInlineOps.put (GuardInlineOps.put (view s r) 29 fp) 21 x21)

def literal (p : Nat) : Option Fp :=
  if p = curveEntry then some GuardConstants.curve
  else if p = differenceEntry then some GuardConstants.difference
  else none

def argument (s : Stack) (p : Nat) :=
  if p = zeroEntry then some GuardConstants.zero else read s p

def copiedKey (s : Stack) (p : Nat) (key : Bytes) :=
  put (put s p (key.take 16)) (p+16) (key.drop 16)

/-- Only the nonvolatile registers contribute to the continuation of a
helper call. A square also overwrites the input temporary at X1. -/
def execute (key : Bytes) (s : Stack) (r : Reg) : Op → Option Machine
  | .canonical => if GuardCanonical.run key then some (s,r) else none
  | .frame fp x21 => some (s,(start s r fp x21).r)
  | .key d => some (copiedKey s d key,r)
  | .read d p => some (write s d (GuardRead.run (get s p 32) (KeyStoreOps.width ..)),r)
  | .copy d p => some (GuardPre.copy s d p,r)
  | .square d p n => do
    let z := GuardSquare.run (← read s p) n
    return (write (write s p z) d z,r)
  | .delta => some (store s (run (view s r) GuardInlineOps.delta) 136)
  | .mul d a b => do
    return (write s d (GuardProduct.run (← literal a) (← read s b)),r)
  | .incr => some (store s (run (view s r) GuardInlineOps.unit) 176)
  | .pack d p => do return (put s d (GuardPack.run (← argument s p)),r)
  | .compare p q => if GuardPre.compareAt s p q then none else some (s,r)
  | .offset => some (store s (run (view s r) GuardInlineOps.offset) 216)

def eval (key : Bytes) : List Op → Machine → Option Machine
  | [],m => some m
  | op::ops,m => (execute key m.1 m.2 op).bind (eval key ops)

def enter (s : Stack) (key : Bytes) (_h : key.length = 32) : Option Machine :=
  (decode GuardText.strict).bind fun ops => eval key ops (s,fun _ => 0)

theorem presented (s : Stack) (key : Bytes) (h : key.length = 32) (p : Nat) :
    copiedKey s p key = put s p key := by
  have a := (KeyStoreOps.adjacent s p (key.take 16) (key.drop 16)).1
  rw [List.length_take,h,List.take_append_drop] at a
  exact a

theorem field (s : Stack) (p : Nat) (x : Fp) :
    get (write s p x) p 40 = bytes x :=
  AffineFrame.read s p 40 _ (GuardPre.width x)

theorem skipped (s : Stack) (p q : Nat) (x : Fp) (h : p+40 ≤ q ∨ q+40 ≤ p) :
    get (write s q x) p 40 = get s p 40 :=
  AffineFrame.apart _ _ _ _ _ (by rw [GuardPre.width]; exact h)

theorem skippedPack (s : Stack) (p q : Nat) (x : Fp) (h : p+40 ≤ q ∨ q+32 ≤ p) :
    get (put s q (GuardPack.run x)) p 40 = get s p 40 :=
  AffineFrame.apart _ _ _ _ _ (by rw [(GuardPack.recovered x).1]; exact h)

theorem projected (s : Stack) (r : Reg) (p : Nat) (x : Fp)
    (slot : p = 96 ∨ p = 304 ∨ p = 56) (h : get s (304+p) 40 = bytes x) :
    load (view s r) p = x.raw := by
  rw [← GuardPre.words x,← h]
  rcases slot with rfl|rfl|rfl <;> rfl

theorem compared (s : Stack) (x : Fp) :
    GuardPre.compareAt (put (put s 704 (GuardPack.run x)) 608
      (GuardPack.run GuardConstants.zero)) 704 608 = GuardCompare.run x GuardConstants.zero := by
  rw [GuardPre.compareAt,AffineFrame.apart _ _ _ _ _
    (by rw [(GuardPack.recovered _).1];decide),
    AffineFrame.read _ _ _ _ (GuardPack.recovered x).1,
    AffineFrame.read _ _ _ _ (GuardPack.recovered _).1]
  rfl

structure Saved (r : Reg) : Prop where
  bias : r 20 = GuardCarry.base+1
  base : r 21 = 560 ∧ r 29 = 880

theorem started (s : Stack) (r : Reg) : Saved (start s r 880 560).r := by
  rw [start,GuardLive.balanced_eq]
  exact ⟨rfl,rfl,rfl⟩

theorem existing (s : Stack) (r : Reg) (h : Saved r) :
    GuardLive.balanced (view s r) = view s r := by
  rw [GuardLive.balanced_eq]
  unfold GuardInline.bias GuardInlineOps.put
  congr 1
  funext i
  by_cases a : i = 20
  · subst i
    exact h.bias.symm
  · simp [a,view]

theorem nineteen (s : Stack) (r : Reg) (h : r 19 = 19) :
    GuardInlineOps.put (view s r) 19 19 = view s r := by
  unfold GuardInlineOps.put
  congr 1
  funext i
  by_cases a : i = 19
  · subst i
    exact h.symm
  · simp [a,view]

def afterDelta (s : Stack) (r : Reg) := run (view s r) GuardInlineOps.delta
def afterIncr (s : Stack) (r : Reg) := run (view s r) GuardInlineOps.unit
def afterOffset (s : Stack) (r : Reg) := run (view s r) GuardInlineOps.offset

theorem difference (key : Bytes) (s : Stack) (r : Reg) (y : Fp)
    (h : Saved r) (a : get s 400 40 = bytes (GuardField.once y)) :
    execute key s r .delta = some (write s 440 (delta y),(afterDelta s r).r) ∧
    Saved (afterDelta s r).r ∧ (afterDelta s r).r 19 = 19 := by
  have m := GuardLive.delta_raw (view s r) (GuardField.once y)
    (projected s r 96 _ (by decide) a)
  rw [GuardLive.deltaAt,existing _ _ h,← GuardLive.delta_eq] at m
  refine ⟨?_,⟨h.bias,h.base⟩,rfl⟩
  rw [execute,store,m]
  rfl

theorem increment (key : Bytes) (s : Stack) (r : Reg) (y : Fp)
    (h : Saved r) (k : r 19 = 19)
    (a : get s 608 40 = bytes (GuardProduct.run GuardConstants.curve (GuardField.once y))) :
    execute key s r .incr = some (write s 480 (denom y),(afterIncr s r).r) ∧
    Saved (afterIncr s r).r := by
  have m := GuardLive.incr_raw (view s r) _ (projected s r 304 _ (by decide) a)
  rw [GuardLive.incrAt,nineteen _ _ k,← GuardLive.incr_eq] at m
  refine ⟨?_,⟨h.bias,h.base⟩⟩
  rw [execute,store,m]
  rfl

theorem offset (key : Bytes) (s : Stack) (r : Reg) (y : Fp)
    (h : Saved r) (a : get s 360 40 = bytes y) :
    let t := afterOffset s r
    execute key s r .offset = some (write s 520 (e y),t.r) ∧
    GuardWiring.inputA t = (e y).raw ∧
    (t.r 19 = t.r 23 % B ∧ t.r 26 = t.r 22 % B) ∧ Saved t.r := by
  have m := GuardLive.offset_raw (view s r) y (projected s r 56 _ (by decide) a)
  have l := GuardLive.offset_registers (view s r)
  rw [← GuardLive.offset_eq] at m
  rw [m] at l
  rw [GuardLive.offsetState,existing _ _ h] at m l
  refine ⟨?_,l.1,l.2,⟨h.bias,h.base⟩⟩
  rw [execute,store,m]
  rfl

theorem loaded (s : Stack) (p : Nat) (key : Bytes) (h : key.length = 32)
    (a : get s p 32 = key) :
    GuardRead.run (get s p 32) (KeyStoreOps.width ..) = GuardRead.run key h := by
  subst key
  rfl

theorem square (key : Bytes) (s : Stack) (r : Reg) (d p : Nat) (x : Fp)
    (a : get s p 40 = bytes x) :
    execute key s r (.square d p 1) =
      some (write (write s p (GuardField.once x)) d (GuardField.once x),r) := by
  have hp : read s p = some x := by rw [GuardPre.read,a,GuardPre.roundtrip]
  simp only [execute,bind,pure,Option.bind_some,hp]
  rfl

theorem product (key : Bytes) (s : Stack) (r : Reg) (d c p : Nat) (a b : Fp)
    (k : literal c = some a) (l : get s p 40 = bytes b) :
    execute key s r (.mul d c p) = some (write s d (GuardProduct.run a b),r) := by
  have hp : read s p = some b := by rw [GuardPre.read,l,GuardPre.roundtrip]
  simp only [execute,bind,pure,Option.bind_some,k,hp]

theorem packed (key : Bytes) (s : Stack) (r : Reg) (p : Nat) (x : Fp)
    (k : p ≠ zeroEntry) (a : get s p 40 = bytes x) :
    execute key s r (.pack 704 p) = some (put s 704 (GuardPack.run x),r) := by
  have hp : argument s p = some x := by simp [argument,k,GuardPre.read,a,GuardPre.roundtrip]
  simp only [execute,bind,pure,Option.bind_some,hp]

def both (s : Stack) (x : Fp) :=
  put (put s 704 (GuardPack.run x)) 608 (GuardPack.run GuardConstants.zero)

theorem next (key : Bytes) (op : Op) (ops : List Op) (s t : Stack) (r u : Reg)
    (h : execute key s r op = some (t,u)) :
    eval key (op :: ops) (s,r) = eval key ops (t,u) := by
  simp only [eval,h,Option.bind_some]

/-- Words 87–102 and 103–118 pack the two operands before comparing
their four 64-bit words. The second zero check reuses both buffers. -/
theorem zeroTest (key : Bytes) (s : Stack) (r : Reg) (p : Nat) (x : Fp)
    (k : p ≠ zeroEntry) (a : get s p 40 = bytes x) (ops : List Op) :
    eval key (.pack 704 p :: .pack 608 zeroEntry :: .compare 704 608 :: ops) (s,r) =
      if GuardCompare.run x GuardConstants.zero then none
      else eval key ops (both s x,r) := by
  have z : execute key (put s 704 (GuardPack.run x)) r (.pack 608 zeroEntry) =
      some (both s x,r) := by rfl
  rw [next _ _ _ _ _ _ _ (packed key s r p x k a),next _ _ _ _ _ _ _ z]
  simp only [eval,execute,both,compared]
  split <;> rfl

theorem apartBoth (s : Stack) (x : Fp) (p : Nat) (a : p+40 ≤ 608) :
    get (both s x) p 40 = get s p 40 := by
  rw [both,skippedPack _ _ _ _ (by omega),skippedPack _ _ _ _ (by omega)]

theorem safeWrite (s : Stack) (p : Nat) (x : Fp) (i : Nat) (k : p+40 ≤ 800)
    (h : 800 ≤ i) : write s p x i = s i :=
  WideStack.outside _ _ _ _ (by rw [GuardPre.width]; omega)

theorem safeBoth (s : Stack) (x : Fp) (i : Nat) (h : 800 ≤ i) : both s x i = s i := by
  rw [both,WideStack.outside _ _ _ _ (by rw [(GuardPack.recovered _).1];omega),
    WideStack.outside _ _ _ _ (by rw [(GuardPack.recovered _).1];omega)]

theorem completed (s : Stack) (post : State) (y : Fp)
    (regs : GuardWiring.inputA post = (e y).raw)
    (low : post.r 19 = post.r 23 % B ∧ post.r 26 = post.r 22 % B) (saved : Saved post.r) :
    Ready (write (write (both (both (write s 480 (denom y)) (delta y)) y)
      520 (e y)) 744 (u y)) post.r y := by
  refine ⟨?_,?_,field ..,regs,low,saved.base,saved.bias⟩
  · simp (disch := decide) only [skipped,apartBoth,field]
  · simp (disch := decide) only [skipped,field]

inductive Outcome (s : Stack) (key : Bytes) (y : Fp) : Option Machine → Prop where
  | rejected (bad : accepted key y = false) : Outcome s key y none
  | passed {t : Stack} {r : Reg} (ok : accepted key y = true) (live : Ready t r y)
      (kept : ∀ i, 800 ≤ i → t i = s i) : Outcome s key y (some (t,r))

private theorem refuse (s : Stack) (key : Bytes) (y : Fp) (flag : Bool)
    {z out : Option Machine} (eq : z = if flag then none else out)
    (bad : flag = true → accepted key y = false)
    (ok : flag = false → Outcome s key y out) :
    Outcome s key y z := by
  rw [eq]
  cases flag
  · exact ok rfl
  · exact .rejected (bad rfl)

theorem executed (s : Stack) (key : Bytes) (h : key.length = 32) :
    Outcome s key (GuardRead.run key h) (enter s key h) := by
  let y := GuardRead.run key h
  let z := GuardField.once y
  let init : Reg := fun _ => 0
  let r := (start s init 880 560).r
  have a : execute key s init (.frame 880 560) = some (s,r) := rfl
  let s1 := put s 608 key
  have b : execute key s r (.key 608) = some (s1,r) := by
    rw [execute,presented _ _ h]
  let s2 := write s1 360 y
  have c : execute key s1 r (.read 360 608) = some (s2,r) := by
    rw [execute,loaded s1 608 key h (AffineFrame.read _ _ _ _ h)]
  let s3 := write s2 608 y
  have d : execute key s2 r (.copy 608 360) = some (s3,r) := by
    rw [execute,GuardPre.transferred _ _ _ (by decide),field]
    rfl
  let s4 := write (write s3 608 z) 400 z
  have f : execute key s3 r (.square 400 608 1) = some (s4,r) :=
    square key s3 r 400 608 y (field ..)
  let s5 := write s4 440 (delta y)
  let r5 := (afterDelta s4 r).r
  obtain ⟨g,bias,imm⟩ := difference key s4 r y (started ..) (field ..)
  let productY := GuardProduct.run GuardConstants.curve z
  let s6 := write s5 608 productY
  have j : execute key s5 r5 (.mul 608 curveEntry 400) = some (s6,r5) :=
    product key s5 r5 608 curveEntry 400 GuardConstants.curve z rfl
      (by simp (disch := decide) only [s5,s4,skipped,field])
  let s7 := write s6 480 (denom y)
  let r7 := (afterIncr s6 r5).r
  obtain ⟨k,save⟩ := increment key s6 r5 y bias imm (field ..)
  have dp : get s7 440 40 = bytes (delta y) := by
    simp (disch := decide) only [s7,s6,s5,skipped,field]
  let s8 := both s7 (delta y)
  have yp : get s8 360 40 = bytes y := by
    simp (disch := decide) only [s8,s7,s6,s5,s4,s3,s2,apartBoth,skipped,field]
  let s9 := both s8 y
  let s10 := write s9 520 (e y)
  let r10 := (afterOffset s9 r7).r
  obtain ⟨l,regs,low,kept⟩ := offset key s9 r7 y save
    (by simp (disch := decide) only [s9,apartBoth,yp])
  let s11 := write s10 744 (u y)
  have m : execute key s10 r10 (.mul 744 differenceEntry 440) = some (s11,r10) :=
    product key s10 r10 744 differenceEntry 440 GuardConstants.difference (delta y) rfl
      (by simp (disch := decide) only [s10,s9,s8,skipped,apartBoth,dp])
  have ready : Ready s11 r10 y := completed s6 (afterOffset s9 r7) y regs low kept
  have safe (i : Nat) (hi : 800 ≤ i) : s11 i = s i := by
    simp (disch := first | exact hi | decide) only
      [s11,s10,s9,s8,s7,s6,s5,s4,s3,s2,safeWrite,safeBoth]
    exact WideStack.outside _ _ _ _ (by rw [h];omega)
  rw [enter,decoded,Option.bind_some,body,eval,execute]
  split
  · rename_i pass
    rw [Option.bind_some,next _ _ _ _ _ _ _ a,next _ _ _ _ _ _ _ b,
      next _ _ _ _ _ _ _ c,next _ _ _ _ _ _ _ d,next _ _ _ _ _ _ _ f,
      next _ _ _ _ _ _ _ g,next _ _ _ _ _ _ _ j,next _ _ _ _ _ _ _ k]
    refine refuse s key y _ (zeroTest key s7 r7 440 (delta y) (by decide) dp _) ?_ ?_
    · intro rejected
      simp [accepted,rejected]
    intro first
    refine refuse s key y _ (zeroTest key s8 r7 360 y (by decide) yp _) ?_ ?_
    · intro rejected
      simp [accepted,rejected]
    intro second
    rw [next _ _ _ _ _ _ _ l,next _ _ _ _ _ _ _ m,eval]
    exact .passed (by simp [accepted,pass,first,second]) ready safe
  · rename_i rejected
    exact .rejected (by simp [accepted,rejected])

theorem Outcome.observed {s : Stack} {key : Bytes} {y : Fp} {out : Option Machine}
    : Outcome s key y out →
    match out with
    | none => accepted key y = false
    | some (t,reg) => accepted key y = true ∧ Ready t reg y := by
  intro proof
  cases proof with
  | rejected bad => exact bad
  | passed ok live _ => exact ⟨ok,live⟩

theorem opened (s : Stack) (key : Bytes) (h : key.length = 32) :
    let y := GuardRead.run key h
    match enter s key h with
    | none => accepted key y = false
    | some (t,reg) => accepted key y = true ∧ Ready t reg y :=
  (executed s key h).observed

theorem Outcome.kept {s : Stack} {key : Bytes} {y : Fp} {out : Option Machine}
    (proof : Outcome s key y out) {t : Stack} {reg : Reg} (ok : out = some (t,reg))
    (i : Nat) (hi : 800 ≤ i) : t i = s i := by
  subst out
  cases proof with
  | passed _ _ kept => exact kept i hi

/-- The saved register pairs start at SP+496. No write through the first
product for a root operand can reach that address. -/
theorem preserved (s : Stack) (key : Bytes) (h : key.length = 32) (t : Stack) (reg : Reg)
    (ok : enter s key h = some (t,reg)) (i : Nat) (hi : 800 ≤ i) : t i = s i :=
  (executed s key h).kept ok i hi

structure Checked : Prop where
  schedule : GuardSchedule.decode GuardText.strict = some GuardSchedule.body
  opening : decode GuardText.strict = some body
  squareBuffers : ∀ (key : Bytes) (s : Stack) (r : Reg) (d p : Nat) (x : Fp),
    get s p 40 = bytes x → execute key s r (.square d p 1) =
      some (write (write s p (GuardField.once x)) d (GuardField.once x),r)
  result : ∀ (s : Stack) (key : Bytes) (h : key.length = 32),
    Outcome s key (GuardRead.run key h) (enter s key h)
  saves : ∀ (s : Stack) (key : Bytes) (h : key.length = 32) (t : Stack) (reg : Reg),
    enter s key h = some (t,reg) → ∀ i, 800 ≤ i → t i = s i

theorem checked : Checked :=
  ⟨GuardSchedule.decoded,decoded,square,executed,preserved⟩

end Fastpq.Security.GuardOpening
