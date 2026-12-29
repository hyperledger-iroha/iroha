import FastpqDeployCustodyNative

/-! arm64 verify_record at 0x1071f5fb8 in e3ab3bf1dc1a, from the height and
vector count checks through the post-manifest loop. Images are views from
the indicated allocation or subobject. Each effect digest result is the
return storage of the call at 0x1071f64c4 for the selected tape pointer.
A successful row uses maxWord as the continuation marker. Only the loop
exit writes this word to the return object.

This projection starts from initialized, readable fields, a successful
manifest rebuild and stable, disjoint objects. Uninitialized data has no
hardware interpretation. tape.py checks instructions and offsets in the
retained linked function. TODO: prove the complete machine path including
the rebuild, drops, allocation validity and callee execution. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
namespace Fastpq.Security.DeployTapeNative

open DeployContext (read read64)
open DeployResult (Image)
open DeployPrepare (maxWord)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

def hash (m : Image) (a : Nat) : Vector UInt8 32 :=
  Vector.ofFn fun i => (m (a+i.val)).getD 0

/-- A word equality compares all its little-endian bytes. -/
theorem bytes (x y : Image) (a b width : Nat) (eq : read x a width = read y b width) :
    ∀ i, i < width → (x (a+i)).getD 0 = (y (b+i)).getD 0 := by
  induction width generalizing a b with
  | zero => omega
  | succ w ih =>
    rw [DeployContext.read, DeployContext.read] at eq
    have lo := ((x a).getD 0).toNat_lt
    have hi := ((y b).getD 0).toNat_lt
    intro i lt
    cases i with
    | zero =>
      simp only [Nat.add_zero]
      apply UInt8.toNat_inj.mp
      omega
    | succ i =>
      rw [show a+i.succ=a+1+i by omega, show b+i.succ=b+1+i by omega]
      exact ih _ _ (by omega) i (by omega)

theorem word (x y : Image) (a b width : Nat)
    (eq : ∀ i, i < width → (x (a+i)).getD 0 = (y (b+i)).getD 0) :
    read x a width = read y b width := by
  induction width generalizing a b with
  | zero => rfl
  | succ w ih =>
    have first := eq 0 (by omega)
    simp only [Nat.add_zero] at first
    rw [DeployContext.read,DeployContext.read,first,ih (a+1) (b+1)]
    intro i lt
    rw [show a+1+i=a+(i+1) by omega, show b+1+i=b+(i+1) by omega]
    exact eq _ (by omega)

/-- CCMP with condition EQ and replacement NZCV = 0. -/
def ccmp (z : Bool) (left right : Nat) : Bool :=
  if z then decide (left = right) else false

def quad (x y : Image) (a b : Nat) : Bool :=
  let z := decide (read64 x a = read64 y b)
  let z := ccmp z (read64 x (a+8)) (read64 y (b+8))
  let z := ccmp z (read64 x (a+16)) (read64 y (b+16))
  ccmp z (read64 x (a+24)) (read64 y (b+24))

theorem ccmp_iff (z : Bool) (left right : Nat) :
    ccmp z left right = true ↔ z = true ∧ left = right := by
  cases z <;> simp [ccmp]

theorem quad_iff (x y : Image) (a b : Nat) :
    quad x y a b = true ↔ hash x a = hash y b := by
  simp only [quad,ccmp_iff,decide_eq_true_eq]
  constructor
  · rintro ⟨⟨⟨e0,e1⟩,e2⟩,e3⟩
    apply Vector.ext
    intro i hi
    simp only [hash,Vector.getElem_ofFn]
    by_cases h0 : i < 8
    · exact bytes _ _ _ _ _ e0 i h0
    by_cases h1 : i < 16
    · rw [show a+i=a+8+(i-8) by omega,show b+i=b+8+(i-8) by omega]
      exact bytes _ _ _ _ _ e1 _ (by omega)
    by_cases h2 : i < 24
    · rw [show a+i=a+16+(i-16) by omega,show b+i=b+16+(i-16) by omega]
      exact bytes _ _ _ _ _ e2 _ (by omega)
    rw [show a+i=a+24+(i-24) by omega,show b+i=b+24+(i-24) by omega]
    exact bytes _ _ _ _ _ e3 _ (by omega)
  · intro h
    have all (i : Nat) (lt : i < 32) : (x (a+i)).getD 0 = (y (b+i)).getD 0 := by
      have e := congrArg (fun v : Vector UInt8 32 => v[i]) h
      simpa only [hash,Vector.getElem_ofFn] using e
    refine ⟨⟨⟨?_,?_⟩,?_⟩,?_⟩
    all_goals
      apply word
      intro i lt
      try simp only [Nat.add_assoc]
      apply all
      omega

def route (t e : Image) : Prop :=
  read t 24 4 = read e 0 4 ∧
  (read t 24 4 ≠ 0 → read t 60 4 = read e 36 4 ∧ hash t 28 = hash e 4)

/-- A zero route tag skips both the lane and the incarnation loads. -/
def routeTest (t e : Image) : Bool :=
  decide (read t 24 4 = read e 0 4) &&
    if read t 24 4 = 0 then true
    else decide (read t 60 4 = read e 36 4) && quad t e 28 4

theorem route_iff (t e : Image) : routeTest t e = true ↔ route t e := by
  by_cases zero : read t 24 4 = 0 <;> simp [routeTest,route,zero,quad_iff]

def gate (ok : Bool) (next : Nat) : Nat := if ok then next else 18

theorem gate_iff (ok : Bool) (next : Nat) :
    gate ok next = maxWord ↔ ok = true ∧ next = maxWord := by
  cases ok <;> simp [gate,maxWord]

def compareDigest (r l : Image) : Nat :=
  if read r 0 1 = 255 then gate (quad r l 1 120) maxWord else 15

theorem compared (r l : Image) :
    compareDigest r l = maxWord ↔ read r 0 1 = 255 ∧ hash r 1 = hash l 120 := by
  by_cases ok : read r 0 1 = 255
  · simp only [compareDigest,ok,↓reduceIte,gate_iff,quad_iff,and_true,true_and]
  · simp [compareDigest,ok,maxWord]

def row (t l e m r : Image) (n cap : Nat) : Nat :=
  gate (decide (read l 228 4 < n)) <|
  gate (decide (read64 t 144 = read64 m 32)) <|
  gate (quad t m 112 0) <|
  gate (quad t e 64 40) <|
  gate (decide (read t 104 1 = read e 80 1)) <|
  gate (routeTest t e) <|
  gate (decide (read64 t 96 = read64 e 72)) <|
  gate (decide (read64 t 16 = read l 232 4)) <|
  gate (decide (read64 t 16 ≤ cap)) <|
  compareDigest r l

theorem row_iff (t l e m r : Image) (n cap : Nat) :
    row t l e m r n cap = maxWord ↔
      read l 228 4 < n ∧ read64 t 144 = read64 m 32 ∧
      hash t 112 = hash m 0 ∧ hash t 64 = hash e 40 ∧
      read t 104 1 = read e 80 1 ∧ route t e ∧
      read64 t 96 = read64 e 72 ∧ read64 t 16 = read l 232 4 ∧
      read64 t 16 ≤ cap ∧ read r 0 1 = 255 ∧ hash r 1 = hash l 120 := by
  simp only [row,gate_iff,quad_iff,compared,route_iff,decide_eq_true_eq]

theorem rowCodes (t l e m r : Image) (n cap : Nat) :
    let code := row t l e m r n cap
    code = 18 ∨ code = 15 ∨ code = maxWord := by
  simp only [row,gate,compareDigest]
  repeat' first | split | decide

/-- x26 carries the digest address, 120 bytes into each leaf. -/
theorem leafOffset (base i : Nat) :
    ((base+120)%2^64+240*i)%2^64 = ((base+240*i)%2^64+120)%2^64 ∧
    ((base+120+240*i)%2^64+108)%2^64 = (base+240*i+228)%2^64 ∧
    ((base+120+240*i)%2^64+112)%2^64 = (base+240*i+232)%2^64 := by
  simp only [Nat.mod_add_mod]
  repeat' first | constructor | (congr 1 <;> omega)

/-- x25 and the base corresponding to x26 advance independently. The
counter decrements only if the current observation permits continuation. -/
def loop (test : Nat → Nat → Nat) (t l : Nat) : Nat → Nat
  | 0 => maxWord
  | remaining+1 =>
      let code := test (t%2^64) (l%2^64)
      if code = maxWord then loop test ((t+232)%2^64) ((l+240)%2^64) remaining
      else code

theorem loop_iff (test : Nat → Nat → Nat) (t l count : Nat) :
    loop test t l count = maxWord ↔
      ∀ i, i < count → test ((t+232*i)%2^64) ((l+240*i)%2^64) = maxWord := by
  induction count generalizing t l with
  | zero => simp [loop]
  | succ count ih =>
    have step : loop test t l (count+1) = maxWord ↔
        test (t%2^64) (l%2^64) = maxWord ∧
        loop test ((t+232)%2^64) ((l+240)%2^64) count = maxWord := by
      by_cases ok : test (t%2^64) (l%2^64) = maxWord <;> simp only [loop,ok,↓reduceIte] <;> simp_all
    rw [step,ih]
    simp only [Nat.mod_add_mod]
    constructor
    · rintro ⟨first,rest⟩ i lt
      cases i with
      | zero => simpa using first
      | succ i =>
        rw [show t+232*(i+1)=t+232+232*i by omega,
            show l+240*(i+1)=l+240+240*i by omega]
        exact rest i (by omega)
    · intro h
      refine ⟨by simpa using h 0 (by omega),?_⟩
      intro i lt
      rw [show t+232+232*i=t+232*(i+1) by omega,
          show l+240+240*i=l+240*(i+1) by omega]
      exact h _ (by omega)

theorem firstFailure (test : Nat → Nat → Nat) (t l n : Nat)
    (stop : test (t%2^64) (l%2^64) ≠ maxWord) :
    loop test t l (n+1) = test (t%2^64) (l%2^64) := by
  simp [loop,stop]

def visit (heap digest : Nat → Image) (r m lim : Image) (t l : Nat) : Nat :=
  let e := (read64 r 8 + 88 * read (heap l) 228 4) % 2^64
  row (heap t) (heap l) (heap e) m (digest t) (read64 r 16) (read64 lim 0)

def atIndex (heap digest : Nat → Image) (r m lim : Image) (i : Nat) : Nat :=
  visit heap digest r m lim ((read64 r 120 + 232*i)%2^64) ((read64 r 64 + 240*i)%2^64)

def run (heap digest : Nat → Image) (r m lim : Image) : Nat :=
  gate (decide (read64 r 200 = read64 m 32)) <|
  gate (decide (read64 r 128 = read64 r 72)) <|
  loop (visit heap digest r m lim) (read64 r 120) (read64 r 64) (read64 r 128)

theorem run_iff (heap digest : Nat → Image) (r m lim : Image) :
    run heap digest r m lim = maxWord ↔
      read64 r 200 = read64 m 32 ∧ read64 r 128 = read64 r 72 ∧
      ∀ i, i < read64 r 128 → atIndex heap digest r m lim i = maxWord := by
  rw [run,gate_iff,gate_iff,loop_iff]
  simp only [atIndex,decide_eq_true_eq]

theorem linear (heap digest : Nat → Image) (r m lim : Image) (i : Nat)
    (tapeFits : read64 r 120 + 232*i < 2^64)
    (leafFits : read64 r 64 + 240*i < 2^64)
    (entryFits : read64 r 8 + 88 * read (heap (read64 r 64 + 240*i)) 228 4 < 2^64) :
    atIndex heap digest r m lim i =
      row (heap (read64 r 120 + 232*i)) (heap (read64 r 64 + 240*i))
        (heap (read64 r 8 + 88 * read (heap (read64 r 64 + 240*i)) 228 4))
        m (digest (read64 r 120 + 232*i)) (read64 r 16) (read64 lim 0) := by
  simp only [atIndex,visit,Nat.mod_eq_of_lt tapeFits,Nat.mod_eq_of_lt leafFits,
    Nat.mod_eq_of_lt entryFits]

#print axioms bytes
#print axioms word
#print axioms ccmp_iff
#print axioms quad_iff
#print axioms route_iff
#print axioms gate_iff
#print axioms compared
#print axioms row_iff
#print axioms rowCodes
#print axioms leafOffset
#print axioms loop_iff
#print axioms firstFailure
#print axioms run_iff
#print axioms linear
end Fastpq.Security.DeployTapeNative
