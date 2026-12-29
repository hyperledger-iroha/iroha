import FastpqDispatchLifecycle
import FastpqDispatchIterator
import FastpqDispatchScope
import FastpqDispatchFee

/-! The singleton meter projection, from the input slice through the
iterator, lifecycle and policy adapter. Intervening calls preserve the
private slots used below. Model an arbitrary 12-byte origin result and
both outcomes of the lifecycle tag test. A second next on the returned
cursor bypasses capture, even with an arbitrary index return register.
TODO: derive the frame, object and call contracts and the intervening
control flow from one execution of the linked program. -/

-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
namespace Fastpq.Security.DispatchMeter
open DispatchCapture
open DispatchLifecycle (Layout Delivered Memory)
open DispatchHandoff (Words Ready Reached)
open DispatchNative (Data put store)
open AuthenticatedExecution (Evidence)
open Iroha.Isi.Asset.Numeric (W)
open NoritoProof (Bytes)
set_option maxHeartbeats 700000

/-- Install the BL return address at the call to Enumerate::next. -/
def nextRegs (a : Data) := (put a 30 (iterNextPC+8)).reg

/-- Both setup loads read the memory returned by the selector. The first
uses the result pointer and the last four bytes are addressed through SP. -/
def afterOrigin (sp : Nat) (o : Data) (scratch : Words) (resultMem : DispatchCopy.Bytes) : Data :=
  store ⟨scratch,o.slot⟩ 6460 (DispatchCopy.readLE resultMem (sp+6460) 4)

def Finished (d : Evidence) (sp p : Nat) (h : Words) (got : DispatchIterator.Cpu) : Prop :=
  ∀ (args stack slots : Words), args 0 = sp+3312 → ∃ last,
    DispatchIterator.run 35 (DispatchIterator.start args stack got.cursor) = some last ∧
    DispatchIterator.Empty args (p+16) 1 last ∧
    DispatchIterator.Matches p last (DispatchBorrow.next d.tx.payload.instructions 1) ∧
    (following sp h ⟨last.reg,slots⟩).map Prod.fst = some 24

def Metered (d : Evidence) (r : Words) (sp : Nat) (a stack h scratch : Words) (resultMem : DispatchCopy.Bytes) (x : Data) : Prop :=
  Packed sp r x ∧ ∃ saved fee reg got y o,
    exec sp h (meterOrigin ++ meterSpill) ⟨r,a⟩ = some saved ∧
    exec sp h meterFee saved = some fee ∧ DispatchFee.Saved sp h r fee ∧
    exec sp h (iterNext.take 1) fee = some reg ∧ reg.reg 0 = sp+3312 ∧
    (DispatchIterator.construct (fee.slot 752) (fee.slot 760) stack).bind
      (fun c => DispatchIterator.run 59 (DispatchIterator.start (nextRegs reg) stack c)) =
        some got ∧
    DispatchIterator.Yield (nextRegs reg) (r 4) got ∧ got.pc = iterSpillPC ∧
    DispatchIterator.Matches (r 4) got (DispatchBorrow.next d.tx.payload.instructions 0) ∧
    Finished d sp (r 4) h got ∧
    following sp h ⟨got.reg,fee.slot⟩ = some (18,y) ∧ y.slot 3352 = 0 ∧ y.slot 472 = r 4 ∧
    exec sp h (originCall.take 8) y = some o ∧ o.reg 0 = r 1 ∧ o.reg 1 = h (r 3) ∧ o.reg 2 = r 4 ∧
    o.reg 3 = 0 ∧ o.reg 4 = 1 ∧ o.reg 8 = sp+6452 ∧
    exec sp (DispatchCopy.word resultMem) (setup.take 22) (afterOrigin sp o scratch resultMem) = some x ∧
    x.slot 9360 = DispatchCopy.word resultMem (sp+6452) ∧
    x.slot 9368 = DispatchCopy.readLE resultMem (sp+6460) 4

variable {r : Words} {l t u : Nat}

/-- The meter receives the signed slice length. On this path an absent
attachment is encoded by the null representation of the custody borrow.
The ABI projection does not prescribe the representation of a present one. -/
def Input (d : Evidence) (r : Words) : Prop :=
  r 5 = d.tx.payload.instructions.length ∧ (d.tx.payload.attachments = none → r 7 = 0)

theorem arguments {raw : Bytes} {d : Evidence} (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action]) (input : Input d r) :
    r 5 = 1 ∧ r 7 = 0 := by
  obtain ⟨_,payload,_⟩ := TransferDispatch.shape signed
  exact ⟨by rw [input.1,single]; rfl,input.2 (by rw [payload]; rfl)⟩

theorem metered {d : Evidence} (single : d.tx.payload.instructions = [.transfer d.action])
    (layout : Layout r l t u) (count : r 5 = 1) (a stack h scratch : Words) (resultMem : DispatchCopy.Bytes) :
    ∃ x, Metered d r (l+608) a stack h scratch resultMem x := by
  let sp := l+608
  obtain ⟨saved,save,_⟩ := spills sp h r a
  obtain ⟨fee,read,fields⟩ := DispatchFee.capture save
  have f := fields.inputs
  obtain ⟨reg,step,ptr,_⟩ := enumerator sp h fee
  have pos := layout.positive.2.2.2
  obtain ⟨got,run,ok,matchFirst,remaining⟩ := DispatchIterator.enumerated (nextRegs reg) stack (r 4) pos
    layout.widths.2.2.2 (.transfer d.action)
  have done : Finished d sp (r 4) h got := by
    intro args localStack slots same
    obtain ⟨last,steps,e,matched⟩ := remaining args localStack (same.trans ptr.symm)
    rw [single]
    exact ⟨last,steps,e,matched,exhausted sp h ⟨last.reg,slots⟩ e.item⟩
  rw [← single] at matchFirst
  have live : got.reg 1 ≠ 0 := ok.item ▸ pos
  obtain ⟨y,next,idx,ins,tx,keep⟩ := item sp h ⟨got.reg,fee.slot⟩ live
  have index := idx.trans ok.index
  have first := ins.trans ok.item
  have k := keep r f
  obtain ⟨o,steps,state,owner,arg,n,one,buf,slots,_⟩ := origin sp h y
  have carried : Spilled sp r (afterOrigin sp o scratch resultMem).slot ∧
      (afterOrigin sp o scratch resultMem).slot 3352 = 0 ∧ (afterOrigin sp o scratch resultMem).slot 472 = r 4 := by
    unfold afterOrigin
    rw [slots]
    exact ⟨⟨k.origin,k.executor,k.state,k.signer,k.first,k.count,k.custody⟩,index,first⟩
  obtain ⟨x,call,p,lo,high⟩ := pack sp (DispatchCopy.word resultMem) r (afterOrigin sp o scratch resultMem) carried.1
    carried.2.1 carried.2.2
  refine ⟨x,p,saved,fee,reg,got,y,o,save,read,fields,step,ptr,?_,ok,ok.pc,matchFirst,done,
    next,index,first,steps,state.trans k.state,owner.trans (tx.trans fields.transaction),
    arg.trans first,n.trans index,one,buf,call,lo,high.trans
      (Nat.mod_eq_of_lt (DispatchCopy.read_lt resultMem (sp+6460) 4))⟩
  rw [f.first,f.count,count]
  exact run

/-- The caller inherits the frame pointer of its own immediate parent.
On normal return it resumes immediately after that parent's BL. -/
def link (g : Data) (l t : Nat) (wrap : Bool) : Words :=
  (put (put g 29 (if wrap then t+64 else l+592))
    30 (if wrap then thunkPC+64 else lifeDirectPC+44)).reg

theorem linked {g : Data} {h : Words} (ready : Ready r h g.reg) (wrap : Bool) :
    Ready r h (link g l t wrap) :=
  ⟨ready.absent,ready.state,ready.executor,ready.signer,ready.item⟩

/-- Recompute the BL destinations at the projected call boundaries. The
iterator and caller objects have independent test placements. -/
def Calls : Prop :=
  target iterNextPC iterNext 1 DispatchIterator.enumerateNextPC =
    some DispatchIterator.enumerateNextPC ∧
  target originCallPC originCall 8 originPC = some originPC ∧
  target setupPC setup 22 lifeEntryPC = some lifeEntryPC ∧
  target lifeDirectPC lifeDirect 10 DispatchCaller.callerPC = some DispatchCaller.callerPC ∧
  target lifeCatchPC lifeCatch 17 catchPC = some catchPC ∧
  target thunkPC thunk 15 DispatchCaller.callerPC = some DispatchCaller.callerPC

theorem calls : Calls := ⟨rfl,destinations⟩

theorem exampleLayout {d : Evidence} (single : d.tx.payload.instructions = [.transfer d.action]) :
    ∃ r l t u, Layout r l t u ∧ Input d r := by
  refine ⟨(fun i => if i = 5 then 1 else if i = 7 then 0 else 16384+256*i),
    2304,1024,1136,?_,?_,fun _ => rfl⟩
  case refine_2 => rw [single]; rfl
  constructor
  · unfold DispatchHandoff.Separate
    decide
  all_goals decide

/-- A tag representing the journal option selects the same scope in
the instruction model and in the typed lifecycle transition. -/
def ScopeRoute (tag : Nat) (wrapped : Bool) : Prop :=
  ∀ {σ : Type} (s : DispatchScope.State σ), (tag % 256 = 255 ↔ s.journal = none) →
    wrapped = s.wrapped ∧ ∀ {R P : Type} (o : DispatchScope.Origin)
      (run : DispatchScope.Callback σ R P),
      (DispatchScope.mir s o run).map (fun r => (r.state,r.result)) =
        some (DispatchScope.source s o run)

def Verified (raw : Bytes) (d : Evidence) (w finalWorld : W) : Prop :=
  DispatchScope.Verified ∧ Calls ∧ (∃ r l t u, Layout r l t u ∧ Input d r) ∧
  ∀ r l t u, Layout r l t u → Input d r →
    ∀ (a stack h scratch : Words) (resultMem : DispatchCopy.Bytes) (m : DispatchCopy.Bytes)
      (noise : Nat → Words) (tag : Nat) (caller slots : Words) (z profile : Bool),
    let wrap := decide (tag % 256 ≠ 255)
    ScopeRoute tag wrap ∧
    ∃ x g tail, Metered d r (l+608) a stack h scratch resultMem x ∧
      Delivered r l t u x m scratch noise tag g tail ∧
      Reached raw d w finalWorld r (DispatchCopy.word (Memory m l t u x wrap))
        (link g l t wrap) ((if wrap then t else l)-320) caller slots z wrap profile ∧
      DispatchResume.Connected l (if wrap then t else l)
        (if wrap then t+64 else l+592) (if wrap then thunkPC+64 else lifeDirectPC+44)
        (DispatchCopy.word (Memory m l t u x wrap)) (link g l t wrap) caller slots z tail

theorem verified {raw d w finalWorld} (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    (native : DispatchNative.Verified raw d w finalWorld) :
    Verified raw d w finalWorld := by
  refine ⟨DispatchScope.verified,calls,exampleLayout single,?_⟩
  intro r l t u layout input a stack h scratch resultMem m noise tag caller slots z profile
  obtain ⟨count,absent⟩ := arguments signed single input
  obtain ⟨x,ran⟩ := metered single layout count a stack h scratch resultMem
  obtain ⟨g,tail,steps⟩ := DispatchLifecycle.delivered layout absent ran.1 m scratch noise tag
  refine ⟨?_,x,g,tail,ran,steps,?_⟩
  · intro σ s htag
    exact ⟨DispatchScope.route htag,fun o run => DispatchScope.correspondence s o run⟩
  obtain ⟨_,_,_,_,_,_,_,_,finish,ready⟩ := steps
  let wrap := decide (tag % 256 ≠ 255)
  have handoff := DispatchHandoff.reached signed single native layout.separate
    (linked (l := l) (t := t) ready wrap) ((if wrap then t else l)-320) caller slots z wrap profile
  have low : 320 ≤ if wrap then t else l := by
    split
    · exact layout.low
    · rw [layout.frames]; unfold DispatchUnwind.l; omega
  exact ⟨handoff,DispatchResume.connected low rfl rfl handoff finish⟩

#print axioms arguments
#print axioms metered
#print axioms linked
#print axioms calls
#print axioms exampleLayout
#print axioms verified

end Fastpq.Security.DispatchMeter
