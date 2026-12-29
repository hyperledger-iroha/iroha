import Fastpq.Security.ReportPayment

/-! Normal drop glue after the Ok store in verify_bound. The linked
text selects four storage releases, predecessor zeroization and a
non-final Arc decrement. Allocation identity and size are checked
against the live heap. Imported library calls are represented by their
effects. Unmapping an allocation models loss of access, not erasure
by the allocator. The two panic paths are outside the normal return. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn fields(
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::struct DeepComposition {
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::struct DeepGeometry {
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::struct PublicColumnReconstruction {
-- Rust: crates/fastpq_prover/src/backend/fixed_schedule.rs::struct PeriodicSelectors {
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::enum Phase {
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::struct Transcript {
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::impl Drop for Transcript {
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::enum Message {
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge(&mut self)
-- Rust: crates/fastpq_prover/src/backend/compact_sha3.rs::struct Context {

namespace Fastpq.Security.ReportDrop
open ReturnBytes (Memory)
set_option maxRecDepth 8192
set_option maxHeartbeats 4000000

/-- Whole linked symbols. Imported stubs have no local body. -/
def words : Nat → List Nat
  | 0x7ac6c => [0xa9bf7bfd,0x910003fd,0x97ffe080,0xa8c17bfd,0xd65f03c0]
  | 0x7a8c0 => [0xa9bf7bfd,0x910003fd,0x9400033b,0xa8c17bfd,0xd65f03c0]
  | 0x73408 => [0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0x940c9b81,0x14000008,0xf94007e0,0x94000625,0x1400000b,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffffa,0xf94007e0,0x9400061e,0xa9427bfd,0x9100c3ff,0xd65f03c0,0x940d2200,0xf9400be0,0x940d2bb5]
  | 0x7a67c => [0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0x940a9940,0x14000009,0xf94007e8,0x9100a100,0x94000068,0x14000009,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffff9,0xf94007e8,0x9100a100,0x94000060,0x14000008,0xf94007e0,0x9400004a,0x1400000b,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffffa,0xf94007e0,0x94000043,0xa9427bfd,0x9100c3ff,0xd65f03c0,0x940d0557,0xf9400be0,0x940d0f0c]
  | 0x72e74 => [0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0x940c9cab,0x14000008,0xf94007e0,0x9400072b,0x1400000b,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffffa,0xf94007e0,0x94000724,0xa9427bfd,0x9100c3ff,0xd65f03c0,0x940d2365,0xf9400be0,0x940d2d1a]
  | 0x7b5b4 => [0xa9bf7bfd,0x910003fd,0x97fffd05,0xa8c17bfd,0xd65f03c0]
  | 0x39a21c => [0xd65f03c0]
  | 0x74cb8 => [0xa9bf7bfd,0x910003fd,0x940aade9,0xa8c17bfd,0xd65f03c0]
  | 0x320b8c => [0xa9bf7bfd,0x910003fd,0x9100c000,0x94026da5,0xa8c17bfd,0xd65f03c0]
  | 0x7a83c => [0xa9bf7bfd,0x910003fd,0x97ffff89,0xa8c17bfd,0xd65f03c0]
  | 0x7a7f0 => [0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e0,0xf9400009,0xd2f00008,0x8b080128,0xd2f0000a,0xeb0a0129,0x9a9f2508,0xf1000508,0x54000040,0x14000004,0xf94007e0,0x97fffe25,0x14000001,0xa9417bfd,0x910083ff,0xd65f03c0]
  | 0x39a130 => [0xd65f03c0]
  | 0x74b3c => [0xa9bf7bfd,0x910003fd,0x940aad9d,0xa8c17bfd,0xd65f03c0]
  | 0x7a9d0 => [0xa9bf7bfd,0x910003fd,0x940cfc61,0xa8c17bfd,0xd65f03c0]
  | 0x320464 => [0xa9bf7bfd,0x910003fd,0x52800108,0xaa0803e1,0x52800408,0xaa0803e2,0x94026b5e,0xa8c17bfd,0xd65f03c0]
  | 0x7a668 => [0xa9bf7bfd,0x910003fd,0x97ffe77f,0xa8c17bfd,0xd65f03c0]
  | 0x3201b8 => [0xa9bf7bfd,0x910003fd,0x52800108,0xaa0803e1,0x52800808,0xaa0803e2,0x94026c09,0xa8c17bfd,0xd65f03c0]
  | 0x7446c => [0xa9bf7bfd,0x910003fd,0x940bbf21,0xa8c17bfd,0xd65f03c0]
  | 0x3640f8 => [0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e0,0xf9400009,0x52800028,0xcb0803e8,0xf8680128,0xf1000508,0x54000040,0x14000006,0x52800040,0x97fe23b1,0xf94007e0,0x97fad0eb,0x14000002,0x14000001,0xa9417bfd,0x910083ff,0xd65f03c0]
  | _ => []

inductive Event where
  | vector (align stride : Nat)
  | boxed
  | zeroize (offset : Nat)
  | arc (offset : Nat)
  | phase
  | fault
  deriving DecidableEq, Repr

def callee (base index w : Nat) :=
  if w / 2^26 = 37 then Link.branch (base+4*index) w else 0

/-- Recognize the normal arm64 paths. In both Vec routines B at +5
skips the unwind path and reloads X0 at +13. The two transcript
branches reload the saved pointer at +14 and +25. A wrapper passes
X0 unchanged. In the RawVec bodies MOV W8 and MOV X1/X2 carry the
alignment and stride to the library. Unknown bodies fail closed. -/
def plan : Nat → Nat → Nat → List Event
  | 0,_,_ => [.fault]
  | fuel+1,a,p =>
    if a = 0x3b9af0 then [.vector 4 4]
    else if a = 0x3b9b5c then [.boxed]
    else match words a with
    | [0xd65f03c0] => []
    | [0xa9bf7bfd,0x910003fd,bl,0xa8c17bfd,0xd65f03c0] =>
      plan fuel (callee a 2 bl) p
    | [0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,first,0x14000008,
        _,_,_,_,_,_,_,0xf94007e0,second,0xa9427bfd,0x9100c3ff,0xd65f03c0,_,_,_] =>
      plan fuel (callee a 4 first) p ++ plan fuel (callee a 14 second) p
    | [0xa9bf7bfd,0x910003fd,alignment,0xaa0803e1,size,0xaa0803e2,bl,0xa8c17bfd,0xd65f03c0] =>
      if callee a 6 bl = 0x3bb1f4 ∧ alignment/2^21 = 0x294 ∧ alignment%32 = 8 ∧
          size/2^21 = 0x294 ∧ size%32 = 8 then [.vector (alignment/32%65536) (size/32%65536)]
      else [.fault]
    | 0xd100c3ff :: 0xa9027bfd :: 0x910083fd :: [0xf90007e0,first,0x14000009,
        _,_,_,_,_,_,_,_,0xf94007e8,0x9100a100,second,0x14000008,_,_,_,_,_,_,_,
        0xf94007e0,third,0xa9427bfd,0x9100c3ff,0xd65f03c0,_,_,_] =>
      plan fuel (callee a 4 first) p ++ plan fuel (callee a 16 second) (p+40) ++
        plan fuel (callee a 26 third) p
    | [0xa9bf7bfd,0x910003fd,0x9100c000,bl,0xa8c17bfd,0xd65f03c0] =>
      if callee a 3 bl = 0x3bc22c then [.zeroize (p+48)] else [.fault]
    | [0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e0,0xf9400009,0x52800028,
        0xcb0803e8,0xf8680128,0xf1000508,0x54000040,0x14000006,_,_,_,_,_,
        0x14000001,0xa9417bfd,0x910083ff,0xd65f03c0] => [.arc p]
    | [0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e0,0xf9400009,0xd2f00008,
        0x8b080128,0xd2f0000a,0xeb0a0129,0x9a9f2508,0xf1000508,0x54000040,
        0x14000004,_,_,_,0xa9417bfd,0x910083ff,0xd65f03c0] => [.phase]
    | _ => [.fault]

theorem recipes :
    plan 6 0x7ac6c 0 = [.vector 8 64] ∧ plan 6 0x7a8c0 0 = [.boxed] ∧
    plan 6 0x3b9af0 0 = [.vector 4 4] ∧ plan 6 0x73408 0 = [.vector 8 32] ∧
    plan 6 0x7a67c 0 = [.zeroize 48,.arc 40,.phase] := by decide +kernel

/-- CSINC after the niche comparison, followed by SUBS #1 and B.EQ.
A valid pending tape has a capacity below the high-bit niche. -/
def dropTape (word : Nat) : Bool :=
  (if word ≥ 2^63 then (word+2^63)%2^64 else 1) == 1

theorem tape_iff (w : Nat) (width : w < 2^64) :
    dropTape w = true ↔ w < 2^63 ∨ w = 2^63+1 := by
  rw [dropTape,beq_iff_eq]
  split
  · rw [Nat.mod_eq_sub_mod (by omega : 2^64 ≤ w+2^63),Nat.mod_eq_of_lt (by omega)]
    omega
  · omega

/-- LDADDL of -1 returns the previous strong count. Only a final
reference takes the acquire fence and drop_slow path. -/
def decrement (strong : Nat) := (strong+(2^64-1))%2^64

theorem shared (strong : Nat) (many : 2 ≤ strong) (width : strong < 2^64) :
    strong ≠ 1 ∧ decrement strong = strong-1 ∧ 0 < decrement strong := by
  unfold decrement
  rw [Nat.mod_eq_sub_mod (by omega : 2^64 ≤ strong+(2^64-1)),Nat.mod_eq_of_lt (by omega)]
  omega

inductive Resource where
  | allocation (bytes align : Nat)
  | strongCounter
  deriving DecidableEq

def Resource.size : Resource → Nat
  | .allocation bytes _ => bytes
  | .strongCounter => 8

/-- Linear permissions held at the call. A strongCounter grant is a
single Arc release at its atomic linearization point. -/
structure Owners where
  live : Nat → Option Resource

def Owners.unowned (h : Owners) (addr : Nat) : Prop :=
  ∀ p b, h.live p = some b → addr < p ∨ p+b.size ≤ addr

def consume (h : Owners) (ptr : Nat) : Owners :=
  ⟨fun k => if k = ptr then none else h.live k⟩

theorem consumed (h : Owners) (ptr : Nat) :
    (consume h ptr).live ptr = none ∧ ∀ k, k ≠ ptr → (consume h ptr).live k = h.live k := by
  simp [consume]
  intro k ne
  simp [ne]

def word (m : Memory) (p : Nat) :=
  (ReturnBytes.load m p 8).map DecoderRefinement.little

inductive Action where
  | empty
  | free (ptr bytes align : Nat)
  | release (ptr strong : Nat)
  deriving DecidableEq, Repr

/-- Zero capacity uses no allocator. For these nonzero-sized elements
a nonempty request must use capacity, including any spare slots. -/
def layout (ptr len cap align stride : Nat) : Option Action :=
  if 0 < ptr ∧ 0 < align ∧ 0 < stride ∧ ptr % align = 0 ∧ len ≤ cap ∧
     cap*stride < 2^63 ∧ ptr+cap*stride ≤ 2^64 then
    if cap = 0 then some .empty else some (.free ptr (cap*stride) align)
  else none

theorem free_iff (ptr len cap align stride b n a : Nat) :
    layout ptr len cap align stride = some (.free b n a) ↔
      (0 < ptr ∧ 0 < align ∧ 0 < stride ∧ ptr % align = 0 ∧ len ≤ cap ∧
        cap*stride < 2^63 ∧ ptr+cap*stride ≤ 2^64) ∧
        cap ≠ 0 ∧ ptr = b ∧ cap*stride = n ∧ align = a := by
  unfold layout
  split
  · split <;> simp_all
  · rename_i invalid
    exact ⟨fun h => by contradiction,fun h => (invalid h.1).elim⟩

theorem empty_iff (ptr len cap align stride : Nat) :
    layout ptr len cap align stride = some .empty ↔
      0 < ptr ∧ 0 < align ∧ 0 < stride ∧ ptr % align = 0 ∧ len = 0 ∧ cap = 0 ∧ ptr ≤ 2^64 := by
  by_cases c : cap = 0
  · subst cap
    simp [layout]
  · unfold layout
    split <;> simp [c]

/-- The captured Vec puts capacity, pointer and length at 0, 8, 16.
The boxed [u64] fat pointer has data and element count at 0 and 8. -/
def classify (m : Memory) (target p : Nat) : Option Action := do
  match plan 6 target 0 with
  | [.vector a stride] => layout (← word m (p+8)) (← word m (p+16)) (← word m p) a stride
  | [.boxed] =>
    let n ← word m (p+8)
    layout (← word m p) n n 8 8
  | [.zeroize 48,.arc 40,.phase] =>
    let phase ← word m p
    let ptr ← word m (p+40)
    let strong ← word m ptr
    guard (target == 0x7a67c && !dropTape phase &&
      decide (2 ≤ strong ∧ strong < 2^64 ∧ 0 < ptr ∧ ptr%8 = 0 ∧ ptr+8 ≤ 2^64 ∧
        p+80 ≤ 2^64 ∧ ReturnBytes.Apart p 80 ptr 8))
    return .release ptr strong
  | _ => none

def unmap (m : Memory) (ptr bytes : Nat) : Memory :=
  fun i => if ptr ≤ i ∧ i < ptr+bytes then none else m i

def release (m : Memory) (p ptr strong : Nat) : Memory :=
  ReportMemory.overlay (ReportMemory.overlay m (p+48) (List.replicate 32 0)) ptr
    (DecoderRefinement.writeLE 8 (decrement strong))

def execute (h : Owners) (m : Memory) (target p : Nat) : Action → Option (Owners × Memory)
  | .empty => some (h,m)
  | .free ptr n a =>
    if h.live ptr = some (.allocation n a) then some (consume h ptr,unmap m ptr n) else none
  | .release ptr strong =>
    if target = 0x7a67c ∧ h.live ptr = some .strongCounter then
      some (consume h ptr,release m p ptr strong)
    else none

def checked (h : Owners) (target p : Nat) (m : Memory) :=
  (classify m target p).bind (execute h m target p)

/-- Total memory projection for the caller's frame rule. Only a
successful checked operation witnesses a normal return. -/
def drop (h : Owners) (target p : Nat) (m : Memory) : Memory :=
  ((checked h target p m).map Prod.snd).getD m

def localEffect (target p addr : Nat) : Prop :=
  target = 0x7a67c ∧ p+48 ≤ addr ∧ addr < p+80

theorem checked_free (h : Owners) (target p : Nat) (m : Memory) (ptr bytes align : Nat)
    (observed : classify m target p = some (.free ptr bytes align)) :
    checked h target p m = some (consume h ptr,unmap m ptr bytes) ↔
      h.live ptr = some (.allocation bytes align) := by
  rw [checked,observed,Option.bind_some,execute]
  split <;> simp_all

theorem no_double_free (h : Owners) (target p : Nat) (m : Memory) (ptr n a : Nat) :
    execute (consume h ptr) m target p (.free ptr n a) = none := by
  rw [execute,(consumed h ptr).1]
  rfl

theorem unmapped (m : Memory) (ptr n i : Nat) (hi : i < n) :
    unmap m ptr n (ptr+i) = none := by
  unfold unmap
  split <;> first | rfl | omega

theorem released (m : Memory) (p ptr strong : Nat) (away : ReturnBytes.Apart p 80 ptr 8) :
    ReturnBytes.Has (release m p ptr strong) ptr (DecoderRefinement.writeLE 8 (decrement strong)) ∧
    ReturnBytes.Has (release m p ptr strong) (p+48) (List.replicate 32 0) := by
  refine ⟨ReportMemory.placed _ _ _,ReportMemory.retained _ _ _ _ _ (ReportMemory.placed _ _ _) ?_⟩
  unfold ReturnBytes.Apart at away ⊢
  rw [List.length_replicate]
  change p+48+32 ≤ ptr ∨ ptr+8 ≤ p+48
  omega

theorem execute_frame (h : Owners) (target p : Nat) (m : Memory) (addr : Nat)
    (off : ¬localEffect target p addr) (safe : h.unowned addr)
    (a : Action) (h' : Owners) (m' : Memory)
    (ok : execute h m target p a = some (h',m')) : m' addr = m addr := by
  cases a with
  | empty => cases ok; rfl
  | free ptr n align =>
    rw [execute] at ok
    split at ok
    · rename_i owned
      cases ok
      have outside := safe _ _ owned
      simp only [Resource.size] at outside
      unfold unmap
      split <;> first | rfl | omega
    · contradiction
  | release ptr strong =>
    rw [execute] at ok
    split at ok
    · rename_i owned
      cases ok
      have outside := safe _ _ owned.2
      have untouched : ¬(p+48 ≤ addr ∧ addr < p+80) := fun b => off ⟨owned.1,b⟩
      simp only [Resource.size] at outside
      have width : (DecoderRefinement.writeLE 8 (decrement strong)).length = 8 := rfl
      simp only [release,ReportMemory.overlay,width,List.length_replicate]
      split
      · omega
      · rfl
    · contradiction

theorem preserves (h : Owners) (target p : Nat) (m : Memory) (addr : Nat)
    (off : ¬localEffect target p addr) (safe : h.unowned addr) :
    drop h target p m addr = m addr := by
  unfold drop
  cases ok : checked h target p m with
  | none => rfl
  | some hm =>
    obtain ⟨h',m'⟩ := hm
    obtain ⟨a,_,done⟩ := Option.bind_eq_some_iff.mp ok
    exact execute_frame h target p m addr off safe a h' m' done

theorem unowned_next (h : Owners) (target p : Nat) (m : Memory) (addr : Nat)
    (safe : h.unowned addr) (h' : Owners) (m' : Memory)
    (ok : checked h target p m = some (h',m')) : h'.unowned addr := by
  have used (ptr : Nat) : (consume h ptr).unowned addr := by
    intro b k grant
    by_cases e : b = ptr
    · rw [e,(consumed h ptr).1] at grant
      contradiction
    · rw [(consumed h ptr).2 _ e] at grant
      exact safe _ _ grant
  obtain ⟨a,_,done⟩ := Option.bind_eq_some_iff.mp ok
  cases a with
  | empty => cases done; exact safe
  | free b _ _ =>
    rw [execute] at done
    split at done
    · cases done; exact used b
    · contradiction
  | release b _ =>
    rw [execute] at done
    split at done
    · cases done; exact used b
    · contradiction

abbrev Calls := List (Nat × Nat × Nat)

def boundCalls : Calls :=
  [(1106,0x7ac6c,0x1bc8),(1110,0x7a8c0,0x1a10),(1114,0x3b9af0,0x16d0),
   (1117,0x73408,0x7e0),(1120,0x7a67c,0x360)]

/-- This execution threads the remaining grants through all calls.
There is no default success when a source word or a grant is absent. -/
def series (sp : Nat) : Calls → Owners → Memory → Option (Owners × Memory)
  | [],h,m => some (h,m)
  | (_,target,off)::rest,h,m => do
    let (next,after) ← checked h target (sp+off) m
    series sp rest next after

theorem series_frame (sp : Nat) (calls : Calls) (h : Owners) (m : Memory) (addr : Nat)
    (away : ∀ i target offset, (i,target,offset) ∈ calls → ¬localEffect target (sp+offset) addr)
    (safe : h.unowned addr) (h' : Owners) (m' : Memory)
    (ok : series sp calls h m = some (h',m')) : m' addr = m addr ∧ h'.unowned addr := by
  induction calls generalizing h m with
  | nil => cases ok; exact ⟨rfl,safe⟩
  | cons c cs ih =>
    obtain ⟨i,target,off⟩ := c
    rw [series] at ok
    obtain ⟨⟨next,after⟩,step,tail⟩ := Option.bind_eq_some_iff.mp ok
    have live := unowned_next h target (sp+off) m addr safe next after step
    obtain ⟨same,last⟩ := ih next after
      (fun a b d mem => away a b d (.tail _ mem)) live tail
    obtain ⟨a,_,done⟩ := Option.bind_eq_some_iff.mp step
    exact ⟨same.trans (execute_frame h target (sp+off) m addr
      (away i target off (.head _)) safe a next after done),last⟩

theorem bound_frame (sp : Nat) (h : Owners) (m : Memory) (addr : Nat)
    (above : sp+0x3b0 ≤ addr) (safe : h.unowned addr) (h' : Owners) (m' : Memory)
    (ok : series sp boundCalls h m = some (h',m')) : m' addr = m addr ∧ h'.unowned addr := by
  refine series_frame _ _ _ _ _ ?_ safe _ _ ok
  intro i target offset mem hit
  simp only [boundCalls,List.mem_cons,List.not_mem_nil,Prod.mk.injEq] at mem
  unfold localEffect at hit
  rcases mem with a|a|a|a|a|a <;> first | contradiction | omega

theorem return_preserved (sp out : Nat) (h : Owners) (m : Memory)
    (above : sp+0x3b0 ≤ out) (safe : ∀ i, i < 112 → h.unowned (out+i))
    (h' : Owners) (m' : Memory) (ok : series sp boundCalls h m = some (h',m'))
    (bytes : List UInt8) (size : bytes.length = 112) (ready : ReturnBytes.Has m out bytes) :
    ReturnBytes.load m' out 112 = some bytes := by
  rw [← size,ReturnBytes.load_has]
  intro i b hi
  have inRange := (List.getElem?_eq_some_iff.mp hi).choose
  rw [(bound_frame sp h m (out+i) (by omega) (safe i (by omega)) h' m' ok).1]
  exact ready i b hi

/-- Concrete witness with four distinct allocations, a nonpending
phase, two strong references, and spare query capacity. Only the
source words read by the five drop paths need initial values. -/
def exampleWords : Nat → Option Nat
  | 0x11bc8 => some 301
  | 0x11bd0 => some 0x20000
  | 0x11bd8 => some 301
  | 0x11a10 => some 0x30000
  | 0x11a18 => some 512
  | 0x116d0 => some 80
  | 0x116d8 => some 0x40000
  | 0x116e0 => some 77
  | 0x107e0 => some 923
  | 0x107e8 => some 0x50000
  | 0x107f0 => some 923
  | 0x10360 => some (2^63+2)
  | 0x10388 => some 0x60000
  | 0x60000 => some 2
  | _ => none

def exampleMemory : Memory := fun addr => do
  let w ← exampleWords (addr-addr%8)
  (DecoderRefinement.writeLE 8 w)[addr%8]?

def exampleOwners (queryBytes : Nat) : Owners :=
  ⟨fun
    | 0x20000 => some (.allocation (301*64) 8)
    | 0x30000 => some (.allocation (512*8) 8)
    | 0x40000 => some (.allocation queryBytes 4)
    | 0x50000 => some (.allocation (923*32) 8)
    | 0x60000 => some .strongCounter
    | _ => none⟩

def observe (queryBytes : Nat) : Option Bool := do
  let (h,m) ← series 0x10000 boundCalls (exampleOwners queryBytes) exampleMemory
  return [0x20000,0x30000,0x40000,0x50000,0x60000].all (fun a => (h.live a).isNone) &&
    word m 0x60000 == some 1 &&
    (List.range 32).all (fun i => m (0x10390+i) == some 0)

theorem concrete : observe (80*4) = some true := by decide +kernel

/-- Substituting the length for the capacity loses the release grant. -/
theorem wrong_capacity : observe (77*4) = none := by decide +kernel

end Fastpq.Security.ReportDrop
