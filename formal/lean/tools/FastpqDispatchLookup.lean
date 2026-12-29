import FastpqDispatchCache

/-! Exhibit valid selector inputs for a hit, a cold initialization and a
retry after another initializer unwinds. Only the transaction bytes and
the address layout are fixed. Neither the initial contents of the memo
nor the unused Try slot on a hit need contain a valid digest.

TODO: derive the successful Try frame and scheduling events from the
linked serializer and runtime. These witnesses establish existence in
the publication model, without requiring any particular schedule. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn get_or_try_compute(
namespace Fastpq.Security.DispatchLookup
open DispatchCache (Layout Lookup Returned)
open DispatchPublication (Cell Ticket Path Payload Step new)
open DispatchCopy (Bytes store word_store)
open DispatchAcquire (Sample)
open SourceAdmission (Hash)
set_option maxRecDepth 8192
set_option maxHeartbeats 400000

variable {tx sp : Nat}

/-- The stack reservation for a cold lookup covers all payload writes. -/
theorem frame (h : Layout tx sp) : DispatchWriter.Frame tx (sp-1648) := by
  have := h.apart
  have := h.room
  have := h.warm.upper
  have := h.warm.stack
  exact ⟨by omega,by omega,h.warm.aligned,by omega⟩

/-- Construct a successful Try slot from the streaming writer. The
selector has not yet attempted to claim the synchronization word. -/
theorem source (b : Payload) (tx z : Nat) (scratch : Bytes) :
    ∃ m, DispatchWriter.Source b m tx z .computed := by
  let tag : Bytes := fun i => if i = z+992 then 255 else scratch i
  refine ⟨DispatchDigest.result tag (z+993) (ExecutorEntry.entry b),?_,
    ⟨false,0,.ok ()⟩,?_⟩
  · simp [DispatchDigest.result,tag]
  · rw [DispatchDigest.written,ExecutorMemo.computed]
    rfl

private theorem missSample {s : Cell} (scratch : Bytes) (tx : Nat)
    (nz : s.control ≠ 0) (fits : s.control < 2^64) :
    Sample s (store scratch (tx+504) s.control) tx :=
  ⟨(word_store ..).trans (Nat.mod_eq_of_lt fits),fun h => (nz h).elim⟩

/-- The warm lookup reuses the cold lookup's actual published memory.
The racing lookup starts with a different owner, sees a miss and may
complete through poison and retry. The two successful initializers write
the same value into their respective histories. -/
def Cases (b : Payload) (tx sp : Nat) : Prop :=
  ∀ (noise : Hash) (scratch : Bytes), ∃ cold warm racing : Lookup b tx sp,
    cold.first = new noise ∧ cold.first.control = 3 ∧
    warm.first = cold.joined ∧ warm.before = cold.resume ∧
    warm.first.control = 0 ∧ warm.branch = scratch ∧
    racing.first.control = 1 ∧ racing.joined = cold.joined ∧
    ∃ poisoned, Step b tx racing.first poisoned ∧ poisoned.control = 2 ∧
      Returned b tx poisoned racing.joined

theorem available (b : Payload) (layout : Layout tx sp) : Cases b tx sp := by
  intro noise scratch
  obtain ⟨branch,input⟩ := source b tx (sp-1648) scratch
  obtain ⟨out,stores,_⟩ := DispatchWriter.initialized input (frame layout)
  let winner : Ticket := ⟨1,branch,sp-1648,.computed⟩
  let loser : Ticket := ⟨0,scratch,0,.computed⟩
  let active : Cell := ⟨1,some winner,false,[noise]⟩
  let running : Cell := ⟨1,some loser,false,[noise]⟩
  let poisoned : Cell := ⟨2,none,false,[noise]⟩
  let filled : Cell := ⟨1,some winner,true,[DispatchCompare.read out (tx+472),noise]⟩
  let done : Cell := ⟨0,none,true,filled.history⟩
  have claim : Step b tx (new noise) active := .win (seen := 3) winner rfl
  have other : Step b tx (new noise) running := .win (seen := 3) loser rfl
  have abort : Step b tx running poisoned := .poison (t := loser) (head := 0) rfl rfl
  have retry : Step b tx poisoned active := .win (seen := 2) winner rfl
  have save : Step b tx active filled := .fill (t := winner) rfl rfl input (frame layout) stores
  have finish {s : Cell} (prefixPath : Path b tx s active) : Returned b tx s done :=
    .won (t := winner) (head := 0) (.next prefixPath save) rfl rfl rfl
  have first := finish (.next .start claim)
  obtain ⟨path,zero⟩ := DispatchCache.completed .start first
  obtain ⟨memory,read,_⟩ := DispatchAcquire.available path zero scratch
  let cold : Lookup b tx sp :=
    ⟨noise,new noise,done,done,_,branch,memory,memory,.start,
      missSample scratch tx (by change 3 ≠ 0; decide) (by change 3 < 2^64; decide),
      fun h => (nomatch h),
      fun _ => ⟨input,first⟩,read,.start,read⟩
  let warm : Lookup b tx sp :=
    ⟨noise,done,done,done,memory,scratch,memory,memory,path,read,fun _ => rfl,
      fun h => (h zero).elim,read,.start,read⟩
  let racing : Lookup b tx sp :=
    ⟨noise,running,done,done,_,branch,memory,memory,.next .start other,
      missSample scratch tx (by change 1 ≠ 0; decide) (by change 1 < 2^64; decide),
      fun h => (nomatch h),
      fun _ => ⟨input,finish (.next (.next .start abort) retry)⟩,read,.start,read⟩
  exact ⟨cold,warm,racing,rfl,rfl,rfl,rfl,zero,rfl,rfl,rfl,poisoned,abort,rfl,
    finish (.next .start retry)⟩

#print axioms frame
#print axioms source
#print axioms available
end Fastpq.Security.DispatchLookup
