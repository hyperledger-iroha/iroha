import Amx.Coordinator
import Iroha.Isi.Witness.AmxGlobal

/-! The supervised Global expiry relay, from a fresh cursor for one original funded Begin
through its first Ready or Decided observation. The Rust cursor is in-memory. A fresh
binding starts at the original Begin height; a retained binding resumes the same next
height and a process restart reconstructs the scan. `History` assumes finalized views
agree on previously authenticated heights. Rust rechecks the Begin carrier and the
currently opened source against the captured view; its cursor stores the scanned height,
without storing each earlier block hash. The proof of cross-view absence relies on that
finality premise. New blocks beyond a captured tip may contain a Decision.

`poll` projects pending native proof stages, source or resource refusals and passes serving
another identity onto a stationary cursor. Terminal phases retain the *first observation*
for the trace theorem. A subsequent wrapper may resume after Ready or freshly authenticate
a saved positive locator. Neither the Ready observation nor an unverified locator supplies
a ledger decision. The bound counts serviced discovery polls, not underlying archive stages. -/

-- Rust: crates/iroha_core/src/query/native_receipts/amx_expiry_read.rs::fn expiry_amx_decision<
-- Rust: crates/iroha_core/src/query/native_receipts/amx_expiry_read.rs::pub fn poll(
-- Rust: crates/irohad/src/amx_relay/expiry.rs::fn select(
-- Rust: crates/irohad/src/amx_relay/expiry.rs::fn observe<
-- Rust: crates/irohad/src/amx_relay/expiry.rs::fn ready(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/state.rs::fn expire_one(

namespace Amx.RelayExpiry
open Iroha Iroha.Isi.Amx

structure Intent where
  begun : Begin
  height : Nat

structure CertifiedDecision where
  record : Decision
  time : Nat
  deriving DecidableEq, Repr

/-- For a fixed original intent, the native Decision witness key selects at most one record per height. -/
abbrev History := Nat → Option CertifiedDecision

def Accepted (b : Begin) (height : Nat) (d : CertifiedDecision) : Prop :=
  d.record.tx = b.tx ∧ (d.record.outcome = .commit → height ≤ b.deadline ∧ d.time < b.expires)

instance (b h d) : Decidable (Accepted b h d) := by unfold Accepted; infer_instance

inductive Phase where
  | scan (next : Nat)
  | ready (capturedEnd : Nat)
  | decided (height : Nat) (d : CertifiedDecision)
  deriving DecidableEq, Repr

/-- Times and heights here represent the corresponding unsigned Rust inputs. -/
structure Pass where
  now : Nat
  tip : Nat
  /-- The reconstructed request-context digest is the active identity and its source view is admitted. -/
  selected : Bool
  /-- The original per-height proof reader completed, including original carrier authentication. -/
  authenticated : Bool

def maxHeight : Nat := 2^64 - 1

def upper (i : Intent) (p : Pass) : Nat := min (i.begun.deadline + 1) p.tip

def Admitted (i : Intent) (n : Nat) (p : Pass) : Prop :=
  p.selected = true ∧ i.begun.expires ≤ p.now ∧ i.begun.deadline < maxHeight ∧
  i.height ≤ upper i p ∧ 2 ≤ i.height ∧ n - 1 ≤ upper i p ∧ p.tip ≤ maxHeight

instance (i n p) : Decidable (Admitted i n p) := by unfold Admitted; infer_instance

/-- Project one poll onto the fresh discovery cursor. A refusal leaves its next height owed.
The final absent height needs the same checked increment as an intermediate absent height. -/
def poll (i : Intent) (history : History) (p : Pass) : Phase → Phase
  | .scan n =>
    if Admitted i n p then
      if n > upper i p then .ready (upper i p)
      else if p.authenticated then
        match history n with
        | some d => if Accepted i.begun n d then .decided n d else .scan n
        | none =>
          if n < maxHeight then
            if n + 1 > upper i p then .ready (upper i p) else .scan (n + 1)
          else .scan n
      else .scan n
    else .scan n
  | result => result

def run (i : Intent) (history : History) (passes : Nat → Pass) : Nat → Phase
  | 0 => .scan i.height
  | k+1 => poll i history (passes k) (run i history passes k)

/-- Ready covers precisely the observed interval. A reported Decision has an original
certified record for this transaction and satisfies both signed Commit boundaries. -/
def Sound (i : Intent) (history : History) : Phase → Prop
  | .scan n => i.height ≤ n ∧ n ≤ i.begun.deadline + 1 ∧
      ∀ h, i.height ≤ h → h < n → history h = none
  | .ready last => i.height ≤ last ∧ last ≤ i.begun.deadline + 1 ∧
      ∀ h, i.height ≤ h → h ≤ last → history h = none
  | .decided n d => i.height ≤ n ∧ n ≤ i.begun.deadline + 1 ∧
      history n = some d ∧ Accepted i.begun n d ∧
      ∀ h, i.height ≤ h → h < n → history h = none

private theorem poll_sound {i history p s} (sound : Sound i history s) :
    Sound i history (poll i history p s) := by
  cases s with
  | ready | decided => exact sound
  | scan n =>
    obtain ⟨lower, cap, scanned⟩ := sound
    have top := Nat.min_le_left (i.begun.deadline + 1) p.tip
    change upper i p ≤ i.begun.deadline + 1 at top
    simp only [poll]
    split
    next ha =>
      split
      next h => exact ⟨ha.2.2.2.1, top, fun k lo hi => scanned k lo (by omega)⟩
      next h =>
        split
        next =>
          split
          next d record =>
            split
            next accepted => exact ⟨lower, cap, record, accepted, scanned⟩
            next => exact ⟨lower, cap, scanned⟩
          next record =>
            have updated : ∀ k, i.height ≤ k → k ≤ n → history k = none := by
              intro k lo hi
              rcases Nat.lt_or_eq_of_le hi with lt | rfl
              · exact scanned k lo lt
              · exact record
            split
            next =>
              split
              next bound => exact ⟨ha.2.2.2.1, top, fun k lo hi => updated k lo (by omega)⟩
              next bound => exact ⟨by omega, by omega, fun k lo hi => updated k lo (by omega)⟩
            next => exact ⟨lower, cap, scanned⟩
        next => exact ⟨lower, cap, scanned⟩
    next => exact ⟨lower, cap, scanned⟩

theorem scan_sound (i : Intent) (history : History) (passes : Nat → Pass)
    (bounds : i.height ≤ i.begun.deadline + 1) (k : Nat) :
    Sound i history (run i history passes k) := by
  induction k with
  | zero => exact ⟨Nat.le_refl _, bounds, fun h lo hi => by omega⟩
  | succ k ih => exact poll_sound ih

/-- A retained, non-positive cursor can continue just after a Ready prefix when later
captured views extend it. Agreement is required only through the already-consumed height. -/
theorem resume_ready_prefix {i oldView nextView last}
    (old : Sound i oldView (.ready last)) (room : last < i.begun.deadline + 1)
    (agrees : ∀ h, i.height ≤ h → h ≤ last → nextView h = oldView h) :
    Sound i nextView (.scan (last + 1)) := by
  obtain ⟨lo, _, absent⟩ := old
  refine ⟨by omega, by omega, ?_⟩
  intro h start before
  have ended : h ≤ last := by omega
  rw [agrees h start ended]
  exact absent h start ended

/-- Outcome projection for a previously authenticated positive locator. A new borrower
at that locator can only confirm a freshly read Decision; every other branch remains
unresolved and must retain the locator, including a newly absent proof or a shorter view. -/
inductive Recheck where
  | unresolved
  | confirmed (d : CertifiedDecision)
  deriving DecidableEq, Repr

def recheck (i : Intent) (history : History) (p : Pass) (locator : Nat) : Recheck :=
  if Admitted i locator p ∧ locator ≤ upper i p ∧ p.authenticated = true then
    match history locator with
    | none => .unresolved
    | some d => if Accepted i.begun locator d then .confirmed d else .unresolved
  else .unresolved

theorem locator_requires_original {i history p h d} :
    recheck i history p h = .confirmed d ↔
      Admitted i h p ∧ h ≤ upper i p ∧ p.authenticated = true ∧
      history h = some d ∧ Accepted i.begun h d := by
  constructor
  · intro positive
    by_cases usable : Admitted i h p ∧ h ≤ upper i p ∧ p.authenticated = true
    · cases rec : history h with
      | none => simp [recheck, usable, rec] at positive
      | some other =>
        by_cases good : Accepted i.begun h other
        · have same : other = d := by simpa [recheck, usable, rec, good] using positive
          subst d
          exact ⟨usable.1, usable.2.1, usable.2.2, rfl, good⟩
        · simp [recheck, usable, rec, good] at positive
    · simp [recheck, usable] at positive
  · rintro ⟨admit, covered, auth, record, accept⟩
    simp [recheck, admit, covered, auth, record, accept]

/-- A terminal observation is one position beyond any live cursor. -/
private def position (i : Intent) : Phase → Nat
  | .scan n => n
  | _ => i.begun.deadline + 2

private theorem monotone_poll {i history p s} (sound : Sound i history s) :
    position i s ≤ position i (poll i history p s) := by
  cases s with
  | ready | decided => exact Nat.le_refl _
  | scan n =>
    have hn := sound.2.1
    change n ≤ position i (poll i history p (.scan n))
    simp only [poll]
    repeat' split
    all_goals (try dsimp only [position]) <;> omega

/-- Service of an individual read. The wrapper has a usable captured view and the archive
stage returns an authenticated answer. Service permits arbitrarily many intermediate polls. -/
def Served (i : Intent) (history : History) (n : Nat) (p : Pass) : Prop :=
  Admitted i n p ∧ (upper i p < n ∨ p.authenticated = true ∧
    match history n with
    | none => n < maxHeight
    | some d => Accepted i.begun n d)

private theorem served_advances {i history p n} (hn : n ≤ i.begun.deadline + 1)
    (h : Served i history n p) : n < position i (poll i history p (.scan n)) := by
  obtain ⟨admit, service⟩ := h
  simp only [poll, if_pos admit]
  split
  next => simp only [position]; omega
  next within =>
    obtain ⟨auth, done⟩ := service.resolve_left within
    simp only [auth, if_true]
    cases he : history n with
    | none =>
      simp only [he] at done
      simp only [if_pos done]
      split <;> simp only [position] <;> omega
    | some d =>
      simp only [he] at done
      simp only [if_pos done, position]
      omega

private theorem attains_minimum (f : Nat → Nat) : ∃ j, ∀ k, f j ≤ f k := by
  classical
  suffices aux : ∀ r j, f j = r → ∃ j, ∀ k, f j ≤ f k from aux _ 0 rfl
  intro r
  induction r using Nat.strongRecOn with
  | ind r ih =>
    intro j eq
    by_cases least : ∀ k, f j ≤ f k
    · exact ⟨j, least⟩
    · obtain ⟨k, smaller⟩ := Classical.not_forall.mp least
      exact ih (f k) (by omega) k rfl

/-- If the worker stays alive, each selected and still-owed original height eventually gets
a usable view and an authenticated answer (or lies beyond the captured end). The view tip,
clock, pass spacing and number of temporary refusals can vary independently at each step. -/
theorem eventual_observation (i : Intent) (history : History) (passes : Nat → Pass)
    (bounds : i.height ≤ i.begun.deadline + 1)
    (service : ∀ j n, (∀ k ≥ j, run i history passes k = .scan n) →
      ∃ k ≥ j, Served i history n (passes k)) :
    ∃ k, (∃ last, run i history passes k = .ready last) ∨
      ∃ h d, run i history passes k = .decided h d := by
  classical
  let pos := fun k => position i (run i history passes k)
  have mono : ∀ j k, j ≤ k → pos j ≤ pos k := by
    intro j k le
    induction le with
    | refl => exact Nat.le_refl _
    | step le ih => exact Nat.le_trans ih (monotone_poll (p := passes _) (scan_sound i history passes bounds _))
  let remaining := fun k => i.begun.deadline + 2 - pos k
  obtain ⟨j, minimal⟩ := attains_minimum remaining
  cases hj : run i history passes j with
  | ready last => exact ⟨j, .inl ⟨last, hj⟩⟩
  | decided h d => exact ⟨j, .inr ⟨h, d, hj⟩⟩
  | scan n =>
    have hn := scan_sound i history passes bounds j
    rw [hj] at hn
    have cap := hn.2.1
    have pj : pos j = n := by simp [pos, hj, position]
    have samePos (k : Nat) (hk : j ≤ k) : pos k = n := by
      have lower := mono j k hk
      have upper := minimal k
      dsimp only [remaining] at upper
      omega
    have fixed (k : Nat) (hk : j ≤ k) : run i history passes k = .scan n := by
      have pp := samePos k hk
      cases he : run i history passes k with
      | scan m => simp [pos, he, position] at pp; rw [pp]
      | ready | decided => simp [pos, he, position] at pp; omega
    obtain ⟨k, hk, served⟩ := service j n fixed
    have next := samePos (k+1) (by omega)
    change position i (poll i history (passes k) (run i history passes k)) = n at next
    rw [fixed k hk] at next
    exact False.elim ((Nat.ne_of_gt (served_advances cap served)) next)

/-- On well-formed history away from successor overflow, an archive completion suffices.
This fairness hypothesis concerns only the worker, captured view and per-height reader. -/
theorem eventual_on_completed_reads (i : Intent) (history : History) (passes : Nat → Pass)
    (bounds : i.height ≤ i.begun.deadline + 1) (fits : i.begun.deadline + 1 < maxHeight)
    (valid : ∀ n d, i.height ≤ n → n ≤ i.begun.deadline + 1 →
      history n = some d → Accepted i.begun n d)
    (service : ∀ j n, (∀ k ≥ j, run i history passes k = .scan n) →
      ∃ k ≥ j, Admitted i n (passes k) ∧ (passes k).authenticated = true) :
    ∃ k, (∃ last, run i history passes k = .ready last) ∨
      ∃ h d, run i history passes k = .decided h d := by
  apply eventual_observation i history passes bounds
  intro j n stuck
  obtain ⟨k, later, view, read⟩ := service j n stuck
  have row := scan_sound i history passes bounds j
  rw [stuck j (Nat.le_refl _)] at row
  obtain ⟨lo, hi, _⟩ := row
  refine ⟨k, later, view, .inr ⟨read, ?_⟩⟩
  cases got : history n with
  | none => exact Nat.lt_of_le_of_lt hi fits
  | some d => exact valid n d lo hi got

/-- With service at every poll, the signed height interval bounds how many polls are
needed, even if the captured tip grows on each pass. -/
theorem bounded_serviced_scan (i : Intent) (history : History) (passes : Nat → Pass)
    (bounds : i.height ≤ i.begun.deadline + 1)
    (service : ∀ k n, run i history passes k = .scan n → Served i history n (passes k)) :
    let k := i.begun.deadline + 2 - i.height
    (∃ last, run i history passes k = .ready last) ∨
      ∃ h d, run i history passes k = .decided h d := by
  have advances (k : Nat) : ∀ n, run i history passes k = .scan n → i.height + k ≤ n := by
    induction k with
    | zero => intro n eq; simp [run] at eq; omega
    | succ k ih =>
      intro n next
      rw [run] at next
      cases prior : run i history passes k with
      | scan m =>
        have before := ih m prior
        have sound := scan_sound i history passes bounds k
        rw [prior] at sound next
        have strict := served_advances sound.2.1 (service k m prior)
        rw [next] at strict
        change m < n at strict
        omega
      | ready | decided => simp [prior, poll] at next
  dsimp only
  generalize hk : i.begun.deadline + 2 - i.height = k
  cases result : run i history passes k with
  | ready last => exact .inl ⟨last, rfl⟩
  | decided h d => exact .inr ⟨h, d, rfl⟩
  | scan n =>
    have lo := advances k n result
    have sound := scan_sound i history passes bounds k
    rw [result] at sound
    have hi := sound.2.1
    omega

private theorem ready_endpoint {i history passes h} (covers : ∀ j, h ≤ upper i (passes j))
    (k : Nat) : ∀ last, run i history passes k = .ready last → h ≤ last := by
  induction k with
  | zero => simp [run]
  | succ k ih =>
    intro last result
    rw [run] at result
    cases hs : run i history passes k with
    | ready past =>
      simp [hs, poll] at result
      exact result ▸ ih past hs
    | decided => simp [hs, poll] at result
    | scan n =>
      simp only [hs, poll] at result
      repeat' split at result
      all_goals first
        | contradiction
        | (cases result; exact covers k)

/-- Once the first original Decision lies in every captured view, a fresh scan with the
same individual-read fairness recovers that exact Decision. Advancing tips cannot starve it. -/
theorem discovers_first_decision (i : Intent) (history : History) (passes : Nat → Pass)
    (bounds : i.height ≤ i.begun.deadline + 1) {h : Nat} {d : CertifiedDecision}
    (begun : i.height ≤ h) (found : history h = some d)
    (first : ∀ n, i.height ≤ n → n < h → history n = none)
    (covers : ∀ k, h ≤ upper i (passes k))
    (service : ∀ j n, (∀ k ≥ j, run i history passes k = .scan n) →
      ∃ k ≥ j, Served i history n (passes k)) :
    ∃ k, run i history passes k = .decided h d := by
  obtain ⟨k, ⟨last, ready⟩ | ⟨n, other, positive⟩⟩ :=
    eventual_observation i history passes bounds service
  · have sound := scan_sound i history passes bounds k
    rw [ready] at sound
    have absent := sound.2.2 h begun (ready_endpoint covers k last ready)
    simp [found] at absent
  · have sound := scan_sound i history passes bounds k
    rw [positive] at sound
    obtain ⟨start, _, record, _, earlier⟩ := sound
    have equal : n = h := by
      rcases Nat.lt_trichotomy n h with lt | eq | gt
      · have absent := first n start lt
        simp [record] at absent
      · exact eq
      · have absent := earlier h begun gt
        simp [found] at absent
    subst n
    have same : other = d := Option.some.inj (record.symm.trans found)
    exact ⟨k, same ▸ positive⟩

section Witnesses
open Iroha.Isi.Witness.Amx

private def intent : Intent := ⟨txBegun, 4⟩
private def decision : CertifiedDecision := ⟨⟨3, .commit⟩, 4500⟩
private def records : History := fun h => if h = 5 then some decision else none
private def pass (tip : Nat) : Pass := ⟨5000, tip, true, true⟩

/-- A refused original read followed by another selected identity leaves the same height
owed. Successful reads in growing views then recover exactly the Commit at height five. -/
theorem resume_after_refusal :
    let passes := fun k => match k with
      | 0 => { pass 5 with authenticated := false }
      | 1 => { pass 5 with selected := false }
      | _ => pass (5 + k)
    run intent records passes 2 = .scan 4 ∧ run intent records passes 3 = .scan 5 ∧
      run intent records passes 4 = .decided 5 decision := by decide +kernel

/-- Local wake at time equality and authenticated absence through height four permit
dispatch even if the next height carries a Commit. At ledger time 1000 the actual native
Expire still refuses the live row; at time 5000 it aborts a row that remains undecided. -/
theorem ready_is_scoped_to_captured_history :
    run intent records (fun _ => pass 4) 1 = .ready 4 ∧ records 5 = some decision ∧
    (expire gctx 3).succeeds ⟨noLedger, noAuthz, live⟩ = false ∧
    (expire { gctx with time := 5000 } 3).succeeds ⟨noLedger, noAuthz, live⟩ = true ∧
    (after (expire { gctx with time := 5000 } 3) ⟨noLedger, noAuthz, live⟩).fam.written =
      [.decision ⟨3, .abort⟩] := by decide +kernel

/-- Resume the earlier short capture at the next height. Rechecking its positive locator
after an archive refusal or a rollback of the view produces no confirmation. -/
theorem resume_and_recheck :
    poll intent records (pass 5) (.scan 5) = .decided 5 decision ∧
    recheck intent records (pass 5) 5 = .confirmed decision ∧
    recheck intent records { pass 5 with authenticated := false } 5 = .unresolved ∧
    recheck intent records (pass 4) 5 = .unresolved ∧
    recheck intent (fun _ => none) (pass 5) 5 = .unresolved := by decide +kernel

/-- A valid cursor can run forever if its original source keeps refusing. -/
theorem permanent_refusal (k : Nat) :
    run intent records (fun _ => { pass 5 with authenticated := false }) k = .scan 4 := by
  induction k with
  | zero => rfl
  | succ k ih => rw [run, ih]; decide +kernel

/-- Missing successor height at the u64 limit, a substituted transaction, and Commit at
signed time equality all retain the current cursor. None can authorize a Ready or Decided. -/
theorem rejected_observations :
    poll ⟨{ txBegun with deadline := maxHeight - 1 }, maxHeight - 2⟩ (fun _ => none)
      (pass maxHeight) (.scan maxHeight) = .scan maxHeight ∧
    poll intent (fun _ => some ⟨⟨99, .abort⟩, 4500⟩) (pass 5) (.scan 5) = .scan 5 ∧
    poll intent (fun _ => some ⟨⟨3, .commit⟩, 5000⟩) (pass 5) (.scan 5) = .scan 5 := by
  decide +kernel

end Witnesses
end Amx.RelayExpiry
