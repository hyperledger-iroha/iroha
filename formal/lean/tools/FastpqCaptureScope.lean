import FastpqWritePermits

/-! One quantity capture scope in Core. The business callback supplies its
return status, completed plan, live postchecks and any new sticky observations.
Publication rechecks the current parent and pending tables after the callback.
Mandatory commitments and optional archives have distinct refusal paths.
Only the outer transaction owns rollback, including a caught business error. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::pub(crate) fn apply_with_quantity_candidate<T>(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn poison(&mut self, issue: QuantityCaptureIssue) {
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal.rs::pub(super) fn publish(
namespace Fastpq.Security.CaptureScope
open SourceAdmission (Hash Source Entry)
open WritePermits (WorldKey Write Attempt)
open FundedTape (Tape)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

inductive Issue where
  | unsupportedOwner | unownedMutation | missingIncarnation | invalidFacts
  | capacity | admission (refusal : Nat) | interruptedScope
  deriving DecidableEq

inductive Gap where
  | rawQuantityWrite | partialTypedOperation
  deriving DecidableEq

structure Usage where
  entries : UInt64
  deltas : UInt64
  inputBytes : UInt64
  statementBytes : UInt64
  deriving DecidableEq

def zero : Usage := ⟨0,0,0,0⟩

structure Commitment where
  context : Source × Entry
  count : UInt32
  chain : Hash
  deriving DecidableEq

structure Journal where
  hash : Hash
  before : Option Commitment
  pendingLen : Nat
  baseline : Option Commitment
  commitment : Commitment

structure Archive where
  hash : Hash
  effects : Tape
  parentBefore : Usage
  pendingBefore : Usage
  oldFull : Usage
  baseline : Usage
  full : Usage
  pendingAfter : Usage

inductive Preparation where
  | deferred
  | refused (reason : Issue)
  | ready (journal : Journal) (optional : Except Issue Archive)

/-- Lookups at the publication point, after any callback effects. -/
structure View where
  usage : Usage
  full : Hash → Option Usage
  count : Nat
  commitment : Hash → Option Commitment

structure Flags where
  issue : Option Issue
  invalid : Bool
  gap : Option Gap
  unowned : Bool
  censusFailed : Bool

/-- Plan identity is retained across the temporary replacement. The
callback observations include flags raised by nested operations. -/
structure Input where
  deferred : Bool
  prepared : Preparation
  previousOwned : Bool
  previousPlan : Option (List (Write WorldKey) × WritePermits.Cursor)
  prior : Flags
  callback : Flags
  parentIssue : Option Issue
  parent : View
  pending : View
  completedPlan : Bool
  permitsComplete : Bool
  appliedPorts : Nat
  postMatches : Bool
  tapeMatches : Bool
  rawAssets : Bool
  rawDefinitions : Bool
  businessOk : Bool

def specialize (i : Input) (ws : List (Write WorldKey)) (acts : List (Attempt WorldKey))
    (post tape : Bool) : Input :=
  {i with
    completedPlan := true, permitsComplete := WritePermits.accepted ws acts,
    appliedPorts := (WritePermits.run ws WritePermits.start acts).consumed,
    postMatches := post, tapeMatches := tape}

def bindHash (i : Input) (key : Hash) : Input :=
  {i with prepared := match i.prepared with
    | .ready j a => .ready {j with hash := key} (a.map fun o => {o with hash := key})
    | p => p}

def bindTape (i : Input) (t : Tape) : Input :=
  {i with prepared := match i.prepared with
    | .ready j a => .ready j (a.map fun o => {o with effects := t})
    | p => p}

def preparationIssue : Preparation → Option Issue
  | .refused e | .ready _ (.error e) => some e
  | _ => none

def journal : Preparation → Option Journal
  | .ready j _ => some j
  | _ => none

def archive : Preparation → Option Archive
  | .ready _ (.ok a) => some a
  | _ => none

def halted (i : Input) := i.deferred || match i.prepared with
  | .deferred => true
  | _ => false

def first {α : Type} (a b : Option α) := a.orElse fun _ => b

def publishable (i : Input) (j : Journal) :=
  j.pendingLen = i.pending.count ∧ j.baseline = i.parent.commitment j.hash ∧
    j.before = first (i.pending.commitment j.hash) j.baseline

instance (i : Input) (j : Journal) : Decidable (publishable i j) := by
  unfold publishable
  infer_instance

def currentFull (i : Input) (h : Hash) :=
  (first (i.pending.full h) (i.parent.full h)).getD zero

def unchanged (i : Input) (a : Archive) :=
  i.pending.usage = a.pendingBefore ∧ i.parent.usage = a.parentBefore ∧
    currentFull i a.hash = a.oldFull

instance (i : Input) (a : Archive) : Decidable (unchanged i a) := by
  unfold unchanged
  infer_instance

def nested (i : Input) := i.previousOwned || i.previousPlan.isSome
def raw (i : Input) := i.rawAssets || i.rawDefinitions
def complete (i : Input) := i.completedPlan && i.permitsComplete && i.postMatches
def broken (i : Input) := (journal i.prepared).isSome && !complete i

def notify (b : Bool) (e : Issue) := if b then some e else none

/-- First diagnostic wins. Both nested-scope checks produce the same
diagnostic and set the same invalid bit. -/
def issue (i : Input) :=
  first i.prior.issue (first (preparationIssue i.prepared)
    (first (notify (nested i) .interruptedScope)
    (first i.callback.issue (first (notify (broken i) .invalidFacts)
    (first (notify (raw i) .unownedMutation) (notify (!i.businessOk) .interruptedScope))))))

def coverage (i : Input) :=
  first i.prior.gap (first i.callback.gap
    (if broken i && i.appliedPorts != 0 then some .partialTypedOperation
     else if raw i then some .rawQuantityWrite else none))

/-- The journal can publish even after a business error and even if
the optional tape was refused. -/
def publish (i : Input) :=
  if complete i then journal i.prepared else none

def published (i : Input) :=
  (publish i).filter (fun j => decide (publishable i j))

def invalid (i : Input) :=
  i.prior.invalid || nested i || i.callback.invalid ||
    ((publish i).isSome && (published i).isNone)

def tapeChecked (i : Input) := i.completedPlan && i.postMatches && i.tapeMatches

/-- Invalidation of a mandatory journal alone does not prevent insertion
of the optional tape. Readers check coverage separately. -/
def install (i : Input) (a : Archive) : Except Issue Archive :=
  if issue i = none ∧ i.parentIssue = none ∧ unchanged i a then
    if tapeChecked i then .ok a else .error .invalidFacts
  else .error .interruptedScope

def attempt (i : Input) : Option (Except Issue Archive) :=
  if i.businessOk then (archive i.prepared).map (install i) else none

def inserted (i : Input) :=
  match attempt i with
  | some (.ok a) => some a
  | _ => none

def diagnostic (i : Input) :=
  match attempt i with
  | some (.error e) => first (issue i) (some e)
  | _ => issue i

structure Output where
  business : Option Bool
  owned : Bool
  plan : Option (List (Write WorldKey) × WritePermits.Cursor)
  flags : Flags
  published : Option Journal
  inserted : Option Archive

def run (i : Input) : Output :=
  if halted i then ⟨none,i.previousOwned,i.previousPlan,i.prior,none,none⟩
  else
    let f : Flags := ⟨diagnostic i,invalid i,coverage i,
      i.prior.unowned || i.callback.unowned || raw i,
      i.prior.censusFailed || i.callback.censusFailed || (diagnostic i).isSome⟩
    ⟨some i.businessOk,i.previousOwned,i.previousPlan,f,published i,inserted i⟩

/-- A local insertion and a covered mandatory journal. World observation
and the final source census are separate checks at transaction application. -/
def accepted (i : Input) :=
  let out := run i
  out.inserted.isSome && out.published.isSome && !out.flags.invalid && out.flags.gap.isNone

variable {i : Input} {j : Journal} {a : Archive} {key : Hash} {t : Tape}

theorem commute (i : Input) (key : Hash) (t : Tape) :
    bindHash (bindTape i t) key = bindTape (bindHash i key) t := by
  unfold bindHash bindTape
  cases h : i.prepared with
  | ready j opt => cases opt <;> rfl
  | _ => rfl

theorem restored (i : Input) :
    (run i).owned = i.previousOwned ∧ (run i).plan = i.previousPlan := by
  unfold run
  split <;> exact ⟨rfl,rfl⟩

theorem result (i : Input) :
    (run i).business = if halted i then none else some i.businessOk := by
  unfold run
  split <;> rfl

theorem deferred (stop : halted i = true) :
    (run i).business = none ∧ (run i).flags = i.prior ∧
    (run i).published = none ∧ (run i).inserted = none := by
  simp [run,stop]

theorem publication :
    (run i).published = some j ↔ halted i = false ∧ complete i = true ∧
      journal i.prepared = some j ∧ publishable i j := by
  cases h : halted i <;> cases c : complete i <;> simp [run,h,published,publish,c]

theorem insertion :
    (run i).inserted = some a ↔ halted i = false ∧ i.businessOk = true ∧
      archive i.prepared = some a ∧ issue i = none ∧ i.parentIssue = none ∧
      unchanged i a ∧ tapeChecked i = true := by
  cases h : halted i
  · cases b : i.businessOk
    · simp [run,h,inserted,attempt,b]
    · cases ar : archive i.prepared with
      | none => simp [run,h,inserted,attempt,b,ar]
      | some v =>
        by_cases ready : issue i = none ∧ i.parentIssue = none ∧ unchanged i v
        · obtain ⟨healthy,clear,same⟩ := ready
          cases tape : tapeChecked i <;>
            simp [run,h,inserted,attempt,b,ar,install,healthy,clear,same,tape] <;> grind
        · simp [run,h,inserted,attempt,b,ar,install,ready] <;> grind
  · simp [run,h]

theorem accepted_outputs :
    accepted i = true ↔ (∃ a, (run i).inserted = some a) ∧
      (∃ j, (run i).published = some j) ∧
      (run i).flags.invalid = false ∧ (run i).flags.gap = none := by
  simp [accepted,Option.isSome_iff_exists,and_assoc]

theorem checked (ok : accepted i = true) :
    i.permitsComplete = true ∧ i.postMatches = true ∧ i.tapeMatches = true ∧
      i.businessOk = true := by
  obtain ⟨⟨a,save⟩,⟨j,sent⟩,_⟩ := accepted_outputs.mp ok
  obtain ⟨_,b,_,_,_,_,tape⟩ := insertion.mp save
  have finished := (publication.mp sent).2.1
  simp only [complete,tapeChecked,Bool.and_eq_true] at finished tape
  exact ⟨finished.1.2,finished.2,tape.2,b⟩

theorem specialized {ws acts post tape}
    (ok : accepted (specialize i ws acts post tape) = true) :
    WritePermits.accepted ws acts = true ∧ post = true ∧ tape = true ∧ i.businessOk = true :=
  checked ok

theorem bound (ok : accepted (bindHash i key) = true) :
    (run (bindHash i key)).published.map Journal.hash = some key ∧
    (run (bindHash i key)).inserted.map Archive.hash = some key := by
  obtain ⟨⟨a,save⟩,⟨j,sent⟩,_⟩ := accepted_outputs.mp ok
  have prepared := (insertion.mp save).2.2.1
  have requested := (publication.mp sent).2.2.1
  rw [sent,save]
  simp only [bindHash] at prepared requested
  cases p : i.prepared with
  | ready x opt =>
    cases opt <;> rw [p] at prepared requested <;> cases prepared <;> cases requested
    exact ⟨rfl,rfl⟩
  | _ => rw [p] at prepared; contradiction

theorem bound_tape (ok : accepted (bindTape i t) = true) :
    (run (bindTape i t)).inserted.map Archive.effects = some t := by
  obtain ⟨⟨a,save⟩,_⟩ := accepted_outputs.mp ok
  have prepared := (insertion.mp save).2.2.1
  rw [save]
  simp only [bindTape] at prepared
  cases p : i.prepared with
  | ready x opt =>
    cases opt <;> rw [p] at prepared <;> cases prepared
    rfl
  | _ => rw [p] at prepared; contradiction

theorem first_none {α : Type} (x y : Option α) :
    first x y = none ↔ x = none ∧ y = none := by
  cases x <;> simp [first]

theorem notify_none (b : Bool) (e : Issue) :
    notify b e = none ↔ b = false := by cases b <;> simp [notify]

theorem clear :
    issue i = none ↔ i.prior.issue = none ∧ preparationIssue i.prepared = none ∧
      nested i = false ∧ i.callback.issue = none ∧ broken i = false ∧
      raw i = false ∧ i.businessOk = true := by
  simp [issue,first_none,notify_none]

theorem eligible {p : Preparation} (saved : archive p = some a) :
    ∃ j, p = .ready j (.ok a) := by
  cases p with
  | ready x opt => cases opt <;> cases saved; exact ⟨x,rfl⟩
  | _ => contradiction

/-- No mandatory publication guard is implicit in optional insertion. -/
structure Insertable (i : Input) (j : Journal) (a : Archive) : Prop where
  available : i.deferred = false
  prepared : i.prepared = .ready j (.ok a)
  owner : i.previousOwned = false
  plan : i.previousPlan = none
  initial : i.prior.issue = none
  inner : i.callback.issue = none
  parent : i.parentIssue = none
  assets : i.rawAssets = false
  definitions : i.rawDefinitions = false
  returned : i.businessOk = true
  completed : i.completedPlan = true
  permits : i.permitsComplete = true
  post : i.postMatches = true
  tape : i.tapeMatches = true
  accounting : unchanged i a

theorem insertable :
    (run i).inserted = some a ↔ ∃ j, Insertable i j a := by
  rw [insertion]
  constructor
  · rintro ⟨open_,b,found,clear_,parent,same,checked_⟩
    obtain ⟨x,p⟩ := eligible found
    obtain ⟨prior,_,fresh,cb,full,typed,_⟩ := clear.mp clear_
    simp [halted,p] at open_
    simp [nested] at fresh
    simp [raw] at typed
    simp [broken,p,journal,complete] at full
    simp [tapeChecked] at checked_
    exact ⟨x,open_,p,fresh.1,fresh.2,prior,cb,parent,typed.1,typed.2,b,
      checked_.1.1,full.1.2,checked_.1.2,checked_.2,same⟩
  · rintro ⟨x,open_,p,own,plan,prior,cb,parent,assets,defs,b,c,perm,post,tape,same⟩
    simp [halted,p,archive,clear,preparationIssue,open_,own,plan,prior,cb,parent,assets,
      defs,b,c,perm,post,tape,same,nested,broken,raw,complete,tapeChecked]

theorem scope_clear (h : Insertable i j a) :
    halted i = false ∧ nested i = false ∧ complete i = true ∧
    broken i = false ∧ raw i = false ∧ issue i = none ∧ tapeChecked i = true := by
  obtain ⟨open_,p,own,plan,prior,cb,_,assets,defs,b,c,perm,post,tape,_⟩ := h
  simp [clear,halted,p,preparationIssue,open_,own,plan,prior,cb,assets,defs,b,c,perm,
    post,tape,nested,broken,raw,complete,tapeChecked]

theorem insertion_status (h : Insertable i j a) :
    (run i).flags.issue = none ∧
    (run i).flags.gap = first i.prior.gap i.callback.gap ∧
    (run i).flags.invalid = (i.prior.invalid || i.callback.invalid || !decide (publishable i j)) ∧
    (run i).published = (if publishable i j then some j else none) := by
  obtain ⟨go,nonested,full,valid,typed,noissue,checked_⟩ := scope_clear h
  have choose : publish i = some j := by simp [publish,full,h.prepared,journal]
  have save : attempt i = some (.ok a) := by
    simp [attempt,install,h.returned,h.prepared,archive,noissue,h.parent,h.accounting,checked_]
  have same : first i.callback.gap none = i.callback.gap := by cases i.callback.gap <;> rfl
  by_cases can : publishable i j <;>
    simp [run,go,diagnostic,save,noissue,invalid,nonested,coverage,valid,typed,same,
      published,choose,can]

/-- The ordinary path has clean mandatory coverage exactly when it
published the same prepared journal against the three retained snapshots,
with neither a previous nor a nested coverage loss. -/
theorem accepted_iff :
    accepted i = true ↔ ∃ j a, Insertable i j a ∧ publishable i j ∧
      i.prior.invalid = false ∧ i.callback.invalid = false ∧
      i.prior.gap = none ∧ i.callback.gap = none := by
  rw [accepted_outputs]
  constructor
  · rintro ⟨⟨a,ins⟩,_,valid,cov⟩
    obtain ⟨j,h⟩ := insertable.mp ins
    obtain ⟨_,g,bad,_⟩ := insertion_status h
    rw [bad] at valid
    rw [g,first_none] at cov
    simp at valid
    exact ⟨j,a,h,valid.2,valid.1.1,valid.1.2,cov⟩
  · rintro ⟨j,a,h,can,init,inner,prior,cb⟩
    obtain ⟨_,g,bad,pub⟩ := insertion_status h
    refine ⟨⟨a,insertable.mpr ⟨j,h⟩⟩,⟨j,?_⟩,?_,?_⟩
    · simp [pub,can]
    · simp [bad,init,inner,can]
    · rw [g,first_none]
      exact ⟨prior,cb⟩

theorem poisoned {e : Issue} (go : halted i = false) (reason : issue i = some e) :
    (run i).flags.issue = some e ∧ (run i).flags.censusFailed = true ∧
      (run i).inserted = none := by
  have retained : diagnostic i = some e := by
    unfold diagnostic
    split <;> rw [reason] <;> rfl
  have absent : (run i).inserted = none := by
    cases h : (run i).inserted with
    | none => rfl
    | some a =>
      obtain ⟨_,_,_,clean,_⟩ := insertion.mp h
      rw [reason] at clean
      contradiction
  simp [run,go,retained] at absent ⊢
  exact absent

theorem sticky {e : Issue} (go : halted i = false) (prior : i.prior.issue = some e) :
    (run i).flags.issue = some e ∧ (run i).inserted = none := by
  have p : issue i = some e := by rw [issue,prior]; rfl
  exact ⟨(poisoned go p).1,(poisoned go p).2.2⟩

theorem interrupted (go : halted i = false) (active : nested i = true) :
    (run i).flags.invalid = true ∧ (run i).flags.issue ≠ none ∧
      (run i).inserted = none := by
  have bad : issue i ≠ none := fun clean => by
    have := (clear.mp clean).2.2.1
    rw [active] at this
    contradiction
  obtain ⟨e,reason⟩ := Option.ne_none_iff_exists'.mp bad
  obtain ⟨next,_,no⟩ := poisoned go reason
  exact ⟨by simp [run,go,invalid,active],by simp [next],no⟩

theorem raw_write (go : halted i = false) (dirty : raw i = true) :
    (run i).flags.unowned = true ∧ (run i).flags.gap ≠ none ∧
      (run i).flags.issue ≠ none ∧ (run i).inserted = none := by
  have bad : issue i ≠ none := fun clean => by
    have := (clear.mp clean).2.2.2.2.2.1
    rw [dirty] at this
    contradiction
  obtain ⟨e,reason⟩ := Option.ne_none_iff_exists'.mp bad
  obtain ⟨next,_,no⟩ := poisoned go reason
  refine ⟨by simp [run,go,dirty],?_,by simp [next],no⟩
  simp [run,go,coverage,first_none,dirty]
  split <;> simp

theorem partial_operation (go : halted i = false) (failed : broken i = true) :
    (run i).published = none ∧ (run i).inserted = none ∧
    (run i).flags.issue ≠ none ∧
    (i.appliedPorts ≠ 0 → (run i).flags.gap =
      first i.prior.gap (first i.callback.gap (some .partialTypedOperation))) := by
  have bad : issue i ≠ none := fun clean => by
    have := (clear.mp clean).2.2.2.2.1
    rw [failed] at this
    contradiction
  obtain ⟨e,reason⟩ := Option.ne_none_iff_exists'.mp bad
  obtain ⟨next,_,no⟩ := poisoned go reason
  have incomplete : complete i = false := by
    simp [broken] at failed
    exact failed.2
  refine ⟨by simp [run,go,published,publish,incomplete],no,by simp [next],?_⟩
  intro used
  simp [run,go,coverage,failed,used]

theorem publish_refused (go : halted i = false) (attempted : publish i = some j)
    (bad : ¬publishable i j) :
    (run i).published = none ∧ (run i).flags.invalid = true ∧ accepted i = false := by
  simp [run,go,published,attempted,bad,invalid,accepted]

theorem later_error (go : halted i = false) (requested : journal i.prepared = some j)
    (full : complete i = true) (current : publishable i j) (err : i.businessOk = false) :
    (run i).published = some j ∧ (run i).inserted = none ∧
      (run i).business = some false ∧ (run i).flags.issue ≠ none := by
  have bad : issue i ≠ none := fun clean => by
    have := (clear.mp clean).2.2.2.2.2.2
    rw [err] at this
    contradiction
  obtain ⟨e,reason⟩ := Option.ne_none_iff_exists'.mp bad
  obtain ⟨next,_,no⟩ := poisoned go reason
  exact ⟨publication.mpr ⟨go,full,requested,current⟩,no,by simp [result,go,err],by simp [next]⟩

theorem optional_refusal {e : Issue} (go : halted i = false)
    (prep : i.prepared = .ready j (.error e))
    (full : complete i = true) (current : publishable i j) :
    (run i).published = some j ∧ (run i).inserted = none ∧
      (run i).flags.issue = first i.prior.issue (some e) ∧
      (run i).flags.gap = first i.prior.gap
        (first i.callback.gap (if raw i then some .rawQuantityWrite else none)) := by
  refine ⟨publication.mpr ⟨go,full,by rw [prep]; rfl,current⟩,?_⟩
  simp [run,go,inserted,diagnostic,attempt,prep,archive,issue,preparationIssue,coverage,
    broken,full,first]

theorem unsupported {e : Issue} (go : halted i = false)
    (prep : i.prepared = .refused e) :
    (run i).published = none ∧ (run i).inserted = none ∧
      (run i).flags.issue = first i.prior.issue (some e) ∧ (run i).business = some i.businessOk := by
  cases b : i.businessOk <;> cases c : complete i <;>
    simp [run,go,published,publish,c,journal,prep,inserted,diagnostic,attempt,b,archive,
      issue,preparationIssue,first]

theorem halted_iff :
    halted i = true ↔ i.deferred = true ∨ i.prepared = .deferred := by
  cases p : i.prepared <;> simp [halted,p]

theorem stale_archive (go : halted i = false) (business : i.businessOk = true)
    (offered : archive i.prepared = some a) (clear_ : issue i = none)
    (stale : ¬ (i.parentIssue = none ∧ unchanged i a)) :
    (run i).inserted = none ∧ (run i).flags.issue = some .interruptedScope ∧
      (run i).flags.censusFailed = true := by
  have refused : attempt i = some (.error .interruptedScope) := by
    simp [attempt,business,offered,install,clear_,stale]
  simp [run,go,inserted,diagnostic,refused,clear_,first]

theorem invalid_tape (go : halted i = false) (business : i.businessOk = true)
    (offered : archive i.prepared = some a) (clear_ : issue i = none)
    (parent : i.parentIssue = none) (same : unchanged i a) (bad : tapeChecked i = false) :
    (run i).inserted = none ∧ (run i).flags.issue = some .invalidFacts ∧
      (run i).flags.censusFailed = true := by
  have refused : attempt i = some (.error .invalidFacts) := by
    simp [attempt,business,offered,install,clear_,parent,same,bad]
  simp [run,go,inserted,diagnostic,refused,clear_,first]

/-- A failed mandatory publication invalidates the journal even when
the optional path inserts the tape. No coverage follows from a tape alone. -/
theorem stale_journal (h : Insertable i j a) (bad : ¬ publishable i j) :
    (run i).inserted = some a ∧ (run i).flags.issue = none ∧
      (run i).flags.invalid = true ∧ (run i).published = none ∧ accepted i = false := by
  obtain ⟨clean,_,_,_⟩ := insertion_status h
  obtain ⟨go,_,full,_⟩ := scope_clear h
  have requested : publish i = some j := by simp [publish,full,h.prepared,journal]
  obtain ⟨absent,lost,failed⟩ := publish_refused go requested bad
  exact ⟨insertable.mpr ⟨j,h⟩,clean,lost,absent,failed⟩

/-- Lookups in the pending tables after the two insert_reserved calls.
Backing allocation is retained by the corresponding preparation owner. -/
def replace {α : Type} (prior : Hash → Option α) (key : Hash) (value : α) :=
  fun h => if h = key then some value else prior h

def after (i : Input) : View :=
  let p := i.pending
  let next := match (run i).published with
    | none => p
    | some j => {p with
        count := p.count + (if (p.commitment j.hash).isSome then 0 else 1)
        commitment := replace p.commitment j.hash j.commitment}
  match (run i).inserted with
  | none => next
  | some a => {next with usage := a.pendingAfter, full := replace p.full a.hash a.full}

def baseUsage (i : Input) (previous : Option Usage) :=
  match (run i).inserted with
  | none => previous
  | some a => some a.parentBefore

theorem no_insert (no : (run i).inserted = none) (previous : Option Usage) :
    (after i).usage = i.pending.usage ∧ (after i).full = i.pending.full ∧
      baseUsage i previous = previous := by
  cases pub : (run i).published <;> simp [after,baseUsage,no,pub]

theorem no_publication (no : (run i).published = none) :
    (after i).commitment = i.pending.commitment ∧ (after i).count = i.pending.count := by
  cases ins : (run i).inserted <;> simp [after,no,ins]

theorem archive_update (ok : (run i).inserted = some a) (previous : Option Usage) :
    (after i).usage = a.pendingAfter ∧ baseUsage i previous = some i.parent.usage ∧
      (after i).full a.hash = some a.full ∧
      ∀ k, k ≠ a.hash → (after i).full k = i.pending.full k := by
  have base := (insertion.mp ok).2.2.2.2.2.1.2.1
  simp [after,baseUsage,ok,base,replace]
  intro k ne
  simp [ne]

theorem journal_update (ok : (run i).published = some j) :
    (after i).commitment j.hash = some j.commitment ∧
      (after i).count = j.pendingLen + (if (i.pending.commitment j.hash).isSome then 0 else 1) ∧
      ∀ k, k ≠ j.hash → (after i).commitment k = i.pending.commitment k := by
  have size := (publication.mp ok).2.2.2.1
  cases ins : (run i).inserted <;> simp [after,ins,ok,size,replace] <;>
    intro k ne <;> simp [ne]

theorem successful {ws acts post tape}
    (ok : accepted (specialize i ws acts post tape) = true) :
    acts.map Attempt.write = ws ∧ (∀ a ∈ acts, a.applied = true) ∧
      (specialize i ws acts post tape).appliedPorts = ws.length := by
  have good := (specialized ok).1
  obtain ⟨exact_,all⟩ := WritePermits.exact_writes good
  have finished : WritePermits.finish ws (WritePermits.run ws WritePermits.start acts) = none :=
    Option.isNone_iff_eq_none.mp good
  exact ⟨exact_,all,(WritePermits.finish_ok.mp finished).2⟩

end Fastpq.Security.CaptureScope
