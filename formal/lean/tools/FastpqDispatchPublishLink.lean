import FastpqDispatchWriterWords
import FastpqDispatchAtomic
import FastpqDispatchMemoWords
import FastpqDispatchPages
import FastpqDispatchLink

/-! Relocations for both transaction identity writers and the queue
implementation of Once. A placement supplies a base for each object
member and the addresses of its unresolved imports. The branch
criterion applies to every placement. The example below also checks
the writer page pairs and the two closure tables.

TODO: derive symbol binding, disjoint section mappings, TLS access,
external services and any veneers from the linked node and its loader.
The pointer patches here assume ordinary unsigned Mach-O relocations. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn get_or_try_compute(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn install(self) {
namespace Fastpq.Security.DispatchPublishLink
open DispatchWriterWords DispatchAtomicWords
open DispatchMemoWords (atomicStartPC memoStartPC)
open DispatchCapture (target)
open DispatchNative (destination relocate)
set_option maxHeartbeats 1200000
set_option maxRecDepth 16384

structure Placement where
  cgu1 : Nat
  cgu3 : Nat
  cgu4 : Nat
  cgu7 : Nat
  atomic : Nat
  std : Nat
  memcpy : Nat
  computeHash : Nat
  tryBranch : Nat
  fromResidual : Nat
  park : Nat
  unwind : Nat
  panic : Nat
  signal : Nat

def sample : Placement :=
  ⟨0xc000000,0xa000000,0xb000000,0xe000000,0xf000000,0x10000000,
   0x11000000,0x11000004,0x11000008,0x1100000c,0x11000010,0x11000020,0x11000030,0x11000040⟩

structure Window where
  base : Nat
  code : List Nat
  calls : List (Nat × Nat)

def writer (p : Placement) : List Window :=
  [⟨p.cgu1+computedForcePC,computedForce,[(8,p.atomic+atomicStartPC),(34,p.std+onceEntryPC)]⟩,
   ⟨p.cgu1+preparedForcePC,preparedForce,[(8,p.atomic+atomicStartPC),(34,p.std+onceEntryPC)]⟩,
   ⟨p.cgu1+computedTakePC,computedTake,[(25,p.cgu7+computedWritePC)]⟩,
   ⟨p.cgu1+preparedTakePC,preparedTake,[(25,p.cgu7+preparedWritePC)]⟩,
   ⟨p.cgu3+computedVtablePC,computedVtable,[(6,p.cgu3+computedCallPC)]⟩,
   ⟨p.cgu3+preparedVtablePC,preparedVtable,[(6,p.cgu3+preparedCallPC)]⟩,
   ⟨p.cgu3+computedCallPC,computedCall,[(8,p.cgu1+computedTakePC)]⟩,
   ⟨p.cgu3+preparedCallPC,preparedCall,[(8,p.cgu1+preparedTakePC)]⟩,
   ⟨p.cgu4+computedValuePC,computedValue,[]⟩,
   ⟨p.cgu7+computedStartPC,computedStart,[(10,p.cgu1+computedForcePC)]⟩,
   ⟨p.cgu7+preparedStartPC,preparedStart,[(10,p.cgu1+preparedForcePC)]⟩,
   ⟨p.cgu7+getOrInitPC,getOrInit,[(2,p.cgu7+computedTryPC)]⟩,
   ⟨p.cgu7+computedTryPC,computedTry,[(9,p.atomic+atomicStartPC),(18,p.cgu7+computedStartPC)]⟩,
   ⟨p.cgu7+preparedTryPC,preparedTry,[(9,p.atomic+atomicStartPC),(18,p.cgu7+preparedStartPC)]⟩,
   ⟨p.cgu7+computedWritePC,computedWrite,[(6,p.cgu7+computedInitPC)]⟩,
   ⟨p.cgu7+preparedWritePC,preparedWrite,[(6,p.cgu7+preparedInitPC)]⟩,
   ⟨p.cgu7+computedInitPC,computedInit,[(5,p.cgu4+computedValuePC)]⟩,
   ⟨p.cgu7+preparedInitPC,preparedInit,[(5,p.cgu7+preparedValuePC)]⟩,
   ⟨p.cgu7+preparedValuePC,preparedValue,[(13,p.memcpy),(17,p.memcpy)]⟩,
   ⟨p.cgu7+tryInsertPC,tryInsert,[(12,p.cgu7+preparedTryPC),(33,p.memcpy)]⟩,
   ⟨p.cgu7+setValuePC,setValue,[(5,p.cgu7+tryInsertPC)]⟩,
   ⟨p.cgu4+installPC,install,[(11,p.cgu7+setValuePC)]⟩,
   ⟨p.cgu4+computePC,compute,[(2,p.computeHash)]⟩,
   ⟨p.cgu4+computedColdPC,computedCold,[(3,p.cgu4+computePC)]⟩,
   ⟨p.cgu4+computedBranchPC,computedBranch,[(2,p.tryBranch)]⟩,
   ⟨p.cgu4+computedErrorPC,computedError,[(6,p.memcpy),(11,p.memcpy),(16,p.fromResidual)]⟩,
   ⟨p.cgu4+computedErrorBackPC,computedErrorBack,[]⟩,
   ⟨p.cgu4+computedSubmitPC,computedSubmit,[(12,p.cgu7+getOrInitPC)]⟩]

def once (p : Placement) : List Window :=
  [⟨p.std+onceEntryPC,onceEntry,[]⟩,
   ⟨p.std+onceForcePC,onceForce,[(16,p.std+onceWaitPC)]⟩,
   ⟨p.std+onceWakePC,onceWake,[(20,p.signal),(26,p.std+0x2f4ec)]⟩,
   ⟨p.std+onceReturnPC,onceReturn,[]⟩,
   ⟨p.std+onceUnwindPC,onceUnwind,[(2,p.std+oncePoisonPC),(4,p.unwind),(5,p.panic)]⟩,
   ⟨p.std+onceWaitPC,onceWait,[(44,p.std+0x23228),(71,p.std+0x2f4ec),(89,p.park),(94,p.std+0x3cb18),(95,p.std+0x34d54)]⟩,
   ⟨p.std+oncePoisonPC,oncePoison,[(33,p.signal),(39,p.std+0x2f4ec)]⟩]

/-- Enumerate all BL opcodes including any added to a previously
call-free window. The index is relative to the window's first word. -/
def complete (w : Window) : Bool :=
  (List.range w.code.length).filter (fun i => w.code[i]! / 2^26 == 37) == w.calls.map Prod.fst

def sites (ws : List Window) : List Nat :=
  ws.flatMap fun w => w.calls.map fun c => w.base + 4*c.1

def fits (base : Nat) (code : List Nat) (i dst : Nat) : Prop :=
  let pc := base+4*i
  code[i]? = some 0x94000000 ∧ pc % 4 = 0 ∧ dst % 4 = 0 ∧
  pc+4 ≤ 2^64 ∧ dst+4 ≤ 2^64 ∧ dst < pc+2^27 ∧ pc ≤ dst+2^27

def lands (base : Nat) (code : List Nat) (i dst : Nat) : Bool :=
  decide (base+4*i+4 ≤ 2^64 ∧ dst+4 ≤ 2^64) &&
    target base code i dst == some dst

/-- The displacement interval is half open, including backward calls.
Both the source and destination must fit a complete instruction. -/
theorem criterion (base : Nat) (code : List Nat) (i dst : Nat) :
    lands base code i dst = true ↔ fits base code i dst := by
  simp only [lands,Bool.and_eq_true,decide_eq_true_eq,beq_iff_eq,fits]
  unfold target
  cases raw : code[i]? with
  | none => simp
  | some word =>
    change (_ ∧ ((relocate word (base+4*i) dst).bind fun bl => some (destination (base+4*i) bl)) = some dst) ↔ _
    cases patch : relocate word (base+4*i) dst with
    | some bl =>
      obtain ⟨op,al,ad,_,atDst,_⟩ := DispatchLink.correct patch
      simp only [relocate,Bool.and_eq_true,beq_iff_eq,Nat.blt_eq,Nat.ble_eq] at patch
      split at patch
      · simp only [Option.bind_some,atDst,Option.some.injEq]
        exact ⟨fun h => ⟨op,al,ad,h.1.1,h.1.2,by omega,by omega⟩,fun h =>
          ⟨⟨h.2.2.2.1,h.2.2.2.2.1⟩,trivial⟩⟩
      · contradiction
    | none =>
      simp only [relocate,Bool.and_eq_true,beq_iff_eq,Nat.blt_eq,Nat.ble_eq] at patch
      simp only [Option.bind_none,Option.some.injEq]
      constructor
      · rintro ⟨_,bad⟩; contradiction
      · rintro ⟨op,al,ad,_,_,hi,lo⟩
        split at patch <;> first | contradiction | simp_all

def direct (ws : List Window) : Bool :=
  ws.all fun w => w.calls.all fun c => lands w.base w.code c.1 c.2

theorem all_calls (ws : List Window) :
    direct ws = true ↔
      ∀ w ∈ ws, ∀ c ∈ w.calls, fits w.base w.code c.1 c.2 := by
  simp only [direct,List.all_eq_true,criterion]

/-- Check all 34 writer calls and 13 Once calls. No two relocations
in this placement claim the same text address. -/
theorem branches :
    let w := writer sample
    let s := once sample
    (w ++ s).all complete = true ∧
    (sites w).length = 34 ∧ (sites s).length = 13 ∧
    (sites (w ++ s)).Nodup ∧ direct (w ++ s) = true := by
  decide +kernel

/-- Signed immediate destinations for B, B.cond, CBZ/CBNZ and TBZ/TBNZ.
The position is a byte address. BL is handled by the relocation table. -/
private def signed (pc imm width : Nat) :=
  if imm < 2^(width-1) then pc+4*imm else pc+4*imm-4*2^width

private def branch (pc w : Nat) : Option Nat :=
  if w / 2^26 = 5 then some (destination pc w)
  else if w / 2^24 = 0x54 ∨ w / 2^25 % 64 = 0x1a then
    some (signed pc (w / 32 % 2^19) 19)
  else if w / 2^25 % 64 = 0x1b then some (signed pc (w / 32 % 2^14) 14)
  else none

private def localEdges (pc : Nat) (ws : List Nat) : List (Nat × Nat) :=
  (List.range ws.length).filterMap fun i =>
    (branch (pc+4*i) ws[i]!).map fun dst => (pc+4*i,dst)

private def addresses (origin : Nat) (pairs : List (Nat × Nat)) :=
  pairs.map fun e => (origin + 4*e.1,origin + 4*e.2)

/-- All 59 writer and 43 Once local edges, in retained window order.
Indices refer to the complete original function, including targets
in omitted code such as unwrap failure and the reference-count abort. -/
theorem local_branches :
    let p := sample
    let force := [(10,11),(12,36),(13,14),(35,37),(36,39),(37,38),(38,39)]
    let attempt := [(11,12),(13,20),(14,15),(19,25),(24,29),(25,26),(28,29)]
    (writer p).flatMap (fun w => localEdges w.base w.code) =
      addresses (p.cgu1+computedForcePC) force ++
      addresses (p.cgu1+preparedForcePC) force ++
      addresses (p.cgu1+computedTakePC) [(17,19),(18,29)] ++
      addresses (p.cgu1+preparedTakePC) [(17,19),(18,29)] ++
      addresses (p.cgu3+computedCallPC) [(9,10)] ++
      addresses (p.cgu3+preparedCallPC) [(9,10)] ++
      addresses (p.cgu7+computedStartPC) [(11,12)] ++
      addresses (p.cgu7+preparedStartPC) [(11,12)] ++
      addresses (p.cgu7+computedTryPC) attempt ++
      addresses (p.cgu7+preparedTryPC) attempt ++
      addresses (p.cgu7+computedWritePC) [(7,8),(30,31)] ++
      addresses (p.cgu7+preparedWritePC) [(7,8),(30,31)] ++
      addresses (p.cgu7+preparedValuePC) [(19,21),(20,30)] ++
      addresses (p.cgu7+tryInsertPC) [(14,15),(16,18),(17,35),(34,40),(39,40)] ++
      addresses (p.cgu7+setValuePC) [(9,11),(10,24),(23,27),(26,27)] ++
      addresses (p.cgu4+memoStartPC)
        [(37,41),(44,45),(49,51),(50,69),(68,102),(102,38),(83,84),(97,98)] ∧
    (once sample).flatMap (fun w => localEdges w.base w.code) =
      addresses (sample.std+onceEntryPC)
        [(9,40),(39,56),(43,33),(45,103),(54,33),(55,44),(72,108),(74,103),
         (77,80),(79,103),(82,116),(89,94),(92,78),(93,99),(98,78),(102,78)] ++
      addresses (sample.std+onceWaitPC)
        [(14,20),(18,45),(20,95),(26,40),(32,94),(38,31),(51,64),(52,64),
         (60,48),(62,78),(68,72),(79,82),(81,63),(86,80),(90,87),(93,80),(96,45)] ++
      addresses (sample.std+oncePoisonPC)
        [(10,46),(12,41),(15,18),(17,41),(20,54),(27,32),(30,16),(31,37),(36,16),(40,16)] := by
  decide +kernel

/-- Patch and decode a PAGE21/PAGEOFF12 pair over the retained words. -/
def page (base : Nat) (ws : List Nat) (i reg symbol : Nat) : Option Nat := do
  let pc := base+4*i
  let adrp ← ws[i]?
  let add ← ws[i+1]?
  let (a,b) ← DispatchPages.patch pc symbol reg adrp add
  DispatchPages.decode pc reg a b

/-- Each wrapper passes its table in X3 and the diagnostic location in
X4. FromResidual uses a distinct location in X1 on the failure path. -/
theorem pages :
    let p := sample
    page (p.cgu1+computedForcePC) computedForce 30 3 (p.cgu1+computedTablePC) =
      some (p.cgu1+computedTablePC) ∧
    page (p.cgu1+preparedForcePC) preparedForce 30 3 (p.cgu1+preparedTablePC) =
      some (p.cgu1+preparedTablePC) ∧
    page (p.cgu1+computedForcePC) computedForce 32 4 (p.cgu1+0xa01180) =
      some (p.cgu1+0xa01180) ∧
    page (p.cgu1+preparedForcePC) preparedForce 32 4 (p.cgu1+0xa01180) =
      some (p.cgu1+0xa01180) ∧
    page (p.cgu4+computedErrorPC) computedError 14 1 (p.cgu4+0x9c2cc0) =
      some (p.cgu4+0x9c2cc0) := by
  decide +kernel

/-- Preserve the first three 64-bit words. Only the two zero pointer
slots have unsigned relocations in these 40-byte records. -/
def table (base shim take : Nat) (raw : List Nat) : Option (List Nat) :=
  if base % 8 = 0 ∧ base+40 ≤ 2^64 ∧ shim % 4 = 0 ∧ shim+4 ≤ 2^64 ∧
      take % 4 = 0 ∧ take+4 ≤ 2^64 ∧ raw = [0,8,8,0,0] then
    some ((raw.set 3 shim).set 4 take)
  else none

/-- MOV X21,X3, LDR X8,[X21,#32], BLR X8. The shim is at +24.
Return the effective address and the fetched target together. -/
def callback (x3 : Nat) (data : List Nat) : Option (Nat × Nat) := do
  guard (onceEntry[5]! == 0xaa0303f5 && onceForce[29]! == 0xf94012a8 &&
         onceForce[32]! == 0xd63f0100)
  let index := onceForce[29]! / 1024 % 4096
  let method ← data[index]?
  return (x3+8*index,method)

theorem method {base shim take : Nat} {raw linked : List Nat}
    (placed : table base shim take raw = some linked) :
    linked = [0,8,8,shim,take] ∧ linked[3]? = some shim ∧
    callback base linked = some (base+32,take) := by
  unfold table at placed
  split at placed
  · rename_i h
    obtain ⟨_,_,_,_,_,_,rfl⟩ := h
    cases placed
    exact ⟨rfl,rfl,rfl⟩
  · contradiction

def invoke (pc : Nat) (wrapper : List Nat) (addr shim take : Nat)
    (raw : List Nat) : Option (Nat × Nat) := do
  let x3 ← page pc wrapper 30 3 addr
  let data ← table addr shim take raw
  callback x3 data

/-- Both callbacks enter their own Take body directly. The other
method of each table enters the vtable shim. -/
theorem callbacks :
    let p := sample
    let a := p.cgu1+computedTablePC
    let b := p.cgu1+preparedTablePC
    a+40 = b ∧
    invoke (p.cgu1+computedForcePC) computedForce a (p.cgu3+computedVtablePC)
      (p.cgu1+computedTakePC) computedTable = some (a+32,p.cgu1+computedTakePC) ∧
    invoke (p.cgu1+preparedForcePC) preparedForce b (p.cgu3+preparedVtablePC)
      (p.cgu1+preparedTakePC) preparedTable = some (b+32,p.cgu1+preparedTakePC) := by
  decide +kernel

#print axioms criterion
#print axioms all_calls
#print axioms branches
#print axioms local_branches
#print axioms pages
#print axioms method
#print axioms callbacks
end Fastpq.Security.DispatchPublishLink
