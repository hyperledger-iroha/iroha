import Iroha.Isi.Amx.GlobalHandoff

/-! Historic global committee authority for a delayed decision. This uses the
participant tracker's actual ISI model, including its priority lookup and the
pruning pass after each observed height. -/
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn context(&self, epoch:
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn validate(&self)
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn covers_decision_intervals(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn needs_decision_context(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn requires_context(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn prune_decision_contexts(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn decision_context_filter(
-- Rust: crates/iroha_data_model/src/sumeragi_finality/certified_result.rs::pub fn into_parts(self)
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn unresolved_yes(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn settle<E: AmxEscrow>(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn handoff(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn observe(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn verify_block_with_contexts(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn verify_record_with_contexts(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn verify_handoff(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn apply_handoff_retaining_evicted(
-- Rust: crates/iroha_core/src/sumeragi/amx/native.rs::impl Execute for RelayGlobalAmxHandoffV1
-- Rust: crates/iroha_core/src/sumeragi/amx/native/retained.rs::fn copy(

namespace Amx.DecisionContext
open Iroha.Isi.Amx

/-- Rust compares the first height against a saturating u64 deadline successor. -/
def requiresContext (entry : PEntry) (e : Epoch) : Bool :=
  entry.open && decide (entry.begunAt ≤ e.last) &&
    decide (e.first ≤ min (entry.deadline + 1) (2^64-1))

/-- The closure borrows one immutable prepared slice for the entire scan. A hit keeps
the original witness. A miss replaces it with the first match or clears it. -/
def witnessStep (prepared : List PEntry) (prior : Option PEntry) (e : Epoch) : Option PEntry :=
  if prior.any (fun x => requiresContext x e) then prior
  else prepared.find? (fun x => requiresContext x e)

private def Borrowed (prepared : List PEntry) (w : Option PEntry) : Prop :=
  ∀ x, w = some x → x ∈ prepared

private theorem witness_correct {prepared prior} (borrowed : Borrowed prepared prior) (e : Epoch) :
    Borrowed prepared (witnessStep prepared prior e) ∧
      (witnessStep prepared prior e).isSome = prepared.any (fun x => requiresContext x e) := by
  unfold witnessStep
  split
  next hit =>
    refine ⟨borrowed,?_⟩
    cases prior with
    | none => contradiction
    | some x =>
      exact (List.any_eq_true.mpr ⟨x,borrowed x rfl,hit⟩).symm
  next miss =>
    constructor
    · exact fun _ found => List.mem_of_find?_eq_some found
    · clear miss borrowed
      induction prepared with
      | nil => rfl
      | cons x xs ih =>
        cases h : requiresContext x e <;> simp_all

/-- The two projections are the retained archive and the all-needed check in validation.
Both use the same cache transition. Validation can stop at its first false bit. -/
private def scan (prepared : List PEntry) : Option PEntry → List Epoch → List Epoch × Bool
  | _, [] => ([],true)
  | prior, e::es =>
    let next := witnessStep prepared prior e
    let tail := scan prepared next es
    (if next.isSome then e::tail.1 else tail.1, next.isSome && tail.2)

def cachedFilter (prepared : List PEntry) (contexts : List Epoch) : List Epoch :=
  (scan prepared none contexts).1

def cachedRequired (prepared : List PEntry) (contexts : List Epoch) : Bool :=
  (scan prepared none contexts).2

private theorem scan_exact (prepared : List PEntry) (prior : Option PEntry)
    (borrowed : Borrowed prepared prior) (contexts : List Epoch) :
    let test := fun e => prepared.any (fun x => requiresContext x e)
    scan prepared prior contexts = (contexts.filter test,contexts.all test) := by
  induction contexts generalizing prior with
  | nil => rfl
  | cons e es ih =>
    obtain ⟨mem,accepted⟩ := witness_correct borrowed e
    simp only [scan,ih _ mem,accepted,List.filter_cons,List.all_cons]

/-- No sort order, disjointness, uniqueness, or valid interval assumption is needed
for the cache itself. This applies equally to the first invalid archived context. -/
theorem cached_exact (prepared : List PEntry) (contexts : List Epoch) :
    let test := fun e => prepared.any (fun x => requiresContext x e)
    cachedFilter prepared contexts = contexts.filter test ∧
      cachedRequired prepared contexts = contexts.all test := by
  have h := scan_exact prepared none (by intro x hx; contradiction) contexts
  exact ⟨congrArg Prod.fst h,congrArg Prod.snd h⟩

/-- At a representable epoch start, saturation at u64::MAX has exactly the ISI
model's unbounded comparison result, even if the deadline is already maximal. -/
theorem needs_exact (p : Participant) (e : Epoch) (width : e.first < 2^64) :
    p.prepared.any (fun x => requiresContext x e) = p.needs e := by
  have sat (n : Nat) : (e.first ≤ min n (2^64-1)) = (e.first ≤ n) := by
    apply propext
    omega
  simp only [Participant.needs,requiresContext,sat]

theorem pruning_exact (p : Participant) (contexts : List Epoch)
    (width : ∀ e ∈ contexts, e.first < 2^64) :
    cachedFilter p.prepared contexts = contexts.filter p.needs ∧
      cachedRequired p.prepared contexts = contexts.all p.needs := by
  obtain ⟨retained,checked⟩ := cached_exact p.prepared contexts
  rw [retained,checked]
  clear retained checked
  induction contexts with
  | nil => exact ⟨rfl,rfl⟩
  | cons e es ih =>
    have h := needs_exact p e (width e (by simp))
    obtain ⟨keep,all⟩ := ih (fun x mem => width x (List.mem_cons_of_mem _ mem))
    simp only [List.filter_cons,List.all_cons,h,keep,all,and_self]

/-- Once the current boundary is verified, consuming the result commitment supplies
its successor to mem::replace. Replacing previous with the displaced current returns
the original previous context for possible archival. -/
def moveBoundary (t : Tracker) (successor : Epoch) : Tracker × Option Epoch :=
  let displaced := t.current
  let withNext := { t with current := successor }
  ({ withNext with previous := some displaced }, withNext.previous)

/-- The participant checks the evicted epoch against the pre-observation obligations.
It then prunes entries and reuses witnesses from that filtered prepared slice. -/
def movedParticipant (p : Participant) (successor : Epoch) : Participant :=
  let (tracker,evicted) := moveBoundary p.tracker successor
  let archived := match evicted with
    | some old =>
      if p.prepared.any (fun x => requiresContext x old) then p.contexts ++ [old] else p.contexts
    | none => p.contexts
  let height := max p.globalHeight p.tracker.current.last
  let kept := p.prepared.filter (fun x => decide (height ≤ x.deadline) || x.open)
  { p with tracker := tracker, globalHeight := height, prepared := kept
           held := p.held.filter (fun x => decide (height ≤ x.height + maxWindow))
           contexts := cachedFilter kept archived }

theorem moved_handoff_exact (p : Participant) (n : Epoch)
    (archive : ∀ e ∈ p.contexts, e.first < 2^64)
    (previous : ∀ e, p.tracker.previous = some e → e.first < 2^64) :
    movedParticipant p n = advancedParticipant p n p.tracker.current.last := by
  let g := max p.globalHeight p.tracker.current.last
  let q := { p with prepared := p.prepared.filter (fun x => decide (g ≤ x.deadline) || x.open) }
  have prune (xs : List Epoch) (width : ∀ e ∈ xs, e.first < 2^64) :
      cachedFilter q.prepared xs = xs.filter q.needs := (pruning_exact q xs width).1
  have base := prune p.contexts archive
  unfold movedParticipant advancedParticipant Participant.observe
  cases hp : p.tracker.previous with
  | none =>
    simp only [moveBoundary,hp,Tracker.advance]
    rw [show cachedFilter _ p.contexts = _ from base]
    rfl
  | some old =>
    have h := previous old hp
    have extended := prune (p.contexts ++ [old]) (by
      intro e mem
      simp at mem
      rcases mem with mem|rfl
      · exact archive _ mem
      · exact h)
    simp only [moveBoundary,hp,Tracker.advance,needs_exact p old h]
    split
    · rw [show cachedFilter _ (p.contexts ++ [old]) = _ from extended]
      rfl
    · rw [show cachedFilter _ p.contexts = _ from base]
      rfl

/-- A context may reside in one of three locations in the participant. -/
def Available (p : Participant) (e : Epoch) : Prop :=
  e = p.tracker.current ∨ p.tracker.previous = some e ∨ e ∈ p.contexts

/-- An admitted historical context is unambiguous, and no newer than the live epoch.
Participant graph validation checks uniqueness and order on restore. -/
structure Known (p : Participant) (e : Epoch) : Prop where
  available : Available p e
  unambiguous : ∀ a, Available p a → a.number = e.number → a = e
  bounded : e.number ≤ p.tracker.current.number

private theorem preserveFind {α} {key keep : α → Bool} {x : α} (hx : keep x = true)
    (xs : List α) (h : xs.find? key = some x) : (xs.filter keep).find? key = some x := by
  induction xs with
  | nil => simp at h
  | cons a xs ih =>
    by_cases ha : key a = true
    · simp [ha] at h
      subst a
      simp [hx, ha]
    · simp [ha] at h
      by_cases hk : keep a = true <;> simp [hk, ha, ih h]

private theorem needs {p : Participant} {x : PEntry} {e : Epoch}
    (hm : x ∈ p.prepared) (ho : x.open = true)
    (left : x.begunAt ≤ e.last) (right : e.first ≤ x.deadline + 1) :
    p.needs e = true := by
  exact List.any_eq_true.mpr ⟨x, hm, by simp [ho, left, right]⟩

private theorem observe_entry {p : Participant} {x : PEntry} {tx height : Nat}
    (hx : p.entry tx = some x) (ho : x.open = true) :
    (p.observe height).entry tx = some x :=
  preserveFind (by simp [ho]) p.prepared hx

private theorem observe_known {p : Participant} {x : PEntry} {e : Epoch} (h : Nat)
    (he : Known p e) (hm : x ∈ p.prepared) (ho : x.open = true)
    (left : x.begunAt ≤ e.last) (right : e.first ≤ x.deadline + 1) :
    Known (p.observe h) e := by
  let g := max p.globalHeight h
  let q : Participant := { p with
    globalHeight := g
    prepared := p.prepared.filter fun x => decide (g ≤ x.deadline) || x.open
    held := p.held.filter fun x => decide (g ≤ x.height + maxWindow) }
  have hmq : x ∈ q.prepared := List.mem_filter.mpr ⟨hm, by simp [ho]⟩
  have hn := needs hmq ho left right
  refine ⟨?_, ?_, he.bounded⟩
  · rcases he.available with hc | hp | hk
    · exact .inl hc
    · exact .inr (.inl hp)
    · exact .inr (.inr (List.mem_filter.mpr ⟨hk, hn⟩))
  · intro a ha
    apply he.unambiguous
    rcases ha with hc | hp | hk
    · exact .inl hc
    · exact .inr (.inl hp)
    · exact .inr (.inr (List.mem_filter.mp hk).1)

private def rotate (p : Participant) (n : Epoch) : Participant :=
  { p with tracker := p.tracker.advance n, contexts := match p.tracker.previous with
    | some old => if p.needs old then p.contexts ++ [old] else p.contexts
    | none => p.contexts }

private theorem rotate_known {p : Participant} {e n : Epoch} (he : Known p e)
    (hn : n.number = p.tracker.current.number + 1) (need : p.needs e = true) :
    Known (rotate p n) e := by
  have older : e.number < n.number := by have := he.bounded; omega
  refine ⟨?_, ?_, Nat.le_of_lt older⟩
  · rcases he.available with hc | hp | hk
    · exact .inr (.inl (congrArg some hc.symm))
    · right; right; simp [rotate, hp, need]
    · right; right
      cases hp : p.tracker.previous with
      | none => simpa [rotate, hp] using hk
      | some old => by_cases h : p.needs old = true <;> simp [rotate, hp, h, hk]
  · intro a ha hnum
    apply he.unambiguous a _ hnum
    rcases ha with hc | hp | hk
    · change a = n at hc
      subst a
      omega
    · exact .inl (Option.some.inj hp).symm
    · cases hp : p.tracker.previous with
      | none => exact .inr (.inr (by simpa [rotate, hp] using hk))
      | some old =>
        by_cases h : p.needs old = true
        · simp [rotate, hp, h] at hk
          rcases hk with hm | rfl
          · exact .inr (.inr hm)
          · exact .inr (.inl hp)
        · exact .inr (.inr (by simpa [rotate, hp, h] using hk))

/-- Height observations and any number of consecutive epoch advances. The native
ISI ignores a duplicate. The data-model participant may observe the previous epoch’s
last height again, which is also a history step. -/
inductive History (p : Participant) : Participant → Prop
  | start : History p p
  | observed {q} : History p q → (h : Nat) → History p (q.observe h)
  | advanced {q} : History p q → (n : Epoch) → n.number = q.tracker.current.number + 1 →
      (h : Nat) → History p (advancedParticipant q n h)

/-- The data-model handoff first verifies using live authority only. A replay of
the installed boundary observes the previous epoch's final height again. A
current proof consumes the authenticated successor through the boundary gate. -/
def participantHandoff (c : Crypto) (p : Participant) (b : Block) : Option Participant := do
  guard (p.tracker.verify c [] b)
  if b.epoch ≠ p.tracker.current.number then
    guard (p.tracker.replaysBoundary c b)
    return p.observe b.height
  let successor ← p.tracker.next c b
  return movedParticipant p successor

theorem participant_handoff_in_history {c : Crypto} {p q : Participant} {b : Block}
    (archive : ∀ e ∈ p.contexts, e.first < 2^64)
    (previous : ∀ e, p.tracker.previous = some e → e.first < 2^64)
    (ok : participantHandoff c p b = some q) : History p q := by
  cases verified : p.tracker.verify c [] b with
  | false =>
    unfold participantHandoff at ok
    rw [verified] at ok
    contradiction
  | true =>
    by_cases stale : b.epoch ≠ p.tracker.current.number
    · cases replay : p.tracker.replaysBoundary c b with
      | false =>
        simp [participantHandoff,verified,guard,stale,replay] at ok
        contradiction
      | true =>
        simp [participantHandoff,verified,guard,stale,replay] at ok
        subst q
        exact .observed .start _
    · cases next : p.tracker.next c b with
      | none => simp [participantHandoff,verified,guard,stale,next] at ok
      | some successor =>
        simp [participantHandoff,verified,guard,stale,next] at ok
        subst q
        rw [moved_handoff_exact p successor archive previous]
        refine .advanced .start successor ?_ _
        unfold Tracker.next at next
        obtain ⟨n,_,allowed⟩ := Option.bind_eq_some_iff.mp next
        split at allowed
        next valid => cases allowed; exact valid.2.1
        next => contradiction

/-- The effective and replay branches of the native handoff instruction are both
in the history above. -/
theorem handler_in_history {ctx : PCtx A} {p : Participant} {f f' : PState A} {b : Block}
    (hp : f.participant = some p) (ok : handedOffGlobal ctx f p b = some f') :
    ∃ q, f'.participant = some q ∧ History p q := by
  rcases handedOffGlobal_cases ok with rfl | ⟨n, _, _, hn, rfl⟩
  · exact ⟨_, hp, .start⟩
  · exact ⟨_, rfl, .advanced .start n hn _⟩

/-- The original open Yes and its applicable committee survive the same history. -/
theorem entry_context_survives {p q : Participant} {e : Epoch} {x : PEntry} {tx : Nat}
    (hist : History p q) (he : Known p e) (hx : p.entry tx = some x) (ho : x.open = true)
    (left : x.begunAt ≤ e.last) (right : e.first ≤ x.deadline + 1) :
    Known q e ∧ q.entry tx = some x ∧ q.tracker.inst = p.tracker.inst ∧
      q.tracker.global = p.tracker.global := by
  induction hist with
  | start => exact ⟨he, hx, rfl, rfl⟩
  | observed _ h ih =>
    obtain ⟨k, found, inst, scope⟩ := ih
    exact ⟨observe_known h k (List.mem_of_find?_eq_some found) ho left right,
      observe_entry found ho, inst, scope⟩
  | advanced _ n hn h ih =>
    obtain ⟨k, found, inst, scope⟩ := ih
    have hm := List.mem_of_find?_eq_some found
    have kr := rotate_known k hn (needs hm ho left right)
    exact ⟨observe_known h kr hm ho left right, observe_entry (p := rotate _ n) found ho, inst, scope⟩

theorem lookup {p : Participant} {e : Epoch} (he : Known p e) :
    p.tracker.context p.contexts e.number = some e := by
  have archive (hm : e ∈ p.contexts) : p.contexts.find? (fun a => a.number == e.number) = some e := by
    cases hf : p.contexts.find? (fun a => a.number == e.number) with
    | none => exact False.elim ((List.find?_eq_none.mp hf) e hm (by simp))
    | some a =>
      have hnum : a.number = e.number := by simpa using (List.find?_some (p := fun a : Epoch => a.number == e.number) hf)
      exact congrArg some (he.unambiguous a (.inr (.inr (List.mem_of_find?_eq_some hf))) hnum)
  unfold Tracker.context
  split
  next h => exact congrArg some (he.unambiguous _ (.inl rfl) h.symm)
  next hc =>
    cases hp : p.tracker.previous with
    | none =>
      apply archive
      rcases he.available with h | h | h
      · exact False.elim (hc (congrArg Epoch.number h))
      · simp [hp] at h
      · exact h
    | some prev =>
      dsimp only
      split
      next h => exact congrArg some (he.unambiguous _ (.inr (.inl hp)) h)
      next hn =>
        apply archive
        rcases he.available with h | h | h
        · exact False.elim (hc (congrArg Epoch.number h))
        · rw [hp, Option.some.injEq] at h
          exact False.elim (hn (congrArg Epoch.number h))
        · exact h

/-- A genuinely certified and included decision for an unresolved Yes still
passes the settlement proof check after arbitrarily many handoffs, including
after observation of heights beyond the decision deadline. -/
theorem delayed_decision_verifies {p q : Participant} {x : PEntry} {e : Epoch}
    {proof : RecordProof} {d : Decision} (c : Crypto) (hist : History p q)
    (he : Known p e) (hx : p.entry d.tx = some x) (ho : x.open = true)
    (decision : proof.record = .decision d) (epoch : proof.block.epoch = e.number)
    (covered : e.first ≤ proof.block.height ∧ proof.block.height ≤ e.last)
    (interval : inObligation x d.outcome proof.block = true)
    (cert : c.certified p.tracker.inst p.tracker.global e proof.block = true)
    (inc : c.included proof.block (.decision d) = true) :
    q.tracker.verifyRecord c (keptFor q d.tx) proof = true := by
  simp only [inObligation, Bool.and_eq_true, decide_eq_true_eq] at interval
  have left := Nat.le_trans interval.1.1.1 covered.2
  have bound : proof.block.height ≤ x.deadline + 1 := by
    have h := interval.1.1.2
    split at h <;> omega
  obtain ⟨k, found, inst, scope⟩ := entry_context_survives hist he hx ho left (Nat.le_trans covered.1 bound)
  simp [Tracker.verifyRecord, Tracker.verify, keptFor, found, ho, decision, inc, epoch,
    lookup k, covered, inst, scope, cert]

end Amx.DecisionContext
