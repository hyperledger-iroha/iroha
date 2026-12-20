import Std

/-! Projection of the production driver's persist-before-effect barrier. Sequences
are the unsigned values supplied by the write queue. Each action keeps its full
identity as an opaque id, its fetch source's equality class, and the result of
Rust's payload_bytes. Arithmetic on retained bytes saturates at u64 boundaries.
The dropped counter counts completed removals and assumes its increment fits.
Admission and release describe calls to the kernel's effect handler. -/
namespace Sumeragi.DriverBarrier

inductive Kind where
  | PersistSafety | StoreBody | Send | Broadcast | BuildControlWitness
  | DriveApplicationControl | ReceiveApplicationControl | BuildPayload | AuthorPayload
  | RecoverProposalAdmission | AcquirePayload | ReceivePayloadChunk | DisseminatePayload
  | Execute | DiscardExecution | CommitBlock | FetchPayload | ServePayload | ServeBlocks
  | PayloadRejected | ReportEvidence | LocalFault | Halt
  deriving DecidableEq, Repr, Inhabited

structure Action where
  kind : Kind
  source : Nat := 0
  id : Nat := 0
  bytes : Nat := 0
  deriving DecidableEq, Repr, Inhabited

private def exemptKinds : List Kind := [.PersistSafety, .StoreBody, .Execute, .DiscardExecution,
  .BuildPayload, .RecoverProposalAdmission, .AuthorPayload, .AcquirePayload, .ReceivePayloadChunk,
  .BuildControlWitness, .DriveApplicationControl, .ReceiveApplicationControl, .PayloadRejected, .LocalFault]
private def droppableKinds : List Kind :=
  [.Send, .Broadcast, .DisseminatePayload, .ServeBlocks, .ServePayload]

def gated (a : Action) := !exemptKinds.contains a.kind
def droppable (a : Action) := droppableKinds.contains a.kind
/-- These effects survive both pressure eviction and replacement of duplicate fetches. -/
def protectedEffect (a : Action) := gated a && !droppable a && a.kind != .FetchPayload

abbrev Entry := Nat × Action

structure State where
  pending : Option Nat := none
  held : List Entry := []
  bytes : Nat := 0
  dropped : Nat := 0
  effectsLimit : Nat := 1024
  bytesLimit : Nat := 32 * 2^20
  deriving Repr, Inhabited

private inductive Comparison where | le | ge | gt
private def Comparison.test : Comparison → Nat → Nat → Bool
  | .le, a, b => decide (a ≤ b)
  | .ge, a, b => decide (a ≥ b)
  | .gt, a, b => decide (a > b)
private def Comparison.rust : Comparison → String
  | .le => " <= "
  | .ge => " >= "
  | .gt => " > "
private def remapOrder := Comparison.ge
private def limitOrder := Comparison.gt
private def releaseOrder := Comparison.le

def persisting (s : State) (seq : Nat) := {s with pending := some seq}

/-- A queued body write that the next gated effect must follow (§7.4 body durability). -/
def awaiting (s : State) (seq : Nat) := {s with pending := some (s.pending.elim seq (max · seq))}

def later (old new seq : Nat) := if remapOrder.test seq old then max seq new else seq

def superseded (s : State) (old new : Nat) : State :=
  {s with pending := s.pending.map (later old new),
          held := s.held.map (fun e => (later old new e.1, e.2))}

private def keepFetch (a : Action) (e : Entry) :=
  !(a.kind == .FetchPayload && e.2.kind == .FetchPayload && e.2.source == a.source)

private def removable (e : Entry) := droppable e.2
private def protectedEntry (e : Entry) := protectedEffect e.2

private def overLimit (s : State) :=
  limitOrder.test s.held.length s.effectsLimit || limitOrder.test s.bytes s.bytesLimit

private theorem shorter (xs : List Entry) (e : Entry) (h : xs.find? removable = some e) :
    (xs.eraseP removable).length < xs.length := by
  have mem := List.mem_of_find?_eq_some h
  have has := List.any_eq_true.mpr ⟨e, mem, List.find?_some h⟩
  have pos := List.length_pos_of_mem mem
  rw [List.length_eraseP, if_pos has]
  omega

/-- Remove the first droppable entry on each iteration while either limit is
exceeded. A queue of entirely protected entries may exceed either limit. -/
private def trim (s : State) : State :=
  if overLimit s then
    match _h : s.held.find? removable with
    | none => s
    | some e => trim {s with held := s.held.eraseP removable, bytes := s.bytes - e.2.bytes,
                             dropped := s.dropped + 1}
  else s
termination_by s.held.length
decreasing_by exact shorter _ _ _h

def hold (s : State) (seq : Nat) (a : Action) : State :=
  trim {s with held := (s.held.filter (keepFetch a)) ++ [(seq, a)],
               bytes := min (2^64-1) (s.bytes + a.bytes)}

/-- A non-fetch action with capacity neither coalesces nor evicts prior work. -/
theorem holdWithinLimits {s : State} {seq : Nat} {a : Action}
    (notFetch : a.kind ≠ .FetchPayload) (count : s.held.length + 1 ≤ s.effectsLimit)
    (bytes : s.bytes + a.bytes ≤ s.bytesLimit) :
    (hold s seq a).held = s.held ++ [(seq,a)] := by
  have keep (e : Entry) : keepFetch a e = true := by simp [keepFetch, notFetch]
  have kept : s.held.filter (keepFetch a) = s.held := List.filter_eq_self.mpr (fun e _ => keep e)
  unfold hold
  rw [kept, trim]
  have fits : min (2^64-1) (s.bytes + a.bytes) ≤ s.bytesLimit := by omega
  simp [overLimit, limitOrder, Comparison.test, Nat.not_lt_of_ge count, Nat.not_lt_of_ge fits]

theorem holdBroadcastWithinLimits {s : State} {seq : Nat} {a : Action}
    (broadcast : a.kind = .Broadcast) (count : s.held.length + 1 ≤ s.effectsLimit)
    (bytes : s.bytes + a.bytes ≤ s.bytesLimit) :
    (hold s seq a).held = s.held ++ [(seq,a)] :=
  holdWithinLimits (by simp [broadcast]) count bytes

def admit (s : State) (a : Action) : State × Option Action :=
  match s.pending with
  | some seq => if gated a then (hold s seq a, none) else (s, some a)
  | none => (s, some a)

private def covered (durable : Nat) (e : Entry) := releaseOrder.test e.1 durable

def releasePrefix (s : State) (durable : Nat) := s.held.takeWhile (covered durable)
def release (s : State) (durable : Nat) : State × List Action :=
  let released := releasePrefix s durable
  let pending := if s.pending.any (fun seq => releaseOrder.test seq durable) then none else s.pending
  ({s with pending, held := s.held.dropWhile (covered durable),
           bytes := released.foldl (fun bytes e => bytes - e.2.bytes) s.bytes}, released.map Prod.snd)

theorem later_ge (old new seq : Nat) : seq ≤ later old new seq := by
  simp only [later, remapOrder, Comparison.test]
  split <;> omega

theorem supersededWait (old new seq : Nat) (affected : old ≤ seq) : new ≤ later old new seq := by
  simp [later, remapOrder, Comparison.test, affected, Nat.le_max_right]

theorem later_cases (old new seq : Nat) : later old new seq = seq ∨ later old new seq = new := by
  simp only [later, remapOrder, Comparison.test]
  split <;> omega

theorem later_mono (old new : Nat) {a b : Nat} (h : a ≤ b) :
    later old new a ≤ later old new b := by
  simp only [later, remapOrder, Comparison.test, decide_eq_true_eq]
  split <;> split <;> omega

private theorem keep_not_removable (e : Entry) (drop : removable e = true) :
    protectedEntry e = false := by simp [protectedEntry, protectedEffect, removable] at *; simp [drop]

private theorem protected_erase (xs : List Entry) :
    (xs.eraseP removable).filter protectedEntry = xs.filter protectedEntry := by
  induction xs with
  | nil => rfl
  | cons e es ih =>
    by_cases h : removable e = true
    · simp [h, keep_not_removable e h]
    · cases hp : protectedEntry e <;> simp [h, hp, ih]

private theorem trimSpec (s : State) : (trim s).held.Sublist s.held ∧
    (trim s).held.filter protectedEntry = s.held.filter protectedEntry ∧
    (trim s).pending = s.pending ∧
    (overLimit (trim s) = false ∨ (trim s).held.find? removable = none) := by
  fun_induction trim s with
  | case1 s over h => simp [h]
  | case2 s over e h ih =>
    exact ⟨ih.1.trans List.eraseP_sublist, ih.2.1.trans (protected_erase _), ih.2.2⟩
  | case3 s under => simp [under]

theorem holdSublist (s : State) (seq : Nat) (a : Action) :
    (hold s seq a).held.Sublist (s.held ++ [(seq, a)]) :=
  (trimSpec _).1.trans (List.filter_sublist.append_right _)

private theorem protected_kept (xs : List Entry) (a : Action) :
    (xs.filter (keepFetch a)).filter protectedEntry = xs.filter protectedEntry := by
  induction xs with
  | nil => rfl
  | cons e es ih =>
    by_cases h : keepFetch a e = true
    · cases hp : protectedEntry e <;> simp [h, hp, ih]
    · have fields : (a.kind = .FetchPayload ∧ e.2.kind = .FetchPayload) ∧ e.2.source = a.source := by
        simpa [keepFetch] using h
      have isFetch := fields.1.2
      have skip : protectedEntry e = false := by simp [protectedEntry, protectedEffect, isFetch]
      simp [h, skip, ih]

/-- Protected effects and their relative order survive adding an arbitrary
action, even if byte or count pressure drops all droppable messages. -/
theorem holdProtected (s : State) (seq : Nat) (a : Action) :
    (hold s seq a).held.filter protectedEntry = (s.held ++ [(seq,a)]).filter protectedEntry := by
  unfold hold
  rw [(trimSpec _).2.1]
  simp only [List.filter_append, protected_kept]

theorem holdPending (s : State) (seq : Nat) (a : Action) :
    (hold s seq a).pending = s.pending := (trimSpec _).2.2.1

theorem heldOnAdmit (s : State) (seq : Nat) (a : Action)
    (p : s.pending = some seq) (g : gated a = true) :
    admit s a = (hold s seq a, none) := by simp [admit, p, g]

theorem admitImmediate (s : State) (a : Action) :
    (admit s a).2 = some a ↔ s.pending = none ∨ gated a = false := by
  cases h : s.pending <;> cases g : gated a <;> simp [admit, h, g]

/-- The sequence-tagged released entries form an initial segment. -/
theorem releasePartition (s : State) (durable : Nat) :
    releasePrefix s durable ++ (release s durable).1.held = s.held :=
  List.takeWhile_append_dropWhile

theorem releaseCovered (s : State) (durable n : Nat) (a : Action)
    (inBatch : (n,a) ∈ releasePrefix s durable) : n ≤ durable := by
  have ok (xs : List Entry) (e : Entry) (he : e ∈ xs.takeWhile (covered durable)) : covered durable e := by
    induction xs with
    | nil => simp at he
    | cons x xs ih =>
      cases h : covered durable x <;> simp [h] at he
      rcases he with rfl | he
      · exact h
      · exact ih he
  exact of_decide_eq_true (ok _ _ inBatch)

theorem releasedActions (s : State) (durable : Nat) :
    (release s durable).2 = (releasePrefix s durable).map Prod.snd := rfl

theorem releaseAll (s : State) (durable : Nat) (allCovered : ∀ e ∈ s.held, e.1 ≤ durable) :
    (release s durable).2 = s.held.map Prod.snd ∧ (release s durable).1.held = [] := by
  have h : ∀ e ∈ s.held, covered durable e := fun e he => decide_eq_true (allCovered e he)
  have hp := List.takeWhile_append_of_pos (l₂ := []) h
  have hs := List.dropWhile_append_of_pos (l₂ := []) h
  simp only [List.append_nil, List.takeWhile_nil] at hp
  simp only [List.append_nil, List.dropWhile_nil] at hs
  simp [release, releasePrefix, hp, hs]

/-- Queue order and the barrier's current upper bound on every held effect. -/
structure Invariant (s : State) : Prop where
  ordered : s.held.Pairwise (fun a b => a.1 ≤ b.1)
  waiting : ∀ e ∈ s.held, ∃ pending, s.pending = some pending ∧ e.1 ≤ pending

theorem initialInvariant (count bytes : Nat) :
    Invariant { effectsLimit := count, bytesLimit := bytes } := by constructor <;> simp

theorem persistingInvariant (s : State) (seq : Nat) (inv : Invariant s)
    (newest : ∀ n ∈ s.pending, n ≤ seq) : Invariant (persisting s seq) := by
  refine ⟨inv.ordered, ?_⟩
  intro e he
  obtain ⟨last, h, upper⟩ := inv.waiting e he
  exact ⟨seq, rfl, Nat.le_trans upper (newest _ (by simp [h]))⟩

theorem awaitingInvariant (s : State) (seq : Nat) (inv : Invariant s) :
    Invariant (awaiting s seq) := by
  refine ⟨inv.ordered, ?_⟩
  intro e he
  obtain ⟨last, h, upper⟩ := inv.waiting e he
  exact ⟨max last seq, by simp [awaiting, h], Nat.le_trans upper (Nat.le_max_left _ _)⟩

theorem awaiting_pending (s : State) (seq : Nat) :
    (awaiting s seq).pending = some (s.pending.elim seq (max · seq)) := rfl

theorem supersededInvariant (s : State) (old new : Nat) (inv : Invariant s) :
    Invariant (superseded s old new) := by
  constructor
  · apply List.pairwise_map.mpr
    exact inv.ordered.imp (fun h => later_mono old new h)
  · intro e he
    obtain ⟨x, mem, rfl⟩ := List.mem_map.mp he
    obtain ⟨p, hp, bound⟩ := inv.waiting x mem
    exact ⟨later old new p, by simp [superseded, hp], later_mono old new bound⟩

theorem admitInvariant (s : State) (a : Action) (inv : Invariant s) : Invariant (admit s a).1 := by
  cases p : s.pending with
  | none => simpa [admit, p] using inv
  | some seq =>
    by_cases g : gated a = true
    · rw [heldOnAdmit s seq a p g]
      change Invariant (hold s seq a)
      have bound (e : Entry) (he : e ∈ s.held) : e.1 ≤ seq := by
        obtain ⟨n, hn, upper⟩ := inv.waiting e he
        have eq := Option.some.inj (hn.symm.trans p)
        omega
      have sub := holdSublist s seq a
      refine ⟨List.Pairwise.sublist sub (?_), ?_⟩
      · simp [List.pairwise_append, inv.ordered]
        exact fun n x hx => bound (n,x) hx
      · intro e he
        have mem := sub.subset he
        refine ⟨seq, (holdPending ..).trans p, ?_⟩
        simp only [List.mem_append, List.mem_singleton] at mem
        rcases mem with old | rfl
        · exact bound e old
        · exact Nat.le_refl _
    · simpa [admit, p, g] using inv

theorem releaseInvariant (s : State) (durable : Nat) (inv : Invariant s) :
    Invariant (release s durable).1 := by
  have sub : (release s durable).1.held.Sublist s.held := List.dropWhile_sublist _
  refine ⟨List.Pairwise.sublist sub inv.ordered, ?_⟩
  intro e he
  obtain ⟨n, hn, upper⟩ := inv.waiting e (sub.subset he)
  by_cases done_ : n ≤ durable
  · have allCovered (x : Entry) (hx : x ∈ s.held) : x.1 ≤ durable := by
      obtain ⟨n', hn', upper'⟩ := inv.waiting x hx
      have eq : n' = n := Option.some.inj (hn'.symm.trans hn)
      omega
    simp [(releaseAll s durable allCovered).2] at he
  · exact ⟨n, by simp [release, hn, releaseOrder, Comparison.test, done_], upper⟩

/-- A pending record acknowledged by the ordered writer suffices to drain all
remaining effects, in their original order. -/
theorem releasePending (s : State) (pending durable : Nat) (inv : Invariant s)
    (waiting : s.pending = some pending) (written : pending ≤ durable) :
    (release s durable).2 = s.held.map Prod.snd ∧ (release s durable).1.held = [] := by
  apply releaseAll
  intro e he
  obtain ⟨seq, same, bound⟩ := inv.waiting e he
  have := Option.some.inj (same.symm.trans waiting)
  omega

theorem admitPending (s : State) (a : Action) : (admit s a).1.pending = s.pending := by
  cases h : s.pending <;> cases g : gated a <;> simp [admit, h, g, holdPending]

theorem release_pending (s : State) (d : Nat) :
    (release s d).1.pending = s.pending.filter (fun n => decide (d < n)) := by
  cases h : s.pending with
  | none => simp [release, h]
  | some n =>
    by_cases covered : n ≤ d <;>
      simp [release, h, releaseOrder, Comparison.test, Option.filter, covered, Nat.not_lt_of_ge,
        Nat.lt_of_not_ge]

theorem releaseAbove (s : State) (durable : Nat) (inv : Invariant s)
    {e : Entry} (mem : e ∈ (release s durable).1.held) : durable < e.1 := by
  have above (xs : List Entry) (sorted : xs.Pairwise (fun a b => a.1 ≤ b.1))
      (member : e ∈ xs.dropWhile (covered durable)) : durable < e.1 := by
    induction xs with
    | nil => simp at member
    | cons x xs ih =>
      obtain ⟨first, rest⟩ := List.pairwise_cons.mp sorted
      by_cases h : x.1 ≤ durable
      · apply ih rest
        simpa [covered, releaseOrder, Comparison.test, h] using member
      · simp [covered, releaseOrder, Comparison.test, h] at member
        rcases member with rfl | tail
        · omega
        · have bound := first e tail
          omega
  exact above s.held inv.ordered mem

theorem release_noop (s : State) (d : Nat) (held : ∀ e ∈ s.held, d < e.1)
    (pending : ∀ seq ∈ s.pending, d < seq) : release s d = (s, []) := by
  have hold : s.held.takeWhile (covered d) = [] ∧ s.held.dropWhile (covered d) = s.held := by
    cases h : s.held with
    | nil => simp
    | cons x xs =>
      have bound := held x (by simp [h])
      simp [covered, releaseOrder, Comparison.test, Nat.not_le_of_gt bound]
  have p : s.pending.any (fun seq => releaseOrder.test seq d) = false := by
    cases h : s.pending with
    | none => rfl
    | some n =>
      have bound := pending n (by simp [h])
      simp [releaseOrder, Comparison.test, Nat.not_le_of_gt bound]
  simp [release, releasePrefix, hold.1, hold.2, p]

theorem releaseOrdered (s : State) (durable : Nat) (inv : Invariant s) :
    releasePrefix s durable = s.held.filter (covered durable) := by
  have split := releasePartition s durable
  have prefixOk : ∀ e ∈ releasePrefix s durable, covered durable e = true := by
    rintro ⟨n,a⟩ he
    exact decide_eq_true (releaseCovered s durable n a he)
  have suffixLate : ∀ e ∈ (release s durable).1.held, ¬ covered durable e = true := by
    intro e he
    have later := releaseAbove s durable inv he
    simp [covered, releaseOrder, Comparison.test, Nat.not_le_of_gt later]
  calc
    _ = (releasePrefix s durable ++ (release s durable).1.held).filter (covered durable) := by
      rw [List.filter_append, List.filter_eq_self.mpr prefixOk, List.filter_eq_nil_iff.mpr suffixLate]
      simp
    _ = _ := congrArg (List.filter (covered durable)) split

/-- Held effects whose delivery policy retains every occurrence. -/
def protectedHeld (s : State) := (s.held.map Prod.snd).filter protectedEffect

theorem protectedHeld_hold (s : State) (seq : Nat) (a : Action) :
    protectedHeld (hold s seq a) = protectedHeld s ++ [a].filter protectedEffect := by
  have h := congrArg (List.map Prod.snd) (holdProtected s seq a)
  cases keep : protectedEffect a <;>
    simpa only [protectedHeld, List.filter_map, protectedEntry, Function.comp_def,
      List.filter_append, List.map_append, List.filter_cons, List.filter_nil,
      keep, Bool.false_eq_true, if_false, if_true, List.map_cons, List.map_nil] using h

private theorem offerConservation (s : State) (a : Action) (inv : Invariant s) :
    (admit s a).2.toList.filter protectedEffect ++ protectedHeld (admit s a).1 =
      protectedHeld s ++ [a].filter protectedEffect := by
  cases h : s.pending with
  | none =>
    have empty : s.held = [] := by
      apply List.eq_nil_iff_forall_not_mem.mpr
      intro e he
      obtain ⟨n, waiting, _⟩ := inv.waiting e he
      simp [h] at waiting
    simp [admit, h, protectedHeld, empty]
  | some seq =>
    by_cases g : gated a = true
    · simp [admit, h, g, protectedHeld_hold]
    · have unprotected : protectedEffect a = false := by simp [protectedEffect, g]
      simp [admit, h, g, unprotected]

private theorem releaseConservation (s : State) (d : Nat) :
    (release s d).2.filter protectedEffect ++ protectedHeld (release s d).1 = protectedHeld s := by
  have eq := congrArg (fun xs : List Entry => (xs.map Prod.snd).filter protectedEffect)
    (releasePartition s d)
  simpa only [protectedHeld, releasedActions, List.map_append, List.filter_append] using eq

/-- An arbitrary finite driver-barrier history. Its two logs keep precisely the
admitted input actions and the actions returned to the kernel, including duplicates. -/
inductive History (start : State) : List Action → List Action → State → Prop
  | initial : History start [] [] start
  | persist (prior : History start ins outs s) (seq : Nat) (fresh : ∀ n ∈ s.pending, n ≤ seq) :
      History start ins outs (persisting s seq)
  | replace (prior : History start ins outs s) (old new : Nat) :
      History start ins outs (superseded s old new)
  | offer (prior : History start ins outs s) (a : Action) :
      History start (ins ++ [a]) (outs ++ (admit s a).2.toList) (admit s a).1
  | acknowledge (prior : History start ins outs s) (d : Nat) :
      History start ins (outs ++ (release s d).2) (release s d).1

/-- For CommitBlock, ReportEvidence and Halt, the published prefix followed by
the remaining queue equals the input history, in order and with multiplicity. -/
theorem History.conservation {start ins outs finish} (history : History start ins outs finish)
    (initial : Invariant start) :
    Invariant finish ∧ outs.filter protectedEffect ++ protectedHeld finish =
      protectedHeld start ++ ins.filter protectedEffect := by
  induction history with
  | initial => simp [initial]
  | persist _ seq fresh ih => exact ⟨persistingInvariant _ seq ih.1 fresh, ih.2⟩
  | replace _ old new ih =>
    refine ⟨supersededInvariant _ old new ih.1, ?_⟩
    simpa only [protectedHeld, superseded, List.map_map, Function.comp_def] using ih.2
  | offer _ a ih =>
    refine ⟨admitInvariant _ a ih.1, ?_⟩
    simp only [List.filter_append, List.append_assoc]
    rw [offerConservation _ _ ih.1, ← List.append_assoc, ih.2, List.append_assoc]
  | acknowledge _ d ih =>
    refine ⟨releaseInvariant _ d ih.1, ?_⟩
    rw [List.filter_append, List.append_assoc, releaseConservation, ih.2]

/-- Once a final acknowledgement drains a history beginning empty, every
protected effect has been returned to the kernel exactly in its input order. -/
theorem History.drained {start ins outs finish} (history : History start ins outs finish)
    (initial : Invariant start) (empty : start.held = []) (drained : finish.held = []) :
    outs.filter protectedEffect = ins.filter protectedEffect := by
  simpa [protectedHeld, empty, drained] using (history.conservation initial).2

/-- Exactly these three gated variants survive both pressure and fetch coalescing. -/
theorem protected_iff (a : Action) : protectedEffect a = true ↔
    a.kind = .CommitBlock ∨ a.kind = .ReportEvidence ∨ a.kind = .Halt := by
  obtain ⟨k, source, id, bytes⟩ := a
  change (!exemptKinds.contains k && !droppableKinds.contains k && k != .FetchPayload) = true ↔
    k = .CommitBlock ∨ k = .ReportEvidence ∨ k = .Halt
  cases k <;> decide

/-- All gated effects, including retransmitted votes that may be evicted. -/
def gatedHeld (s : State) := (s.held.map Prod.snd).filter gated

private theorem offerOrder (s : State) (a : Action) (inv : Invariant s) :
    ((admit s a).2.toList.filter gated ++ gatedHeld (admit s a).1).Sublist
      (gatedHeld s ++ [a].filter gated) := by
  cases h : s.pending with
  | none =>
    have empty : s.held = [] := by
      apply List.eq_nil_iff_forall_not_mem.mpr
      intro e he
      obtain ⟨n, waiting, _⟩ := inv.waiting e he
      simp [h] at waiting
    simp [admit, h, gatedHeld, empty]
  | some seq =>
    by_cases g : gated a = true
    · rw [heldOnAdmit s seq a h g]
      have sub := ((holdSublist s seq a).map Prod.snd).filter gated
      simpa only [gatedHeld, List.map_append, List.map_cons, List.map_nil, List.filter_append,
        Option.toList_none, List.filter_nil, List.nil_append] using sub
    · simp [admit, h, g]

/-- O1 for the gated outputs: pressure eviction and same-source fetch replacement
may omit earlier actions. They cannot create, duplicate or reorder the survivors. -/
theorem History.returnedInOrder {start ins outs finish} (history : History start ins outs finish)
    (initial : Invariant start) :
    (outs.filter gated ++ gatedHeld finish).Sublist (gatedHeld start ++ ins.filter gated) := by
  induction history with
  | initial => simp
  | persist _ _ _ ih => exact ih
  | replace _ old new ih =>
    simpa only [gatedHeld, superseded, List.map_map, Function.comp_def] using ih
  | @offer xs ys s prior a ih =>
    have now := (offerOrder s a (prior.conservation initial).1).append_left (ys.filter gated)
    have then_ := ih.append_right ([a].filter gated)
    simp only [List.filter_append, List.append_assoc] at now then_ ⊢
    exact now.trans then_
  | @acknowledge xs ys s prior d ih =>
    have eq := congrArg (fun entries : List Entry => (entries.map Prod.snd).filter gated)
      (releasePartition s d)
    have split : (release s d).2.filter gated ++ gatedHeld (release s d).1 = gatedHeld s := by
      simpa only [gatedHeld, releasedActions, List.map_append, List.filter_append] using eq
    rw [List.filter_append, List.append_assoc, split]
    exact ih

def Kind.rustName : Kind → String
  | .PersistSafety => "PersistSafety"
  | .StoreBody => "StoreBody"
  | .Send => "Send"
  | .Broadcast => "Broadcast"
  | .BuildControlWitness => "BuildControlWitness"
  | .DriveApplicationControl => "DriveApplicationControl"
  | .ReceiveApplicationControl => "ReceiveApplicationControl"
  | .BuildPayload => "BuildPayload"
  | .AuthorPayload => "AuthorPayload"
  | .RecoverProposalAdmission => "RecoverProposalAdmission"
  | .AcquirePayload => "AcquirePayload"
  | .ReceivePayloadChunk => "ReceivePayloadChunk"
  | .DisseminatePayload => "DisseminatePayload"
  | .Execute => "Execute"
  | .DiscardExecution => "DiscardExecution"
  | .CommitBlock => "CommitBlock"
  | .FetchPayload => "FetchPayload"
  | .ServePayload => "ServePayload"
  | .ServeBlocks => "ServeBlocks"
  | .PayloadRejected => "PayloadRejected"
  | .ReportEvidence => "ReportEvidence"
  | .LocalFault => "LocalFault"
  | .Halt => "Halt"

/-- The variant order is compared to the owning Rust Action declaration. -/
def allKinds : List Kind := [
  .PersistSafety, .StoreBody, .Send, .Broadcast, .BuildControlWitness, .DriveApplicationControl,
  .ReceiveApplicationControl, .BuildPayload, .AuthorPayload, .RecoverProposalAdmission,
  .AcquirePayload, .ReceivePayloadChunk, .DisseminatePayload, .Execute, .DiscardExecution,
  .CommitBlock, .FetchPayload, .ServePayload, .ServeBlocks, .PayloadRejected, .ReportEvidence,
  .LocalFault, .Halt]

def actionNames := allKinds.map Kind.rustName

theorem allKinds_complete (kind : Kind) : kind ∈ allKinds := by cases kind <;> decide
theorem actionNames_unique : actionNames.Nodup := by decide

private def Kind.pattern (k : Kind) : String :=
  "Action::" ++ k.rustName ++
    (if [.PersistSafety, .LocalFault, .ReportEvidence, .Halt].contains k then "(_)" else " { .. }")

private def alternatives (ks : List Kind) := String.intercalate " | " (ks.map Kind.pattern)

def gatedRust := "pub fn gated(action: &Action) -> bool { !matches!(action, " ++ alternatives exemptKinds ++ ") }"
def droppableRust := "pub fn droppable(action: &Action) -> bool { matches!(action, " ++ alternatives droppableKinds ++ ") }"

def persistingRust := "pub fn persisting(&mut self, seq: u64) { self.pending = Some(seq); }"
def awaitingRust := "pub fn awaiting(&mut self, seq: u64) {
  self.pending = Some(self.pending.map_or(seq, |pending| pending.max(seq))); }"
def supersededRust := "pub fn superseded(&mut self, old: u64, new: u64) {
  let later = |seq: u64| if seq" ++ remapOrder.rust ++ "old { seq.max(new) } else { seq };
  for (seq, _) in &mut self.held { *seq = later(*seq); }
  self.pending = self.pending.map(later); }"

def admitRust := "pub fn admit(&mut self, action: Action) -> Option<Action> {
  match self.pending { Some(seq) if gated(&action) => { self.hold(seq, action); None }
  _ => Some(action), } }"

def holdRust := "fn hold(&mut self, seq: u64, action: Action) {
  if let Action::FetchPayload { source, .. } = &action { let wanted = source;
    self.held.retain(|(_, held)| !matches!(held, Action::FetchPayload { source, .. } if source == wanted),); }
  self.bytes = self.bytes.saturating_add(payload_bytes(&action));
  self.held.push_back((seq, action));
  while self.held.len()" ++ limitOrder.rust ++ "self.limits.effects || self.bytes" ++ limitOrder.rust ++ "self.limits.payload_bytes {
    let Some(index) = self.held.iter().position(|(_, held)| droppable(held)) else { break; };
    if let Some((_, dropped)) = self.held.remove(index) {
      self.bytes = self.bytes.saturating_sub(payload_bytes(&dropped));
      self.dropped += 1;
    }
  }
}"

def releaseRust := "pub fn release(&mut self, durable: u64) -> Vec<Action> {
  if self.pending.is_some_and(|seq| seq" ++ releaseOrder.rust ++ "durable) { self.pending = None; }
  let mut released = Vec::new();
  while self.held.front().is_some_and(|(seq, _)| *seq" ++ releaseOrder.rust ++ "durable) {
    if let Some((_, action)) = self.held.pop_front() {
      self.bytes = self.bytes.saturating_sub(payload_bytes(&action));
      released.push(action);
    }
  }
  released
}"

/-! Timeout votes carry no charged bulk data under message_payload_bytes.
This value counts retained bulk payload, independently of encoded vote length.
The source gate checks both complete match expressions, including every arm
that precedes the wildcard and the Broadcast delegation to this function. -/
def timeoutPayloadBytes : Nat := 0

private def messagePayloadBytesRust := "pub fn message_payload_bytes(msg: &WireMessage) -> u64 {
  let len = |bytes: usize| u64::try_from(bytes).unwrap_or(u64::MAX);
  let manifest = |m: &iroha_sumeragi::message::PayloadManifest| {
    len(m.availability.as_slice().len()).saturating_add(len(iroha_sumeragi::types::MAX_CONTROL_WITNESS_BYTES)) };
  match msg {
    WireMessage::Proposal(p) => len(p.availability.as_slice().len())
      .saturating_add(len(iroha_sumeragi::types::MAX_CONTROL_WITNESS_BYTES)),
    WireMessage::PayloadManifest(m) => manifest(m),
    WireMessage::PayloadChunk(chunk) => len(chunk.bytes.as_slice().len()),
    WireMessage::ApplicationControl(_) => len(iroha_sumeragi::types::MAX_CONTROL_WITNESS_BYTES),
    WireMessage::SyncResponse(r) => r.blocks.iter().map(|entry| manifest(&entry.manifest))
      .fold(0, u64::saturating_add), _ => " ++ toString timeoutPayloadBytes ++ ", } }"

private def payloadBytesRust := "fn payload_bytes(action: &Action) -> u64 { match action {
  Action::Send { msg, .. } | Action::Broadcast { msg, .. } => message_payload_bytes(msg),
  Action::CommitBlock { block, .. } | Action::DisseminatePayload { body: block, .. } => {
    (block.payload().as_slice().len() as u64).saturating_add(block.availability().as_slice().len() as u64)
      .saturating_add(iroha_sumeragi::types::MAX_CONTROL_WITNESS_BYTES as u64) }
  _ => 0, } }"

def rustRules : List (String × String) :=
  [("gated", gatedRust), ("droppable", droppableRust), ("persisting", persistingRust),
   ("awaiting", awaitingRust),
   ("superseded", supersededRust), ("admit", admitRust), ("hold", holdRust), ("release", releaseRust),
   ("messagePayloadBytes", messagePayloadBytesRust), ("payloadBytes", payloadBytesRust)]

/-- Interleaved sends can be dropped under pressure; Commit and Halt remain
held through a stale acknowledgement and release in emission order. -/
example : let commit : Action := { kind := .CommitBlock, id := 1 }
    let halt : Action := { kind := .Halt, id := 2 }
    let vote : Action := { kind := .Send, id := 3 }
    let s₀ := persisting { effectsLimit := 1, bytesLimit := 0 } 5
    let s₁ := (admit ((admit s₀ vote).1) commit).1
    let s₂ := (admit (superseded s₁ 5 9) halt).1
    (release s₂ 5).2 = [] ∧ (release s₂ 9).2 = [commit, halt] := by cbv

/-- Fetches with equal source identities coalesce; different sources stay ordered.
A superseded record moves their required watermark forward, including equality. -/
example : let first : Action := { kind := .FetchPayload, source := 9, id := 1 }
    let other : Action := { kind := .FetchPayload, source := 7, id := 2 }
    let newer : Action := { kind := .FetchPayload, source := 9, id := 3 }
    let s := persisting {} 4
    let before := (admit (admit s first).1 other).1
    let after := (admit (superseded before 4 11) newer).1
    (release after 10).2 = [] ∧ (release after 11).2 = [other, newer] := by cbv

end Sumeragi.DriverBarrier
