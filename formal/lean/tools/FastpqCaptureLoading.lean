import FastpqBundlePC
import FastpqIteratorRetention

/-! Map the retained q77 bundle's executable segment in the process used
by the iterator model. The caller BL and all wrapper instruction fetches
share the same pages. Arbitrary completions supply uncaptured bytes.

The process model checks permissions on every byte of a store. Consequently
a sequence of permitted stores cannot change any executable page of this
segment, even if a store starts on a different page.

TODO: relate the host's actual reservation, page tables and protection
changes to this mapping and discharge the ABI's external call contracts. -/

namespace Fastpq.Security.CaptureLoading
open Native Link
open Native.Abi (State Relation)
open IteratorMapping (Process Completion Segment)
open IteratorProcess (CanStore store)
set_option maxRecDepth 32768
set_option maxHeartbeats 6000000
noncomputable section

def header : Option Segment :=
  (RelocationBytes.record BundleLoad.commands 32 72).map IteratorMapping.segment

theorem layout : header = some ⟨0,5193728,0,5193728,5,5,0⟩ := by rfl

/-- The slots come from the linked bundle. The two closing blocks come
from applying their captured object relocations. -/
def disk (rest : Completion) (p : Nat) : UInt8 :=
  (BundleLoad.fileByte p).getD ((BundleCall.callerFile .transfer p).getD
    ((BundleCall.callerFile .effect p).getD (rest p)))

/-- The page number selects the mapping. Its index within the mapping
and the offset within the page select the file byte. -/
def load (rest : Completion) (prior : Process) (slide : UInt64) : Process := fun p =>
  match header with
  | none => prior p
  | some s =>
    let first := (slide.toNat + s.vm) / 16384
    let page := p / 16384
    if first ≤ page ∧ page < first + s.span / 16384 then
      let j := (page - first)*16384 + p%16384
      if j < s.size then some ⟨disk rest (s.off+j),s.initProt,some (s.off+j)⟩
      else some ⟨0,s.initProt,none⟩
    else prior p

def Mapped (slide : UInt64) (rest : Completion) (m : Process) :=
  ∀ q, q < 5193728 → m (slide.toNat+q) = some ⟨disk rest q,5,some q⟩

variable {slide : UInt64} {rest : Completion} {prior m t : Process}

theorem mapped (aligned : slide.toNat % 16384 = 0) :
    Mapped slide rest (load rest prior slide) := by
  intro q bound
  have idx : ((slide.toNat+q)/16384-slide.toNat/16384)*16384 +
      (slide.toNat+q)%16384 = q := by omega
  simp only [load,layout,Nat.add_zero,idx,bound,Nat.zero_add,↓reduceIte]
  split
  · rfl
  · omega

theorem outside (aligned : slide.toNat % 16384 = 0) {p : Nat}
    (h : p < slide.toNat ∨ slide.toNat+5193728 ≤ p) :
    load rest prior slide p = prior p := by
  simp only [load,layout,Nat.add_zero]
  split
  · omega
  · rfl

/-- Read the virtual address and size of each segment, including the
three whose captured headers end after the size field. -/
def ranges : Option (List (Nat × Nat)) :=
  BundleLoad.segmentPositions.mapM fun pos => do
    let bytes ← if pos = 32 then RelocationBytes.record BundleLoad.commands pos 72
      else RelocationBytes.record BundleLoad.otherSegments pos 40
    return (RelocationBytes.field bytes 24 8,RelocationBytes.field bytes 32 8)

theorem segments : ranges =
    some [(0,5193728),(5193728,131072),(5324800,49152),(5373952,8159232)] := by rfl

def extent : Nat :=
  (ranges.getD []).foldl (fun last s => max last (s.1+s.2)) 0

theorem pages : extent = 826*16384 := by rw [extent,segments]; rfl

/-- Check the reservation for the complete image before installing its
text pages. None of the other three segments is installed by this step. -/
def reserve (rest : Completion) (prior : Process) (slide : UInt64) : Option Process :=
  if slide.toNat % 16384 = 0 ∧ slide.toNat + extent ≤ 2^64 ∧
      (List.range extent).all (fun q => (prior (slide.toNat+q)).isNone) = true then
    some (load rest prior slide)
  else none

theorem reserve_iff :
    reserve rest prior slide = some m ↔
      slide.toNat % 16384 = 0 ∧ slide.toNat + 13533184 ≤ 2^64 ∧
      (∀ q, q < 13533184 → prior (slide.toNat+q) = none) ∧ load rest prior slide = m := by
  have size : extent = 13533184 := pages
  simp only [reserve,size,List.all_eq_true,List.mem_range,Option.isNone_iff_eq_none]
  split
  · rename_i h
    exact ⟨fun eq => ⟨h.1,h.2.1,h.2.2,Option.some.inj eq⟩,
      fun ok => congrArg some ok.2.2.2⟩
  · rename_i h
    exact ⟨fun eq => by contradiction,fun ok => (h ⟨ok.1,ok.2.1,ok.2.2.1⟩).elim⟩

theorem preserves_prior (success : reserve rest prior slide = some m)
    {p : Nat} {c : IteratorMapping.Cell} (used : prior p = some c) : m p = some c := by
  obtain ⟨aligned,_,free,rfl⟩ := reserve_iff.mp success
  have clear : p < slide.toNat ∨ slide.toNat+5193728 ≤ p := by
    by_cases h : p < slide.toNat ∨ slide.toNat+5193728 ≤ p
    · exact h
    have miss := free (p-slide.toNat) (by omega)
    rw [Nat.add_sub_of_le (by omega),used] at miss
    contradiction
  rw [outside aligned clear,used]

theorem provider {b : Nat} {links : IteratorFixups.Imports} {original : Process}
    (aligned : slide.toNat % 16384 = 0)
    (separate : b+65536 ≤ slide.toNat ∨ slide.toNat+5193728 ≤ b)
    (kept : IteratorRetention.Retained b links original prior) :
    IteratorRetention.Retained b links original (load rest prior slide) :=
  IteratorRetention.transport kept fun _ _ _ => outside aligned (by omega)

/-- Rebasing, binding and protecting the provider never allocate a
previously absent byte outside the provider image. -/
theorem provider_outside {data : IteratorFixups.File} {b p : Nat}
    {links : IteratorFixups.Imports} (ok : IteratorFixups.accepts data = true)
    (valid : IteratorMapping.Valid b)
    (ready : IteratorFixups.Installed data prior b links m)
    (apart : p < b ∨ b+65536 ≤ p) (empty : prior p = none) : m p = none := by
  have eq := Option.some.inj (ready.generated.symm.trans
    (IteratorFixups.installed ok valid prior links))
  have absent {t : Process} (a n : Nat) (h : t p = none) : store t a n p = none := by
    simp [store,h]
  have missing := (IteratorMapping.outside (IteratorFixups.raw data) prior p apart).trans empty
  rw [eq,IteratorFixups.patch,IteratorFixups.protect]
  simp only [show ¬(b+16384 ≤ p ∧ p < b+32768) by omega,↓reduceIte]
  cases links.panic <;> simp only [IteratorFixups.rebase] <;>
    repeat' first | exact missing | apply absent

/-- An eight-byte write cannot overlap even a single byte of the RX map. -/
theorem disjoint {a : Nat} (kept : Mapped slide rest m) (ok : CanStore m a) :
    a+8 ≤ slide.toNat ∨ slide.toNat+5193728 ≤ a := by
  by_cases left : a+8 ≤ slide.toNat
  · exact .inl left
  by_cases right : slide.toNat+5193728 ≤ a
  · exact .inr right
  let i := slide.toNat-a
  let q := a-slide.toNat
  obtain ⟨c,hit,write,_⟩ := ok i (by dsimp [i]; omega)
  rw [show a+i = slide.toNat+q by dsimp [i,q]; omega,
    kept q (by dsimp [q]; omega)] at hit
  cases hit
  simp [IteratorMapping.writable] at write

inductive Stores : Process → Process → Prop
  | refl (m : Process) : Stores m m
  | step {m t : Process} {a : Nat} (n : Nat) (prev : Stores m t) (ok : CanStore t a) :
    Stores m (store t a n)

theorem retained (kept : Mapped slide rest m) (writes : Stores m t) :
    Mapped slide rest t := by
  induction writes with
  | refl => exact kept
  | step n prev ok ih =>
    intro q bound
    have clear := disjoint ih ok
    rw [store]
    split
    · omega
    · exact ih q bound

def instruction (m : Process) (pc : UInt64) :=
  (IteratorMapping.fetch m pc.toNat).map UInt32.ofNat

theorem translated (kept : Mapped slide rest m) (ok : NativeLoading.placement slide)
    {pc : UInt64} {p : Nat} (addr : BundleLoad.physical slide pc = some p) :
    instruction m pc = BundleLoad.word (fun j => some (disk rest j)) p := by
  unfold NativeLoading.placement at ok
  simp only [BundleLoad.physical,BundleLoad.parsed,bind,Option.bind_some] at addr
  split at addr
  · have eq := Option.some.inj addr
    have pos : pc.toNat = slide.toNat+p := by omega
    have byte (j : Nat) (hj : j < 4) :
        IteratorMapping.readX m (pc.toNat+j) = some (disk rest (p+j)).toNat := by
      rw [IteratorMapping.readX,pos,Nat.add_assoc,kept _ (by omega)]
      simp [IteratorMapping.executable]
    have first : IteratorMapping.readX m pc.toNat = some (disk rest p).toNat := byte 0 (by decide)
    simp only [instruction,IteratorMapping.fetch,
      show pc.toNat%4 = 0 ∧ pc.toNat+4 ≤ 2^64 by omega,and_self,↓reduceIte,
      first,byte 1 (by decide),byte 2 (by decide),byte 3 (by decide)]
    rfl
  · contradiction

theorem fetched (kept : Mapped slide rest m) (ok : NativeLoading.placement slide)
    {pc : UInt64} {w : UInt32} (hit : BundleLoad.fetchAt BundleLoad.fileByte slide pc = some w) :
    instruction m pc = some w := by
  obtain ⟨p,addr,read⟩ := Option.bind_eq_some_iff.mp hit
  rw [translated kept ok addr]
  obtain ⟨a,ha,read⟩ := Option.bind_eq_some_iff.mp read
  obtain ⟨b,hb,read⟩ := Option.bind_eq_some_iff.mp read
  obtain ⟨c,hc,read⟩ := Option.bind_eq_some_iff.mp read
  obtain ⟨d,hd,read⟩ := Option.bind_eq_some_iff.mp read
  simp only [BundleLoad.word,disk,ha,hb,hc,hd,Option.getD_some]
  exact read

theorem slots (kept : Mapped slide rest m) (ok : NativeLoading.placement slide)
    (s : Slot) {i w : Nat} (hw : (words s)[i]? = some w) :
    instruction m (LoadedImage.pc slide s i) = some w.toUInt32 :=
  fetched kept ok (BundleLoad.retained slide ok s hw)

def jump (m : Process) (r : Relation) (slide : UInt64) := do
  let w ← instruction m (BundleCall.callPC r slide)
  LoadedImage.bl (BundleCall.callPC r slide) w

theorem destination (kept : Mapped slide rest m) (ok : NativeLoading.placement slide)
    (r : Relation) :
    jump m r slide = some (LoadedImage.pc slide (BundleCall.entry r) 0,
      UInt64.ofNat (BundleCall.site r+4) + slide) := by
  have bounds : 1736 ≤ BundleCall.site r ∧ BundleCall.site r + 4 ≤ 3902940 ∧
      BundleCall.site r % 4 = 0 := by cases r <;> decide +kernel
  have site : BundleLoad.word (fun p => some (disk rest p)) (BundleCall.site r) =
      BundleLoad.word (BundleCall.callerFile r) (BundleCall.site r) := by cases r <;> rfl
  have addr : BundleLoad.physical slide (BundleCall.callPC r slide) = some (BundleCall.site r) :=
    BundleLoad.translate slide ok _ bounds.1 bounds.2.1 bounds.2.2
  rw [← BundleCall.destination r slide ok]
  simp only [jump,BundleCall.jump,translated kept ok addr,BundleLoad.fetchAt,
    addr,Option.bind_some,site]

/-- At every instruction boundary, zero or more permission-checked
stores may occur, including before the first branch. -/
structure History (slide : UInt64) (rest : Completion) (prior : Process)
    (memory : Nat → Process) : Prop where
  start : Stores (load rest prior slide) (memory 0)
  step : ∀ i, Stores (memory i) (memory (i+1))

variable {memory : Nat → Process}

theorem stable (aligned : slide.toNat % 16384 = 0)
    (hist : History slide rest prior memory) (i : Nat) : Mapped slide rest (memory i) := by
  induction i with
  | zero => exact retained (mapped aligned) hist.start
  | succ i ih => exact retained ih (hist.step i)

/-- Execute from the process PC with the same ABI steps as BundlePC.
The first counter gives the remaining fuel and the second counts fetches. -/
def run (memory : Nat → Process) (r : Abi.Relation) (slide exit : UInt64) (err : Bool) :
    Nat → Nat → UInt64 → State → Option (UInt64 × State)
  | 0,_,_,_ => none
  | n+1,i,pc,s => do
    let word ← instruction (memory i) pc
    if word.toNat == 0xd65f03c0 then
      match s.r 30 with
      | .arg 30 => return (exit,s)
      | .produced .resume lr => run memory r slide exit err n (i+1) (UInt64.ofNat lr) s
      | _ => none
    else if let some (target,lr) := LoadedImage.bl pc word then
      let (tag,internal) ← Live.atAddress r (target - slide).toNat
      if internal.isSome then
        run memory r slide exit err n (i+1) target (Abi.put s 30 (BundlePC.addressWord lr))
      else run memory r slide exit err n (i+1) lr (← Codegen.externalCall err s tag)
    else
      let (k,t) ← Codegen.localStep ⟨[],[]⟩ 0 word.toNat s
      run memory r slide exit err n (i+1) (pc + UInt64.ofNat (4*k)) t

/-- A successful sparse execution only reads captured bytes. On such a
path even the final machine state agrees for every completion. -/
theorem simulate (kept : ∀ i, Mapped slide rest (memory i)) (ok : NativeLoading.placement slide)
    (i : Nat) {r : Relation} {exit : UInt64} {err : Bool} {n : Nat} {pc : UInt64}
    {s : State} {out : UInt64 × State}
    (done : BundlePC.run r slide exit err n pc s = some out) :
    run memory r slide exit err n i pc s = some out := by
  induction n generalizing i pc s with
  | zero => simp [BundlePC.run] at done
  | succ n ih =>
    rw [BundlePC.run] at done
    obtain ⟨w,hit,done⟩ := Option.bind_eq_some_iff.mp done
    rw [run,fetched (kept i) ok hit]
    simp only [bind,Option.bind_some] at done ⊢
    split at done
    · rename_i ret
      simp only [ret,↓reduceIte]
      split at done <;> rename_i h
      all_goals simp only [h]
      all_goals first | exact done | exact ih (i+1) done | contradiction
    · rename_i cont
      simp only [cont]
      cases branch : LoadedImage.bl pc w with
      | some pair =>
        rcases pair with ⟨target,lr⟩
        simp only [branch] at done ⊢
        obtain ⟨⟨tag,internal⟩,atDest,done⟩ := Option.bind_eq_some_iff.mp done
        rw [atDest,Option.bind_some]
        split at done
        · rename_i inside
          simp only [inside,↓reduceIte]
          exact ih (i+1) done
        · rename_i outside
          simp only [outside]
          obtain ⟨u,call,done⟩ := Option.bind_eq_some_iff.mp done
          rw [call,Option.bind_some]
          exact ih (i+1) done
      | none =>
        simp only [branch] at done ⊢
        obtain ⟨⟨k,u⟩,step,done⟩ := Option.bind_eq_some_iff.mp done
        rw [step,Option.bind_some]
        exact ih (i+1) done

def fromCaller (memory : Nat → Process) (r : Relation) (slide : UInt64) (err : Bool) := do
  let (pc,lr) ← jump (memory 0) r slide
  let (resume,s) ← run memory r slide lr err 320 1 pc {}
  return (resume,BundlePC.inspect s)

theorem caller (kept : ∀ i, Mapped slide rest (memory i)) (ok : NativeLoading.placement slide)
    (r : Relation) (err : Bool) :
    fromCaller memory r slide err = BundlePC.fromCaller r slide err := by
  obtain ⟨s,result,view⟩ :=
    BundlePC.returned r slide (UInt64.ofNat (BundleCall.site r+4) + slide) ok err
  simp only [fromCaller,destination (kept 0) ok r,BundleCall.entry,bind,Option.bind_some,
    pure,simulate kept ok 1 result,view,BundlePC.caller r slide ok err]

variable {E σ : Type}

/-- Read the call arguments and replay the path selected by the returned
tag, using the same observer and error representation as BundleMachine. -/
def execute (memory : Nat → Process) (r : Abi.Relation) (slide : UInt64) (l : Codegen.Segment)
    (body : VerifierPolicy.Limits → Codegen.Outcome E) (raw : E → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) : Option (List Nat × σ) := do
  let ⟨(.body,args)::_,_⟩ ← (fromCaller memory r slide false).map Prod.snd | none
  let limits ← Codegen.decodeInputs l args
  let value := body limits
  let slots := Codegen.pack raw value
  let ⟨[(.body,again),(.observe,report)],result⟩ ←
    (fromCaller memory r slide value.toOption.isNone).map Prod.snd | none
  guard (args == again)
  let observed ← Codegen.event slots report
  let out ← result.mapM (Codegen.resolve slots)
  return (out,f observed)

theorem execute_eq (kept : ∀ i, Mapped slide rest (memory i)) (ok : NativeLoading.placement slide)
    (r : Relation) (l : Codegen.Segment) (body : VerifierPolicy.Limits → Codegen.Outcome E)
    (raw : E → Fin 13 → Nat) (f : VerifierReport.Event → σ) :
    execute memory r slide l body raw f = BundlePC.execute r slide l body raw f := by
  simp only [execute,caller kept ok,BundlePC.execute]
  rfl

open FieldRealization FixedAirInputs
variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ) (r : Abi.Relation)

def accepts (slide : UInt64) (memory : Nat → Process) : Bool :=
  let value := execute memory r slide l (Codegen.closure v p h a log) raw f
  ((value.map fun z => (Codegen.unpack z.1,z.2)).bind Prod.fst).isSome

/-- Start at the relocated call instruction and fetch from the mapped
process even when writes intervene. The decision still uses the modeled
body closure and the ABI's external calls. -/
theorem decision (ok : NativeLoading.placement slide) (aligned : slide.toNat % 16384 = 0)
    (hist : History slide rest prior memory) :
    accepts v p h a log l raw f r slide memory =
      (Implementation.decision v p h (Codegen.submitted a l) log).isSome := by
  rw [← BundlePC.decision v p h a log l raw f r slide ok]
  simp only [accepts,execute_eq (stable aligned hist) ok,BundlePC.accepts]

/-- Successful reservation discharges the slide and placement obligations.
Only permission-checked stores may separate consecutive fetches. -/
theorem reserved (success : reserve rest prior slide = some (memory 0))
    (writes : ∀ i, Stores (memory i) (memory (i+1))) :
    accepts v p h a log l raw f r slide memory =
      (Implementation.decision v p h (Codegen.submitted a l) log).isSome := by
  obtain ⟨aligned,room,_,start⟩ := reserve_iff.mp success
  have ok : NativeLoading.placement slide := by unfold NativeLoading.placement; omega
  have hist : History slide rest prior memory := ⟨by rw [start]; exact .refl _,writes⟩
  exact decision v p h a log l raw f r ok aligned hist

/-- Construct one process from both images. A successful provider load
leaves the bundle's entire reservation free at any disjoint placement.
The bundle installation preserves the provider's code, imports and final
permissions. The constant fetch schedule witnesses an admissible run. -/
theorem coexist (rest : Completion) {data : IteratorFixups.File}
    (checked : IteratorFixups.accepts data = true) {b : Nat}
    (valid : IteratorMapping.Valid b) (links : IteratorFixups.Imports)
    (aligned : slide.toNat % 16384 = 0) (room : slide.toNat+13533184 ≤ 2^64)
    (apart : b+65536 ≤ slide.toNat ∨ slide.toNat+13533184 ≤ b) :
    ∃ prior m, IteratorFixups.Installed data (fun _ => none) b links prior ∧
      reserve rest prior slide = some m ∧ IteratorRetention.Retained b links prior m ∧
      accepts v p h a log l raw f r slide (fun _ => m) =
        (Implementation.decision v p h (Codegen.submitted a l) log).isSome := by
  obtain ⟨prior,ready⟩ := IteratorFixups.initialized checked valid (fun _ => none) links
  have success : reserve rest prior slide = some (load rest prior slide) :=
    reserve_iff.mpr ⟨aligned,room,
      fun _ _ => provider_outside checked valid ready (by omega) rfl,rfl⟩
  exact ⟨prior,_,ready,success,provider aligned (by omega) (IteratorRetention.installed ready),
    reserved v p h a log l raw f r (memory := fun _ => load rest prior slide)
      success (fun _ => .refl _)⟩

end
end Fastpq.Security.CaptureLoading
