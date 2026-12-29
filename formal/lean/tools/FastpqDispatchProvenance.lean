import FastpqDispatchDecision
import FastpqDispatchSelect
import FastpqDispatchJournal

/-! Follow the origin from the fee owner through selection, the two setup
loads and the lifecycle getter. Both reads of the journal observe the same
represented state. The lifecycle tag comes from the second getter, even
when a seal alone enables selection. Private helper frames have separate
storage. TODO: derive their separation, helper predicate results and the
callback frame contract from a loaded execution. -/

-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
namespace Fastpq.Security.DispatchProvenance
open DispatchDecision DispatchOriginLayout DispatchOriginWords
open DispatchOrigin (Context Input)
open DispatchScope (Origin State)
open DispatchNative (Data put)
open DispatchCopy (Bytes word)
open DispatchJournal (Valid Represents journal world loaded)
open DispatchHandoff (Words)
open AuthenticatedExecution (Evidence)
open Iroha.Isi.Asset.Numeric (W)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

def Chosen (path : Route) (sp : Nat) (m y : Data) (stale : Nat) (fallback prior out : Raw) : Prop :=
  match path with
  | .fallback => copyOut originFallbackPC originFallback (place y fallback) = some (m.reg 8,out)
  | .rejected => copyOut originRejectedPC originRejected (place y fallback) = some (m.reg 8,out)
  | .narrow => ∃ x0 d, DispatchSelect.narrow (y.slot 72) stale = some x0 ∧
      pass sp (place y fallback) x0 = some d ∧ d.reg 0 = x0 ∧ d.reg 1 = sp+384 ∧
      d.reg 8 = m.reg 8 ∧ DispatchSelect.choose (d.reg 0) (argument sp d) prior = some out

theorem paths (c : Context) (x : Input) (path : Route) {fallback : Raw}
    (fit : Fits fallback) (repr : Rep fallback (DispatchOrigin.derived c.journal))
    (width : x.index < 2^64) (stale : Nat) (prior : Raw) :
    ∃ out, Fits out ∧ Rep out (expected c x path) ∧
      ∀ sp m y, Saved sp m y → m.reg 3 = x.index → Chosen path sp m y stale fallback prior out := by
  cases path with
  | fallback => exact ⟨_,fit,repr,fun _ _ _ keep _ => (copies keep fit).1⟩
  | rejected => exact ⟨_,fit,repr,fun _ _ _ keep _ => (copies keep fit).2⟩
  | narrow =>
    obtain ⟨x0,out,conv,_,run,ok,field⟩ := DispatchSelect.select repr fit x.index stale prior width
    refine ⟨out,ok,field,?_⟩
    intro sp m y keep idx
    obtain ⟨d,call,reg,ptr,buf,arg⟩ := passed keep fit x0
    exact ⟨x0,d,by rw [keep.index,idx,conv],call,reg,ptr,buf,by rw [reg,arg,run]⟩

variable {σ : Type}

/-- Separate each of the meter's 12-byte writes from the world pointer
and the entire journal prefix read by the two getter calls. -/
def Apart (state j p : Nat) : Prop :=
  (p+12 ≤ state+0x2168 ∨ state+0x2170 ≤ p) ∧ (p+12 ≤ j ∨ j+348 ≤ p)

theorem kept {m : Bytes} {state p : Nat} {s : State σ} (ok : Valid m state)
    (rep : Represents m (journal m state) s) (outside : Apart state (journal m state) p)
    (out : Raw) :
    journal (write m p out) state = journal m state ∧ Valid (write m p out) state ∧
    Represents (write m p out) (journal (write m p out) state) s := by
  obtain ⟨ptr,blk⟩ := outside
  have w : world (write m p out) state = world m state :=
    word_write_other m p out _ (by omega)
  have j : journal (write m p out) state = journal m state := by unfold journal; rw [w]
  refine ⟨j,?_,?_⟩
  · unfold Valid
    rw [w,j]
    exact ok
  · unfold Represents
    rw [j,word_write_other m p out _ (by omega),read_write_other m p out _ (by omega)]
    exact rep

theorem getter (m stack : Bytes) (state dst : Nat) (s : State σ)
    (rep : Represents m (journal m state) s) :
    ∃ v, DispatchJournal.get m stack (journal m state) dst = some v ∧
      Opt (read v dst) s.origin := by
  refine ⟨_,DispatchJournal.get_ok m stack _ dst (by unfold journal; omega),?_⟩
  cases h : s.journal with
  | none =>
    have absent := rep.1.mpr h
    rw [show s.origin = none by simp [State.origin,h]]
    change (read _ dst).tag = 255
    rw [tag_read,loaded]
    simp only [absent,↓reduceIte]
    simp
  | some old =>
    have live : word m (journal m state) ≠ 2 := fun eq => by rw [rep.1.mp eq] at h; cases h
    have prev : s.origin = some old.origin := by simp [State.origin,h]
    simp only [prev,loaded,live,↓reduceIte,read_write (fits_read _ _)]
    exact rep.2 _ prev

def context (s : State σ) (c : Context) := {c with journal := s.origin, sealed := s.sealed}
def item (d : Evidence) (base : Nat) : Input :=
  ⟨.instructions base d.tx.payload.instructions.length,base,0,true,DispatchOrigin.digest d⟩

/-- The selector allocates 432 bytes below the meter and its derived
helper another 64 bytes. The BL at slot eight returns at byte 36. -/
def Returned (d : Evidence) (s : State σ) (c : Context) (l state tx base : Nat)
    (m stack : Bytes) (spill stale : Nat) (out : Raw) (o : Origin) : Prop :=
  let sp := l+176
  let x := item d base
  let ctx := context s c
  let buf := l+608+6452
  Fits out ∧ Rep out o ∧ (∀ other, Rep out other ↔ other = o) ∧
  DispatchOrigin.origin ctx x = some o ∧ (o = .directNetworkInstruction 0 ↔ DispatchOrigin.Current ctx d) ∧
  ∃ v fallback path,
    DispatchSelect.getterArgs (l+112) state (sp+108) (word m) =
      some (getterPC,journal m state,l+112+36,sp+108) ∧
    DispatchJournal.get m stack (journal m state) (l+112+36) = some v ∧
    Opt (read v (l+112+36)) s.origin ∧
    DispatchSelect.derive (read v (l+112+36)) (read stack (sp+108)) spill = some fallback ∧
    route ctx x = some path ∧
    ∀ call : Data, call.reg 0 = state → call.reg 1 = tx → call.reg 2 = base →
      call.reg 3 = 0 → call.reg 4 = 1 → call.reg 8 = buf →
      let a := put call 30 (DispatchCapture.originCallPC+36)
      DispatchOrigin.input d base call.reg = x ∧
      ∃ y z, enter sp a = some y ∧ Saved sp a y ∧
        Chosen path sp a y stale fallback (read m buf) out ∧
        leave sp (place y fallback) = some (l+608,z) ∧
        z.reg 29 = call.reg 29 ∧ z.reg 30 = DispatchCapture.originCallPC+36 ∧
        z.reg 28 = call.reg 28 ∧ z.reg 27 = call.reg 27

theorem returned {d : Evidence} (single : d.tx.payload.instructions = [.transfer d.action])
    (s : State σ) (c : Context) (l state tx base : Nat) (m stack : Bytes) (spill stale : Nat)
    (ok : Valid m state) (rep : Represents m (journal m state) s) :
    ∃ out o, Returned d s c l state tx base m stack spill stale out o := by
  let ctx := context s c
  let x := item d base
  obtain ⟨v,got,valid⟩ := getter m stack state (l+112+36) s rep
  obtain ⟨fallback,made,fit,field⟩ :=
    DispatchSelect.derived valid (fits_read _ _) (read stack (l+176+108)) spill
  obtain ⟨path,routeOK,mir⟩ := agreement ctx x
  obtain ⟨out,room,repr,run⟩ :=
    paths ctx x path fit field (by change 0 < 2^64; decide) stale (read m (l+608+6452))
  refine ⟨out,_,room,repr,fun other => ⟨fun h => unique h repr,fun e => e.symm ▸ repr⟩,mir,?_,
    v,fallback,path,DispatchSelect.getterCall _ _ _ _ ok.1 ok.2.1,got,valid,made,routeOK,?_⟩
  · let regs := fun i : Nat => if i = 2 then base else if i = 4 then 1 else 0
    have yes := ((DispatchOrigin.classified (o := regs) (base := base) single rfl rfl rfl).2 ctx).1
    change DispatchOrigin.origin ctx x = some (.directNetworkInstruction 0) ↔ _ at yes
    rw [mir,Option.some.injEq] at yes
    exact yes
  · intro call _ _ addr idx body _
    obtain ⟨y,start,keep⟩ := saved (l+176) (put call 30 (DispatchCapture.originCallPC+36))
    obtain ⟨z,done,fp,lr,x28,x27⟩ := restored keep fallback
    exact ⟨by simp [DispatchOrigin.input,item,addr,idx,body],y,z,start,keep,run _ _ _ keep idx,
      done,fp,lr,x28,x27⟩

private theorem entry_state (l : Nat) (m y : Data)
    (h : DispatchCapture.enter (l+608) DispatchCapture.lifeEntry m = some (l,y)) :
    y.reg 0 = m.reg 0 := by
  have ok : 608 ≤ l+608 := by omega
  have base : l+608-32-576 = l := by omega
  have fp : l+608-32+16 = l+592 := by omega
  unfold DispatchCapture.enter DispatchCapture.lifeEntry at h
  simp only [guard,ok,↓reduceIte,pure_bind,base,fp] at h
  let a := DispatchNative.save (DispatchNative.store (DispatchNative.store m 576 (m.reg 28))
    584 (m.reg 27)) 592
  let z := (DispatchCapture.exec l m.slot (DispatchCapture.lifeEntry.drop 4)
    (put a 29 (l+592))).getD a
  have h' : some (l,z) = some (l,y) := h
  exact (Prod.mk.inj (Option.some.inj h')).2 ▸ (show z.reg 0 = m.reg 0 from rfl)

def Observed (s : State σ) (l : Nat) (x : Data) (m stack v : Bytes) (out : Raw) (o : Origin) : Prop :=
  ∃ y, DispatchCapture.enter (l+608) DispatchCapture.lifeEntry (DispatchLifecycle.entry l x) = some (l,y) ∧
    y.slot 72 = x.reg 0 ∧ y.slot 80 = x.reg 1 ∧ read m (y.slot 80) = out ∧
    DispatchJournal.Fetched l y m stack s v ∧
    ∀ previous, s.origin = some previous →
      ∃ n frame, DispatchJournal.install l y m v = some (n,frame) ∧
        DispatchJournal.Updated m n (x.reg 0) s out o ∧ read frame (l+528) = out ∧
        read frame (l+144) = read v (l+156) ∧
        ∀ (post t : Bytes) (after : State σ), Valid post (x.reg 0) →
          Represents post (journal post (x.reg 0)) after →
          read t (l+144) = read frame (l+144) →
            ∃ z, DispatchJournal.restore l y post t = some z ∧
              DispatchJournal.Updated post z (x.reg 0) after (read v (l+156)) previous

/-- The tag used to select the lifecycle branch is fixed before the
caller projection runs. Its getter depends on X0 alone. -/
def source (state : Nat) : Data := ⟨fun _ => state,fun _ => state⟩

theorem observed {s : State σ} {l state : Nat} {x : Data} {m stack v : Bytes} {out : Raw} {o : Origin}
    (same : x.reg 0 = state) (ok : Valid m state) (rep : Represents m (journal m state) s)
    (got : DispatchJournal.Fetched l (source state) m stack s v)
    (arg : read m (x.reg 1) = out) (field : Rep out o) : Observed s l x m stack v out o := by
  obtain ⟨y,started,fp,_,st,ptr,_⟩ := DispatchCapture.lifecycle l (DispatchLifecycle.entry l x)
  change y.slot 72 = x.reg 0 at st
  change y.slot 80 = x.reg 1 at ptr
  have reg : y.reg 0 = x.reg 0 := entry_state l (DispatchLifecycle.entry l x) y started
  have raw : read m (y.slot 80) = out := by rw [ptr,arg]
  obtain ⟨w,fetch,wrap⟩ := DispatchJournal.verified.2 l y m stack s (reg.trans st.symm) fp
    (by rw [st,same]; exact ok) (by rw [st,same]; exact rep)
  have eq : DispatchJournal.fetch l y m stack = DispatchJournal.fetch l (source state) m stack := by
    unfold DispatchJournal.fetch
    rw [reg,same]
    rfl
  have tagged := fetch.1
  rw [eq,got.1] at tagged
  have vw := (Prod.mk.inj (Option.some.inj tagged)).1
  subst w
  refine ⟨y,started,st,ptr,raw,fetch,?_⟩
  intro previous present
  have done := wrap previous o present (by rw [raw]; exact field)
  rw [st,raw] at done
  exact done

theorem reloaded {d : Evidence} {r a stack h scratch : Words} {sp : Nat} {x : Data}
    {m : Bytes} {out : Raw} (fit : Fits out)
    (ran : DispatchMeter.Metered d r sp a stack h scratch (write m (sp+6452) out) x) :
    unpack (x.slot 9360) (x.slot 9368) = out ∧
    read (write (write m (sp+6452) out) (sp+9360) out) (x.reg 1) = out := by
  have ptr := ran.1.origin
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,lo,hi⟩ := ran
  refine ⟨?_,by rw [ptr,read_write fit]⟩
  change x.slot 9368 = DispatchCopy.readLE (write m (sp+6452) out) (sp+6452+8) 4 at hi
  rw [lo,hi,word_write fit,last_write fit,unpack_low fit]


open DispatchLifecycle (Memory)
open DispatchMeter (link)
open DispatchCapture (lifeDirectPC thunkPC)

/-- The same tag and the same lifecycle input are used in the getter,
the callback route, the policy handoff and the normal resumption. -/
def Run (raw : NoritoProof.Bytes) (d : Evidence) (w finalWorld : W)
    (s : State σ) (r : Words) (l t u : Nat) (x : Data) (m stack : Bytes) (out : Raw) (o : Origin)
    (scratch : Words) (noise : Nat → Words) (caller slots : Words) (z profile : Bool) : Prop :=
  ∃ v : Bytes, ∃ g tail,
    let tag := (v (l+156) : UInt8).toNat
    let wrap := decide (tag % 256 ≠ 255)
    Observed s l x m stack v out o ∧
    wrap = s.wrapped ∧
    (∀ {R P : Type} (run : DispatchScope.Callback σ R P),
      (DispatchScope.mir s o run).map (fun r => (r.state,r.result)) =
        some (DispatchScope.source s o run)) ∧
    DispatchLifecycle.Delivered r l t u x m scratch noise tag g tail ∧
    DispatchHandoff.Reached raw d w finalWorld r (word (Memory m l t u x wrap))
      (link g l t wrap) ((if wrap then t else l)-320) caller slots z wrap profile ∧
    DispatchResume.Connected l (if wrap then t else l)
      (if wrap then t+64 else l+592) (if wrap then thunkPC+64 else lifeDirectPC+44)
      (word (Memory m l t u x wrap)) (link g l t wrap) caller slots z tail

def Policy : Prop :=
  ∀ (i : UInt32) (p : DispatchScope.Policy) (prior : Raw), Fits prior →
    makePolicy 0 i.toNat (policy p) prior = some none ∧
    ∃ a, makePolicy 1 i.toNat (policy p) prior = some (some a) ∧ Fits a ∧
      Rep a (.invocationPolicy i p)

def Verified (raw : NoritoProof.Bytes) (d : Evidence) (w finalWorld : W) : Prop :=
  DispatchSelect.Verified ∧ DispatchJournal.Verified ∧ DispatchDecision.Edges ∧ Policy ∧
  ∀ {σ : Type} (s : State σ) (c : Context) init ctor, DispatchConstructor.Layout ctor →
    ∀ r l t u, DispatchLifecycle.Layout r l t u → DispatchMeter.Input d r →
    r 3 = ctor.reg 8 →
    let m := (DispatchConstructor.returned init ctor).mem
    Valid m (r 1) → Represents m (journal m (r 1)) s →
    Apart (r 1) (journal m (r 1)) (l+608+6452) →
    Apart (r 1) (journal m (r 1)) (l+608+9360) →
    ∀ (a stack scratch : Words) (privateStack lifeStack : Bytes) (spill stale : Nat)
      (noise : Nat → Words) (caller slots : Words) (z profile : Bool),
      ∃ out o x,
        let result := write m (l+608+6452) out
        let arg := write result (l+608+9360) out
        Returned d s c l (r 1) (ctor.reg 0) (r 4) m privateStack spill stale out o ∧
        DispatchMeter.Metered d r (l+608) a stack (word m) scratch result x ∧
        DispatchOrigin.Delivered raw d r (l+608) a stack (word m) scratch result x (ctor.reg 0) ∧
        unpack (x.slot 9360) (x.slot 9368) = out ∧ read arg (x.reg 1) = out ∧
        Run raw d w finalWorld s r l t u x arg lifeStack out o scratch noise caller slots z profile

theorem verified {raw d w finalWorld} (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    (native : DispatchNative.Verified raw d w finalWorld) :
    Verified raw d w finalWorld := by
  refine ⟨DispatchSelect.verified,DispatchJournal.verified,edges,fun i p _ => policyFields_ok i p,?_⟩
  intro σ s c init ctor layout r l t u frame input fee m ok rep first second
    a stack scratch privateStack lifeStack spill stale noise caller slots z profile
  obtain ⟨out,o,selected⟩ := returned single s c l (r 1) (ctor.reg 0) (r 4)
    m privateStack spill stale ok rep
  let result := write m (l+608+6452) out
  let arg := write result (l+608+9360) out
  obtain ⟨j,valid,repr⟩ := kept ok rep first out
  rw [← j] at second
  obtain ⟨_,good,model⟩ := kept valid repr second out
  obtain ⟨v,got⟩ := DispatchJournal.fetched l (source (r 1)) arg lifeStack s rfl good model
  let tag := (v (l+156)).toNat
  obtain ⟨_,_,_,meter⟩ := DispatchMeter.verified signed single native
  obtain ⟨scope,x,g,tail,ran,steps,reach,connected⟩ :=
    meter r l t u frame input a stack (word m) scratch result arg noise tag caller slots z profile
  obtain ⟨wrap,typed⟩ := scope s got.2.2.1
  obtain ⟨slotsOK,readOK⟩ := reloaded selected.1 ran
  have delivery := DispatchOrigin.delivered signed single ran
  obtain ⟨_,_,_,_,owner,_⟩ := DispatchConstructor.verified init ctor layout
  have same : word m (r 3) = ctor.reg 0 := by rw [fee]; exact owner
  rw [same] at delivery
  exact ⟨out,o,x,selected,ran,delivery,slotsOK,readOK,v,g,tail,
    observed ran.1.state good model got readOK selected.2.1,wrap,typed o,steps,reach,connected⟩

#print axioms paths
#print axioms kept
#print axioms getter
#print axioms returned
#print axioms observed
#print axioms reloaded
#print axioms verified

end Fastpq.Security.DispatchProvenance
