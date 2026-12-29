import Fastpq.Security.ReturnedPayment

/-! Drop the binding in verify_decoded after the transcript's Arc release.
The linked path reads the old counts at the atomic steps. The final
strong release destroys the payload and drops the implicit weak reference.
Imported Box, zeroize and Global operations use their memory contracts.
The return proof uses a stable allocation between the count observations.
It excludes panics, a racing change of the descriptor and a sentinel Weak. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::struct Context {
-- Rust: crates/fastpq_prover/src/backend/compact_sha3.rs::struct AbsorbedPrefix {
-- Rust: crates/fastpq_isi/src/keccak256.rs::struct Sponge {
namespace Fastpq.Security.PrefixRelease
open ReportDrop (Owners word decrement unmap)
open ReportExit (Context Observer Drop Stable Quiet Ready)
open BodyArguments (decodedSP boundSP resultSlot)
open ReturnBytes (Memory readResult)
open ReportMemory (overlay)
set_option maxRecDepth 16384
set_option maxHeartbeats 3600000

def words : Nat → List Nat
  | 0x2184dc => [0xd100c3ff,0xa9027bfd,0x910083fd,0xf9400008,0xf90003e8,0x91002008,0xf90007e8,0xf9400008,0x91004100,0x97f98821,0x14000008,0x910003e0,0x97f96ff6,0x1400000b,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffffa,0x910003e0,0x97f96fef,0xa9427bfd,0x9100c3ff,0xd65f03c0,0x94068dc6,0xf9400be0,0x9406977b]
  | 0x7a584 => [0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0x940cfd6f,0x14000009,0xf94007e8,0x91004100,0x97fffedb,0x14000009,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffff9,0xf94007e8,0x91004100,0x97fffed3,0x14000009,0xf94007e8,0x91038100,0x97fffed4,0x1400000c,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffff9,0xf94007e8,0x91038100,0x97fffecc,0xa9427bfd,0x9100c3ff,0xd65f03c0,0x940d0593,0xf9400be0,0x940d0f48]
  | 0x744e4 => [0xa9bf7bfd,0x910003fd,0x940bccee,0xa8c17bfd,0xd65f03c0]
  | 0x3678a4 => [0xd10103ff,0xa9037bfd,0x9100c3fd,0xf9000be0,0xf9400008,0xf9000fe8,0xb1000508,0x540001c0,0x14000001,0xf9400fe8,0xaa0803e9,0x91002129,0xf81f03a9,0xf81f83a8,0xf85f03a9,0x52800028,0xcb0803e8,0xf8680128,0xf1000508,0x54000060,0x1400000a,0x14000022,0x52800040,0x97fe15bb,0xf9400be8,0x91002109,0xf90003e9,0xf9400108,0xf90007e8,0x14000002,0x14000018,0x52800108,0xaa0803e0,0xf0000d41,0x91358021,0x97fe74db,0x14000001,0x14000001,0x52803808,0xaa0803e0,0x52800108,0xaa0803e1,0xf0000d42,0x9135e042,0x97fe7520,0x14000001,0xf94007e1,0xf94003e0,0x52800108,0xaa0803e2,0x52803808,0xaa0803e3,0x94015306,0x14000001,0x14000001,0xa9437bfd,0x910103ff,0xd65f03c0]
  | 0x7a110 => [0xa9bf7bfd,0x910003fd,0x94000008,0xa8c17bfd,0xd65f03c0]
  | 0x7a124 => [0xa9bf7bfd,0x910003fd,0x94000003,0xa8c17bfd,0xd65f03c0]
  | 0x2ecfec => [0xd10083ff,0xa9017bfd,0x910043fd,0xaa0003e8,0x92401d08,0xf90007e8,0xb40001e8,0x14000001,0xf94007e8,0xf1000508,0x54000240,0x14000001,0xf94007e8,0xf1000908,0x54000200,0x14000001,0xf94007e8,0xf1000d08,0x540001c0,0x14000001,0x1400000e,0x90000820,0x912f9800,0x52800a68,0xaa0803e1,0xf00010e2,0x911d2042,0x94033b16,0xd5033bbf,0x14000007,0xd50339bf,0x14000005,0xd5033bbf,0x14000003,0xd5033bbf,0x14000001,0xa9417bfd,0x910083ff,0xd65f03c0]
  | 0x7a138 => [0xa9bf7bfd,0x910003fd,0x97fff07d,0xa8c17bfd,0xd65f03c0]
  | 0x76334 => [0xa9bf7bfd,0x910003fd,0x940b3ef2,0xa8c17bfd,0xd65f03c0]
  | 0x345f04 => [0xa9bf7bfd,0x910003fd,0x9401db29,0xa8c17bfd,0xd65f03c0]
  | _ => []

/-- Control and calls on the normal path. The linked conditional branches
are forward BEQ and CBZ. The acquisition fence has argument 2, so its
CBZ falls through and the second equality branch is taken. -/
inductive Event where
  | call (index target : Nat)
  | acquire
  | release (index : Nat)
  deriving Repr, DecidableEq

def body (base : Nat) := if base = 0x3640f8 then ReportDrop.words base else words base

def follow (base : Nat) (taken : List Nat) : Nat → Nat → Option (List Event)
  | 0,_ => none
  | fuel+1,i => do
    let w ← (body base)[i]?
    if w = 0xd65f03c0 then return []
    let next := follow base taken fuel
    if w / 2^26 = 37 then
      return .call i (ReportDrop.callee base i w) :: (← next (i+1))
    if w / 2^26 = 5 then next (i+w%2^26)
    else if w / 2^24 = 0x54 ∧ w%32 = 0 ∨ w / 2^24 = 0xb4 then
      next (if i ∈ taken then i+w/32%2^19 else i+1)
    else if w = 0xd50339bf then return .acquire :: (← next (i+1))
    else if w = 0xf8680128 then return .release i :: (← next (i+1))
    else next (i+1)

def path (base : Nat) (taken : List Nat := []) := follow base taken 60 0

theorem linked :
    ReportDrop.plan 6 0x7a83c 0 = [.arc 0] ∧
    path 0x3640f8 = some [.release 7] ∧
    path 0x3640f8 [9] = some [.release 7,.call 12 0x2ecfec,.call 14 0x2184dc] ∧
    path 0x2ecfec [14] = some [.acquire] ∧
    path 0x2184dc = some [.call 9 0x7a584,.call 19 0x744e4] ∧
    path 0x7a584 = some [.call 4 0x3b9b50,.call 16 0x7a110,.call 28 0x7a124] ∧
    path 0x7a110 = some [.call 2 0x7a138] ∧ path 0x7a124 = some [.call 2 0x7a138] ∧
    path 0x7a138 = some [.call 2 0x76334] ∧ path 0x76334 = some [.call 2 0x345f04] ∧
    path 0x345f04 = some [.call 2 0x3bcbb0] ∧ path 0x744e4 = some [.call 2 0x3678a4] ∧
    path 0x3678a4 = some [.release 17] ∧
    path 0x3678a4 [19] = some [.release 17,.call 23 0x2ecfec,.call 35 0x304c9c,
      .call 44 0x304dd4,.call 52 0x3bc58c] := by decide +kernel

def add (pc i : Nat) :=
  let w := ((body pc)[i]?).getD 0
  if w / 2^22 = 0x244 then w / 2^10 % 4096 else 0

def mov (pc i : Nat) :=
  let w := ((body pc)[i]?).getD 0
  if w / 2^21 = 0x294 then w / 32 % 65536 else 0

def dataOffset := add 0x2184dc 8
def hashOffset := dataOffset + add 0x7a584 15
def xofOffset := dataOffset + add 0x7a584 27
def weakOffset := add 0x3678a4 11
def size := mov 0x3678a4 50
def alignment := mov 0x3678a4 48

theorem layout :
    dataOffset = 16 ∧ hashOffset = 32 ∧ xofOffset = 240 ∧ weakOffset = 8 ∧
    size = 448 ∧ alignment = 8 ∧ mov 0x3678a4 38 = size ∧ mov 0x3678a4 40 = alignment ∧
    mov 0x3640f8 11 = 2 ∧ mov 0x3678a4 22 = 2 ∧
    ((body 0x3640f8).drop 5).take 4 = [0x52800028,0xcb0803e8,0xf8680128,0xf1000508] ∧
    ((body 0x3678a4).drop 15).take 4 = [0x52800028,0xcb0803e8,0xf8680128,0xf1000508] := by
  decide +kernel

/-- A strong release at old count one calls drop_slow. The implicit
weak reference keeps the allocation live through both zeroize calls.
The width of ClearingWords<25> is 25 times 8 bytes. -/
def put (m : Memory) (atAddr value : Nat) :=
  overlay m atAddr (DecoderRefinement.writeLE 8 value)

def erase (m : Memory) (p : Nat) := overlay m p (List.replicate 200 0)

def destroy (m : Memory) (p b n weak : Nat) :=
  let after := unmap (put m p 0) b n
  let cleared := erase (erase after (p+hashOffset)) (p+xofOffset)
  put cleared (p+weakOffset) (decrement weak)

inductive Action where
  | shared (strong : Nat)
  | finalStrong (b n weak : Nat)
  deriving DecidableEq, Repr

def applyRelease (m : Memory) (p : Nat) : Action → Memory
  | .shared strong => put m p (decrement strong)
  | .finalStrong b n weak =>
    let z := destroy m p b n weak
    if weak = 1 then unmap z p size else z

def classify (h : Owners) (m : Memory) (p strong : Nat) : Option Action := do
  guard (0 < strong ∧ strong < 2^64)
  if strong ≠ 1 then return .shared strong
  else
    let weak ← word m (p+weakOffset)
    guard (0 < weak ∧ weak < 2^64)
    let b ← word m (p+dataOffset)
    let n ← word m (p+dataOffset+8)
    guard (0 < b ∧ n < 2^63 ∧ b+n ≤ 2^64)
    guard (n = 0 ∨ (h.live b = some (.allocation n 1) ∧ ReturnBytes.Apart p size b n))
    return .finalStrong b n weak

def run (h : Owners) (slot : Nat) (m : Memory) : Option Memory := do
  let p ← word m slot
  guard (0 < p ∧ p%alignment = 0 ∧ p+size ≤ 2^64 ∧ h.live p = some (.allocation size alignment))
  let strong ← word m p
  let a ← classify h m p strong
  return applyRelease m p a

theorem nonfinal (h : Owners) (m : Memory) (p strong : Nat)
    (many : 2 ≤ strong) (width : strong < 2^64) :
    classify h m p strong = some (.shared strong) ∧
    applyRelease m p (.shared strong) = put m p (strong-1) := by
  obtain ⟨ne,eq,_⟩ := ReportDrop.shared strong many width
  simp [guard,classify,show 0 < strong by omega,width,ne,applyRelease,eq]

theorem last (m : Memory) (p b n i : Nat) (inside : i < 448) :
    applyRelease m p (.finalStrong b n 1) (p+i) = none := by
  simp only [applyRelease,↓reduceIte,show size = 448 from rfl]
  exact ReportDrop.unmapped _ p 448 i inside

theorem strong_cleared (m : Memory) (p b n weak : Nat) :
    ReturnBytes.Has (destroy m p b n weak) (p+32) (List.replicate 200 0) ∧
    ReturnBytes.Has (destroy m p b n weak) (p+240) (List.replicate 200 0) := by
  have len : (DecoderRefinement.writeLE 8 (decrement weak)).length = 8 := rfl
  simp only [destroy,put,erase,show hashOffset = 32 from rfl,
    show xofOffset = 240 from rfl,show weakOffset = 8 from rfl]
  constructor
  · apply ReportMemory.retained
    · apply ReportMemory.retained
      · exact ReportMemory.placed _ _ _
      · simp only [ReturnBytes.Apart,List.length_replicate]; omega
    · simp only [ReturnBytes.Apart,List.length_replicate,len]; omega
  · apply ReportMemory.retained
    · exact ReportMemory.placed _ _ _
    · simp only [ReturnBytes.Apart,List.length_replicate,len]; omega

theorem weak_survives (m : Memory) (p b n weak : Nat) (many : 2 ≤ weak) (fit : weak < 2^64) :
    ReturnBytes.Has (applyRelease m p (.finalStrong b n weak)) (p+8)
      (DecoderRefinement.writeLE 8 (weak-1)) ∧
    ReturnBytes.Has (applyRelease m p (.finalStrong b n weak)) (p+32) (List.replicate 200 0) ∧
    ReturnBytes.Has (applyRelease m p (.finalStrong b n weak)) (p+240) (List.replicate 200 0) := by
  obtain ⟨ne,eq,_⟩ := ReportDrop.shared weak many fit
  simp only [applyRelease,ne,↓reduceIte]
  refine ⟨?_,strong_cleared ..⟩
  rw [← eq]
  exact ReportMemory.placed _ _ _

private theorem granted {P : Prop} [Decidable P] {x : PUnit}
    (h : (guard P : Option Unit) = some x) : P := by
  by_cases proof : P
  · exact proof
  · simp [guard,proof] at h

theorem encoded_heap {h : Owners} {m : Memory} {p strong b n weak : Nat}
    (got : classify h m p strong = some (.finalStrong b n weak)) :
    strong = 1 ∧ word m (p+8) = some weak ∧ 0 < weak ∧ weak < 2^64 ∧
    word m (p+16) = some b ∧ word m (p+24) = some n ∧
    (n = 0 ∨ (h.live b = some (.allocation n 1) ∧ ReturnBytes.Apart p size b n)) := by
  unfold classify at got
  obtain ⟨_,_,select⟩ := Option.bind_eq_some_iff.mp got
  split at select
  · cases select
  rename_i lastOne
  obtain ⟨wc,read,tail⟩ := Option.bind_eq_some_iff.mp select
  obtain ⟨_,valid,tail⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨base,data,tail⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨len,count,tail⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨_,_,tail⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨_,box,fin⟩ := Option.bind_eq_some_iff.mp tail
  cases fin
  exact ⟨by omega,read,(granted valid).1,(granted valid).2,data,
    count,granted box⟩

private theorem effect {h : Owners} {m : Memory} {p strong i : Nat} {a : Action}
    (head : h.live p = some (.allocation size alignment)) (off : h.unowned i)
    (got : classify h m p strong = some a) : applyRelease m p a i = m i := by
  have hdr : i < p ∨ p+448 ≤ i := off _ _ head
  have width (x : Nat) : (DecoderRefinement.writeLE 8 x).length = 8 := rfl
  cases a with
  | shared val =>
    simp only [applyRelease,put,overlay,width]
    split <;> first | rfl | omega
  | finalStrong b n weak =>
    have other : ¬(b ≤ i ∧ i < b+n) := by
      rcases (encoded_heap got).2.2.2.2.2.2 with rfl|⟨owned,_⟩
      · omega
      · have safe : i < b ∨ b+n ≤ i := off _ _ owned
        omega
    have keep := show ¬(p ≤ i ∧ i < p+448) by omega
    have first := show ¬(p ≤ i ∧ i < p+8) by omega
    have second := show ¬(p+8 ≤ i ∧ i < p+8+8) by omega
    have sha := show ¬(p+32 ≤ i ∧ i < p+32+200) by omega
    have shake := show ¬(p+240 ≤ i ∧ i < p+240+200) by omega
    have unchanged : destroy m p b n weak i = m i := by
      simp only [destroy,put,unmap,erase,overlay,width,List.length_replicate,
        show weakOffset = 8 from rfl,show hashOffset = 32 from rfl,
        show xofOffset = 240 from rfl,first,second,sha,
        shake,other,↓reduceIte]
    rw [applyRelease]
    split
    · simp only [unmap,show size = 448 from rfl,keep,unchanged,↓reduceIte]
    · exact unchanged

theorem outside {h : Owners} {slot i : Nat} {m z : Memory} (off : h.unowned i)
    (ok : run h slot m = some z) : z i = m i := by
  obtain ⟨p,_,tail⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,live,tail⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨strong,_,tail⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨a,got,fin⟩ := Option.bind_eq_some_iff.mp tail
  cases fin
  exact effect (granted live).2.2.2 off got

/-- The function-valued drop ABI is total. The guard in checked below
ensures only the successful projection can reach the caller. -/
def dispatch (h : Owners) (closure : Drop) : Drop := fun t p m =>
  if t = 0x7a83c then (run h p m).getD m else closure t p m

theorem callers (h : Owners) (closure : Drop) (clear : ReturnCleanup.Clear h)
    (safe : ReportExit.Preserves BodyArguments.closureSP ReportExit.closureCalls closure) :
    ReturnCleanup.Callers (dispatch h closure) := by
  constructor
  · intro i t off mem m addr hp
    obtain ⟨_,rfl,_⟩ := Prod.mk.inj (List.mem_singleton.mp mem) |>.imp_right Prod.mk.inj
    simp only [dispatch,↓reduceIte]
    cases e : run h (decodedSP+off) m with
    | none => rfl
    | some z => exact outside (clear _ hp) e
  · intro i t off mem m addr hp
    have hold := safe i t off mem m addr hp
    obtain ⟨_,rfl,_⟩ := Prod.mk.inj (List.mem_singleton.mp mem) |>.imp_right Prod.mk.inj
    exact hold

def slot := decodedSP + 0x50

theorem consumed_at_call (h : Owners) (closure : Drop) (m z : Memory)
    (ok : run h slot m = some z) :
    let d := ReturnCleanup.outer (dispatch h closure)
    let before := ReportExit.cleanUp boundSP ReportExit.boundCalls d m
    ReportExit.cleanUp decodedSP ReportExit.decodedCalls d before = z := by
  change (run h slot m).getD m = z
  rw [ok]
  rfl

def checked (k : Context) (h : Owners) (closure : Drop) (obs : Observer) (m : Memory) :=
  if (run h slot m).isSome then
    (ReportExit.finish k (ReturnCleanup.outer (dispatch h closure)) obs m).bind
      fun s => readResult s.mem k.out.toNat
  else none

theorem returned {k : Context} {h : Owners} {closure : Drop} {obs : Observer} {m : Memory}
    (ready : Ready k m) (clear : ReturnCleanup.Clear h)
    (safe : ReportExit.Preserves BodyArguments.closureSP ReportExit.closureCalls closure)
    (quiet : Quiet obs) (out : ReportExit.outside k.out.toNat) :
    checked k h closure obs m =
      if (run h slot m).isSome then readResult m resultSlot else none := by
  rw [checked,ReportExit.after_return ready (ReturnCleanup.clean (callers h closure clear safe)) quiet out]

/-- Check the binding pointer against the pointer in the original
transcript, before the local release overwrites its predecessor. -/
def sameBinding (before after : Memory) : Bool :=
  match word before ReturnCleanup.arcSlot with
  | none => false
  | some p => word after slot == some p

theorem same_iff (m z : Memory) : sameBinding m z = true ↔
    ∃ p, word m ReturnCleanup.arcSlot = some p ∧ word z slot = some p := by
  unfold sameBinding
  cases word m ReturnCleanup.arcSlot <;> simp

/-- First replay the five local drops. Inspect the binding and the strong
count in their resulting memory, before the second caller is popped. -/
def chain (k : Context) (localHeap binding : Owners) (closure : Drop) (obs : Observer)
    (m : Memory) :=
  (ReportDrop.series boundSP ReportDrop.boundCalls localHeap m).bind fun z =>
    if sameBinding m z.2 then checked k binding closure obs z.2 else none

def releases (localHeap binding : Owners) (m : Memory) :=
  ((ReportDrop.series boundSP ReportDrop.boundCalls localHeap m).bind fun z =>
    if sameBinding m z.2 then run binding slot z.2 else none).isSome

theorem chain_eq {k : Context} {h binding : Owners} {closure : Drop} {obs : Observer} {m : Memory}
    (ready : Ready k m) (first : ReturnCleanup.Clear h) (clear : ReturnCleanup.Clear binding)
    (safe : ReportExit.Preserves BodyArguments.closureSP ReportExit.closureCalls closure)
    (quiet : Quiet obs) (out : ReportExit.outside k.out.toNat) :
    chain k h binding closure obs m =
      if releases h binding m then readResult m resultSlot else none := by
  unfold chain releases
  cases done : ReportDrop.series boundSP ReportDrop.boundCalls h m with
  | none => rfl
  | some z =>
    have same := ReturnCleanup.stable (h' := z.1) (n := z.2) first done
    have valid : Ready k z.2 := ReportExit.ready_keep ready (fun i hp _ => same i hp)
    rw [Option.bind_some,Option.bind_some]
    split
    case isFalse => rfl
    rw [returned valid clear safe quiet out]
    have bytes : ReturnBytes.load z.2 resultSlot 112 = ReturnBytes.load m resultSlot 112 :=
      ReturnCleanup.load_eq resultSlot 112 fun i hi =>
        same _ (.inl ⟨Nat.le_add_right _ _,Nat.add_lt_add_left hi _⟩)
    unfold readResult
    rw [bytes]

/-- LDADDL returns the old value. SUBS on that value sets the zero
flag exactly at the transition from one to zero. -/
theorem zero_flag (n : Nat) (positive : 0 < n) (width : n < 2^64) :
    decrement n = 0 ↔ n = 1 := by
  by_cases one : n = 1
  · subst n; decide
  · have nz := (ReportDrop.shared n (by omega) width).2.2
    omega

theorem branches (s w : Nat) (spos : 0 < s) (sw : s < 2^64)
    (wpos : 0 < w) (ww : w < 2^64) :
    path 0x3640f8 (if decrement s = 0 then [9] else []) =
      (if s = 1 then some [.release 7,.call 12 0x2ecfec,.call 14 0x2184dc]
        else some [.release 7]) ∧
    path 0x3678a4 (if decrement w = 0 then [19] else []) =
      (if w = 1 then some [.release 17,.call 23 0x2ecfec,.call 35 0x304c9c,
        .call 44 0x304dd4,.call 52 0x3bc58c] else some [.release 17]) := by
  simp only [zero_flag s spos sw,zero_flag w wpos ww]
  constructor
  · split <;> rfl
  · split <;> rfl

/-- The count read at the next call comes from the transcript release
itself. There is no intervening increment in this memory projection. -/
theorem two_to_one (m : Memory) (p ptr : Nat) (apart : ReturnBytes.Apart p 80 ptr 8) :
    word (ReportDrop.release m p ptr 2) ptr = some 1 := by
  have ready := (ReportDrop.released m p ptr 2 apart).1
  have loaded := (ReturnBytes.load_has _ _ _).mpr ready
  change ReturnBytes.load _ _ 8 = _ at loaded
  rw [word,loaded]
  rfl

theorem payload_unmapped (m : Memory) (p b n weak i : Nat)
    (away : ReturnBytes.Apart p 448 b n) (inside : i < n) :
    applyRelease m p (.finalStrong b n weak) (b+i) = none := by
  unfold ReturnBytes.Apart at away
  have sep : ¬(p ≤ b+i ∧ b+i < p+448) := by omega
  have one : ¬(p+32 ≤ b+i ∧ b+i < p+32+200) := by omega
  have two : ¬(p+240 ≤ b+i ∧ b+i < p+240+200) := by omega
  have three : ¬(p+8 ≤ b+i ∧ b+i < p+8+8) := by omega
  have width (x : Nat) : (DecoderRefinement.writeLE 8 x).length = 8 := rfl
  have unmapped : destroy m p b n weak (b+i) = none := by
    simp only [destroy,erase,put,overlay,show weakOffset = 8 from rfl,width,
      show hashOffset = 32 from rfl,show xofOffset = 240 from rfl,List.length_replicate,
      one,two,three,↓reduceIte]
    exact ReportDrop.unmapped _ b n i inside
  rw [applyRelease]
  split
  · simp only [unmap,show size = 448 from rfl,sep,unmapped,↓reduceIte]
  · exact unmapped

/-- Recover the decision from the post-copy memory or propagate a failed
release. Both heaps grant permissions at the point of use. -/
def replay (k : Context) (localHeap binding : Owners) (closure : Drop) (obs : Observer)
    (rights : ReturnBytes.Rights) (m : Memory) (z : ReportExecution.Snapshot) :=
  (ReportMemory.replay rights (ReportExit.prepare k m) boundSP resultSlot z).bind
    (chain k localHeap binding closure obs)

theorem replay_eq (k : Context) (h binding : Owners) (closure : Drop) (obs : Observer)
    (rights : ReturnBytes.Rights) (m : Memory) (root : Nat) (w : VerifierReport.Work)
    (first : ReturnCleanup.Clear h) (clear : ReturnCleanup.Clear binding)
    (safe : ReportExit.Preserves BodyArguments.closureSP ReportExit.closureCalls closure)
    (quiet : Quiet obs) (out : ReportExit.outside k.out.toNat)
    (access : ReturnBytes.Access rights (boundSP+8600) (boundSP+8672) resultSlot)
    (fits : root < 256^32) (small : ∀ n ∈ Codegen.counters w, n < 2^64) :
    ∃ z, ReportMemory.replay rights (ReportExit.prepare k m) boundSP resultSlot
        (ReportExecution.snapshot root w) = some z ∧
      replay k h binding closure obs rights m (ReportExecution.snapshot root w) =
        if releases h binding z then some (root,w) else none := by
  obtain ⟨z,done,ready,correct⟩ := ReportExit.internal (ReportExit.prepared k m)
    rights root w access fits small
  refine ⟨z,done,?_⟩
  rw [replay,done,Option.bind_some,chain_eq ready first clear safe quiet out,correct]

namespace Example

def binding (bytes : Nat) : Owners :=
  ⟨fun
    | 0x60000 => some (.allocation bytes 8)
    | 0x70000 => some (.allocation 257 1)
    | _ => none⟩

def memory (weak len strong : Nat) : Memory :=
  let seed := put ReturnCleanup.descriptors 0x70000 0xab
  let initial := put seed slot 0x60000
  let counts := put (put initial 0x60000 strong) 0x60008 weak
  put (put counts 0x60010 0x70000) 0x60018 len

def test (weak len strong bytes : Nat) : Option (Option Nat × Option Nat × Option UInt8) := do
  let (_,m) ← ReportDrop.series boundSP ReportDrop.boundCalls (ReturnCleanup.owners 320)
    (memory weak len strong)
  let n ← run (binding bytes) slot m
  return (word n 0x60000,word n 0x60008,n 0x70000)

-- The seeded payload byte survives only when another strong owner remains.
example : test 1 257 2 448 = some (none,none,none) := by decide +kernel
example : test 2 257 2 448 = some (some 0,some 1,none) := by decide +kernel
example : test 1 257 3 448 = some (some 1,some 1,some 0xab) := by decide +kernel
example : test 0 257 2 448 = none := by decide +kernel
example : test 1 256 2 448 = none := by decide +kernel
example : test 1 257 2 440 = none := by decide +kernel
example : test 1 257 1 448 = none := by decide +kernel

example : releases (ReturnCleanup.owners 320) (binding 448) (memory 1 257 2) = true := by
  decide +kernel
example : releases (ReturnCleanup.owners 320) (binding 448)
    (put (memory 1 257 2) slot 0x70000) = false := by decide +kernel
example : releases (ReturnCleanup.owners 308) (binding 448) (memory 1 257 2) = false := by
  decide +kernel

end Example
end Fastpq.Security.PrefixRelease
