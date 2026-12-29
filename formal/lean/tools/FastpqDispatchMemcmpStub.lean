import FastpqDispatchMemcmpCore
import FastpqDispatchMemcmpLink

/-! The three digest calls in the pinned Core test use one lazy pointer.
Decode the initial pointer, follow both helpers, select the lazy record,
resolve its symbol and re-read the slot using the same stub instructions.
The main image and shared cache can move by different page increments.

TODO: derive the selected rebase, ordinary GOT binding, dependency order
and protections from the entire executable and the host loader. The
publication step models the resolver's contract. It does not implement
dyld interposition, concurrent binding or the binder's internal calls. -/

-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
namespace Fastpq.Security.DispatchMemcmpStub
open DispatchMemcmpCore
open IteratorMapping (Process fetch readR)
open IteratorProcess (word CanStore store stored untouched)
open PlatformLink (Block put cell)
open ContextLink (words)
open ImportProvider (le uleb stringZ)
open DispatchMemcmpLink (entry)
set_option maxRecDepth 16384
set_option maxHeartbeats 650000
noncomputable section

structure Valid (slide cache : Nat) : Prop where
  pages : slide%4096 = 0
  room : slide+privatePC+8 ≤ 2^64
  provider : DispatchMemcmpLink.Valid cache

structure Mapped (m : Process) (slide cache : Nat) : Prop where
  stubCode : Block m (slide+stubPC) stub
  helperCode : Block m (slide+helperPC) helper
  commonCode : Block m (slide+commonPC) common
  writable : CanStore m (slide+DispatchMemcmpCore.slot)
  binder : word m (slide+got) = some (ImportLoader.dyld cache+0x3a10)

variable {slide cache pc n : Nat} {m : Process}

def cold (m : Process) (slide : Nat) := store m (slide+DispatchMemcmpCore.slot) (slide+le 8 slotBytes)
def bound (m : Process) (slide cache : Nat) := store m (slide+DispatchMemcmpCore.slot) (entry cache)

def branch (m : Process) (pc : Nat) : Option Nat := do
  let code ← words m pc 3
  word m (← ContextStubs.stub pc code)

/-- The common helper materializes the image-private address in X17.
The final three instructions load the ordinary binder slot into X16. -/
def decodeCommon (pc : Nat) (ws : List Nat) : Option (Nat × Nat × Nat) := do
  let [p,a,push,q,l,b] := ws | none
  guard (p = 0xd006cdb1 ∧ a = 0x912bc231 ∧ push = 0xa9bf47f0)
  let addr ← ContextStubs.stub (pc+12) [q,l,b]
  let decrement ← ImportBinder.decrement ws
  return (ScalarLink.address pc p a,addr,decrement)

theorem slots (v : Valid slide cache) :
    ContextStubs.stub (slide+stubPC) stub = some (slide+DispatchMemcmpCore.slot) ∧
    ContextStubs.literal (slide+helperPC) helper = some (slide+commonPC,bindOffset) ∧
    decodeCommon (slide+commonPC) common = some (slide+privatePC,slide+got,16) := by
  have pages := v.pages
  constructor
  · change some (((slide+stubPC)/4096+2+4*13916)*4096+1008) = _
    unfold stubPC DispatchMemcmpCore.slot
    apply congrArg some
    omega
  constructor
  · change some (slide+helperPC+4+4*(0x17fffe7f%2^26)-2^28,bindOffset) = _
    unfold helperPC commonPC
    rw [show slide+0x126a22ee8+4+4*(0x17fffe7f%2^26)-2^28 = slide+0x126a228e8 by omega]
  · change some ((slide+commonPC)/4096*4096+55734*4096+2800,
      ((slide+commonPC+12)/4096+1+4*13916)*4096+1328,16) = _
    unfold commonPC privatePC got
    apply congrArg some
    apply Prod.ext
    · dsimp; omega
    · apply Prod.ext
      · dsimp; omega
      · rfl

/-- Segment 3, ordinal 2, zero symbol flags, DO_BIND and DONE. The
offset in the literal selects this record in the 5,344-byte lazy stream. -/
def record (off : Nat) : Option (Nat × List Nat) := do
  guard (off = bindOffset ∧ off + bindBytes.length ≤ 5344)
  let 0x73::tail := bindBytes | none
  let (delta,0x12::0x40::text) ← uleb 10 tail | none
  let (key,[0x90,0]) ← stringZ text | none
  return (dataBase+delta,key)

theorem recorded :
    le 8 slotBytes = helperPC ∧ record bindOffset = some (DispatchMemcmpCore.slot,DispatchMemcmpLink.name) :=
  ⟨rfl,rfl⟩

private theorem scan {f : Nat → Option Nat} {g : Nat → Nat} (ids : List Nat)
    (same : ∀ i ∈ ids, f i = some (g i)) : ids.mapM f = some (ids.map g) := by
  induction ids with
  | nil => rfl
  | cons i ids ih =>
    rw [List.mapM_cons,same i (.head _),ih (fun j hj => same j (.tail _ hj))]
    rfl

private theorem fromBlock {ws : List Nat} (h : Block m pc ws)
    (small : ∀ w ∈ ws, w < 2^32) :
    words m pc ws.length = some ((List.range ws.length).map fun i => ws[i]?.getD 0) := by
  apply scan
  intro i hi
  have len := List.mem_range.mp hi
  rw [List.getElem?_eq_getElem len,Option.getD_some]
  exact DispatchMemcmpLink.fetched h (List.getElem?_eq_getElem len)
    (small _ (List.getElem_mem len))

theorem observed (v : Valid slide cache) (code : Block m (slide+stubPC) stub) :
    branch m (slide+stubPC) = word m (slide+DispatchMemcmpCore.slot) := by
  have read : words m (slide+stubPC) 3 = some stub := fromBlock code (by decide +kernel)
  simp only [branch,read,Option.bind_eq_bind,Option.bind_some,(slots v).1]

private theorem disjoint {ws : List Nat} (h : Block m pc ws)
    (sep : pc+4*ws.length ≤ slide+DispatchMemcmpCore.slot) :
    Block (store m (slide+DispatchMemcmpCore.slot) n) pc ws := by
  refine ⟨h.align,h.limit,?_⟩
  intro j hj
  rw [store]
  split
  · omega
  · exact h.cells j hj

private theorem changed (h : Mapped m slide cache) (n : Nat) :
    Mapped (store m (slide+DispatchMemcmpCore.slot) n) slide cache := by
  refine ⟨disjoint h.stubCode (by unfold stubPC DispatchMemcmpCore.slot; rw [show stub.length = 3 by rfl]; omega),
    disjoint h.helperCode (by unfold helperPC DispatchMemcmpCore.slot; rw [show helper.length = 3 by rfl]; omega),
    disjoint h.commonCode (by unfold commonPC DispatchMemcmpCore.slot; rw [show common.length = 6 by rfl]; omega),
    ?_, ?_⟩
  · intro i hi
    obtain ⟨c,atC,w,r⟩ := h.writable i hi
    unfold store
    split <;> rw [atC] <;> exact ⟨_,rfl,w,r⟩
  · refine (untouched ?_).trans h.binder
    intro i hi
    rw [store]
    split
    · unfold DispatchMemcmpCore.slot got at *; omega
    · rfl

theorem initial (v : Valid slide cache) (h : Mapped m slide cache) :
    branch (cold m slide) (slide+stubPC) = some (slide+helperPC) := by
  have room := v.room
  rw [cold,recorded.1,observed v (changed h _).stubCode]
  exact stored h.writable (by unfold helperPC; unfold privatePC at room; omega)

theorem hot (v : Valid slide cache) (h : Mapped m slide cache) :
    branch (bound m slide cache) (slide+stubPC) = some (entry cache) := by
  rw [bound,observed v (changed h _).stubCode]
  have lim := (DispatchMemcmpLink.address v.provider).2.2.2
  exact stored h.writable (by omega)

/-- Follow the stub and the two helper blocks. The literal must be
readable as data, even when the entire helper lies in executable text. -/
def probe (m : Process) (pc : Nat) : Option (Nat × Nat × Nat × Nat) := do
  let atHelper ← branch m pc
  let code ← words m atHelper 3
  let value ← ImportBinder.pool m atHelper
  let (atCommon,off) ← ContextStubs.literal atHelper (code.take 2 ++ [value])
  let ws ← words m atCommon 6
  let (ptr,addr,decrement) ← decodeCommon atCommon ws
  return (addr,off,ptr,decrement)

private theorem pool (h : Block m (slide+helperPC) helper) :
    ImportBinder.pool m (slide+helperPC) = some bindOffset := by
  have rd (i : Nat) (lt : i < 12) :
      readR m (slide+helperPC+i) = some (cell helper i).value.toNat := by
    simp [readR,h.cells i lt,cell,IteratorMapping.readable]
  rw [ImportBinder.pool,rd 8 (by decide),rd 9 (by decide),rd 10 (by decide),rd 11 (by decide)]
  rfl

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

theorem probed (v : Valid slide cache) (h : Mapped m slide cache)
    (go : branch m (slide+stubPC) = some (slide+helperPC)) :
    probe m (slide+stubPC) = some (slide+got,bindOffset,slide+privatePC,16) := by
  have readH : words m (slide+helperPC) 3 = some helper := fromBlock h.helperCode (by decide +kernel)
  have readC : words m (slide+commonPC) 6 = some common := fromBlock h.commonCode (by decide +kernel)
  have lit : ContextStubs.literal (slide+helperPC) (helper.take 2 ++ [bindOffset]) =
      some (slide+commonPC,bindOffset) := (slots v).2.1
  unfold probe
  refine chain go ?_
  refine chain readH ?_
  refine chain (pool h.helperCode) ?_
  refine chain lit ?_
  refine chain readC ?_
  refine chain (slots v).2.2 ?_
  rfl

theorem binder (v : Valid slide cache) :
    (ImportLoader.lookup cache ImportBind.binderName).map UInt64.toNat =
    some (ImportLoader.dyld cache+0x3a10) :=
  (ImportProvider.shared cache v.provider.pages v.provider.room).2.2.2.2.1

/-- Publish the lazy record's pointer in the calling image after the
binder and its private argument have both been identified. -/
def publish (m : Process) (slide cache dst off ptr : Nat) : Option Process := do
  let target ← (ImportLoader.lookup cache ImportBind.binderName).map UInt64.toNat
  guard (dst = target ∧ ptr = slide+privatePC)
  let (delta,key) ← record off
  let addr ← (DispatchMemcmpLink.lookup cache key).map UInt64.toNat
  return store m (slide+delta) addr

theorem resolved (v : Valid slide cache) :
    publish m slide cache (ImportLoader.dyld cache+0x3a10) bindOffset (slide+privatePC) =
      some (bound m slide cache) := by
  unfold publish
  refine chain (binder v) ?_
  have ok : (guard (ImportLoader.dyld cache+0x3a10 = ImportLoader.dyld cache+0x3a10 ∧
      slide+privatePC = slide+privatePC) : Option Unit) = some () := by simp [guard]
  refine chain ok ?_
  refine chain recorded.2 ?_
  refine chain (DispatchMemcmpLink.address v.provider).1 ?_
  rfl

/-- Project binding onto the image. Scratch stack bytes are excluded. -/
def bind (m : Process) (pc slide cache : Nat) : Option Process := do
  let (addr,off,ptr,_) ← probe m pc
  let dst ← word m addr
  publish m slide cache dst off ptr

theorem binds (v : Valid slide cache) (h : Mapped m slide cache)
    (go : branch m (slide+stubPC) = some (slide+helperPC)) :
    bind m (slide+stubPC) slide cache = some (bound m slide cache) := by
  unfold bind
  refine chain (probed v h go) ?_
  refine chain h.binder ?_
  exact resolved v

theorem overwrite (m : Process) (a x y : Nat) :
    store (store m a x) a y = store m a y := by
  funext p
  unfold store
  split
  · cases m p <;> rfl
  · rfl

theorem first (v : Valid slide cache) (h : Mapped m slide cache) :
    bind (cold m slide) (slide+stubPC) slide cache = some (bound m slide cache) := by
  have ready : Mapped (cold m slide) slide cache := changed h _
  rw [binds v ready (initial v h),bound,cold,overwrite]
  rfl

theorem reentered (v : Valid slide cache) (h : Mapped m slide cache) :
    (bind (cold m slide) (slide+stubPC) slide cache).bind (fun after =>
      branch after (slide+stubPC)) = some (entry cache) := by
  refine chain (first v h) ?_
  exact hot v h

theorem outside {p : Nat}
    (sep : p < slide+DispatchMemcmpCore.slot ∨ slide+DispatchMemcmpCore.slot+8 ≤ p) :
    bound m slide cache p = m p := by
  unfold bound store
  split
  · omega
  · rfl

theorem readonly (h : Mapped m slide cache) {p : Nat} {c : IteratorMapping.Cell}
    (atP : m p = some c) (ro : IteratorMapping.writable c.perm = false) :
    bound m slide cache p = m p := by
  apply outside
  apply Classical.byContradiction
  intro wrong
  obtain ⟨d,atD,w,_⟩ := h.writable (p-(slide+DispatchMemcmpCore.slot)) (by omega)
  rw [Nat.add_sub_of_le (by omega),atP,Option.some.injEq] at atD
  rw [← atD,ro] at w
  contradiction

open DecoderRefinement (writeLE)

/-- A concrete process image of the selected ranges before the lazy
pointer's rebase. The ordinary import is already resolved in the GOT. -/
def place (m : Process) (slide cache : Nat) : Process := fun p =>
  if slide+stubPC ≤ p ∧ p < slide+stubPC+12 then some (cell stub (p-(slide+stubPC)))
  else if slide+helperPC ≤ p ∧ p < slide+helperPC+12 then some (cell helper (p-(slide+helperPC)))
  else if slide+commonPC ≤ p ∧ p < slide+commonPC+24 then some (cell common (p-(slide+commonPC)))
  else if slide+DispatchMemcmpCore.slot ≤ p ∧ p < slide+DispatchMemcmpCore.slot+8 then
    some ⟨(slotBytes[p-(slide+DispatchMemcmpCore.slot)]?.getD 0).toUInt8,3,none⟩
  else if slide+got ≤ p ∧ p < slide+got+8 then
    some ⟨(writeLE 8 (ImportLoader.dyld cache+0x3a10))[p-(slide+got)]?.getD 0,1,none⟩
  else m p

private theorem initialized (m : Process) (slide cache i : Nat) (hi : i < 8) :
    place m slide cache (slide+DispatchMemcmpCore.slot+i) =
    some ⟨(slotBytes[i]?.getD 0).toUInt8,3,none⟩ := by
  unfold place stubPC helperPC commonPC DispatchMemcmpCore.slot
  split
  · omega
  split
  · omega
  split
  · omega
  split
  · rw [Nat.add_sub_cancel_left]
  · omega

theorem unrebased (m : Process) (slide cache : Nat) :
    word (place m slide cache) (slide+DispatchMemcmpCore.slot) = some (le 8 slotBytes) := by
  apply (HeapWrite.word_iff ..).mpr
  refine ⟨by decide +kernel,?_⟩
  intro i x read
  have len := (List.getElem?_eq_some_iff.mp read).choose
  change i < 8 at len
  have vals : writeLE 8 (le 8 slotBytes) = slotBytes.map Nat.toUInt8 := rfl
  rw [vals,List.getElem?_map] at read
  unfold IteratorProcess.byte
  rw [initialized m slide cache i len]
  cases bx : slotBytes[i]? <;> rw [bx] at read
  · contradiction
  · cases read
    simp [IteratorMapping.readable]

theorem mapped (m : Process) (v : Valid slide cache) : Mapped (place m slide cache) slide cache := by
  have align := v.pages
  have room := v.room
  unfold privatePC at room
  constructor
  · refine ⟨by unfold stubPC; omega, by unfold stubPC; rw [show stub.length = 3 by rfl]; omega, ?_⟩
    intro j hj
    change j < 12 at hj
    unfold place
    split
    · rw [Nat.add_sub_cancel_left]
    · omega
  · refine ⟨by unfold helperPC; omega, by unfold helperPC; rw [show helper.length = 3 by rfl]; omega, ?_⟩
    intro j hj
    change j < 12 at hj
    unfold place stubPC helperPC
    split
    · omega
    split
    · rw [Nat.add_sub_cancel_left]
    · omega
  · refine ⟨by unfold commonPC; omega, by unfold commonPC; rw [show common.length = 6 by rfl]; omega, ?_⟩
    intro j hj
    change j < 24 at hj
    unfold place stubPC helperPC commonPC
    split
    · omega
    split
    · omega
    split
    · rw [Nat.add_sub_cancel_left]
    · omega
  · intro i hi
    exact ⟨_,initialized m slide cache i hi,by change IteratorMapping.writable 3 = true; decide,
      by change IteratorMapping.readable 3 = true; decide⟩
  · apply (HeapWrite.word_iff ..).mpr
    have lim := (ImportProvider.shared cache v.provider.pages v.provider.room).2.1.2.2.2
    change ImportLoader.dyld cache+0x27d24 ≤ 2^64 at lim
    refine ⟨by omega,?_⟩
    intro i x read
    have len := (List.getElem?_eq_some_iff.mp read).choose
    change i < 8 at len
    unfold IteratorProcess.byte place stubPC helperPC commonPC DispatchMemcmpCore.slot got
    split
    · omega
    split
    · omega
    split
    · omega
    split
    · omega
    split
    · rw [Nat.add_sub_cancel_left,read]
      simp [IteratorMapping.readable]
    · omega

/-- The concrete binder uses a two-word frame. Its ordinary GOT read
follows the writeback store of X16 and X17. -/
structure Stack (m : Process) (slide sp : Nat) : Prop where
  room : 16 ≤ sp
  aligned : sp % 16 = 0
  fits : sp < 2^64
  low : CanStore m (sp-16)
  high : CanStore m (sp-16+8)
  away : sp ≤ slide+stubPC ∨ slide+privatePC+8 ≤ sp-16

open ImportBinder (CPU Bank push)
variable {sp : Nat}

private theorem writable_after {a : Nat} (h : CanStore m a) (p x : Nat) :
    CanStore (store m p x) a := by
  intro i hi
  obtain ⟨c,atC,w,r⟩ := h i hi
  unfold store
  split <;> rw [atC] <;> exact ⟨_,rfl,w,r⟩

theorem coldStack (s : Stack m slide sp) : Stack (cold m slide) slide sp :=
  ⟨s.room,s.aligned,s.fits,writable_after s.low _ _,writable_after s.high _ _,s.away⟩

def scratch (m : Process) (slide sp : Nat) := push m (sp-16) bindOffset (slide+privatePC)

def transfer (m : Process) (pc sp : Nat) (r : Bank) : Option CPU := do
  let (addr,off,ptr,decrement) ← probe m pc
  let after := push m (sp-decrement) off ptr
  let dst ← word after addr
  return ⟨dst,sp-decrement,fun i => if i = 16 then dst else if i = 17 then ptr else r i,after⟩

def args (m : Process) (slide cache sp : Nat) (r : Bank) : CPU :=
  let target := ImportLoader.dyld cache+0x3a10
  ⟨target,sp-16,fun i => if i = 16 then target else if i = 17 then slide+privatePC else r i,
    scratch m slide sp⟩

private theorem localWrite (s : Stack m slide sp) {p : Nat}
    (lo : slide+stubPC ≤ p) (hi : p < slide+privatePC+8) : scratch m slide sp p = m p := by
  have room := s.room
  have away := s.away
  exact ImportBinder.outside _ _ _ _ (by omega)

theorem transferred (v : Valid slide cache) (h : Mapped m slide cache)
    (s : Stack m slide sp) (go : branch m (slide+stubPC) = some (slide+helperPC)) (r : Bank) :
    transfer m (slide+stubPC) sp r = some (args m slide cache sp r) := by
  have same : word (scratch m slide sp) (slide+got) = some (ImportLoader.dyld cache+0x3a10) := by
    refine (untouched ?_).trans h.binder
    intro i hi
    apply localWrite s <;> unfold got <;> first | unfold stubPC; omega | unfold privatePC; omega
  unfold transfer
  refine chain (probed v h go) ?_
  refine chain same ?_
  rfl

theorem stacked (v : Valid slide cache) (s : Stack m slide sp) :
    word (scratch m slide sp) (sp-16) = some bindOffset ∧
    word (scratch m slide sp) (sp-16+8) = some (slide+privatePC) := by
  constructor
  · refine (untouched ?_).trans (stored s.low (by decide +kernel))
    intro i hi
    unfold scratch push
    rw [store]
    split
    · omega
    · rfl
  · have room := v.room
    exact stored (writable_after s.high _ _) (by omega)

/-- Consume the stack arguments at dyld_stub_binder's entry. -/
def service (c : CPU) (slide cache : Nat) : Option Process := do
  let off ← word c.mem c.sp
  let ptr ← word c.mem (c.sp+8)
  publish c.mem slide cache c.pc off ptr

theorem served (v : Valid slide cache) (s : Stack m slide sp) (r : Bank) :
    service (args m slide cache sp r) slide cache =
    some (bound (scratch m slide sp) slide cache) := by
  unfold service
  refine chain (stacked v s).1 ?_
  refine chain (stacked v s).2 ?_
  exact resolved v

def run (m : Process) (pc slide cache sp : Nat) (r : Bank) : Option Process := do
  let c ← transfer m pc sp r
  service c slide cache

theorem framed (v : Valid slide cache) (h : Mapped m slide cache) (s : Stack m slide sp) (r : Bank) :
    run (cold m slide) (slide+stubPC) slide cache sp r =
    some (bound (scratch (cold m slide) slide sp) slide cache) := by
  have ready : Mapped (cold m slide) slide cache := changed h _
  unfold run
  refine chain (transferred v ready (coldStack s) (initial v h) r) ?_
  exact served v (coldStack s) r

theorem projection (s : Stack m slide sp) {p : Nat} (sep : p < sp-16 ∨ sp ≤ p) :
    bound (scratch (cold m slide) slide sp) slide cache p = bound m slide cache p := by
  have keep : scratch (cold m slide) slide sp p = cold m slide p :=
    ImportBinder.outside _ _ _ _ (by have := s.room; omega)
  calc
    _ = bound (cold m slide) slide cache p := by unfold bound store; rw [keep]
    _ = _ := by unfold bound cold; rw [overwrite]

theorem framedJump (v : Valid slide cache) (h : Mapped m slide cache) (s : Stack m slide sp)
    (r : Bank) : (run (cold m slide) (slide+stubPC) slide cache sp r).bind
      (fun after => branch after (slide+stubPC)) = some (entry cache) := by
  refine chain (framed v h s r) ?_
  have ready : Mapped (bound m slide cache) slide cache := changed h _
  have code : Block (bound (scratch (cold m slide) slide sp) slide cache) (slide+stubPC) stub := by
    refine ⟨h.stubCode.align,h.stubCode.limit,?_⟩
    intro j hj
    have away := s.away
    change j < 12 at hj
    refine (projection s ?_).trans (ready.stubCode.cells j hj)
    unfold stubPC privatePC at *
    omega
  have target := hot v h
  rw [observed v ready.stubCode] at target
  rw [observed v code]
  refine (untouched ?_).trans target
  intro i hi
  have away := s.away
  apply projection s
  unfold stubPC privatePC DispatchMemcmpCore.slot at *
  omega

#print axioms slots
#print axioms recorded
#print axioms observed
#print axioms initial
#print axioms hot
#print axioms probed
#print axioms binder
#print axioms resolved
#print axioms binds
#print axioms overwrite
#print axioms first
#print axioms reentered
#print axioms outside
#print axioms readonly
#print axioms unrebased
#print axioms mapped
#print axioms coldStack
#print axioms transferred
#print axioms stacked
#print axioms served
#print axioms framed
#print axioms projection
#print axioms framedJump

end
end Fastpq.Security.DispatchMemcmpStub
