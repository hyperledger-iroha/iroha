import FastpqKeyProduct

/-! The local helpers at 321 and 422 take an output pointer, an input
pointer or square count, and a second input pointer. All pointers in
this projection are byte offsets from the decoder's SP. -/
namespace Fastpq.Security.KeySchedule
open SignatureInput (prime mul squares d sqrtM1 pow58)
set_option maxHeartbeats 1600000
set_option maxRecDepth 16384

inductive Call
  | sq (dst count src : Nat)
  | times (dst left right : Nat)

def first : Call := .sq 128 1 0
def curve : Call := .times 128 160 128
def seed : Call := .times 160 96 128

def power : List Call := [
  .sq 64 1 160, .times 64 64 160,
  .sq 32 2 64, .times 64 32 64,
  .sq 32 1 64, .times 128 32 160,
  .sq 32 5 128, .times 64 32 128,
  .sq 32 10 64, .times 64 32 64,
  .sq 32 5 64, .times 128 32 128,
  .sq 32 25 128, .times 64 32 128,
  .sq 32 50 64, .times 64 32 64,
  .sq 32 25 64, .times 128 32 128,
  .sq 32 125 128, .times 128 32 128,
  .sq 32 2 128, .times 32 32 160]

def endCalls : List Call := [.sq 128 1 32, .times 128 128 160, .times 32 96 32]
def alternate : Call := .times 64 32 64

def ptr (r off : Nat) := 0x910003e0 + r + off*1024
def bl (pc target : Nat) := 0x94000000 + (target-pc)
def encode (i : Nat) : Call → List Nat
  | .sq dst n src => [ptr 0 dst,0xd2800001 + 32*n,ptr 2 src,bl (i+3) 422]
  | .times dst a b => [ptr 0 dst,ptr 1 a,ptr 2 b,bl (i+3) 321]

def words (pc : Nat) (cs : List Call) :=
  cs.zipIdx.flatMap fun (c,i) => encode (pc+4*i) c

def constant (x : Nat) :=
  (List.range 4).flatMap fun r =>
    (List.range 4).map fun j =>
      (if j = 0 then 0xd2800000 else 0xf2800000) + j*2^21 +
      x / 2^(64*r+16*j) % 2^16 * 32 + r

def code :=
  encode 92 first ++
  [0xa94807e0,0xa9490fe2,0xd2f00004,0xf1005000,0xfa1f0021,0xfa1f0042,0xda040063,
   0xa90607e0,0xa9070fe2] ++
  constant d ++ [0xa90a07e0,0xa90b0fe2] ++ encode 123 curve ++
  [0xa94807e0,0xa9490fe2,0xb1000400,0xba1f0021,0xba1f0042,0xba1f0063,0xa90807e0,0xa9090fe2] ++
  encode 135 seed ++ words 139 power ++ words 227 endCalls ++
  constant sqrtM1 ++ [0xa90407e0,0xa9050fe2] ++ encode 257 alternate

theorem sites : (KeyText.text.drop 92).take 169 = code ∧ code.length = 169 := by
  decide +kernel

abbrev Slots := Nat → Nat

structure Ops where
  prod : Nat → Nat → Nat
  sq : Nat → Nat → Nat

def set (m : Slots) (dst x : Nat) : Slots := fun i => if i = dst then x else m i

/-- Keep each arithmetic result in the fold accumulator. If the accumulator
itself has function type, Lean can delay the operation until the next
slot lookup and repeat all the preceding arithmetic on every read. -/
structure Frame where
  slots : Slots

def step (op : Ops) (m : Slots) : Call → Frame
  | .sq dst n src => ⟨set m dst (op.sq (m src) n)⟩
  | .times dst a b => ⟨set m dst (op.prod (m a) (m b))⟩

def run (op : Ops) (m : Slots) (cs : List Call) :=
  cs.foldl (fun f => step op f.slots) ⟨m⟩

def Correct (op : Ops) :=
  (∀ x y, x < 2^256 → y < 2^256 → op.prod x y = mul x y) ∧
  (∀ x n, x < prime → 0 < n → n ≤ 125 → op.sq x n = squares x n)

/-- Exponents track only initialized powers of the product at SP+160.
A read of any other slot or an out-of-range count fails. -/
abbrev Powers := Nat → Option Nat

def write (p : Powers) (dst n : Nat) : Powers := fun i => if i = dst then some n else p i

def record (p : Powers) : Call → Option Powers
  | .sq dst n src => do
    guard (0 < n ∧ n ≤ 125)
    let e ← p src
    return write p dst (e*2^n)
  | .times dst a b => do
    let x ← p a
    let y ← p b
    return write p dst (x+y)

def Matches (z : Nat) (p : Powers) (m : Slots) :=
  ∀ i n, p i = some n → m i = z^n%prime

theorem written {z : Nat} {p : Powers} {m : Slots} (h : Matches z p m) (i n : Nat) :
    Matches z (write p i n) (set m i (z^n%prime)) := by
  intro j e he
  unfold write at he
  unfold set
  split
  · simp_all only [↓reduceIte,Option.some.injEq]
  · rename_i ne
    exact h j e (by simpa only [ne,↓reduceIte] using he)

theorem single {z : Nat} {p q : Powers} {m : Slots} {op : Ops} (ok : Correct op)
    (h : Matches z p m) (c : Call) (e : record p c = some q) :
    Matches z q (step op m c).slots := by
  have fits (u : Nat) : u%prime < 2^256 :=
    Nat.lt_trans (Nat.mod_lt _ (by decide : 0 < prime)) (by decide)
  cases c with
  | sq dst n src =>
    simp only [record,guard,bind,pure] at e
    split at e
    · rename_i b
      cases a : p src with
      | none => simp [a] at e
      | some v =>
        simp [a] at e
        subst q
        rw [step,h src v a,ok.2 _ _ (Nat.mod_lt _ (by decide)) b.1 b.2,
          SignatureInput.squares_power]
        exact written h _ _
    · contradiction
  | times dst a b =>
    cases x : p a with
    | none => simp [record,x] at e
    | some i =>
      cases y : p b with
      | none => simp [record,x,y] at e
      | some j =>
        simp [record,x,y] at e
        subst q
        rw [step,h a i x,h b j y,ok.1 _ _ (fits _) (fits _),SignatureInput.mul_power]
        exact written h _ _

theorem many {z : Nat} {p q : Powers} {m : Slots} {op : Ops} (ok : Correct op)
    (h : Matches z p m) (cs : List Call) (e : cs.foldlM record p = some q) :
    Matches z q (run op m cs).slots := by
  induction cs generalizing p m with
  | nil =>
    have same : p = q := Option.some.inj e
    exact same ▸ h
  | cons c cs ih =>
    rw [List.foldlM_cons] at e
    cases w : record p c with
    | none => simp [w] at e
    | some t =>
      rw [w] at e
      exact ih (single ok h c w) e

def start : Powers := fun i => if i = 160 then some 1 else none

theorem exponent (op : Ops) (ok : Correct op) (m : Slots) (z : Nat)
    (hz : m 160 = z) (b : z < prime) :
    let out := (run op m power).slots
    out 32 = pow58 z ∧ out 96 = m 96 ∧ out 160 = z ∧ out 0 = m 0 := by
  have h : Matches z start m := by
    intro i n e
    unfold start at e
    split at e
    · obtain rfl := Option.some.inj e
      subst i
      rw [Nat.pow_one,Nat.mod_eq_of_lt b,hz]
    · contradiction
  have r := many ok h power (q := (power.foldlM record start).getD start) (by rfl)
  refine ⟨?_,rfl,?_,rfl⟩
  · rw [SignatureInput.pow58_eq]
    exact r 32 _ rfl
  · exact hz

end Fastpq.Security.KeySchedule
