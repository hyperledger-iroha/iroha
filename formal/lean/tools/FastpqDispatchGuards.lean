import FastpqDispatchGuardFrame
import FastpqDispatchProvenance

/-! Join the ordinary transfer's predicate windows to the actual meter
call, selector result and journal projection. In this computation only
the three digest comparisons still use the typed predicate. The enable
and callback checks, signed slot, body bit and entry-index test start at
the selector's saved registers and the constructor's output bytes.
TODO: derive the digest reads and comparisons, private-frame preservation
and field layouts from the linked Rust program. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
namespace Fastpq.Security.DispatchGuards
open DispatchOriginWords
open DispatchDecision (Route Saved route enter leave place edge)
open DispatchProvenance (context item Returned Run)
open DispatchNative (Data put)
open DispatchScope (State Origin)
open DispatchCopy (Bytes word)
open DispatchOriginLayout (Raw read write unpack)
open DispatchOrigin (Context Input test)
open DispatchHandoff (Words)
open DispatchJournal (journal)
open AuthenticatedExecution (Evidence)
open Iroha.Isi.Asset.Numeric (W)
set_option maxHeartbeats 750000
set_option maxRecDepth 8192

/-- An omitted successor may fail without affecting the taken edge. -/
def step (pc : Nat) (ws : List Nat) (reg yes no : Nat) (bit : Option Bool)
    (a b : Unit → Option Route) : Option Route := do
  let dst ← DispatchDecision.branch pc ws reg (← bit)
  if dst = DispatchDecision.slotPC yes then a ()
  else if dst = DispatchDecision.slotPC no then b ()
  else none

private theorem taken (pc : Nat) (ws : List Nat) (reg yes no : Nat) (bit : Bool)
    (a b : Unit → Option Route) :
    step pc ws reg yes no (some bit) a b = edge pc ws reg yes no bit (a ()) (b ()) := rfl

/-- The ordinary instruction branch reads the body header only after
the early tests and checks the entry index only after all three matches. -/
def select (sp : Nat) (m : Bytes) (y : Data) (c : Context) (x : Input) : Option Route :=
  let reject := fun _ : Unit => some Route.rejected
  let off := fun _ : Unit => some Route.fallback
  let i := fun _ : Unit => step originSelectPC originSelect 0 94 161
    (DispatchFlags.missing m y) reject (fun _ => some .narrow)
  let t := fun _ : Unit => step originTxHashPC originTxHash 0 94 156
    (some (test c x .txNe)) reject i
  let h := fun _ : Unit => step originCallHashPC originCallHash 0 94 137
    (some (test c x .callNe)) reject t
  let e := fun _ : Unit => step originEntryHashPC originEntryHash 0 94 113
    (some (test c x .networkNe)) reject h
  let p := fun _ : Unit => step originPointerPC originPointer 0 100 94
    (DispatchSlot.test sp m y) e reject
  let a := fun _ : Unit => step originCallbackPC originCallback 0 39 52
    (DispatchFlags.active m y) off p
  let b := fun _ : Unit => step (originBodyPC+4) (originBody.drop 1) 8 48 39
    (DispatchFlags.direct y) a off
  step originEnabledPC originEnabled 0 45 39 (DispatchFlags.enabled m y) b off

variable {σ : Type} {d : Evidence} {m : Bytes} {s : State σ} {c : Context}

theorem selection {sp : Nat} {a y : Data} {base len : Nat}
    (x : Input) (keep : Saved sp a y)
    (fields : DispatchFlags.Fields m (a.reg 0) s c)
    (layout : DispatchSlot.Layout m (a.reg 1) base len)
    (addr : a.reg 2 < 2^64) (idx : a.reg 3 < 2^64)
    (body : x.body = .instructions base len) (candidate : a.reg 2 = x.address)
    (index : a.reg 3 = x.index) (bit : a.reg 4 = if x.direct then 1 else 0) :
    select sp m y (context s c) x = route (context s c) x := by
  obtain ⟨enabled,direct,active,missing⟩ := DispatchFlags.flags x keep fields bit
  have pointer := DispatchSlot.agreement keep layout addr idx (context s c) x body candidate index
  simp only [select,enabled,direct,active,missing,pointer,taken]
  rfl

/-- Execute the meter prefix once. The selector proof below uses the
resulting register file, including the fee-owner pointer and X8. -/
def call (sp : Nat) (r a stack h : Words) : Option Data := do
  let saved ← DispatchCapture.exec sp h (DispatchCapture.meterOrigin ++ DispatchCapture.meterSpill) ⟨r,a⟩
  let fee ← DispatchCapture.exec sp h DispatchCapture.meterFee saved
  let reg ← DispatchCapture.exec sp h (DispatchCapture.iterNext.take 1) fee
  let got ← (DispatchIterator.construct (fee.slot 752) (fee.slot 760) stack).bind
    (fun cursor => DispatchIterator.run 59
      (DispatchIterator.start (DispatchMeter.nextRegs reg) stack cursor))
  let (pc,y) ← DispatchCapture.following sp h ⟨got.reg,fee.slot⟩
  guard (pc = 18)
  DispatchCapture.exec sp h (DispatchCapture.originCall.take 8) y

/-- Both the call and the setup use the same selector result and the
same saved pointer. The load of the signed slot starts at that call's X1. -/
def Trace (d : Evidence) (s : State σ) (c : Context) (l tx : Nat)
    (r a stack scratch : Words) (m privateStack : Bytes) (spill stale : Nat)
    (out : Raw) (x : Data) : Prop :=
  let sp := l+176
  let meter := l+608
  let dst := meter+6452
  let result := write m dst out
  ∃ original v fallback path y z,
    let entry := put original 30 (DispatchCapture.originCallPC+36)
    call meter r a stack (word m) = some original ∧
    original.reg 0 = r 1 ∧ original.reg 1 = tx ∧ original.reg 2 = r 4 ∧
    original.reg 3 = 0 ∧ original.reg 4 = 1 ∧ original.reg 8 = dst ∧
    enter sp entry = some y ∧ Saved sp entry y ∧
    DispatchJournal.get m privateStack (journal m (r 1)) (l+112+36) = some v ∧
    DispatchSelect.derive (read v (l+112+36)) (read privateStack (sp+108)) spill = some fallback ∧
    select sp m y (context s c) (item d (r 4)) = some path ∧
    DispatchProvenance.Chosen path sp entry y stale fallback (read m dst) out ∧
    leave sp (place y fallback) = some (meter,z) ∧ z.reg 30 = DispatchCapture.originCallPC+36 ∧
    DispatchCapture.exec meter (word result) (DispatchCapture.setup.take 22)
      (DispatchMeter.afterOrigin meter original scratch result) = some x

theorem trace {raw l tx} {r : Words} {a stack scratch privateStack spill stale out o x}
    (single : d.tx.payload.instructions = [.transfer d.action])
    (fields : DispatchFlags.Fields m (r 1) s c)
    (layout : DispatchSlot.Layout m tx (r 4) 1)
    (delivered : DispatchOrigin.Delivered raw d r (l+608) a stack (word m) scratch
      (write m (l+608+6452) out) x tx)
    (returned : Returned d s c l (r 1) tx (r 4) m privateStack spill stale out o) :
    Trace d s c l tx r a stack scratch m privateStack spill stale out x := by
  obtain ⟨_,_,_,_,_,v,fallback,path,_,got,_,made,typed,entering⟩ := returned
  obtain ⟨saved,fee,reg,it,localData,original,save,fees,init,iter,next,body,
    state,owner,base,index,flag,buf,_,_,setup⟩ := delivered
  have reached : call (l+608) r a stack (word m) = some original := by
    simp only [call,save,fees,init,iter,next,body,Option.bind_some,guard,↓reduceIte,pure_bind]
  obtain ⟨_,y,z,start,keep,chosen,done,_,lr,_⟩ :=
    entering original state owner base index flag buf
  refine ⟨original,v,fallback,path,y,z,reached,state,owner,base,index,flag,buf,start,
    keep,got,made,?_,chosen,done,lr,setup⟩
  have width : original.reg 2 < 2^64 := by rw [base]; have := layout.limit; omega
  have small : original.reg 3 < 2^64 := by rw [index]; decide
  rw [← state] at fields
  rw [← owner] at layout
  exact (selection (item d (r 4)) keep fields layout width small
    (by simp [item,single]) base index flag).trans typed

/-- All field and separation assumptions precede fee construction. The
five non-digest predicates come from the resulting memory and registers. -/
def Verified (raw : NoritoProof.Bytes) (d : Evidence) (w finalWorld : W) : Prop :=
  DispatchFlags.Verified ∧ DispatchSlot.Verified d ∧
  ∀ {σ : Type} (s : State σ) (c : Context) init ctor, DispatchConstructor.Layout ctor →
    ∀ r l t u, DispatchLifecycle.Layout r l t u → DispatchMeter.Input d r →
    r 3 = ctor.reg 8 →
    DispatchGuardFrame.Protected ctor (r 1) →
    DispatchFlags.Fields ctor.mem (r 1) s c →
    DispatchSlot.Layout ctor.mem (ctor.reg 0) (r 4) 1 →
    DispatchProvenance.Apart (r 1) (journal ctor.mem (r 1)) (l+608+6452) →
    DispatchProvenance.Apart (r 1) (journal ctor.mem (r 1)) (l+608+9360) →
    ∀ (a stack scratch : Words) (privateStack lifeStack : Bytes) (spill stale : Nat)
      (noise : Nat → Words) (caller slots : Words) (z profile : Bool),
      let m := (DispatchConstructor.returned init ctor).mem
      journal m (r 1) = journal ctor.mem (r 1) ∧
      ∃ out o x,
        let result := write m (l+608+6452) out
        let arg := write result (l+608+9360) out
        Trace d s c l (ctor.reg 0) r a stack scratch m privateStack spill stale out x ∧
        Returned d s c l (r 1) (ctor.reg 0) (r 4) m privateStack spill stale out o ∧
        DispatchMeter.Metered d r (l+608) a stack (word m) scratch result x ∧
        DispatchOrigin.Delivered raw d r (l+608) a stack (word m) scratch result x (ctor.reg 0) ∧
        unpack (x.slot 9360) (x.slot 9368) = out ∧ read arg (x.reg 1) = out ∧
        Run raw d w finalWorld s r l t u x arg lifeStack out o scratch noise caller slots z profile

theorem verified {raw w finalWorld} (single : d.tx.payload.instructions = [.transfer d.action])
    (provenance : DispatchProvenance.Verified raw d w finalWorld) :
    Verified raw d w finalWorld := by
  obtain ⟨_,_,_,_,run⟩ := provenance
  refine ⟨DispatchFlags.verified,DispatchSlot.verified single,?_⟩
  intro σ s c init ctor layout r l t u frame input fee safe fields body first second
    a stack scratch privateStack lifeStack spill stale noise caller slots z profile
  obtain ⟨addr,after⟩ := DispatchGuardFrame.flags init layout safe fields
  have header := DispatchGuardFrame.body init layout safe body
  obtain ⟨out,o,x,selected,ran,delivery,steps⟩ := run s c init ctor layout r l t u
    frame input fee after.valid after.rep (by rw [addr]; exact first) (by rw [addr]; exact second)
    a stack scratch privateStack lifeStack spill stale noise caller slots z profile
  exact ⟨addr,out,o,x,trace single after header delivery selected,selected,ran,delivery,steps⟩

#print axioms selection
#print axioms trace
#print axioms verified
end Fastpq.Security.DispatchGuards
