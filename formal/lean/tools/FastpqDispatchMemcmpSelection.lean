import FastpqDispatchMemcmpFrame
import FastpqDispatchMemcmpImage
import FastpqDispatchMemcmpOption
import FastpqDispatchLookup

/-! Instantiate the comparison at each digest test of the selector.
The linked test has a different State layout. Construct its three
Option fields from the development projection and supply the exact
temporary Option prepared by the selector. The resulting maps are
snapshots at each comparison, not a trace of the host loader. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn hash_as_entrypoint(
namespace Fastpq.Security.DispatchMemcmpSelection
open IteratorMapping (Process readR)
open DispatchCopy (Bytes word)
open DispatchMemcmpLayout (View field argument objectTest offset)
open DispatchMemcmpImage (Free Holds Compatible supply)
open DispatchMemcmpOption (Corresponds Input)
open DispatchCompare (Rep Kind)
open DispatchOrigin (Context)
open DispatchIdentity (Replies)
open DispatchNative (Data)
open DispatchOriginLayout (Raw)
open DispatchHandoff (Words)
open DispatchCache (Layout Lookup)
open AuthenticatedExecution (Evidence)
open SourceAdmission (Hash)
noncomputable section
set_option maxHeartbeats 600000
set_option maxRecDepth 16384

def project (m : Bytes) (old state : Nat) : Bytes := fun p => m (old+(p-state-8))

theorem layout {m old c} (h : DispatchDigest.Fields m old c) {state : Nat}
    (room : state+9983 ≤ 2^64) : View (project m old state) state c := by
  have moved (i : Nat) (v : Option Hash) (a : Rep m (old+i) v) :
      Rep (project m old state) (state+8+i) v := by
    have start : state+8+i-state-8 = i := by omega
    cases v with
    | none =>
      change m (old+(state+8+i-state-8)) = 0
      rw [start]
      exact a
    | some x =>
      refine ⟨?_,Eq.trans ?_ a.2⟩
      · change m (old+(state+8+i-state-8)) = 1
        rw [start]
        exact a.1
      · apply Vector.ext
        intro j hj
        simp only [DispatchCompare.read,Vector.getElem_ofFn,project]
        congr 1
        omega
  exact DispatchMemcmpLayout.fields.mpr
    ⟨room,moved _ _ h.network,moved _ _ h.call,moved _ _ h.tx⟩

theorem input {m slide cache x p} (h : Holds m x p 33) (f : Free slide cache p 33) :
    Input m slide x p := by
  have room := h.1
  have sep := f.slot
  unfold DispatchMemcmpCall.Away at sep
  refine ⟨?_,by omega,by unfold DispatchMemcmpCall.Away; omega,
    fun _ => DispatchMemcmpImage.payload h f⟩
  obtain ⟨cell,atP,yes,e⟩ := h.2 0 (by decide)
  simp only [Nat.add_zero] at atP e
  simp only [readR,atP,Option.bind_eq_bind,Option.bind_some,yes,↓reduceIte,e]

/-- The same option test with the concrete helper stack on first use. -/
def first (m : Process) (slide cache sp : Nat) (prior : ImportBinder.Bank)
    (k : Kind) (p q : Nat) : Option Bool := do
  let a ← readR m p
  let b ← readR m q
  if a % 2 = 0 then return decide (b % 2 ≠ 0)
  if b % 2 = 0 then return true
  let (r,lr) ← DispatchMemcmpFrame.invokeFirst m slide cache sp prior k (p+1) (q+1)
  guard (lr = slide+(DispatchMemcmpLayout.hashPC k+16)+4)
  return decide (UInt32.ofNat r.x0 ≠ 0)

theorem framed {m : Process} {slide cache sp p q : Nat} {x y : Bytes}
    (image : DispatchMemcmpCall.Image m slide cache) (stack : DispatchMemcmpStub.Stack m slide sp)
    (prior : ImportBinder.Bank) (k : Kind) (a : DispatchMemcmpCall.Borrow m slide x (p+1))
    (b : DispatchMemcmpCall.Borrow m slide y (q+1))
    (left : DispatchMemcmpFrame.Clear sp (p+1)) (right : DispatchMemcmpFrame.Clear sp (q+1))
    (lazy : Bool) :
    first m slide cache sp prior k p q = DispatchMemcmpOption.test m slide cache lazy k p q := by
  have eq := DispatchMemcmpFrame.agreement image stack prior k a b left right lazy
  simp only [first,DispatchMemcmpOption.test,eq]

def Mounted (c : Context) (sp old : Nat) (mem : Bytes) (regs : Data)
    (stack : Bytes) (answers : Replies) (h : Hash) : Prop :=
  ∀ (m : Process) {slide cache state}, DispatchMemcmpBranches.Valid slide →
    DispatchMemcmpLink.Valid cache → DispatchMemcmpImage.Apart slide cache → state+9983 ≤ 2^64 →
    ∀ k : Kind,
      let p := state+offset k
      let q := sp+DispatchMemcmpLayout.slot k
      let x := project mem old state
      let y := argument sp regs stack answers k
      q+33 ≤ 2^64 → Free slide cache p 33 → Free slide cache q 33 → Compatible x p y q 33 →
      ∀ lazy, let image := DispatchMemcmpImage.place (supply m x p y q 33) slide cache
              DispatchMemcmpOption.test image slide cache lazy k p q =
                objectTest sp mem regs stack answers k ∧
              objectTest sp mem regs stack answers k = some (decide (field c k ≠ some h)) ∧
              ∀ binderSP prior, DispatchMemcmpStub.Stack image slide binderSP →
                DispatchMemcmpFrame.Clear binderSP (p+1) →
                DispatchMemcmpFrame.Clear binderSP (q+1) →
                first image slide cache binderSP prior k p q = objectTest sp mem regs stack answers k ∧
                DispatchMemcmpFrame.Reusable image slide cache binderSP prior k (p+1) (q+1)

theorem mounted {c sp old mem regs stack answers h}
    (view : DispatchDigest.Fields mem old c)
    (ok : Corresponds c sp mem regs stack answers h) :
    Mounted c sp old mem regs stack answers h := by
  intro m slide cache state v w sep room k p q x y right f g compatible lazy
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,_,ne,ca,tx⟩ := DispatchMemcmpLayout.windows
  have left : state+offset k+33 ≤ 2^64 := by cases k <;> omega
  obtain ⟨a,b⟩ := DispatchMemcmpImage.supplied m left right compatible f g
  have image := DispatchMemcmpImage.mapped (supply m x p y q 33) v w sep
  have eq := (ok k).2 image (layout view room) (input a f) (input b g) lazy
  refine ⟨eq,(ok k).1,?_⟩
  intro binderSP prior active lo hi
  refine ⟨?_,DispatchMemcmpFrame.reused image active prior k _ _⟩
  exact (framed image active prior k (DispatchMemcmpImage.payload a f)
    (DispatchMemcmpImage.payload b g) lo hi lazy).trans eq

def Selected (d : Evidence) (c : Context) (l tx : Nat) (r a stack : Words)
    (mem privateStack : Bytes) (stale : Nat) (out : Raw) : Prop :=
  let sp := l+176
  ∀ (_layout : Layout tx sp) (q : Lookup d.tx.payloadBytes tx sp) (fast : Bool),
    ∃ original y fallback path left right,
      let answers : Replies :=
        ⟨fun _ => DispatchCompare.read left (sp+133),fun _ => DispatchCompare.read right (sp+296)⟩
      DispatchGuards.call (l+608) r a stack (word mem) = some original ∧
      original.reg 0 = r 1 ∧ original.reg 1 = tx ∧
      DispatchDecision.Saved sp (DispatchNative.put original 30 (DispatchCapture.originCallPC+36)) y ∧
      DispatchCache.entry q fast = some left ∧ DispatchWarm.transaction q.second tx sp = some right ∧
      answers.entry tx = DispatchOrigin.digest d ∧ answers.tx tx = DispatchOrigin.digest d ∧
      DispatchGuards.select sp mem y privateStack answers DispatchMemcmp.compare = some path ∧
      Corresponds c sp mem y privateStack answers (DispatchOrigin.digest d) ∧
      Mounted c sp (r 1) mem y privateStack answers (DispatchOrigin.digest d) ∧
      DispatchProvenance.Chosen path sp
        (DispatchNative.put original 30 (DispatchCapture.originCallPC+36)) y stale fallback
        (DispatchOriginLayout.read mem (l+608+6452)) out

theorem selected {d : Evidence} {l tx : Nat} {r a stack scratch : Words}
    {mem privateStack : Bytes} {spill stale : Nat} {out : Raw} {x : Data} {c : Context}
    (route : DispatchGuards.Trace d l tx r a stack scratch mem privateStack spill stale out x)
    (view : DispatchDigest.Fields mem (r 1) c)
    (sel : DispatchCache.Selected d l tx r a stack mem privateStack stale out) :
    Selected d c l tx r a stack mem privateStack stale out := by
  intro frame q fast
  obtain ⟨o,_,_,_,_,_,hit,st,_⟩ := route
  obtain ⟨original,y,fallback,path,left,right,call,txreg,saved,e,t,h,k,choose,chosen⟩ :=
    sel frame q fast
  cases Option.some.inj (hit.symm.trans call)
  let answers : Replies :=
    ⟨fun _ => DispatchCompare.read left (l+176+133),fun _ => DispatchCompare.read right (l+176+296)⟩
  have ready : DispatchDigest.Fields mem (o.reg 0) c := by rw [st]; exact view
  have cmp := DispatchMemcmpOption.corresponds saved ready privateStack answers
    (DispatchOrigin.digest d) h k
  exact ⟨o,y,fallback,path,left,right,call,st,txreg,saved,e,t,h,k,
    choose _ DispatchMemcmp.contract,cmp,mounted view cmp,chosen⟩

#print axioms layout
#print axioms input
#print axioms framed
#print axioms mounted
#print axioms selected
end
end Fastpq.Security.DispatchMemcmpSelection
