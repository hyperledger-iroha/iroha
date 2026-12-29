import FastpqDeployResult

/-! The source-leaf comparison in the ordinary FASTPQ execution-effect
verifier, deploy unit 07. Block 64 receives a successfully decoded artifact.
The source starts at byte 384. The other operand is the expected source
pointer in the closure's fourth word. The two images below are relative
to those leaf bases. Only the thirteen comparison blocks and the separate
route equality helper enter this model.

The projected fields retain their byte representations. Equality of
initialized, same-width integer representations is independent of byte
order. For memcmp we use the zero-result part of its byte contract.
The inactive payload of an unrouted value and the last three padding
bytes of a leaf need no values.

TODO: derive valid, readable field bytes and the Rust layouts from the
decoder, and connect the memcmp contract to the linked implementation.
Agreement on uninitialized storage does not establish defined LLVM loads. -/

-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
-- Rust: crates/iroha_data_model/src/fastpq/source_statement.rs::pub struct FastpqOrdinarySourceStatementLeafV1
-- Rust: crates/iroha_data_model/src/fastpq/source_statement.rs::pub enum FastpqSourceRouteV1
namespace Fastpq.Security.DeployEquality
open DeployResult (Image)

set_option maxHeartbeats 1100000
set_option maxRecDepth 4096

abbrev Bytes := List (Option UInt8)

def field (x : Image) (off width : Nat) : Bytes :=
  (List.range width).map (fun i => x (off+i))

def equalBytes : Bytes → Bytes → Bool
  | [], [] => true
  | a :: xs, b :: ys => if a = b then equalBytes xs ys else false
  | _, _ => false

theorem byteComparison (x y : Bytes) : equalBytes x y = true ↔ x = y := by
  induction x generalizing y with
  | nil => cases y <;> simp [equalBytes]
  | cons a xs ih =>
    cases y with
    | nil => simp [equalBytes]
    | cons b ys => by_cases h : a = b <;> simp [equalBytes, h, ih]

def zeroTag : Bytes := [some 0,some 0,some 0,some 0]

structure Route where
  tag : Bytes
  lane : Option (Bytes × Bytes)
  deriving DecidableEq

def readRoute (x : Image) : Route :=
  let tag := field x 0 4
  ⟨tag, if tag = zeroTag then none else some (field x 36 4,field x 4 32)⟩

/-- In the separate PartialEq helper, mismatched tags branch from 2 to
8. Equal zero tags return from 6. Block 10 checks the lane ID before 16
compares the full incarnation. The phi at 8 joins these four results. -/
def routeGuard (x y : Image) : Bool :=
  if field x 0 4 = field y 0 4 then
    if field x 0 4 = zeroTag then true else
      if field x 36 4 = field y 36 4 then equalBytes (field x 4 32) (field y 4 32)
      else false
  else false

theorem routeComparison (x y : Image) :
    routeGuard x y = true ↔ readRoute x = readRoute y := by
  by_cases t : field x 0 4 = field y 0 4
  · by_cases u : field y 0 4 = zeroTag
    · simp [routeGuard,readRoute,t,u]
    · by_cases l : field x 36 4 = field y 36 4 <;>
        simp [routeGuard,readRoute,t,u,l,byteComparison]
  · simp [routeGuard,readRoute,t]

theorem unrouted (x y : Image) (a : field x 0 4 = zeroTag)
    (b : field y 0 4 = zeroTag) : routeGuard x y = true := by
  simp [routeGuard,a,b]

theorem routed (x y : Image) (lane : field x 0 4 ≠ zeroTag) :
    routeGuard x y = true ↔ field x 0 4 = field y 0 4 ∧
      field x 36 4 = field y 36 4 ∧ field x 4 32 = field y 4 32 := by
  by_cases t : field x 0 4 = field y 0 4
  · by_cases l : field x 36 4 = field y 36 4 <;>
      simp [routeGuard, lane, ← t, l, byteComparison]
  · simp [routeGuard,t]

/-- Field order here follows the optimized comparison. The first two
members of the source context are named separately. -/
structure Leaf where
  statementIndex : Bytes
  entryIndex : Bytes
  effectCount : Bytes
  slot : Bytes
  height : Bytes
  networkId : Bytes
  entryHash : Bytes
  executionKind : Bytes
  route : Route
  dataSpaceId : Bytes
  effectsDigest : Bytes
  permRoot : Bytes
  txSetHash : Bytes
  deriving DecidableEq

def readLeaf (x : Image) : Leaf :=
  ⟨field x 224 4, field x 228 4, field x 232 4, field x 152 8, field x 72 8,
   field x 40 32, field x 80 32, field x 236 1, readRoute x, field x 112 8,
   field x 120 32, field x 160 32, field x 192 32⟩

def between (x y : Image) (lo hi : Nat) : Prop :=
  ∀ i, lo ≤ i → i < hi → x i = y i

theorem fieldRange (x y : Image) (offset width : Nat) :
    field x offset width = field y offset width ↔ between x y offset (offset + width) := by
  simp only [field,List.map_inj_left,List.mem_range]
  constructor
  · intro h i lo hi
    have eq := h (i - offset) (by omega)
    rwa [Nat.add_sub_of_le lo] at eq
  · intro h i bound
    exact h (offset+i) (by omega) (by omega)

private theorem divide (x y : Image) (a b c : Nat) (h : a ≤ b) (k : b ≤ c) :
    between x y a c ↔ between x y a b ∧ between x y b c := by
  constructor
  · intro eq
    exact ⟨fun i l u => eq i l (by omega),fun i l u => eq i (by omega) u⟩
  · rintro ⟨left,right⟩ i l u
    by_cases mid : i < b
    · exact left i l mid
    · exact right i (by omega) u

private theorem routeRange (x y : Image) :
    readRoute x = readRoute y ↔ between x y 0 4 ∧
      (field x 0 4 ≠ zeroTag → between x y 4 40) := by
  rw [← routeComparison, divide x y 4 36 40 (by decide) (by decide)]
  by_cases routedTag : field x 0 4 = zeroTag
  · have eq : between x y 0 4 ↔ field x 0 4 = field y 0 4 :=
      (fieldRange x y 0 4).symm
    simp [routeGuard,routedTag,eq]
  · rw [routed x y routedTag,fieldRange,fieldRange,fieldRange]
    simp only [routedTag, ne_eq, not_false_eq_true, true_implies]
    exact ⟨fun ⟨a,b,c⟩ => ⟨a,c,b⟩,fun ⟨a,c,b⟩ => ⟨a,b,c⟩⟩

/-- All fixed fields occupy [40,237). The discriminant occupies [0,4).
The other 36 route bytes matter exactly when the route is present.
The final three bytes of this 240-byte Rust leaf are padding. -/
theorem coverage (x y : Image) :
    readLeaf x = readLeaf y ↔ between x y 0 4 ∧
      (field x 0 4 ≠ zeroTag → between x y 4 40) ∧ between x y 40 237 := by
  rw [divide x y 40 72 237 (by decide) (by decide),
      divide x y 72 80 237 (by decide) (by decide),
      divide x y 80 112 237 (by decide) (by decide),
      divide x y 112 120 237 (by decide) (by decide),
      divide x y 120 152 237 (by decide) (by decide),
      divide x y 152 160 237 (by decide) (by decide),
      divide x y 160 192 237 (by decide) (by decide),
      divide x y 192 224 237 (by decide) (by decide),
      divide x y 224 228 237 (by decide) (by decide),
      divide x y 228 232 237 (by decide) (by decide),
      divide x y 232 236 237 (by decide) (by decide)]
  simp only [readLeaf,Leaf.mk.injEq,fieldRange,routeRange]
  constructor
  · rintro ⟨s,i,c,t,h,n,e,k,⟨r,l⟩,d,f,p,w⟩
    exact ⟨r,l,n,h,e,d,f,t,p,w,s,i,c,k⟩
  · rintro ⟨r,l,n,h,e,d,f,t,p,w,s,i,c,k⟩
    exact ⟨s,i,c,t,h,n,e,k,⟨r,l⟩,d,f,p,w⟩

inductive Test where
  | scalar (offset width : Nat)
  | memcmp (offset width : Nat)
  | route

def evaluate (a b : Image) : Test → Bool
  | .scalar off width => decide (field a off width = field b off width)
  | .memcmp off width => equalBytes (field a off width) (field b off width)
  | .route => routeGuard a b

structure Edge where
  label : Nat
  test : Test
  yes : Nat
  no : Nat

def path : List Edge :=
  [⟨64,.scalar 224 4,76,345⟩, ⟨76,.scalar 228 4,82,345⟩,
   ⟨82,.scalar 232 4,88,345⟩, ⟨88,.scalar 152 8,94,345⟩,
   ⟨94,.scalar 72 8,100,345⟩, ⟨100,.memcmp 40 32,105,345⟩,
   ⟨105,.memcmp 80 32,110,345⟩, ⟨110,.scalar 236 1,116,345⟩,
   ⟨116,.route,118,345⟩, ⟨118,.scalar 112 8,124,345⟩,
   ⟨124,.memcmp 120 32,129,345⟩, ⟨129,.memcmp 160 32,136,345⟩,
   ⟨136,.memcmp 192 32,141,345⟩]

def testList (a b : Image) (edges : List Edge) : List Bool :=
  edges.map (fun e => evaluate a b e.test)

def tests (actual expected : Image) := testList actual expected path

theorem count (actual expected : Image) : (tests actual expected).length = 13 := rfl

theorem accepted (actual expected : Image) :
    (tests actual expected).all id = true ↔ readLeaf actual = readLeaf expected := by
  simp [tests,testList,path,evaluate,byteComparison,routeComparison,readLeaf]

/-- A mismatch transfers control immediately. No later comparison is
performed, even when the list of all test outcomes is used in a theorem. -/
def walk (x y : Image) : Nat → List Edge → Nat
  | pc, [] => pc
  | pc, e :: rest =>
    if pc = e.label then
      if evaluate x y e.test then walk x y e.yes rest else e.no
    else pc

def linked : Nat → List Edge → Bool
  | pc, [] => pc == 141
  | pc, e :: rest => (pc == e.label) && (e.no == 345) && linked e.yes rest

theorem linear (x y : Image) (pc : Nat) (edges : List Edge) (ok : linked pc edges = true) :
    walk x y pc edges = if (testList x y edges).all id then 141 else 345 := by
  induction edges generalizing pc with
  | nil => simpa [walk,testList] using (show pc = 141 by simpa [linked] using ok)
  | cons e rest ih =>
    simp only [linked,Bool.and_eq_true,beq_iff_eq] at ok
    cases h : evaluate x y e.test <;>
      simp [walk,ok.1.1,h,ok.1.2,ih e.yes ok.2,testList]

def select (actual expected : Image) := walk actual expected 64 path

theorem branch (actual expected : Image) :
    select actual expected = if readLeaf actual = readLeaf expected then 141 else 345 := by
  unfold select
  rw [linear actual expected 64 path (by decide)]
  change (if (tests actual expected).all id then 141 else 345) = _
  simp only [accepted]

#print axioms byteComparison
#print axioms routeComparison
#print axioms unrouted
#print axioms routed
#print axioms fieldRange
#print axioms coverage
#print axioms count
#print axioms accepted
#print axioms linear
#print axioms branch
end Fastpq.Security.DeployEquality
