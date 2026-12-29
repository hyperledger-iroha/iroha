import FastpqIteratorFixups
import FastpqProcessPlacement

/-! The caller's two lazy pointers and the provider occupy one byte map.
The initial words come from the captured rebases. The first dispatch reads
the helper address there, resolves against the installed export trie and
writes eight bytes. Later calls through either relation read the new word.
TODO: model the dynamic loader's own instructions, concurrent publication
and library selection. This is the single-threaded selected provider. -/
namespace Fastpq.Security.IteratorPlacement
open IteratorLink (External cell helper)
open IteratorMapping (Process Cell resolver Valid)
open IteratorProcess (CanStore word store)
open IteratorRoute (address)
open Native.Abi (Relation)
open Link.NativeLoading (placement)
open DecoderRefinement (writeLE)
open IteratorFixups (File Imports Installed)
set_option maxHeartbeats 900000
set_option maxRecDepth 12288

/-- Interpret the caller's DATA segment and its lazy pointer section.
Require equal relative VM and disk offsets and a writable, non-executable
mapping. The indirect index supplies the slot within that ptrBase. -/
def permission (x : External) : Option Nat := do
  let d ← Link.RelocationBytes.record IteratorLink.imageRows 976 72
  let t ← Link.RelocationBytes.record IteratorLink.imageRows 1048 80
  let off := fun bs i w => Link.RelocationBytes.field bs i w
  let start := off d 24 8
  let size := off d 32 8
  let ptrBase := off t 32 8
  let length := off t 40 8
  guard (off d 40 8 = start ∧ off d 48 8 = size ∧ start ≤ ptrBase ∧
    ptrBase + length ≤ start + size ∧ start + size ≤ 0x520000 ∧
    off t 48 4 = ptrBase ∧ off t 64 4 % 256 = 7 ∧ off t 68 4 = 1849 ∧
    cell x = ptrBase + 8 * IteratorLink.slot x ∧ cell x + 8 ≤ ptrBase + length)
  return off d 60 4

theorem segment (x : External) : permission x = some 3 ∧ cell x+8 ≤ 0x520000 := by
  cases x <;> decide +kernel

def slot (s : UInt64) (x : External) := cell x + s.toNat

def initial (s : UInt64) (x : External) (i : Nat) : Option Cell := do
  let perm ← permission x
  let target ← IteratorLink.rebase s.toNat (cell x)
  let value ← (writeLE 8 target)[i]?
  return ⟨value,perm,some (cell x+i)⟩

def cold (s : UInt64) (m : Process) : Process := fun p =>
  if slot s .next ≤ p ∧ p < slot s .next + 8 then initial s .next (p-slot s .next)
  else if slot s .deref ≤ p ∧ p < slot s .deref + 8 then initial s .deref (p-slot s .deref)
  else m p

variable {s : UInt64} {m orig prior : Process} {b : Nat} {data : File} {links : Imports}

private theorem takeYes {p : Prop} [Decidable p] {α : Type} {x y : α} (h : p) :
    (if p then x else y) = x := by simp [h]

private theorem takeNo {p : Prop} [Decidable p] {α : Type} {x y : α} (h : ¬p) :
    (if p then x else y) = y := by simp [h]

private theorem at_cell (s : UInt64) (m : Process) (x : External) (i : Nat) (hi : i < 8) :
    cold s m (slot s x+i) = initial s x i := by
  have split : slot s .deref + 8 ≤ slot s .next := by
    simp only [slot,cell,IteratorLink.slot]
    omega
  cases x
  · rw [cold,takeYes (by omega),Nat.add_sub_cancel_left]
  · rw [cold,takeNo (by omega),takeYes (by omega),Nat.add_sub_cancel_left]

private theorem first (s : UInt64) (m : Process) (x : External) (i : Nat)
    {z : UInt8} (hit : (writeLE 8 (helper x+s.toNat))[i]? = some z) :
    cold s m (slot s x+i) = some ⟨z,3,some (cell x+i)⟩ := by
  have small := (List.getElem?_eq_some_iff.mp hit).choose
  rw [at_cell _ _ _ _ small,initial,(segment x).1,IteratorLink.initial]
  simp only [bind,Option.bind_some,hit]
  rfl

theorem rebased (hs : placement s) (m : Process) (x : External) :
    word (cold s m) (slot s x) = some (helper x+s.toNat) := by
  apply (HeapWrite.word_iff ..).mpr
  have limit := (IteratorLink.addresses x s hs).2.2.2
  refine ⟨by omega,?_⟩
  intro i z hit
  rw [IteratorProcess.byte,first s m x i hit]
  simp [IteratorMapping.readable]

/-- Compare the abstract pointer memory at every aligned address. -/
def pointers (m : Process) : IteratorLink.Pointers := fun p =>
  if p%8 = 0 then (word m p).map UInt64.ofNat else none

theorem publish {a : Nat} (align : a%8 = 0) (perm : CanStore m a) (target : UInt64) :
    pointers (store m a target.toNat) = IteratorLink.write (pointers m) a target := by
  funext p
  by_cases eq : p = a
  · subst p
    simp [IteratorLink.write,pointers,align,IteratorProcess.stored perm target.toNat_lt]
  rw [IteratorLink.write,takeNo eq,pointers,pointers]
  by_cases hp : p%8 = 0
  · rw [IteratorProcess.untouched (m := m)]
    intro i hi
    simp [store,show ¬(a ≤ p+i ∧ p+i < a+8) by omega]
  · simp [hp]

structure Slots (s : UInt64) (orig m : Process) : Prop where
  writable : ∀ x, CanStore m (slot s x)
  outside : ∀ p, (∀ x, p < slot s x ∨ slot s x+8 ≤ p) → m p = orig p

theorem slots (s : UInt64) (orig : Process) : Slots s orig (cold s orig) := by
  constructor
  · intro x i hi
    have small : i < (writeLE 8 (helper x+s.toNat)).length := hi
    exact ⟨_, first s orig x i (List.getElem?_eq_getElem small),by simp [IteratorMapping.writable],by simp [IteratorMapping.readable]⟩
  · intro p h
    rw [cold,takeNo (by have := h .next; omega),takeNo (by have := h .deref; omega)]

theorem Slots.update (ok : Slots s orig m) (x : External) (n : Nat) :
    Slots s orig (store m (slot s x) n) := by
  constructor
  · intro y i hi
    obtain ⟨c,hit,w,r⟩ := ok.writable y i hi
    unfold store
    split <;> rw [hit] <;> exact ⟨_,rfl,w,r⟩
  · intro p h
    rw [store,takeNo (by have := h x; omega),ok.outside p h]

def request (r : Relation) (x : External) (s : UInt64) (m : Process) :
    Option (Nat × String × UInt64) := do
  let (loc,ret) ← IteratorLink.indirect r x s
  let a ← word m loc
  let (target,dst,sym) ← IteratorLink.request s.toNat a
  guard (target = 0x3be3a4+(s.toNat : Int) ∧ dst = loc)
  let got ← IteratorLink.binder s.toNat (0x3be3a4+s.toNat)
  guard (got = 0x513aa8+s.toNat)
  return (dst,sym,ret)

theorem request_eq (hs : placement s) (r : Relation) (x : External)
    (helperRead : word m (slot s x) = some (helper x+s.toNat)) :
    request r x s m = some (slot s x,IteratorLink.name x,IteratorLink.lr r x s) := by
  rw [slot] at helperRead
  simp only [request,IteratorLink.pointer r x s hs,bind,Option.bind_some,helperRead,
    IteratorLink.requested,IteratorLink.binder_eq _ hs.1,guard,slot,↓reduceIte,and_self]
  rfl

def bindCell (r : Relation) (x : External) (s : UInt64) (b : Nat) (m : Process) :
    Option (Process × UInt64 × UInt64) := do
  let (dst,sym,ret) ← request r x s m
  let target ← resolver m b sym
  return (store m dst target.toNat,target,ret)

variable {u : IteratorAdmission.Input} {t : IteratorAdmission.Prepared}

theorem preserved (atBase : ProcessPlacement.Placed u t b) (ok : Slots u.slide orig m)
    (p : Nat) (lo : b ≤ p) (hi : p < b+65536) : m p = orig p := by
  apply ok.outside
  intro x
  have away := atBase.caller
  have size := (segment x).2
  unfold ReturnBytes.Apart at away
  unfold slot
  omega

theorem mapped (atBase : ProcessPlacement.Placed u t b)
    (image : Installed data prior b links orig) (ok : Slots u.slide orig m) :
    IteratorRoute.Linked u.slide b (resolver m b) ∧
    ∀ i, i < 72 → IteratorMapping.fetch m (IteratorFlat.pc b i) = IteratorImage.code[i]? := by
  have same : MappedSelection.Changes b (IteratorMapping.load (IteratorFixups.raw data) prior b) m :=
    fun p c lo hi hit prot => (preserved atBase ok p lo hi).trans (image.changes p c lo hi hit prot)
  rw [MappedSelection.resolved atBase.image same]
  have a := atBase.image.aligned
  have r := atBase.image.room
  exact ⟨IteratorExports.linked u.mapped (by omega) (by omega),
    MappedSelection.fetched atBase.image same⟩

def Warm (s : UInt64) (b : Nat) (m : Process) (x : External) :=
  ∀ r : Relation, IteratorLink.bound r x s (pointers m) =
    some (address b x,IteratorLink.lr r x s) ∧
    ∀ d, IteratorRoute.cached r x s b (pointers m) d =
      some (IteratorMachine.execute (IteratorRoute.index x) d)

theorem warm (hs : IteratorRoute.Linked s b (resolver m b)) (x : External)
    (read : word m (slot s x) = some (address b x).toNat) : Warm s b m x := by
  intro r
  have aligned : slot s x % 8 = 0 := (IteratorLink.addresses x s hs.caller).1
  have hit : pointers m (cell x+s.toNat) = some (address b x) := by
    change pointers m (slot s x) = _
    simp [pointers,aligned,read]
  have done : IteratorLink.bound r x s (pointers m) =
      some (address b x,IteratorLink.lr r x s) := by
    simp only [IteratorLink.bound,IteratorLink.pointer r x s hs.caller,bind,Option.bind_some,hit]
    rfl
  refine ⟨done,?_⟩
  intro d
  simp only [IteratorRoute.cached,done,bind,Option.bind_some]
  exact IteratorRoute.execute_at x d hs

structure Published (s : UInt64) (b : Nat) (r : Relation) (x : External)
    (orig m next : Process) : Prop where
  write : IteratorFixups.MayWrite m (slot s x) (address b x).toNat
  actual : bindCell r x s b m = some (next,address b x,IteratorLink.lr r x s)
  agrees : IteratorLink.resolveOnce r x s (resolver m b) (pointers m) =
    some (pointers next,address b x,IteratorLink.lr r x s)
  slots : Slots s orig next
  read : word next (slot s x) = some (address b x).toNat
  other : ∀ y, y ≠ x → word next (slot s y) = word m (slot s y)

theorem installed (hs : IteratorRoute.Linked s b (resolver m b)) (r : Relation) (x : External)
    (ok : Slots s orig m) (read : word m (slot s x) = some (helper x+s.toNat)) :
    ∃ next, Published s b r x orig m next := by
  have align : IteratorFlat.safe (slot s x) :=
    ⟨(IteratorLink.addresses x s hs.caller).1,(IteratorLink.addresses x s hs.caller).2.1⟩
  have perm := ok.writable x
  have found : resolver m b (IteratorLink.name x) = some (address b x) := by
    rw [(IteratorRoute.identity x).1,hs.resolves]
  refine ⟨store m (slot s x) (address b x).toNat,
    ⟨align,UInt64.toNat_lt _,perm⟩,?_,?_,ok.update _ _,
    IteratorProcess.stored perm (UInt64.toNat_lt _),?_⟩
  · simp only [bindCell,request_eq hs.caller r x read,bind,Option.bind_some,found]
    rfl
  · rw [publish align.1 perm]
    simp only [IteratorLink.resolveOnce,IteratorLink.ask_eq r x s hs.caller,
      bind,Option.bind_some,found]
    rfl
  · intro y diff
    apply IteratorProcess.untouched
    intro i hi
    have apart : slot s x + 8 ≤ slot s y ∨ slot s y + 8 ≤ slot s x := by
      cases x <;> cases y <;> first | contradiction | simp only [slot,cell,IteratorLink.slot]; omega
    rw [store,takeNo (by omega)]

/-- Both relations may initiate either binding. Every later invocation
uses the published target, preserving each caller's own link register. -/
def Pair (s : UInt64) (b : Nat) (orig : Process) :=
  ∀ (r q : Relation) (x y : External), y ≠ x →
    ∃ mid last,
      Published s b r x orig (cold s orig) mid ∧ Published s b q y orig mid last ∧
      (∀ z, Warm s b last z) ∧
      (∀ p, b ≤ p → p < b+65536 → last p = orig p) ∧
      resolver last b = IteratorExports.resolver b ∧
      (∀ i, i < 72 → IteratorMapping.fetch last (IteratorFlat.pc b i) = IteratorImage.code[i]?)

theorem pair (atBase : ProcessPlacement.Placed u t b)
    (image : Installed data prior b links orig) : Pair u.slide b orig := by
  intro r q x y diff
  have init := slots u.slide orig
  obtain ⟨mid,one⟩ := installed (mapped atBase image init).1 r x init (rebased u.mapped _ _)
  obtain ⟨last,two⟩ := installed (mapped atBase image one.slots).1 q y one.slots
    ((one.other y diff).trans (rebased u.mapped _ _))
  obtain ⟨linked,fetch⟩ := mapped atBase image two.slots
  have same := preserved atBase two.slots
  have keep : MappedSelection.Changes b (IteratorMapping.load (IteratorFixups.raw data) prior b) last :=
    fun p c lo hi hit prot => (same p lo hi).trans (image.changes p c lo hi hit prot)
  refine ⟨mid,last,one,two,?_,same,MappedSelection.resolved atBase.image keep,fetch⟩
  intro z
  have both : z = x ∨ z = y := by
    cases x <;> cases y <;> cases z <;> first | contradiction | exact Or.inl rfl | exact Or.inr rfl
  rcases both with rfl|rfl
  · exact warm linked _ ((two.other _ (Ne.symm diff)).trans one.read)
  · exact warm linked _ two.read

/-- The existing bounded search supplies separation from the caller. No
initial pointer store or external resolver hypothesis is required. -/
theorem selected (shape : ProcessPlacement.Geometry u t)
    (ok : IteratorFixups.accepts data = true) (prior : Process) (links : Imports) :
    let b := ProcessPlacement.base (ProcessPlacement.pick u t 0)
    ∃ m, Installed data prior b links m ∧ Pair u.slide b m := by
  have atBase := (ProcessPlacement.selected shape 0 (by decide)).2.2
  obtain ⟨orig,image⟩ := IteratorFixups.initialized ok atBase.image prior links
  exact ⟨orig,image,pair atBase image⟩

end Fastpq.Security.IteratorPlacement
