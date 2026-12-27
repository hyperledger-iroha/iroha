import Sumeragi.Chain

/-!
# Public lane certification and global merge (multilane specification §§2–4)

The global and lane chains have separate signing contexts. A read can expose any
certified history of the named lane incarnation. The proof compares independent
reads by certificate agreement, without postulating a single authoritative store.
The global parent determines the live records and the static admission function.
Transaction identifiers represent the complete original entrypoints; work identity
can identify an external transaction with its sealed reveal.
-/

namespace Sumeragi.Lanes

/-- Distinct incarnations reusing one lane number have distinct genesis and signing domains. -/
structure Instance where
  lane : Nat
  incarnation : Nat
  deriving DecidableEq, Repr

/-- Global payload reference, including both commitments of the final certified frame. -/
structure Merge where
  key : Instance
  first : Nat
  last : Nat
  tip : Value
  deriving DecidableEq, Repr

structure Record where
  incarnation : Nat
  activeFrom : Nat
  freshness : Nat

structure Batch where
  anchor : Nat
  inputs : List Nat

structure Proposal where
  direct : List Nat
  merges : List Merge

/-- Authenticated openings and deterministic application interfaces. The execution
for each incarnation starts from its derived genesis. Certified values do not
encode their payloads directly; only their hash-bound openings supply inputs. -/
structure Network where
  root : Chain.Execution
  native : Instance → Chain.Execution
  record : List Value → Nat → Option Record
  maxMerge : List Value → Nat
  proposal : Nat → Proposal
  batch : Instance → Value → Option Batch
  /-- Pre-state route, replay and stateless admission, at the proposed global block. -/
  admits : List Value → Value → Instance → Nat → Bool
  work : Nat → Nat
  /-- Whether the frame's input-slot cost fits one global block at the global height
  (§4.2, `MergeBudget::slots`). A fresh frame that fits none is merged without effect. -/
  fits : Nat → Instance → Value → Bool

/-- A ghost frontier per incarnation; retired entries can be retained in the proof
since future references are checked against the parent's live record. -/
abbrev Frontiers := Instance → Nat

def advance (f : Frontiers) (m : Merge) : Frontiers :=
  fun k => if k = m.key then m.last else f k

/-- A read supplies a contiguous certified prefix rooted at this lane's genesis.
The older part is a proof witness and need not be re-read by the executor. -/
structure Read (n : Network) (past : List Value) (h : Nat) (f : Frontiers)
    (m : Merge) (r : Record) (frames : List Value) : Prop where
  live : n.record past m.key.lane = some r
  incarnation : r.incarnation = m.key.incarnation
  active : r.activeFrom < h
  continues : m.first = f m.key + 1
  nonempty : m.first ≤ m.last
  bounded : m.last - m.first + 1 ≤ n.maxMerge past
  size : frames.length = m.last - m.first + 1
  tip : frames.getLast? = some m.tip
  certified : ∃ older : List Value, older.length = f m.key ∧
    Chain.Committed (n.native m.key) [] (older ++ frames)

/-- The whole range agrees between honest reads, even the intermediate blocks
whose hashes are absent from the global reference. -/
theorem rangeAgreement {n past h f m r s a b}
    (left : Read n past h f m r a) (right : Read n past h f m s b) : r = s ∧ a = b := by
  obtain ⟨p, plen, pc⟩ := left.certified
  obtain ⟨q, qlen, qc⟩ := right.certified
  have len : (p ++ a).length = (q ++ b).length := by
    simp [plen, qlen, left.size, right.size]
  have eq : p ++ a = q ++ b := by
    rcases Chain.prefixAgreement pc qc with forward | backward
    · exact forward.eq_of_length len
    · exact (backward.eq_of_length len.symm).symm
  have both := congrArg (List.drop (f m.key)) eq
  rw [← plen, List.drop_append_length, plen, ← qlen, List.drop_append_length] at both
  exact ⟨Option.some.inj (left.live.symm.trans right.live), both⟩

theorem advanceMonotone {n past h f m r frames} (ok : Read n past h f m r frames)
    (k : Instance) : f k ≤ advance f m k := by
  by_cases same : k = m.key
  · subst k
    simp [advance]
    have := ok.continues
    have := ok.nonempty
    omega
  · simp [advance, same]

/-- Stale, oversized or undecodable frames contribute zero candidates even as their
frontier advances. -/
def candidates (n : Network) (h : Nat) (k : Instance) (r : Record) (x : Value) :
    List (Instance × Nat) :=
  match n.batch k x with
  | none => []
  | some b =>
    if b.anchor + r.freshness < h then []
    else if n.fits h k x then b.inputs.map (fun tx => (k, tx)) else []

theorem staleHasNoInputs {n h k r x b} (opened : n.batch k x = some b)
    (stale : b.anchor + r.freshness < h) : candidates n h k r x = [] := by
  simp [candidates, opened, stale]

theorem oversizedHasNoInputs {n h k r x} (oversized : n.fits h k x = false) :
    candidates n h k r x = [] := by
  cases opened : n.batch k x <;> simp [candidates, opened, oversized]

/-- Read in wire order, with frames and transaction positions preserved. -/
inductive Load (n : Network) (past : List Value) (h : Nat) :
    Frontiers → List Merge → List (Instance × Nat) → Frontiers → Prop
  | nil {f} : Load n past h f [] [] f
  | cons {f m r frames tail xs final} : Read n past h f m r frames →
      Load n past h (advance f m) tail xs final →
      Load n past h f (m :: tail) (frames.flatMap (candidates n h m.key r) ++ xs) final

theorem Load.agreement {n past h f ms xs ys f₁ f₂}
    (one : Load n past h f ms xs f₁) (two : Load n past h f ms ys f₂) :
    xs = ys ∧ f₁ = f₂ := by
  induction one generalizing ys f₂ with
  | nil => cases two; exact ⟨rfl, rfl⟩
  | cons left _ ih =>
    cases two with
    | cons right rest =>
      obtain ⟨rfl, rfl⟩ := rangeAgreement left right
      obtain ⟨rfl, rfl⟩ := ih rest
      exact ⟨rfl, rfl⟩

theorem Load.monotone {n past h f ms xs final} (loads : Load n past h f ms xs final)
    (k : Instance) : f k ≤ final k := by
  induction loads with
  | nil => exact Nat.le_refl _
  | cons read _ ih => exact Nat.le_trans (advanceMonotone read k) ih

/-- Every processed reference begins above the old frontier and finishes no
higher than the new frontier. This brackets *all* its heights, including
intermediate frames and stale frames. -/
theorem Load.rangeBounds {n past h f ms xs final} (loads : Load n past h f ms xs final)
    {m : Merge} (member : m ∈ ms) : f m.key < m.first ∧ m.last ≤ final m.key := by
  induction loads with
  | nil => simp at member
  | @cons f head _ _ _ _ _ read rest ih =>
    rcases List.mem_cons.mp member with rfl | later
    · exact ⟨by simp [read.continues], by simpa [advance] using rest.monotone m.key⟩
    · obtain ⟨lb, ub⟩ := ih later
      exact ⟨Nat.lt_of_le_of_lt (advanceMonotone read _) lb, ub⟩

/-- Keep the first admissible original carrier of each work identity in
traversal order. Direct work seeds the already-seen set. -/
def admit (work : Nat → Nat) (valid : Instance → Nat → Bool) :
    List Nat → List (Instance × Nat) → List Nat
  | _, [] => []
  | seen, (k, tx) :: rest =>
    if valid k tx && !(seen.contains (work tx)) then
      tx :: admit work valid (work tx :: seen) rest
    else admit work valid seen rest

theorem admitUnique (work : Nat → Nat) (valid : Instance → Nat → Bool)
    (seen : List Nat) (xs : List (Instance × Nat)) :
    ((admit work valid seen xs).map work).Nodup ∧
    ∀ id ∈ (admit work valid seen xs).map work, id ∉ seen := by
  induction xs generalizing seen with
  | nil => simp [admit]
  | cons head tail ih =>
    obtain ⟨k, tx⟩ := head
    simp only [admit]
    split
    next ok =>
      obtain ⟨nd, fresh⟩ := ih (work tx :: seen)
      have absent : work tx ∉ seen := by simpa using (Bool.and_eq_true_iff.mp ok).2
      simp only [List.map_cons, List.nodup_cons, List.mem_cons]
      refine ⟨⟨fun member => fresh _ member (by simp), nd⟩, ?_⟩
      intro id member
      rcases member with rfl | later
      · exact absent
      · exact fun already => fresh _ later (by simp [already])
    next => exact ih seen

/-- Honest global Prepare checks performed against this installed parent. A
pending or invalid local expansion supplies no successful read witness. -/
def ChecksBeforeVote (n : Network) (past : List Value) (h : Nat) (f : Frontiers) : Prop :=
  ∀ p, (n.root.committee past).Honest p → ∀ t v x,
    (n.root.history past).events p t = .prepare v x →
    (n.proposal x.blockHash).merges.Pairwise (fun a b => a.key.lane < b.key.lane) ∧
      ∃ xs advanced, Load n past h f (n.proposal x.blockHash).merges xs advanced

/-- A global CommitQC entails canonical lane order and a checked contiguous
certified read for every referenced range. Only honest Prepare signers need to
enforce the local check, and the global and lane quorums need not intersect. -/
theorem commitMergeValidity {n past h f v x} (checked : ChecksBeforeVote n past h f)
    (qc : CommitQC (n.root.history past) v x) :
    (n.proposal x.blockHash).merges.Pairwise (fun a b => a.key.lane < b.key.lane) ∧
      ∃ xs advanced, Load n past h f (n.proposal x.blockHash).merges xs advanced := by
  obtain ⟨p, honest, t, prepare⟩ := (qc.honestPrepare (n.root.rules past)).honestVote
  exact checked p honest t v x prepare

/-- Each installed global block exposes a CommitQC, an opened proposal with
strictly ascending lane IDs, and independent certified reads. Heights count
from the agreed global starting height; 'past' selects the verification context. -/
inductive Replay (n : Network) : List Value → Nat → Frontiers →
    List (Value × List Nat) → Frontiers → Prop
  | stop {past h f} : Replay n past h f [] f
  | next {past h f v x xs advanced suffix final} :
      CommitQC (n.root.history past) v x →
      (n.proposal x.blockHash).merges.Pairwise (fun a b => a.key.lane < b.key.lane) →
      Load n past h f (n.proposal x.blockHash).merges xs advanced →
      Replay n (x :: past) (h+1) advanced suffix final →
      Replay n past h f ((x, (n.proposal x.blockHash).direct ++
        admit n.work (n.admits past x) ((n.proposal x.blockHash).direct.map n.work) xs) :: suffix) final

/-- No two independently replayed global histories disagree at a common height,
including the exact ordered inputs produced by lane expansion. -/
theorem globalPrefixAgreement {n past h f a b f₁ f₂}
    (left : Replay n past h f a f₁) (right : Replay n past h f b f₂) : a <+: b ∨ b <+: a := by
  induction left generalizing b f₂ with
  | stop => exact Or.inl List.nil_prefix
  | @next past _ _ _ _ _ _ _ _ first _ reads _ ih =>
    cases right with
    | stop => exact Or.inr List.nil_prefix
    | next second _ loads more =>
      cases agreement (n.root.rules past) first second
      obtain ⟨rfl, rfl⟩ := reads.agreement loads
      rcases ih more with le | ge
      · exact Or.inl (List.cons_prefix_cons.mpr ⟨rfl, le⟩)
      · exact Or.inr (List.cons_prefix_cons.mpr ⟨rfl, ge⟩)

theorem Replay.monotone {n past h f log final} (history : Replay n past h f log final)
    (k : Instance) : f k ≤ final k := by
  induction history with
  | stop => exact Nat.le_refl _
  | next _ _ loads _ ih => exact Nat.le_trans (loads.monotone k) ih

/-- Two references to the same incarnation separated by any number of installed
global blocks have disjoint native height ranges. -/
theorem noRepeatedHeight {n p₁ p₂ p₃ h₁ h₂ h₃ f₀ f₁ f₂ f₃ ms₁ ms₂ xs ys log a b}
    (early : Load n p₁ h₁ f₀ ms₁ xs f₁) (between : Replay n p₂ h₂ f₁ log f₂)
    (late : Load n p₃ h₃ f₂ ms₂ ys f₃) (first : a ∈ ms₁) (second : b ∈ ms₂)
    (same : a.key = b.key) : a.last < b.first := by
  have prior := (early.rangeBounds first).2
  rw [same] at prior
  exact Nat.lt_of_le_of_lt (Nat.le_trans prior (between.monotone b.key)) (late.rangeBounds second).1

end Sumeragi.Lanes
