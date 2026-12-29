import FastpqImportGot
import FastpqGuardDalekLink
import FastpqImportBinder

/-! The binder pushes a pair below the caller's SP. The two stores
commute with mapping the import segments and leave the stack reusable. -/
namespace Fastpq.Security.ImportStack
open IteratorMapping (Process Completion writable)
open IteratorProcess (CanStore store)
open ImportLink (Targets)
open ImportBinder (Ready push)
open GuardDalekLink (Mapped)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

noncomputable def image (m : Process) (slide : Nat) (rest : Completion) (binder : UInt64)
    (t : Targets) : Process :=
  ImportLink.overlay rest (ImportGot.install m slide rest binder) slide t

structure Stack (m : Process) (slide sp : Nat) : Prop where
  room : 16 ≤ sp
  aligned : sp % 16 = 0
  fits : sp < 2^64
  low : CanStore m (sp-16)
  high : CanStore m (sp-16+8)
  sep : sp ≤ slide+ScalarLink.base ∨ slide+0x101924000 ≤ sp-16

variable {m : Process} {slide sp : Nat}

theorem stackByte (a : Stack m slide sp) (rest : Completion) (binder : UInt64) (t : Targets)
    {p : Nat} (inside : sp-16 ≤ p ∧ p < sp) :
    image m slide rest binder t p = m p := by
  have sep := a.sep
  unfold ScalarLink.base at sep
  exact ImportGot.framed m slide rest binder rest t (by omega)

theorem ready (a : Stack m slide sp) (rest : Completion) (binder : UInt64) (t : Targets) :
    Ready (image m slide rest binder t) slide sp := by
  have room := a.room
  refine ⟨room,a.aligned,a.fits,?_,?_,?_⟩
  · intro i hi
    rw [stackByte a rest binder t (by omega)]
    exact a.low i hi
  · intro i hi
    rw [stackByte a rest binder t (by omega)]
    exact a.high i hi
  · have sep := a.sep
    unfold ScalarLink.base at sep
    omega

private theorem imageAt {n : Process} {p : Nat} (same : m p = n p)
    (slide : Nat) (rest : Completion) (binder : UInt64) (t : Targets) :
    image m slide rest binder t p = image n slide rest binder t p := by
  simp only [image,ImportLink.overlay,ImportLink.first,store,ImportLink.initial,
    ImportGot.install,ImportGot.protect,ImportGot.initial,same]

private theorem pushAt {n : Process} {p : Nat} (same : m p = n p) (start off ptr : Nat) :
    push m start off ptr p = push n start off ptr p := by
  simp only [push,store,same]

theorem pushed (a : Stack m slide sp) (rest : Completion) (binder : UInt64) (t : Targets)
    (off ptr : Nat) :
    push (image m slide rest binder t) (sp-16) off ptr =
      image (push m (sp-16) off ptr) slide rest binder t := by
  funext p
  by_cases inside : sp-16 ≤ p ∧ p < sp
  · have sep := a.sep
    unfold ScalarLink.base at sep
    exact (pushAt (stackByte a rest binder t inside) (sp-16) off ptr).trans
      (ImportGot.framed (push m (sp-16) off ptr) slide rest binder rest t (by omega)).symm
  · have away : p < sp-16 ∨ sp-16+16 ≤ p := by have := a.room; omega
    exact (ImportBinder.outside _ _ _ _ away).trans
      (imageAt (ImportBinder.outside (sp-16) off ptr p away) slide rest binder t).symm

theorem mapped (h : Mapped m slide) (rest : Completion) (binder : UInt64) (t : Targets) :
    Mapped (image m slide rest binder t) slide := by
  obtain ⟨⟨⟨⟨hi,hg⟩,hb⟩,hv⟩,hd⟩ := h
  apply GuardDalekLink.boundImports
  exact ⟨⟨⟨⟨ImportGot.mapped hi rest binder,
    fun p hp => (ImportGot.text m slide rest binder (GroupLink.inside hp)).trans (hg p hp)⟩,
    fun p hp => (ImportGot.text m slide rest binder (BorrowedLink.inside hp)).trans (hb p hp)⟩,
    fun p hp => (ImportGot.text m slide rest binder (GuardLink.inside hp)).trans (hv p hp)⟩,
    fun p hp => (ImportGot.text m slide rest binder (GuardDalekLink.inside hp)).trans (hd p hp)⟩

private theorem disjoint {start p : Nat} (can : CanStore m start)
    {c : IteratorMapping.Cell} (hit : m p = some c) (ro : writable c.perm = false) :
    p < start ∨ start+8 ≤ p := by
  by_cases inside : start ≤ p ∧ p < start+8
  · obtain ⟨d,found,wr,_⟩ := can (p-start) (by omega)
    rw [Nat.add_sub_of_le inside.1,hit] at found
    cases found
    simp [ro] at wr
  · omega

theorem preserved (h : Mapped m slide) (a : Stack m slide sp) (off ptr : Nat) :
    Mapped (push m (sp-16) off ptr) slide := by
  apply GuardDalekLink.preserved h
  intro p c hit ro
  have low := disjoint a.low hit ro
  have high := disjoint a.high hit ro
  exact ImportBinder.outside _ _ _ _ (by omega)

private theorem stillWritable {base : Nat} (can : CanStore m base) (start value : Nat) :
    CanStore (store m start value) base := by
  intro i hi
  obtain ⟨c,hit,wr,rd⟩ := can i hi
  rw [store,hit]
  split
  · exact ⟨_,rfl,wr,rd⟩
  · exact ⟨_,rfl,wr,rd⟩

theorem retained (a : Stack m slide sp) (off ptr : Nat) :
    Stack (push m (sp-16) off ptr) slide sp :=
  ⟨a.room,a.aligned,a.fits,stillWritable (stillWritable a.low _ _) _ _,
    stillWritable (stillWritable a.high _ _) _ _,a.sep⟩

structure Checked : Prop where
  live : ∀ {m slide sp}, Stack m slide sp → ∀ rest binder t, Ready (image m slide rest binder t) slide sp
  commute : ∀ {m slide sp}, Stack m slide sp → ∀ rest binder t off ptr,
    push (image m slide rest binder t) (sp-16) off ptr =
      image (push m (sp-16) off ptr) slide rest binder t
  code : ∀ {m slide}, Mapped m slide → ∀ rest binder t, Mapped (image m slide rest binder t) slide
  unchanged : ∀ {m slide sp}, Mapped m slide → Stack m slide sp → ∀ off ptr,
    Mapped (push m (sp-16) off ptr) slide
  reuse : ∀ {m slide sp}, Stack m slide sp → ∀ off ptr, Stack (push m (sp-16) off ptr) slide sp

theorem checked : Checked := ⟨ready,pushed,mapped,preserved,retained⟩

end Fastpq.Security.ImportStack
