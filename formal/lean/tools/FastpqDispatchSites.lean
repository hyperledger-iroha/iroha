import FastpqDispatchLink
import FastpqDispatchIterator
import FastpqDispatchGuardWords
import FastpqDispatchProviderWords
import FastpqDispatchDigestWords
import FastpqDispatchTransit

/-! Simultaneous direct-call relocation for the retained dispatch windows.
Each symbol gets its own address. Windows in one function keep their
offsets from that function's start. Repeated references, including the
twenty memcpy and three memcmp calls, resolve through a single symbol table. External
destinations denote entry addresses or stubs supplied by the linker.

The output is an ordered relocation table. TODO: obtain its placement
from the final image and verify symbol binding, section ownership and
any linker-generated veneers. -/

-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
namespace Fastpq.Security.DispatchSites
set_option maxRecDepth 8192
set_option maxHeartbeats 800000

inductive Symbol where
  | direct | profile | policy | caller | custody | meter | life | thunk
  | deref | attached | origin | catchUnwind | memcpy | enumerateNext
  | sliceNext | sliceIter | iterNew | enumerateInit | intoIter | panicOverflow
  | rustTry | doCall | doCatch | shim | cleanup | cannotUnwind
  | feeTransaction | feeNew | feeCell | feeOnce
  | derived | tryIndex | mapOr | makeDirect | withPolicy
  | getter | asRef | mapOrigin | originField | setter
  | enable | journalSome | active | instructions | payloadBody | ptrSome | ptrEq | entryHash
  | constDeref | sliceGet | sliceIndex | sealSome | indexNone
  | entryNe | callNe | txNe | entryEq | callEq | txEq
  | entryBytes | callBytes | txBytes | fromEntry | txHash | memcmp
  deriving DecidableEq, Repr

structure Window where
  owner : Symbol
  pc : Nat
  words : List Nat
  calls : List (Nat × Symbol)

/-- Object-relative start of each symbol with retained text. The metering,
lifecycle and origin routines include interior windows. -/
def start : Symbol → Option Nat
  | .direct => some DispatchNative.entryPC
  | .profile => some DispatchNative.profilePC
  | .caller => some DispatchCaller.callerPC
  | .custody => some DispatchCaller.custodyPC
  | .meter => some 0x86ac4e8
  | .life => some DispatchCapture.lifeEntryPC
  | .thunk => some DispatchCapture.thunkPC
  | .enumerateNext => some DispatchIterator.enumerateNextPC
  | .sliceNext => some DispatchIterator.sliceNextPC
  | .sliceIter => some DispatchIterator.sliceIterPC
  | .iterNew => some DispatchIterator.iterNewPC
  | .enumerateInit => some DispatchIterator.enumerateInitPC
  | .intoIter => some DispatchIterator.intoIterPC
  | .catchUnwind => some DispatchUnwind.catchingPC
  | .rustTry => some DispatchUnwind.rustTryPC
  | .doCall => some DispatchUnwind.doCallPC
  | .doCatch => some DispatchUnwind.doCatchPC
  | .shim => some DispatchUnwind.shimPC
  | .feeTransaction => some DispatchCapture.feeTransactionPC
  | .feeNew => some DispatchCapture.feeNewPC
  | .feeCell => some DispatchCapture.feeCellPC
  | .feeOnce => some DispatchCapture.feeOncePC
  | .origin => some DispatchOriginWords.originEntryPC
  | .tryIndex => some DispatchOriginWords.tryIndexPC
  | .mapOr => some DispatchOriginWords.mapOrPC
  | .makeDirect => some DispatchOriginWords.makeDirectPC
  | .derived => some DispatchOriginWords.derivedEntryPC
  | .getter => some DispatchOriginWords.getterPC
  | .asRef => some DispatchOriginWords.asRefPC
  | .mapOrigin => some DispatchOriginWords.mapOriginPC
  | .originField => some DispatchOriginWords.originFieldPC
  | .setter => some DispatchOriginWords.setterPC
  | .withPolicy => some DispatchOriginWords.policyEntryPC
  | .enable => some DispatchGuardWords.enablePC
  | .journalSome => some DispatchGuardWords.journalSomePC
  | .active => some DispatchGuardWords.activePC
  | .instructions => some DispatchGuardWords.instructionsPC
  | .payloadBody => some DispatchGuardWords.payloadBodyPC
  | .ptrSome => some DispatchGuardWords.ptrSomePC
  | .ptrEq => some DispatchGuardWords.ptrEqPC
  | .constDeref => some DispatchProviderWords.constDerefPC
  | .sliceGet => some DispatchProviderWords.sliceGetPC
  | .sliceIndex => some DispatchProviderWords.sliceIndexPC
  | .indexNone => some DispatchProviderWords.indexNonePC
  | .sealSome => some DispatchProviderWords.sealSomePC
  | .entryNe => some DispatchDigestWords.entryNePC
  | .callNe => some DispatchDigestWords.callNePC
  | .txNe => some DispatchDigestWords.txNePC
  | .entryEq => some DispatchDigestWords.entryEqPC
  | .callEq => some DispatchDigestWords.callEqPC
  | .txEq => some DispatchDigestWords.txEqPC
  | .entryBytes => some DispatchDigestWords.entryBytesPC
  | .callBytes => some DispatchDigestWords.callBytesPC
  | .txBytes => some DispatchDigestWords.txBytesPC
  | .fromEntry => some DispatchDigestWords.fromEntryPC
  | _ => none

/-- Indices are in words from each window's first instruction. Include
the attachment branch, overflow branch and windows containing no calls. -/
def windows : List Window :=
  [⟨.direct, DispatchNative.entryPC, DispatchNative.direct, [(5,.profile)]⟩,
   ⟨.profile, DispatchNative.profilePC, DispatchNative.profile, [(8,.policy)]⟩,
   ⟨.caller, DispatchCaller.callerPC, DispatchCaller.caller, [(7,.custody), (16,.direct), (29,.deref), (37,.attached)]⟩,
   ⟨.custody, DispatchCaller.custodyPC, DispatchCaller.custody, []⟩,
   ⟨.meter, DispatchCapture.meterOriginPC, DispatchCapture.meterOrigin, []⟩,
   ⟨.meter, DispatchIterator.meterBufferPC, DispatchIterator.meterBuffer, []⟩,
   ⟨.meter, DispatchCapture.meterSpillPC, DispatchCapture.meterSpill, []⟩,
   ⟨.meter, DispatchCapture.meterFeePC, DispatchCapture.meterFee, []⟩,
   ⟨.feeTransaction, DispatchCapture.feeTransactionPC, DispatchCapture.feeTransaction, []⟩,
   ⟨.feeNew, DispatchCapture.feeNewPC, DispatchCapture.feeNew, [(8,.feeCell),(11,.feeOnce),(23,.memcpy)]⟩,
   ⟨.feeCell, DispatchCapture.feeCellPC, DispatchCapture.feeCell, []⟩,
   ⟨.feeOnce, DispatchCapture.feeOncePC, DispatchCapture.feeOnce, [(11,.memcpy),(15,.memcpy)]⟩,
   ⟨.meter, DispatchIterator.meterSlicePC, DispatchIterator.meterSlice, [(2,.sliceIter)]⟩,
   ⟨.meter, DispatchIterator.meterEnumeratePC, DispatchIterator.meterEnumerate, [(3,.enumerateInit), (7,.intoIter)]⟩,
   ⟨.meter, DispatchCapture.iterNextPC, DispatchCapture.iterNext, [(1,.enumerateNext)]⟩,
   ⟨.meter, DispatchCapture.iterSpillPC, DispatchCapture.iterSpill, []⟩,
   ⟨.meter, DispatchCapture.originCallPC, DispatchCapture.originCall, [(8,.origin)]⟩,
   ⟨.meter, DispatchCapture.setupPC, DispatchCapture.setup, [(22,.life)]⟩,
   ⟨.life, DispatchCapture.lifeEntryPC, DispatchCapture.lifeEntry, []⟩,
   ⟨.life, DispatchCapture.lifeCheckPC, DispatchCapture.lifeCheck, []⟩,
   ⟨.life, DispatchCapture.lifeDirectPC, DispatchCapture.lifeDirect, [(6,.memcpy), (10,.caller)]⟩,
   ⟨.life, DispatchCapture.lifeCatchPC, DispatchCapture.lifeCatch, [(6,.memcpy), (14,.memcpy), (17,.catchUnwind)]⟩,
   ⟨.life, DispatchCapture.lifeResultPC, DispatchCapture.lifeResult, [(26,.memcpy),(30,.memcpy)]⟩,
   ⟨.life, DispatchCapture.lifeResumePC, DispatchCapture.lifeResume, []⟩,
   ⟨.thunk, DispatchCapture.thunkPC, DispatchCapture.thunk, [(10,.memcpy), (15,.caller)]⟩,
   ⟨.sliceIter, DispatchIterator.sliceIterPC, DispatchIterator.sliceIter, [(2,.iterNew)]⟩,
   ⟨.iterNew, DispatchIterator.iterNewPC, DispatchIterator.iterNew, []⟩,
   ⟨.enumerateInit, DispatchIterator.enumerateInitPC, DispatchIterator.enumerateInit, []⟩,
   ⟨.intoIter, DispatchIterator.intoIterPC, DispatchIterator.intoIter, []⟩,
   ⟨.enumerateNext, DispatchIterator.enumerateNextPC, DispatchIterator.enumerateNext, [(4,.sliceNext), (41,.panicOverflow)]⟩,
   ⟨.sliceNext, DispatchIterator.sliceNextPC, DispatchIterator.sliceNext, []⟩,
   ⟨.catchUnwind, DispatchUnwind.catchingPC, DispatchUnwind.catching,
    [(11,.memcpy),(16,.memcpy),(21,.memcpy),(27,.rustTry),(36,.memcpy),(41,.memcpy),(45,.memcpy)]⟩,
   ⟨.rustTry, DispatchUnwind.rustTryPC, DispatchUnwind.rustTry, []⟩,
   ⟨.doCall, DispatchUnwind.doCallPC, DispatchUnwind.doCall,
    [(10,.memcpy),(14,.shim),(21,.memcpy),(26,.memcpy),(30,.memcpy)]⟩,
   ⟨.doCatch, DispatchUnwind.doCatchPC, DispatchUnwind.doCatch, [(5,.cleanup),(9,.cannotUnwind)]⟩,
   ⟨.shim, DispatchUnwind.shimPC, DispatchUnwind.shim, [(9,.memcpy),(12,.thunk)]⟩,
   ⟨.origin, DispatchOriginWords.originEntryPC, DispatchOriginWords.originEntry, [(13,.derived)]⟩,
   ⟨.origin, DispatchOriginWords.originEnabledPC, DispatchOriginWords.originEnabled, []⟩,
   ⟨.origin, DispatchOriginWords.originFallbackPC, DispatchOriginWords.originFallback, []⟩,
   ⟨.origin, DispatchOriginWords.originBodyPC, DispatchOriginWords.originBody, []⟩,
   ⟨.origin, DispatchOriginWords.originCallbackPC, DispatchOriginWords.originCallback, []⟩,
   ⟨.origin, DispatchOriginWords.originPointerPC, DispatchOriginWords.originPointer, []⟩,
   ⟨.origin, DispatchOriginWords.originRejectedPC, DispatchOriginWords.originRejected, []⟩,
   ⟨.origin, DispatchOriginWords.originEntryHashPC, DispatchOriginWords.originEntryHash, []⟩,
   ⟨.origin, DispatchOriginWords.originCallHashPC, DispatchOriginWords.originCallHash, []⟩,
   ⟨.origin, DispatchOriginWords.originTxHashPC, DispatchOriginWords.originTxHash, []⟩,
   ⟨.origin, DispatchOriginWords.originSelectPC, DispatchOriginWords.originSelect, [(3,.tryIndex), (17,.mapOr)]⟩,
   ⟨.tryIndex, DispatchOriginWords.tryIndexPC, DispatchOriginWords.tryIndex, []⟩,
   ⟨.mapOr, DispatchOriginWords.mapOrPC, DispatchOriginWords.mapOr, [(23,.makeDirect)]⟩,
   ⟨.makeDirect, DispatchOriginWords.makeDirectPC, DispatchOriginWords.makeDirect, []⟩,
   ⟨.derived, DispatchOriginWords.derivedEntryPC, DispatchOriginWords.derivedEntry, []⟩,
   ⟨.derived, DispatchOriginWords.derivedReadPC, DispatchOriginWords.derivedRead, [(3,.getter)]⟩,
   ⟨.derived, DispatchOriginWords.derivedFinishPC, DispatchOriginWords.derivedFinish, []⟩,
   ⟨.getter, DispatchOriginWords.getterPC, DispatchOriginWords.getter, [(4,.asRef), (6,.mapOrigin)]⟩,
   ⟨.asRef, DispatchOriginWords.asRefPC, DispatchOriginWords.asRef, []⟩,
   ⟨.mapOrigin, DispatchOriginWords.mapOriginPC, DispatchOriginWords.mapOrigin, [(12,.originField)]⟩,
   ⟨.originField, DispatchOriginWords.originFieldPC, DispatchOriginWords.originField, []⟩,
   ⟨.setter, DispatchOriginWords.setterPC, DispatchOriginWords.setter, []⟩,
   ⟨.life, DispatchOriginWords.lifeFetchPC, DispatchOriginWords.lifeFetch, []⟩,
   ⟨.life, DispatchOriginWords.lifeReadPC, DispatchOriginWords.lifeRead, [(3,.getter)]⟩,
   ⟨.life, DispatchOriginWords.lifeSavePC, DispatchOriginWords.lifeSave, []⟩,
   ⟨.life, DispatchOriginWords.lifeNullPC, DispatchOriginWords.lifeNull, []⟩,
   ⟨.life, DispatchOriginWords.lifeInstallPC, DispatchOriginWords.lifeInstall, [(8,.setter)]⟩,
   ⟨.life, DispatchOriginWords.lifeAfterPC, DispatchOriginWords.lifeAfter, []⟩,
   ⟨.life, DispatchOriginWords.lifeRestorePC, DispatchOriginWords.lifeRestore, [(7,.setter)]⟩,
   ⟨.withPolicy, DispatchOriginWords.policyEntryPC, DispatchOriginWords.policyEntry, []⟩,
   ⟨.withPolicy, DispatchOriginWords.policyFieldsPC, DispatchOriginWords.policyFields, []⟩,
   ⟨.origin, DispatchGuardWords.enableLoadPC, DispatchGuardWords.enableLoad, []⟩,
   ⟨.origin, DispatchGuardWords.enableCallPC, DispatchGuardWords.enableCall, [(2,.enable)]⟩,
   ⟨.origin, DispatchGuardWords.activeCallPC, DispatchGuardWords.activeCall, [(1,.active)]⟩,
   ⟨.origin, DispatchGuardWords.bodyLoadPC, DispatchGuardWords.bodyLoad, [(1,.instructions), (21,.constDeref), (23,.sliceGet)]⟩,
   ⟨.origin, DispatchGuardWords.slotCheckPC, DispatchGuardWords.slotCheck, [(2,.entryHash), (5,.ptrSome)]⟩,
   ⟨.origin, DispatchGuardWords.indexCheckPC, DispatchGuardWords.indexCheck, [(2,.indexNone)]⟩,
   ⟨.enable, DispatchGuardWords.enablePC, DispatchGuardWords.enable, [(4,.journalSome), (9,.sealSome)]⟩,
   ⟨.journalSome, DispatchGuardWords.journalSomePC, DispatchGuardWords.journalSome, []⟩,
   ⟨.active, DispatchGuardWords.activePC, DispatchGuardWords.active, []⟩,
   ⟨.instructions, DispatchGuardWords.instructionsPC, DispatchGuardWords.instructions, [(2,.payloadBody)]⟩,
   ⟨.payloadBody, DispatchGuardWords.payloadBodyPC, DispatchGuardWords.payloadBody, []⟩,
   ⟨.ptrSome, DispatchGuardWords.ptrSomePC, DispatchGuardWords.ptrSome, [(12,.ptrEq)]⟩,
   ⟨.ptrEq, DispatchGuardWords.ptrEqPC, DispatchGuardWords.ptrEq, []⟩,
   ⟨.constDeref, DispatchProviderWords.constDerefPC, DispatchProviderWords.constDeref, []⟩,
   ⟨.sliceGet, DispatchProviderWords.sliceGetPC, DispatchProviderWords.sliceGet, [(9,.sliceIndex)]⟩,
   ⟨.sliceIndex, DispatchProviderWords.sliceIndexPC, DispatchProviderWords.sliceIndex, []⟩,
   ⟨.indexNone, DispatchProviderWords.indexNonePC, DispatchProviderWords.indexNone, []⟩,
   ⟨.sealSome, DispatchProviderWords.sealSomePC, DispatchProviderWords.sealSome, []⟩,
   ⟨.origin, DispatchDigestWords.entryPrepPC, DispatchDigestWords.entryPrep, [(10,.entryNe)]⟩,
   ⟨.origin, DispatchDigestWords.callPrepPC, DispatchDigestWords.callPrep, [(11,.fromEntry), (21,.callNe)]⟩,
   ⟨.origin, DispatchDigestWords.txPrepPC, DispatchDigestWords.txPrep, [(6,.txHash), (16,.txNe)]⟩,
   ⟨.entryNe, DispatchDigestWords.entryNePC, DispatchDigestWords.entryNe, [(2,.entryEq)]⟩,
   ⟨.callNe, DispatchDigestWords.callNePC, DispatchDigestWords.callNe, [(2,.callEq)]⟩,
   ⟨.txNe, DispatchDigestWords.txNePC, DispatchDigestWords.txNe, [(2,.txEq)]⟩,
   ⟨.entryEq, DispatchDigestWords.entryEqPC, DispatchDigestWords.entryEq, [(27,.entryBytes)]⟩,
   ⟨.callEq, DispatchDigestWords.callEqPC, DispatchDigestWords.callEq, [(27,.callBytes)]⟩,
   ⟨.txEq, DispatchDigestWords.txEqPC, DispatchDigestWords.txEq, [(27,.txBytes)]⟩,
   ⟨.entryBytes, DispatchDigestWords.entryBytesPC, DispatchDigestWords.entryBytes, [(4,.memcmp)]⟩,
   ⟨.callBytes, DispatchDigestWords.callBytesPC, DispatchDigestWords.callBytes, [(4,.memcmp)]⟩,
   ⟨.txBytes, DispatchDigestWords.txBytesPC, DispatchDigestWords.txBytes, [(4,.memcmp)]⟩,
   ⟨.fromEntry, DispatchDigestWords.fromEntryPC, DispatchDigestWords.fromEntry, []⟩]

structure Site where
  owner : Symbol
  offset : Nat
  dest : Symbol
  raw : Option Nat

def Window.sites (w : Window) : List Site :=
  match start w.owner with
  | none => []
  | some base => w.calls.map fun (i,d) => ⟨w.owner, w.pc - base + 4*i, d, w.words[i]?⟩

def sites : List Site := windows.flatMap Window.sites

/-- Identify all BL opcodes, including any with a nonzero immediate. -/
def branches : Nat → List Nat → List Nat
  | _, [] => []
  | i, w :: ws =>
    let rest := branches (i+1) ws
    if w / 2^26 == 37 then i :: rest else rest

def Window.complete (w : Window) : Bool :=
  match start w.owner with
  | none => false
  | some base => Nat.ble base w.pc && (w.pc-base) % 4 == 0 &&
      branches 0 w.words == w.calls.map Prod.fst

/-- Check coverage against the instruction streams, including all
source offsets and the original BL immediate at every relocation. -/
def Coverage : Prop :=
    windows.length = 98 ∧ (windows.map fun w => w.words.length).sum = 1265 ∧
    windows.all Window.complete = true ∧ sites.length = 83 ∧
    (sites.map fun s => (s.owner,s.offset)).Nodup ∧
    sites.all (fun s => s.raw == some 0x94000000) = true ∧
    sites.countP (fun s => decide (s.dest = .memcpy)) = 20 ∧
    sites.countP (fun s => decide (s.dest = .memcmp)) = 3

theorem census : Coverage := by
  unfold Coverage
  decide +kernel

abbrev Layout := Symbol → Nat

def Site.pc (s : Site) (l : Layout) := l s.owner + s.offset

/-- The forward end of the signed byte interval is excluded. -/
def Site.Fits (s : Site) (l : Layout) : Prop :=
  s.pc l % 4 = 0 ∧ l s.dest % 4 = 0 ∧
    l s.dest < s.pc l + 2^27 ∧ s.pc l ≤ l s.dest + 2^27

def Site.patch (s : Site) (l : Layout) :=
  s.raw.bind fun w => DispatchNative.relocate w (s.pc l) (l s.dest)

private theorem range (s : Site) (h : s ∈ sites) (l : Layout) :
    (s.patch l).isSome = true ↔ s.Fits l := by
  have raw : s.raw = some 0x94000000 :=
    beq_iff_eq.mp (List.all_eq_true.mp census.2.2.2.2.2.1 s h)
  simp only [Site.patch,raw,Option.bind_some,DispatchNative.relocate,Site.Fits,
    Bool.and_eq_true,beq_iff_eq,Nat.blt_eq,Nat.ble_eq,and_assoc]
  split <;> simp_all

structure Row where
  site : Site
  word : Nat

def table (l : Layout) : List Site → Option (List Row)
  | [] => some []
  | s :: ss => (s.patch l).bind fun w => (table l ss).map (⟨s,w⟩ :: ·)

def emit (l : Layout) := table l sites

private theorem available (l : Layout) (xs : List Site) :
    (table l xs).isSome = true ↔ ∀ s ∈ xs, (s.patch l).isSome = true := by
  induction xs with
  | nil => simp [table]
  | cons s ss ih =>
    rw [table,List.forall_mem_cons,← ih]
    cases s.patch l <;> simp

/-- All calls can be patched together exactly when the one placement
puts each destination within range of its aligned call site. -/
theorem placement (layout : Symbol → Nat) :
    (emit layout).isSome = true ↔ ∀ s ∈ sites, s.Fits layout := by
  rw [emit,available]
  exact forall_congr' fun s => forall_congr' fun h => range s h layout

/-- Each relocation reads the captured instruction and emits exactly
the signed linker's word. Both decoders recover the same symbol address. -/
structure Row.Correct (r : Row) (l : Layout) : Prop where
  original : r.site.raw = some 0x94000000
  emitted : r.site.patch l = some r.word
  signed : Link.patch (r.site.pc l) (l r.site.dest) = some r.word
  opcode : r.word / 2^26 = 37
  native : DispatchNative.destination (r.site.pc l) r.word = l r.site.dest
  landing : Link.landing (r.site.pc l) r.word = l r.site.dest

private theorem checked {s : Site} {l : Layout} {w : Nat} (pass : s.patch l = some w) :
    Row.Correct ⟨s,w⟩ l := by
  obtain ⟨x,read,linked⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨word,_,_,tag,dest,hit⟩ := DispatchLink.correct linked
  rw [DispatchLink.patch] at linked
  split at linked
  · exact ⟨read.trans (congrArg some word),pass,linked,tag,dest,hit⟩
  · contradiction

private theorem rows_ok (l : Layout) (xs : List Site) {rows : List Row}
    (ok : table l xs = some rows) :
    rows.map Row.site = xs ∧ ∀ row ∈ rows, row.Correct l := by
  induction xs generalizing rows with
  | nil =>
    rw [table] at ok
    cases ok
    simp
  | cons s ss ih =>
    rw [table] at ok
    obtain ⟨w,pass,rest⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨tail,ready,rfl⟩ := Option.map_eq_some_iff.mp rest
    obtain ⟨order,correct⟩ := ih ready
    rw [List.forall_mem_cons,List.map_cons,order]
    exact ⟨rfl,checked pass,correct⟩

theorem linked {l : Layout} {rows : List Row} (ok : emit l = some rows) :
    rows.length = 83 ∧ rows.map Row.site = sites ∧ ∀ row ∈ rows, row.Correct l := by
  obtain ⟨order,correct⟩ := rows_ok l sites ok
  exact ⟨by rw [← List.length_map (f := Row.site),order,census.2.2.2.1],order,correct⟩

/-- A target reused across windows has one decoded destination, even
if its call displacements have opposite signs. -/
theorem shared {l : Layout} {rows : List Row} (ok : emit l = some rows)
    {a b : Row} (left : a ∈ rows) (right : b ∈ rows) (same : a.site.dest = b.site.dest) :
    DispatchNative.destination (a.site.pc l) a.word =
      DispatchNative.destination (b.site.pc l) b.word := by
  have each := (linked ok).2.2
  rw [(each a left).native,(each b right).native,same]

/-- Independent owner addresses could overlap. Two calls occupying the
same address must request the same final target. This holds in particular
when all relocated call addresses are distinct. -/
def Compatible (l : Layout) : Prop :=
  ∀ a ∈ sites, ∀ b ∈ sites, a.pc l = b.pc l → l a.dest = l b.dest

/-- Install the table into a word-addressed view of text. The keys
are byte addresses of instruction starts. -/
def install (l : Layout) (prior : Nat → Nat) : List Row → Nat → Nat
  | [], p => prior p
  | r :: rs, p => if p = r.site.pc l then r.word else install l prior rs p

private theorem lookup (l : Layout) (prior : Nat → Nat) (rs : List Row)
    (s : Site) (has : s ∈ rs.map Row.site) :
    ∃ r ∈ rs, s.pc l = r.site.pc l ∧ install l prior rs (s.pc l) = r.word := by
  induction rs with
  | nil => simp at has
  | cons r rs ih =>
    rw [install]
    split
    · exact ⟨r,by simp,by assumption,rfl⟩
    · rename_i miss
      rw [List.map_cons,List.mem_cons] at has
      obtain ⟨t,member,addr,word⟩ := ih (has.resolve_left fun h => miss (by rw [h]))
      exact ⟨t,List.mem_cons_of_mem _ member,addr,word⟩

private theorem untouched (l : Layout) (prior : Nat → Nat) (rs : List Row)
    (pc : Nat) (free : ∀ s ∈ rs.map Row.site, pc ≠ s.pc l) :
    install l prior rs pc = prior pc := by
  induction rs with
  | nil => rfl
  | cons r rs ih =>
    rw [List.map_cons,List.forall_mem_cons] at free
    simp only [install,free.1,↓reduceIte]
    exact ih free.2

def Installed (l : Layout) (prior text : Nat → Nat) : Prop :=
  (∀ s ∈ sites, Row.Correct ⟨s,text (s.pc l)⟩ l) ∧
  ∀ pc, (∀ s ∈ sites, pc ≠ s.pc l) → text pc = prior pc

/-- Repeated addresses are safe precisely when their patches agree.
All other instruction words retain their original values. -/
theorem applied {l : Layout} {rows : List Row} (ok : emit l = some rows)
    (compatible : Compatible l) (prior : Nat → Nat) :
    Installed l prior (install l prior rows) := by
  obtain ⟨_,order,each⟩ := linked ok
  constructor
  · intro s member
    have has : s ∈ rows.map Row.site := by rw [order]; exact member
    obtain ⟨t,inRows,addr,word⟩ := lookup l prior rows s has
    have listed : t.site ∈ sites := order ▸ List.mem_map_of_mem inRows
    have same := compatible s member t.site listed addr
    obtain ⟨r,hr,eq⟩ := List.mem_map.mp has
    have signed := (each r hr).signed
    rw [eq,addr,same,(each t inRows).signed] at signed
    rw [word,Option.some.inj signed,← eq]
    exact each r hr
  · intro pc free
    exact untouched l prior rows pc (by rw [order]; exact free)

/-- Exact criterion for a single text map satisfying every direct call.
This is stronger than fitting each pair of symbols independently. -/
theorem image (l : Layout) (prior : Nat → Nat) :
    (∃ text, Installed l prior text) ↔ (∀ s ∈ sites, s.Fits l) ∧ Compatible l := by
  constructor
  · rintro ⟨text,each,_⟩
    constructor
    · intro s member
      exact (range s member l).mp (by rw [(each s member).emitted]; rfl)
    · intro a ha b hb eq
      have left : DispatchNative.destination (a.pc l) (text (a.pc l)) = l a.dest :=
        (each a ha).native
      rw [eq] at left
      exact left.symm.trans (each b hb).native
  · rintro ⟨fits,consistent⟩
    obtain ⟨rows,ok⟩ := Option.isSome_iff_exists.mp ((placement l).mpr fits)
    exact ⟨install l prior rows, applied ok consistent prior⟩

/-- PAGE21 and PAGEOFF12 refer to the same callbacks as the two BLR
sites of __rust_try. The PC is the address of ADRP, even when ADD is
on the next page. This result concerns the patched pair before loading. -/
def Materialized (l : Layout) (idx reg : Nat) (sym : Symbol) : Prop :=
  let pc := l .catchUnwind+4*idx
  ∃ a b, DispatchPages.patch pc (l sym) reg
      (DispatchUnwind.catching[idx]?.getD 0) (DispatchUnwind.catching[idx+1]?.getD 0) =
        some (a,b) ∧ DispatchPages.decode pc reg a b = some (l sym)

private theorem materialized_iff (l : Layout) (idx reg : Nat) (sym : Symbol)
    (rd : reg < 31)
    (hi : DispatchUnwind.catching[idx]? = some (0x90000000+reg))
    (lo : DispatchUnwind.catching[idx+1]? = some (0x91000000+33*reg)) :
    Materialized l idx reg sym ↔ DispatchPages.InRange (l .catchUnwind+4*idx) (l sym) := by
  simp only [Materialized,hi,lo,Option.getD_some]
  constructor
  · rintro ⟨a,b,h,_⟩
    unfold DispatchPages.patch at h
    split at h
    · rename_i valid
      exact valid.1
    · contradiction
  · intro valid
    obtain ⟨a,b,patch⟩ := DispatchPages.available valid rd
    exact ⟨a,b,patch,DispatchPages.correct patch⟩

theorem callbacks (l : Layout) :
    Materialized l 23 0 .doCall ∧ Materialized l 25 2 .doCatch ↔
    DispatchPages.InRange (l .catchUnwind+92) (l .doCall) ∧
    DispatchPages.InRange (l .catchUnwind+100) (l .doCatch) :=
  and_congr (materialized_iff l 23 0 .doCall (by decide) rfl rfl)
    (materialized_iff l 25 2 .doCatch (by decide) rfl rfl)

/-- The placement criterion, both destination checks and the text
installation theorem hold for the same complete set of call sites. -/
def Verified : Prop :=
  Coverage ∧ ∀ l : Layout,
    (Materialized l 23 0 .doCall ∧ Materialized l 25 2 .doCatch ↔
      DispatchPages.InRange (l .catchUnwind+92) (l .doCall) ∧
      DispatchPages.InRange (l .catchUnwind+100) (l .doCatch)) ∧
    ((emit l).isSome = true ↔ ∀ s ∈ sites, s.Fits l) ∧
    (∀ prior, (∃ text, Installed l prior text) ↔ (∀ s ∈ sites, s.Fits l) ∧ Compatible l) ∧
    ∀ rows, emit l = some rows →
      (rows.length = 83 ∧ rows.map Row.site = sites ∧ ∀ row ∈ rows, row.Correct l) ∧
      (∀ a ∈ rows, ∀ b ∈ rows, a.site.dest = b.site.dest →
        DispatchNative.destination (a.site.pc l) a.word =
          DispatchNative.destination (b.site.pc l) b.word) ∧
      (Compatible l → ∀ prior, Installed l prior (install l prior rows))

theorem verified : Verified :=
  ⟨census, fun l => ⟨callbacks l, placement l, image l, fun _ ok =>
    ⟨linked ok, fun _ ha _ hb same => shared ok ha hb same, applied ok⟩⟩⟩

#print axioms callbacks
#print axioms verified
#print axioms census
#print axioms placement
#print axioms linked
#print axioms shared
#print axioms applied
#print axioms image

end Fastpq.Security.DispatchSites
