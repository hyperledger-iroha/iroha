import Iroha.Isi.Soracloud.Assignments

/-!
# Reporter checkpoints of one hosted lease

The lease transition of `write_soracloud_service_lease_usage`, as a function of the report.
-/

namespace Iroha.Isi.Soracloud.Usage

structure Report where
  service : Nat
  version : Nat
  slot : Nat
  incarnation : Nat
  epoch : Nat
  started : Nat
  bytes : Nat
  final : Bool
  nonblank : Bool
  /-- The reporter is a single-signatory account (audit signer). -/
  single : Bool

/-- The reporter's current assignment evidence. -/
structure Evidence where
  placement : Placement
  reconciledAt : Nat

/-- The checkpoint of this reporter, revision, slot, incarnation and epoch. -/
def Report.owns (x : Report) (a : AccountId) (c : Checkpoint) : Bool :=
  c.epoch == x.epoch && c.version == x.version && c.placement.slot == x.slot &&
  c.placement.incarnation == x.incarnation && c.placement.validator == a

/-- Apply `f` to the first element satisfying `p`. -/
def modifyFirst {α : Type} (p : α → Bool) (f : α → α) : List α → List α
  | [] => []
  | x :: xs => if p x then f x :: xs else x :: modifyFirst p f xs

/-- Guards of an update of an existing checkpoint; `active` means currently assigned. -/
def updateOk (x : Report) (c : Checkpoint) (active : Bool) (height : Nat) : Bool :=
  let elapsed := height - c.updatedAt
  let blocks := if x.final then min elapsed 1 else elapsed
  !(active && c.final && !x.final && x.bytes != c.bytes) && decide (c.bytes ≤ x.bytes) &&
  (active || (x.final && !c.final)) &&
  decide (x.bytes - c.bytes ≤ min (blocks * maxEgressPerBlock) maxU64)

/-- Waiting after reassignment cannot increase the terminal allowance beyond one block.
The bound is zero in the same block. -/
theorem terminal_bound {x : Report} {c : Checkpoint} {active : Bool} {height : Nat}
    (h : updateOk x c active height = true) (hf : x.final = true) :
    x.bytes - c.bytes ≤ min (height - c.updatedAt) 1 * maxEgressPerBlock := by
  simp only [updateOk, hf, if_true, Bool.and_eq_true, decide_eq_true_eq] at h
  exact Nat.le_trans h.2 (Nat.min_le_left _ _)

def updated (x : Report) (height : Nat) (c : Checkpoint) : Checkpoint :=
  { c with bytes := x.bytes, updatedAt := height, final := x.final }

def opened (x : Report) (e : Evidence) (epoch height : Nat) : Checkpoint :=
  { epoch := epoch, version := x.version, placement := e.placement, reconciledAt := e.reconciledAt
    bytes := 0, updatedAt := height, final := false }

/-- What the report does to the checkpoints. -/
inductive Outcome where
  /-- Exact repetition: accepted without any write. -/
  | unchanged
  /-- New lease rows before sorting and status refresh; `rolled` for an epoch rollover. -/
  | changed (l : Lease) (rolled : Bool)

/-- `live` are the reporter keys (revision, slot, incarnation, validator) of every current
assignment of the service. -/
def apply (l : Lease) (x : Report) (a : AccountId) (e : Option Evidence) (height : Nat)
    (live : Option (List (List Nat))) : Option Outcome :=
  if x.epoch = l.epoch then
    match l.checkpoints.find? (x.owns a) with
    | some c =>
      if x.bytes = c.bytes ∧ x.final = c.final then some .unchanged
      else if updateOk x c e.isSome height then
        some (.changed { l with
          checkpoints := modifyFirst (x.owns a) (updated x height) l.checkpoints } false)
      else none
    | none =>
      match e with
      | none => none
      | some ev =>
        if x.bytes = 0 ∧ x.final = false ∧ l.checkpoints.length < maxCheckpoints then
          some (.changed { l with checkpoints := l.checkpoints ++ [opened x ev l.epoch height] } false)
        else none
  else
    match e with
    | none => none
    | some ev => do
      let next ← addMax maxU64 l.epoch 1
      if x.epoch = next ∧ x.bytes = 0 ∧ x.final = false ∧ l.checkpoints.length = maxCheckpoints ∧
          l.checkpoints.all (·.final) = true then
        let keys ← live
        if l.checkpoints.any (fun c => keys.contains c.key.tail) then none
        else
          let delta ← addMax maxU128 0 l.checkpointBytes
          let settled ← addMax maxU128 l.settled delta
          some (.changed { l with
            epoch := next, settled := settled, checkpoints := [opened x ev next height] } true)
      else none

def checkShares (l : Lease) (storage : Nat) : Option Lease :=
  if l.allocated storage then some l else none

theorem checkShares_ok {l l' : Lease} {storage : Nat} (h : checkShares l storage = some l') :
    l' = l ∧ l'.allocated storage = true := by
  unfold checkShares at h
  split at h
  · cases h; exact ⟨rfl, by assumption⟩
  · contradiction

/-- Sort, recompute the total, check the slot shares and refresh the status. -/
def finish (l : Lease) (height storage : Nat) : Option Lease := do
  let cs := l.checkpoints.mergeSort (fun x y => !lexLt y.key x.key)
  let l1 := { l with checkpoints := cs }
  let total ← l1.recomputed
  let l2 := { l1 with accounted := total }
  let st ← l2.statusAt height storage
  checkShares { l2 with status := if st = .suspended then l2.status else st } storage

theorem finish_allocated {l l' : Lease} {height storage : Nat}
    (h : finish l height storage = some l') : l'.allocated storage = true := by
  unfold finish at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨_, _, _, _, h⟩ := h
  exact (checkShares_ok h).2

theorem sum_perm {l l' : List Nat} (h : l.Perm l') : l.sum = l'.sum := by
  induction h with
  | nil => rfl
  | cons x _ ih => simp [ih]
  | swap x y l => simp; omega
  | trans _ _ h1 h2 => exact h1.trans h2

theorem finish_spec {l l' : Lease} {height storage : Nat} (h : finish l height storage = some l') :
    l'.epoch = l.epoch ∧ l'.settled = l.settled ∧ l'.started = l.started ∧
    l'.prepaid = l.prepaid ∧ l'.expires = l.expires ∧ l'.accounted = l.settled + l.checkpointBytes ∧
    l'.checkpointBytes = l.checkpointBytes := by
  unfold finish at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨total, ht, st, _, hc⟩ := h
  obtain ⟨rfl, _⟩ := checkShares_ok hc
  have hp : ((l.checkpoints.mergeSort (fun x y => !lexLt y.key x.key)).map (·.bytes)).sum =
      (l.checkpoints.map (·.bytes)).sum :=
    sum_perm ((List.mergeSort_perm _ _).map _)
  have ht := (addMax_eq_some.1 ht).2
  refine ⟨rfl, rfl, rfl, rfl, rfl, ?_, hp⟩
  show total = _
  rw [ht]
  show l.settled + (((l.checkpoints.mergeSort _)).map (·.bytes)).sum = _
  rw [hp]; rfl

theorem modifyFirst_sum {p : Checkpoint → Bool} {f : Checkpoint → Checkpoint} {c : Checkpoint} :
    ∀ {l : List Checkpoint}, l.find? p = some c →
      ((modifyFirst p f l).map (·.bytes)).sum + c.bytes = (l.map (·.bytes)).sum + (f c).bytes
  | [], h => by cases h
  | x :: l, h => by
    unfold modifyFirst
    by_cases hx : p x = true
    · rw [List.find?_cons_of_pos hx] at h
      cases h
      simp only [hx, if_true, List.map_cons, List.sum_cons]; omega
    · rw [List.find?_cons_of_neg hx] at h
      have ih := modifyFirst_sum (f := f) h
      simp only [hx, Bool.false_eq_true, if_false, List.map_cons, List.sum_cons]; omega

/-- Every accepted report keeps the lease incarnation and terms, never lowers the epoch and never
lowers total usage; an epoch rollover moves usage from checkpoints to the settled total exactly. -/
theorem apply_spec {l l' : Lease} {x : Report} {a : AccountId} {e : Option Evidence} {height : Nat}
    {live : Option (List (List Nat))} {rolled : Bool}
    (h : apply l x a e height live = some (.changed l' rolled)) :
    l'.started = l.started ∧ l'.prepaid = l.prepaid ∧ l'.expires = l.expires ∧
    l'.status = l.status ∧ l.settled + l.checkpointBytes ≤ l'.settled + l'.checkpointBytes ∧
    (rolled = true → l'.epoch = l.epoch + 1 ∧ l'.settled = l.settled + l.checkpointBytes ∧
      l'.checkpointBytes = 0 ∧ ∀ c ∈ l.checkpoints, c.final = true) ∧
    (rolled = false → l'.epoch = l.epoch ∧ l'.settled = l.settled) := by
  unfold apply at h
  split at h
  · split at h
    · rename_i c hc
      split at h
      · cases h
      · split at h
        · rename_i hok
          cases h
          have hs := modifyFirst_sum (f := updated x height) hc
          simp only [updateOk, Bool.and_eq_true, decide_eq_true_eq] at hok
          refine ⟨rfl, rfl, rfl, rfl, ?_, by simp, fun _ => ⟨rfl, rfl⟩⟩
          have hle := hok.1.1.2
          change _ + c.bytes = _ + x.bytes at hs
          show l.settled + (l.checkpoints.map (·.bytes)).sum ≤
            l.settled + ((modifyFirst _ _ l.checkpoints).map (·.bytes)).sum
          omega
        · cases h
    · split at h
      · cases h
      · split at h
        · cases h
          refine ⟨rfl, rfl, rfl, rfl, ?_, by simp, fun _ => ⟨rfl, rfl⟩⟩
          show l.settled + _ ≤ l.settled + _
          simp [Lease.checkpointBytes, opened]
        · cases h
  · split at h
    · cases h
    · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
      obtain ⟨next, hn, h⟩ := h
      split at h
      · rename_i hg
        simp only [Option.bind_eq_some_iff] at h
        obtain ⟨keys, _, h⟩ := h
        split at h
        · cases h
        · simp only [Option.bind_eq_some_iff, Option.some.injEq, Outcome.changed.injEq] at h
          obtain ⟨delta, hd, settled, hs, rfl, rfl⟩ := h
          have hd := (addMax_eq_some.1 hd).2
          have hs := (addMax_eq_some.1 hs).2
          refine ⟨rfl, rfl, rfl, rfl, ?_, fun _ => ⟨(addMax_eq_some.1 hn).2, ?_, rfl, ?_⟩, by simp⟩
          · show _ ≤ settled + 0; omega
          · show settled = _; omega
          · exact List.all_eq_true.1 hg.2.2.2.2
      · cases h

end Iroha.Isi.Soracloud.Usage
