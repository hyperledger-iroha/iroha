import Sumeragi.WitnessBase
import Sumeragi.CompiledAgreement
import Sumeragi.CompiledValidateHeight

/-! A closed instance of every hypothesis of `CompiledAgreement.agreement`.
Two receipts at height two come from two independently formed CommitQCs:
view zero at node 0 and view one at node 2. Each has its own install site,
worker trace (the second retries a refused append), local queue, input turns,
configuration decoder and receiving Core window. Every ready configuration
carries native layout and chain parameters that pass the compiled height
validator `CompiledValidateHeight.valid`, which both receipts use. -/
namespace Sumeragi.CompiledAgreementWitness

open WitnessBase VoteAuthentication CertifiedApply CommitInstall FeedbackAgreement
open CommitApply (Trace Input Reply)

def backoff : DriverPersistence.Backoff := ⟨2,8⟩
def never : Nat → Bool := fun _ => false

/-- Prepare, durable append, then the publication poll. -/
theorem trace0 : Trace backoff 1 (head avail0.item) .appended {busy := true}
    [.checked (head avail0.item),.durable (head avail0.item)] :=
  ((((((Trace.initial []).step (.poll 0 never false)).step (.done 0 (.prepared (some value.result)))).step
    (.poll 0 never true)).step (.done 0 (.appended true none))).step (.poll 0 never true))

/-- The first append is refused with backoff; the retry at its due time is durable. -/
theorem trace1 : Trace backoff 1 (head avail1.item) .appended {busy := true}
    [.checked (head avail1.item),.durable (head avail1.item)] :=
  ((((((((Trace.initial []).step (.poll 0 never false)).step (.done 0 (.prepared (some value.result)))).step
    (.poll 0 never true)).step (.done 5 (.appended false (some ⟨3,none⟩)))).step (.poll 7 never true)).step
    (.done 8 (.appended true none))).step (.poll 9 never true))

noncomputable def step0 : Step history domain :=
  ⟨formation0,site0,avail0,backoff,1,.appended,{busy := true},
    [.checked (head avail0.item),.durable (head avail0.item)],trace0,.done 0 (.published 11)⟩
noncomputable def step1 : Step history domain :=
  ⟨formation1,site1,avail1,backoff,1,.appended,{busy := true},
    [.checked (head avail1.item),.durable (head avail1.item)],trace1,.done 10 (.published 12)⟩

def raw0 : CommitApply.Event := .blockApplied 2 value.blockHash 501 11
def raw1 : CommitApply.Event := .blockApplied 2 value.blockHash 501 12

theorem emitted0 : step0.result.event = some raw0 := rfl
theorem emitted1 : step1.result.event = some raw1 := rfl

open DriverFeedback (Item Turn Queue Dispatch)
open AppliedNotice (Update Config Window Headers publish)

/-- Receipt 0: an unrelated local item precedes the notice in the FIFO. -/
def queue0 : Queue := ⟨false,[.other 9,.worker raw0]⟩
def turns0 : List Turn := [{now := 0},{now := 1}]
/-- Receipt 1: the notice arrives during the only input turn. -/
def queue1 : Queue := ⟨false,[]⟩
def turns1 : List Turn := [{now := 10,incoming := [.worker raw1]}]

theorem selected0 : Dispatch.notice raw0 ∈ DriverFeedback.run queue0 turns0 := by decide +kernel
theorem selected1 : Dispatch.notice raw1 ∈ DriverFeedback.run queue1 turns1 := by decide +kernel

theorem inputs0 : Inputs [step0] queue0 turns0 := by
  intro hash header cfg
  dsimp only
  intro mem
  rcases mem with queued | ⟨t,mem,arrived⟩
  · simp only [queue0, raw0, List.mem_cons, Item.worker.injEq, CommitApply.Event.blockApplied.injEq,
      reduceCtorEq, List.not_mem_nil, false_or, or_false] at queued
    obtain ⟨_,rfl,rfl,rfl⟩ := queued
    exact ⟨step0, List.mem_singleton_self _, emitted0⟩
  · simp only [turns0, List.mem_cons, List.not_mem_nil, or_false] at mem
    rcases mem with rfl | rfl <;> simp at arrived

theorem inputs1 : Inputs [step1] queue1 turns1 := by
  intro hash header cfg
  dsimp only
  intro mem
  rcases mem with queued | ⟨t,mem,arrived⟩
  · simp [queue1] at queued
  · simp only [turns1, List.mem_cons, List.not_mem_nil, or_false] at mem
    subst mem
    simp only [raw1, List.mem_cons, Item.worker.injEq, CommitApply.Event.blockApplied.injEq,
      List.not_mem_nil, or_false] at arrived
    obtain ⟨_,rfl,rfl,rfl⟩ := arrived
    exact ⟨step1, List.mem_singleton_self _, emitted1⟩

/-- Native layout and chain parameters accepted by the compiled validator. -/
def native : CompiledValidateHeight.Fields := ⟨⟨2,1,1,4,4⟩,⟨1,2,0,0,4,42⟩⟩
def nativeRetry : CompiledValidateHeight.Fields := ⟨⟨2,1,1,4,4⟩,⟨1,3,0,0,4,42⟩⟩

/-- Receipt 0 continues the epoch: the slot after next is ready with the same authority. -/
def cfg0 : Config := CompiledValidateHeight.encode ⟨⟨⟨7,30⟩,0,2,1,9,90⟩,[0,1,2,3],1⟩ native
def update0 : Update := .continuation (.ready cfg0)
def decode0 : Nat → Option Update := fun n => if n = 11 then some update0 else none
def event0 : AppliedNotice.Event := ⟨2,value.blockHash,501,update0⟩
def window0 : Window := fun i => if 2 ≤ i ∧ i ≤ 4 then some (.ready cfg0) else none

/-- Receipt 1 reserves the boundary: the epoch ends at height three. -/
def cfg1 : Config := CompiledValidateHeight.encode ⟨⟨⟨3,31⟩,0,2,1,3,91⟩,[0,1,2,3],1⟩ nativeRetry

example : CompiledValidateHeight.valid cfg0 = true ∧ CompiledValidateHeight.valid cfg1 = true := by
  decide +kernel
def update1 : Update := .continuation (.pending 3 cfg1.epoch.id)
def decode1 : Nat → Option Update := fun n => if n = 12 then some update1 else none
def event1 : AppliedNotice.Event := ⟨2,value.blockHash,501,update1⟩
def window1 : Window := fun i => if i = 2 ∨ i = 3 then some (.ready cfg1) else none

def noticeTip1 : AppliedNotice.Tip := ⟨2,value.blockHash,some parentValue.blockHash⟩
def prior0 : AppliedNotice.State := ⟨1,noticeTip1,window0⟩
def prior1 : AppliedNotice.State := ⟨1,noticeTip1,window1⟩
def headers0 : Headers := ⟨fun _ => 2,fun _ => value.blockHash,fun _ => cfg0.epoch.id⟩
def headers1 : Headers := ⟨fun _ => 2,fun _ => value.blockHash,fun _ => cfg1.epoch.id⟩

theorem consumed0 : AppliedNotice.consume headers0 CompiledValidateHeight.valid prior0 event0 =
    some [(4,.ready cfg0)] := by
  decide +kernel
theorem consumed1 : AppliedNotice.consume headers1 CompiledValidateHeight.valid prior1 event1 =
    some [(4,.pending 3 cfg1.epoch.id)] := by
  decide +kernel

noncomputable def seen0 : Seen history domain :=
  ⟨[step0],queue0,turns0,inputs0,raw0,decode0,event0,selected0,rfl,rfl⟩
noncomputable def seen1 : Seen history domain :=
  ⟨[step1],queue1,turns1,inputs1,raw1,decode1,event1,selected1,rfl,rfl⟩

noncomputable def receipt0 : CompiledAgreement.Receipt history domain where
  toSeen := seen0
  prior := prior0
  headers := headers0
  after := publish prior0 event0 (some [(4,.ready cfg0)])
  observed := by
    rw [CompiledWindow.consume_eq]
    change Option.map _ (AppliedNotice.consume headers0 CompiledValidateHeight.valid prior0 event0) = _
    rw [consumed0]
    rfl

noncomputable def receipt1 : CompiledAgreement.Receipt history domain where
  toSeen := seen1
  prior := prior1
  headers := headers1
  after := publish prior1 event1 (some [(4,.pending 3 cfg1.epoch.id)])
  observed := by
    rw [CompiledWindow.consume_eq]
    change Option.map _ (AppliedNotice.consume headers1 CompiledValidateHeight.valid prior1 event1) = _
    rw [consumed1]
    rfl

/-- The receipts are independent: different views, nodes, queues, turns,
worker histories, decoders and Core windows. -/
example : receipt0.queue ≠ receipt1.queue ∧ receipt0.raw ≠ receipt1.raw ∧
    formation0.qc.fields.view ≠ formation1.qc.fields.view ∧ formation0.dest ≠ formation1.dest := by
  refine ⟨by decide, by decide, by decide, by decide⟩

/-- `CompiledAgreement.agreement` applied with no hypothesis left open. -/
theorem applied : ∃ x y, CompiledAgreement.Source receipt0 x ∧ CompiledAgreement.Source receipt1 y ∧
    receipt0.after.applied = receipt1.after.applied ∧ receipt0.event.blockHash = receipt1.event.blockHash ∧
    x.job.qc.fields.value = y.job.qc.fields.value :=
  CompiledAgreement.agreement rules.honestMember receipt0 receipt1

/-! ### Hypotheses satisfied by unrelated data -/

/-- `Receipt.prior` is not tied to the step's install site. This Core tip
claims the parent hash 999, while the installed block's parent is 77; at an
equal height `committed` compares only the tip hash. -/
def priorElsewhere : AppliedNotice.State := ⟨1,⟨2,value.blockHash,some 999⟩,window0⟩

theorem consumedElsewhere :
    AppliedNotice.consume headers0 CompiledValidateHeight.valid priorElsewhere event0 = some [(4,.ready cfg0)] := by
  decide +kernel

noncomputable def receiptElsewhere : CompiledAgreement.Receipt history domain where
  toSeen := seen0
  prior := priorElsewhere
  headers := headers0
  after := publish priorElsewhere event0 (some [(4,.ready cfg0)])
  observed := by
    rw [CompiledWindow.consume_eq]
    change Option.map _ (AppliedNotice.consume headers0 CompiledValidateHeight.valid priorElsewhere event0) = _
    rw [consumedElsewhere]
    rfl

example : receiptElsewhere.prior.tip.previous ≠ some block.parent.blockHash := by decide

theorem appliedElsewhere : ∃ x y, CompiledAgreement.Source receiptElsewhere x ∧ CompiledAgreement.Source receipt1 y ∧
    receiptElsewhere.after.applied = receipt1.after.applied ∧
    receiptElsewhere.event.blockHash = receipt1.event.blockHash ∧
    x.job.qc.fields.value = y.job.qc.fields.value :=
  CompiledAgreement.agreement rules.honestMember receiptElsewhere receipt1

/-- `Available.authenticated` is any predicate that holds of the stored
bodies; `fun _ => True` is accepted for the same install site. -/
def availTrivial : Available site0 :=
  ⟨block,[],rfl,readyAt (qc 0) rfl rfl,fun _ => True,fun k b found => ⟨(custody k b found).1,trivial⟩⟩

end Sumeragi.CompiledAgreementWitness
