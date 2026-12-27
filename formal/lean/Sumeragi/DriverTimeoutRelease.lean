import Sumeragi.DriverRecordOrigin
import Sumeragi.DriverTimeoutReservation

/-! Connect the reducer's timeout field at enqueue to the file-store receipt for
the same validator and instance. The record identity decodes to the timeout field
of a same-height reducer snapshot. Other owners and arbitrary queue traffic
remain unconstrained. -/
namespace Sumeragi.DriverTimeoutRelease
open DriverPipeline DriverPersistence DriverRecordOrigin

private def Sourced (origin : Nat) (admits : Key → Nat → Prop) (e : Entry) : Prop :=
  origin ≤ e.seq → match e.write with
    | .record owner contents => admits owner contents
    | _ => True

private def Accounted (p : Entry → Prop) (q : Queue) (rs : List Entry) :=
  ∀ e, e ∈ live q ∨ e ∈ rs → p e

private theorem inserted {q : Queue} {rs p} (before : Accounted p q rs)
    (keep : Entry → Bool) (w : Write) (source : p ⟨q.last+1,w⟩) :
    Accounted p {q with last := q.last+1, waiting := q.waiting.filter keep ++ [⟨q.last+1,w⟩]} rs := by
  intro e occurs
  rcases occurs with queued | disk
  · simp only [live, List.mem_append, List.mem_filter, List.mem_singleton] at queued
    rcases queued with worker | ⟨wait,_⟩ | rfl
    · exact before e (.inl (List.mem_append_left _ worker))
    · exact before e (.inl (List.mem_append_right _ wait))
    · exact source
  · exact before e (.inr disk)

private theorem acknowledged {q : Queue} {rs p} (before : Accounted p q rs) (seq : Nat) :
    Accounted p (done q seq) ((accepted q seq).toList ++ rs) := by
  cases a : accepted q seq with
  | none => simpa [done,a] using before
  | some e =>
    obtain ⟨flight,_⟩ := (accepted_iff ..).mp a
    intro x h
    simp [done,a,live] at h
    apply before
    simpa [live,flight, or_assoc, or_comm, or_left_comm] using h

private theorem rejected {q : Queue} {rs p} (before : Accounted p q rs)
    (seq : Nat) (w : Write) (now : Time) (ret : ReturnedWrite q seq w) :
    Accounted p (failed q seq w now).1 rs := by
  cases a : accepted q seq with
  | none => simpa [failed,a] using before
  | some e =>
    obtain ⟨flight,rfl⟩ := (accepted_iff ..).mp a
    have eq := ret e a
    subst w
    intro x h
    apply before
    rcases h with l | r
    · left
      simp only [failed, a] at l
      split at l <;> simp_all [live]
    · exact Or.inr r

private theorem sources {stored k origin marked admits s} (path : After stored k origin marked admits s) :
    Accounted (Sourced origin admits) s.writes s.receipts := by
  induction path with
  | @start s prior content source eq room fresh =>
    have v := valid (writesTrace prior)
    have before : Accounted (Sourced origin admits) s.writes s.receipts := by
      intro e member afterOrigin
      have hi : e.seq ≤ s.writes.last := by
        rcases member with live | disk
        · exact (v.ordered.bounds _ live).2
        · exact Nat.le_trans (v.receiptBound _ disk) v.ordered.watermark
      omega
    exact inserted before _ _ (fun _ => source)
  | record _ key v source _ ih => exact inserted ih _ _ (fun _ => source)
  | body _ h v _ ih => exact inserted ih _ _ (fun _ => True.intro)
  | prune _ h _ ih => exact inserted ih _ _ (fun _ => True.intro)
  | release _ h v _ ih => exact inserted ih _ _ (fun _ => True.intro)
  | offer _ _ ih => exact ih
  | @poll s _ now ih =>
    intro e h
    apply ih
    simpa only [poll, (next_shape s.writes now).1] using h
  | ok _ seq _ ih => exact acknowledged ih seq
  | err _ seq w now ret ih => exact rejected ih seq w now ret

open DriverTimeoutReservation in
/-- The producer-side interface applies at enqueue. Each same-key input is the
original timeout record or a later snapshot from the supplied reducer history. -/
def Snapshot (owner : Key) (decode : Nat → Option (Reservation α)) (original : Reservation α)
    (later : List (Reservation α)) (key : Key) (contents : Nat) : Prop :=
  key = owner → ∃ r ∈ original :: later, decode contents = some r


/-- An occurrence passed to Kernel::effect, either directly from route or in the
prefix released by a successful completion. -/
inductive ToEffect (stored : Entry → Prop) (s : DriverPipeline.State) (a : DriverBarrier.Action) : List Entry → Prop where
  | direct (gated : DriverBarrier.gated a = true) (passed : (routeHeld s a).2 = some a) :
      ToEffect stored s a s.receipts
  | released (seq : Nat) (auth : ∀ e, accepted s.writes seq = some e → stored e)
      (passed : a ∈ (completeOk s seq).2) : ToEffect stored s a (completeOk s seq).1.receipts

/-- Most recently acknowledged file replacement for this instance and key.
The proof history records matching successes newest first. -/
def lastFile (key : Key) : List Entry → Option Entry :=
  List.find? (fun e => match e.write with | .record owner _ => owner == key | _ => false)

private theorem lastFileOfMember {key n c rs}
    (sorted : rs.Pairwise (fun a b : Entry => b.seq < a.seq))
    (mem : (⟨n,.record key c⟩ : Entry) ∈ rs) :
    ∃ m v, lastFile key rs = some ⟨m,.record key v⟩ ∧ n ≤ m ∧ ⟨m,.record key v⟩ ∈ rs := by
  induction rs with
  | nil => simp at mem
  | cons e rest ih =>
    obtain ⟨higher,ordered⟩ := List.pairwise_cons.mp sorted
    have skip (miss : lastFile key (e :: rest) = lastFile key rest) (different : e ≠ ⟨n,.record key c⟩) :
        ∃ m v, lastFile key (e :: rest) = some ⟨m,.record key v⟩ ∧ n ≤ m ∧ ⟨m,.record key v⟩ ∈ e :: rest := by
      obtain ⟨m,v,found,le,inside⟩ := ih ordered ((List.mem_cons.mp mem).resolve_left (Ne.symm different))
      exact ⟨m,v,miss.trans found,le,List.mem_cons_of_mem _ inside⟩
    obtain ⟨m,w⟩ := e
    cases w with
    | record owner value =>
      by_cases eq : owner = key
      · subst owner
        refine ⟨m,value,by simp [lastFile],?_,by simp⟩
        rcases List.mem_cons.mp mem with same | older
        · cases same; exact Nat.le_refl _
        · exact Nat.le_of_lt (higher _ older)
      · exact skip (by simp [lastFile, eq]) (by simp [eq])
    | body | prune | release => exact skip rfl (by simp)

/-- The newest matching receipt has an enqueue-time source and an authenticated successful write. -/
theorem receiptSource {stored owner origin marked admits s a rs}
    (path : After stored owner origin marked admits s) (selected : marked a)
    (passed : ToEffect stored s a rs) :
    ∃ n c, origin ≤ n ∧ lastFile owner rs = some ⟨n,.record owner c⟩ ∧
      stored ⟨n,.record owner c⟩ ∧ admits owner c := by
  have latest {st} (h : After stored owner origin marked admits st) {j val}
      (le : origin ≤ j) (mem : ⟨j,.record owner val⟩ ∈ st.receipts) :
      ∃ n c, origin ≤ n ∧ lastFile owner st.receipts = some ⟨n,.record owner c⟩ ∧
        stored ⟨n,.record owner c⟩ ∧ admits owner c := by
    have valid := DriverPersistence.valid (writesTrace h.reached)
    obtain ⟨n,c,found,hi,inside⟩ := lastFileOfMember valid.newestFirst mem
    have lo := Nat.le_trans le hi
    exact ⟨n,c,lo,found,valid.authentic _ inside,sources h _ (.inr inside) lo⟩
  cases passed with
  | direct gated passed =>
    obtain ⟨_,_,lo,_,mem⟩ := immediateHasRecord path a selected gated passed
    exact latest path lo mem
  | released seq auth passed =>
    obtain ⟨_,_,lo,_,_,mem⟩ := releasedHasRecord path seq auth selected passed
    exact latest (.ok path seq auth) lo mem

open DriverTimeoutReservation

/-- Consequences of reopening the intact file whose timeout field is `next`.
All other fields of the record are unconstrained. -/
structure RestartFence (old next : Reservation α) : Prop where
  carried : old.view = next.view → next.carried = old.carried
  restart : ∀ (r : SigningRefinement.Views), r.timeout = some next.view →
    old.view.val ≤ SigningRefinement.resumeView r ∧
    ∀ v : View, v ≤ old.view → SigningRefinement.voteFenced (SigningRefinement.timeoutView r) v.val = true

/-- An equal or later compatible timeout keeps the inclusive Prepare and Commit guards closed. -/
theorem restartFence {old next : Reservation α} (h : Compatible old next) : RestartFence old next := by
  obtain ⟨floor, carried⟩ := h.fence
  change old.view.val + 1 ≤ next.view.val + 1 at floor
  refine ⟨carried, ?_⟩
  intro r timeout
  have resume := ((SigningRefinement.resumeView_le_iff r _).mp (Nat.le_refl _)).2.2.1 _ timeout
  refine ⟨by omega, ?_⟩
  intro v smaller
  cases result : SigningRefinement.voteFenced (SigningRefinement.timeoutView r) v.val with
  | true => rfl
  | false =>
    have permitted := (SigningRefinement.voteFence_iff_floor r v).mp result
    simp only [timeout, Option.map_some, Signer.rank] at permitted
    change v.val ≤ old.view.val at smaller
    omega

/-- Fixed instance, validator and height. Project each enqueued same-key record
to the original reservation or a snapshot of the following reducer history.
When the timeout broadcast reaches Kernel::effect, a successful file-store
receipt covers its timeout floor. Reopening that intact snapshot fences Prepare
and Commit through the broadcast view and preserves the full QC on an equal-view retry. -/
private theorem publishedReceipt {α : Type} {stored owner origin s receipts}
    (decode : Nat → Option (Reservation α)) (broadcastId : Reservation α → Nat)
    (before : DriverTimeoutReservation.State α) (i : Input α) {original : Reservation α}
    (produced : .broadcast original ∈ (DriverTimeoutReservation.attempt before i).2) (later : List (CheckpointEvent α))
    (path : After stored owner origin (fun a => a.kind = .Broadcast ∧ a.id = broadcastId original)
      (Snapshot owner decode original (checkpoints (DriverTimeoutReservation.attempt before i).1 later)) s)
    (a : DriverBarrier.Action) (kind : a.kind = .Broadcast) (id : a.id = broadcastId original)
    (passed : ToEffect stored s a receipts) :
    ∃ n c next, origin ≤ n ∧ lastFile owner receipts = some ⟨n,.record owner c⟩ ∧
      stored ⟨n,.record owner c⟩ ∧ decode c = some next ∧
      RestartFence original next := by
  obtain ⟨n,c,lo,latest,written,admitted⟩ := receiptSource path ⟨kind,id⟩ passed
  obtain ⟨r,source,decoded⟩ := admitted rfl
  refine ⟨n,c,r,lo,latest,written,decoded,restartFence ?_⟩
  rcases List.mem_cons.mp source with same | mem
  · exact Or.inr same.symm
  · have recorded := (broadcast_reserved produced).1
    have aligned : Aligned (DriverTimeoutReservation.attempt before i).1 := by
      by_cases ok : permitted before i = true
      · simp [Aligned, DriverTimeoutReservation.attempt, ok, chosen]
      · simp [DriverTimeoutReservation.attempt, ok] at produced
    exact checkpointOrder later aligned recorded _ mem


/-- The record file is named by this consensus instance and the key of the signing slot. -/
def ownerOf (domain : Domain Nat ε) (keyAt : Nat → Nat) (slot : Nat) : Key :=
  ⟨domain.instanceId, keyAt slot⟩

/-- The signing backend supplies the signature and full wire vote in the selected
domain. The newest acknowledged file for that instance and signing key supplies
the restart fence, including when a later record has superseded the original. -/
theorem publishedTimeout {α ε σ : Type} {stored origin s receipts}
    (domain : Domain Nat ε) (keyAt : Nat → Nat) (slot index : Nat) (qcView : α → View)
    (sign : Nat → SignFields Nat ε → Option σ) (decode : Nat → Option (Reservation α))
    (broadcastId : Domain Nat ε → Nat → Reservation α → Nat) (before : DriverTimeoutReservation.State α)
    (i : Input α) {original : Reservation α} (later : List (CheckpointEvent α))
    (produced : .broadcast original ∈
      (DriverTimeoutReservation.attempt before (withSigner domain slot index qcView sign before i)).2)
    (path : After stored (ownerOf domain keyAt slot) origin (fun a => a.kind = .Broadcast ∧ a.id = broadcastId domain index original)
      (Snapshot (ownerOf domain keyAt slot) decode original (checkpoints (DriverTimeoutReservation.attempt before
        (withSigner domain slot index qcView sign before i)).1 later)) s)
    (a : DriverBarrier.Action) (kind : a.kind = .Broadcast) (id : a.id = broadcastId domain index original)
    (passed : ToEffect stored s a receipts) :
    ∃ sig n c next, sign slot ⟨domain, original.view, original.carried.map qcView⟩ = some sig ∧
      buildTimeout domain slot index qcView (chosen before i) sign = some ⟨domain,original,index,sig⟩ ∧
      origin ≤ n ∧ lastFile (ownerOf domain keyAt slot) receipts = some ⟨n,.record (ownerOf domain keyAt slot) c⟩ ∧
      stored ⟨n,.record (ownerOf domain keyAt slot) c⟩ ∧ decode c = some next ∧ RestartFence original next := by
  obtain ⟨sig,_,signature,wire⟩ := instantiatedBroadcast produced
  obtain ⟨n,c,next,release⟩ := publishedReceipt decode (broadcastId domain index) before _ produced later path a kind id passed
  exact ⟨sig,n,c,next,signature,wire,release⟩

/-- A queued view-three record is superseded before the worker sees it. Only
the view-four record reaches the worker; its receipt releases the older vote. -/
private def exercise : Prop :=
  let k : Key := ⟨8,2⟩
  let vote : DriverBarrier.Action := ⟨.Broadcast,0,33,0⟩
  let boot := initial ⟨10,1000⟩ 8 1000
  let first := routeRecord boot k 31
  let held := (routeHeld first vote).1
  let updated := routeRecord held k 41
  let polled := poll updated 100
  let result := completeOk polled.1 2
  polled.2 = some ⟨2,.record k 41⟩ ∧ result.1.receipts = [⟨2,.record k 41⟩] ∧
    result.2 = [vote] ∧ result.1.barrier.held = []

example : exercise := by unfold exercise; decide +kernel

end Sumeragi.DriverTimeoutRelease
