import FastpqDispatchAtomic
import FastpqDispatchWriter

/-! One immutable transaction and its queue word. Events are indexed by
the modification order of that word, with callback stores between claim
and release. The history is newest first. Its initial data is arbitrary
and may never be used for a cache hit. The owner token tracks the unique
successful CASA until the normal or exceptional SWPAL.

Waiter registration uses an aligned address on the running path. Queue
node lifetimes and separation are outside this projection. Parking, failed
attempts and thread-local work that leave the cell alone may stutter.
TODO: derive the event projection including callback execution, thread
and object lifetimes, and exception edges from the loaded node. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn get_or_try_compute(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn install(self) {
namespace Fastpq.Security.DispatchPublication
open DispatchAtomic (tag queue claim enqueue exchange)
open DispatchCompare (read)
open DispatchWriter (Input Source Frame)
open SourceAdmission (Hash)
abbrev Payload := NoritoProof.Bytes
set_option maxHeartbeats 700000
set_option maxRecDepth 8192

structure Ticket where
  tid : Nat
  memory : DispatchCopy.Bytes
  stack : Nat
  method : Input

structure Cell where
  control : Nat
  owner : Option Ticket
  stored : Bool
  history : List Hash

def new (noise : Hash) : Cell := ⟨3,none,false,[noise]⟩

/-- A failed claim never executes an initializer. Even on a successful
claim the winner may unwind before or after writing, in which case the
cleanup leaves the word poisoned. A subsequent force may then retry. -/
inductive Step (b : Payload) (tx : Nat) : Cell → Cell → Prop
  | idle (s) : Step b tx s s
  | win {s : Cell} {seen next} (t : Ticket)
      (won : claim seen s.control = some next) :
      Step b tx s ⟨next,some t,false,s.history⟩
  | wait {s : Cell} {seen next prev sp}
      (running : tag seen = 1) (aligned : sp % 16 = 0) (room : sp+80 ≤ 2^64)
      (linked : enqueue seen s.control sp = some (next,prev)) :
      Step b tx s {s with control := next}
  | fill {s : Cell} {t : Ticket} {out}
      (own : s.owner = some t) (fresh : s.stored = false)
      (source : Source b t.memory tx t.stack t.method) (frame : Frame tx t.stack)
      (stores : DispatchWriter.run t.memory tx t.stack t.method = some out) :
      Step b tx s {s with stored := true, history := read out (tx+472) :: s.history}
  | publish {s : Cell} {t : Ticket} {v head}
      (own : s.owner = some t) (done : s.stored = true)
      (swap : exchange false s.control = some (v,head)) :
      Step b tx s ⟨v,none,true,s.history⟩
  | poison {s : Cell} {t : Ticket} {v head}
      (own : s.owner = some t)
      (swap : exchange true s.control = some (v,head)) :
      Step b tx s ⟨v,none,false,s.history⟩

inductive Path (b : Payload) (tx : Nat) (s : Cell) : Cell → Prop
  | start : Path b tx s s
  | next {x y} : Path b tx s x → Step b tx x y → Path b tx s y

structure Sound (b : Payload) (s : Cell) : Prop where
  bounded : s.control < 2^64
  owner : ∀ t, s.owner = some t → tag s.control = 1
  saved : s.stored = true → s.history.head? = some (ExecutorEntry.entry b)
  zero : tag s.control = 0 → s.control = 0 ∧ s.stored = true

theorem initial (noise : Hash) (b : Payload) : Sound b (new noise) :=
  ⟨by change 3 < 2^64; decide,fun _ h => (nomatch h),fun h => (nomatch h),by intro h; change 3%4 = 0 at h; omega⟩

variable {b : Payload} {tx : Nat} {s u : Cell}

theorem exclusive (ok : Sound b s) (t : Ticket) (own : s.owner = some t)
    (seen next : Nat) : claim seen s.control ≠ some next := by
  intro h
  have r := ok.owner t own
  have := (DispatchAtomic.claim_iff.mp h).1
  omega

theorem preserve (ok : Sound b s) (step : Step b tx s u) : Sound b u := by
  cases step with
  | idle => exact ok
  | win t won =>
    obtain ⟨_,_,rfl⟩ := DispatchAtomic.claim_iff.mp won
    have low := (DispatchAtomic.low s.control).1
    refine ⟨?_,fun _ _ => low,fun h => (nomatch h),?_⟩
    · change queue s.control+1 < 2^64
      have lim := ok.bounded
      unfold queue tag
      omega
    · intro h
      change tag (queue s.control+1) = 0 at h
      omega
  | wait _ aligned room linked =>
    obtain ⟨low,_,_⟩ := DispatchAtomic.preserved aligned linked
    obtain ⟨nz,_,rfl,_⟩ := DispatchAtomic.enqueue_iff.mp linked
    refine ⟨?_,fun t own => low.trans (ok.owner t own),ok.saved,?_⟩
    · simp only
      omega
    · intro h
      have : tag s.control = 0 := low.symm.trans h
      omega
  | fill own fresh source frame stores =>
    obtain ⟨out,eq,correct⟩ := DispatchWriter.initialized source frame
    rw [stores] at eq
    cases eq
    refine ⟨ok.bounded,ok.owner,?_,fun h => ⟨(ok.zero h).1,rfl⟩⟩
    intro _
    exact congrArg some correct
  | publish own done swap =>
    rw [(DispatchAtomic.release _ (ok.owner _ own)).1] at swap
    cases swap
    exact ⟨by change 0 < 2^64; decide,fun _ h => (nomatch h),fun _ => ok.saved done,fun _ => ⟨rfl,rfl⟩⟩
  | poison own swap =>
    rw [(DispatchAtomic.release _ (ok.owner _ own)).2] at swap
    cases swap
    refine ⟨by change 2 < 2^64; decide,fun _ h => (nomatch h),fun h => (nomatch h),?_⟩
    intro h
    change 2%4 = 0 at h
    omega

theorem sound {noise} (path : Path b tx (new noise) s) : Sound b s := by
  induction path with
  | start => exact initial _ _
  | next _ step ih => exact preserve ih step

/-- An old value with the right low tag but a stale waiter pointer
cannot claim the word. No new writer can start after completion. -/
theorem stale {seen next} (diff : s.control ≠ seen) : claim seen s.control ≠ some next :=
  fun won => diff (DispatchAtomic.claim_iff.mp won).2.1

theorem frozen (ok : Sound b s) (ready : s.control = 0) (step : Step b tx s u) :
    u = s := by
  have zero : tag s.control = 0 := by rw [ready]; rfl
  have absent : ∀ t, s.owner ≠ some t := by
    intro t own
    have := ok.owner t own
    omega
  cases step with
  | idle => rfl
  | win _ won =>
    have := (DispatchAtomic.claim_iff.mp won).1
    omega
  | wait _ _ _ linked =>
    have := (DispatchAtomic.enqueue_iff.mp linked).1
    omega
  | fill own _ _ _ _ => exact (absent _ own).elim
  | publish own _ _ => exact (absent _ own).elim
  | poison own _ => exact (absent _ own).elim

theorem stable (ok : Sound b s) (ready : s.control = 0) (future : Path b tx s u) :
    u = s := by
  induction future with
  | start => rfl
  | next _ step ih =>
    rw [ih] at step
    exact frozen ok ready step

theorem published {noise} (path : Path b tx (new noise) s) (ready : s.control = 0) :
    s.history.head? = some (ExecutorEntry.entry b) := by
  have ok := sound path
  apply ok.saved
  exact (ok.zero (by rw [ready]; rfl)).2

/-- Construct an interleaving with an aligned waiter address. The first claimant loses
its initializer to unwind, then the second wins from POISONED, writes
and publishes. No prior digest or initialized buffer is needed. -/
theorem retry (noise : Hash) (loser winner : Ticket) (sp : Nat)
    (align : sp % 16 = 0) (room : sp+80 ≤ 2^64)
    (input : Source b winner.memory tx winner.stack winner.method)
    (frame : Frame tx winner.stack) :
    ∃ last, Path b tx (new noise) last ∧ last.control = 0 ∧
      last.history = [ExecutorEntry.entry b,noise] := by
  let a : Cell := ⟨1,some loser,false,[noise]⟩
  let q := {a with control := sp+8+1}
  let r : Cell := ⟨2,none,false,[noise]⟩
  let w : Cell := ⟨1,some winner,false,[noise]⟩
  have win : Step b tx (new noise) a := .win (seen := 3) loser rfl
  have wait : Step b tx a q := .wait (seen := 1) (prev := 0) rfl align room rfl
  have running : tag q.control = 1 := by change (sp+8+1)%4 = 1; omega
  have abort : Step b tx q r := .poison (t := loser) rfl (DispatchAtomic.release _ running).2
  have force : Step b tx r w := .win (seen := 2) winner rfl
  obtain ⟨out,store,value⟩ := DispatchWriter.initialized input frame
  let filled := {w with stored := true,history := read out (tx+472) :: w.history}
  have fill : Step b tx w filled := .fill (t := winner) rfl rfl input frame store
  let last : Cell := ⟨0,none,true,filled.history⟩
  have done : Step b tx filled last := .publish (t := winner) (head := 0) rfl rfl rfl
  exact ⟨last,.next (.next (.next (.next (.next (.next .start win) wait) abort) force) fill) done,
    rfl,congrArg (fun x => [x,noise]) value⟩

#print axioms initial
#print axioms exclusive
#print axioms preserve
#print axioms sound
#print axioms stale
#print axioms frozen
#print axioms stable
#print axioms published
#print axioms retry
end Fastpq.Security.DispatchPublication
