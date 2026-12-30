import Iroha.Core.Catalog

/-!
# Ownership projections of controller replacement

The NFT, domain and definition loops enumerate the old owner's index, then filter-map the
primary table. Providers are enumerated directly from their primary table. The distinction is
observable if an incoming index is inconsistent. An RWA lot has its own owner table and index.
Account unregistration checks these lots; the enumerations in `rekey_account_id` do not.

Object contents other than the owner are framed. `Kind` distinguishes disjoint key types even
when the numerical representatives of two identifiers coincide.
-/

namespace Iroha.Isi.Account.Rekey.Ownership

inductive Kind where | nft | domain | definition
  deriving DecidableEq

structure State where
  owner : Kind → Nat → Option AccountId
  /-- The unique members returned by iterating each ordered owner bucket. -/
  bucket : Kind → AccountId → List Nat
  nftDomain : Nat → Nat
  nftsByDomain : Nat → Nat → Bool
  provider : Nat → Option AccountId
  rwaOwner : Nat → Option AccountId
  rwasByOwner : AccountId → Nat → Bool

/-- Enumeration of an owner-index BTreeSet, followed by the iterator's primary-table lookup.
The set representation discards duplicates before the loop. -/
def selected (s : State) (k : Kind) (src : AccountId) : List Nat :=
  (s.bucket k src).eraseDups.filter (fun i => (s.owner k i).isSome)

theorem selected_iff (s : State) (k : Kind) (src : AccountId) (i : Nat) :
    i ∈ selected s k src ↔ i ∈ s.bucket k src ∧ (s.owner k i).isSome := by
  simp [selected]

private theorem unique_members (ids : List Nat) : ids.eraseDups.Nodup := by
  match ids with
  | [] => simp
  | head :: rest =>
    rw [List.eraseDups_cons, List.nodup_cons]
    refine ⟨by simp, unique_members _⟩
termination_by ids.length
decreasing_by
  simp only [List.length_cons]
  exact Nat.lt_succ_of_le (List.length_filter_le _ _)

theorem selected_once (s : State) (k : Kind) (src : AccountId) :
    (selected s k src).Nodup := by
  exact List.Pairwise.filter _ (unique_members _)

/-- Entries removed from the old bucket and inserted into the new bucket at this loop.
Order in this set representation is used only for membership and loop uniqueness. -/
def updateBucket (s : State) (k : Kind) (src dst account : AccountId) : List Nat :=
  if account = dst then ((s.bucket k account) ++ selected s k src).eraseDups
  else if account = src then (s.bucket k account).filter (fun i => !(selected s k src).contains i)
  else s.bucket k account

def after (s : State) (src dst : AccountId) : State :=
  { s with
    owner := fun k i => if i ∈ selected s k src then some dst else s.owner k i
    bucket := fun k a => updateBucket s k src dst a
    nftsByDomain := fun d i =>
      s.nftsByDomain d i || (s.nftDomain i == d && (selected s .nft src).contains i)
    provider := fun i => if s.provider i = some src then some dst else s.provider i }

/-- This relation applies to databases with exact owner indexes. -/
def Exact (s : State) : Prop :=
  ∀ k a i, i ∈ s.bucket k a ↔ s.owner k i = some a

theorem selected_of_exact {s : State} (h : Exact s) (k : Kind) (a : AccountId) (i : Nat) :
    i ∈ selected s k a ↔ s.owner k i = some a := by
  rw [selected_iff, h]
  constructor
  · exact And.left
  · intro he; exact ⟨he, by simp [he]⟩

/-- Every object of these three classes actually owned by the predecessor occurs exactly once
in its loop, receives the successor owner, and disappears from the predecessor index. -/
theorem moved_once {s : State} (hex : Exact s) (k : Kind) {src dst : AccountId}
    (hne : src ≠ dst) {i : Nat} (howner : s.owner k i = some src) :
    (selected s k src).count i = 1 ∧ (after s src dst).owner k i = some dst ∧
    i ∉ (after s src dst).bucket k src ∧ i ∈ (after s src dst).bucket k dst := by
  have hi := (selected_of_exact hex k src i).2 howner
  have hc : (selected s k src).count i = 1 := by
    rw [(selected_once s k src).count, if_pos hi]
  exact ⟨hc, by simp [after, hi], by simp [after, updateBucket, hne, hi],
    by simp [after, updateBucket, hi]⟩

/-- Owners outside the scanned bucket keep their original primary-table entries. -/
theorem other_owner {s : State} (hex : Exact s) (k : Kind) {src dst : AccountId}
    {i : Nat} (h : s.owner k i ≠ some src) :
    (after s src dst).owner k i = s.owner k i := by
  simp [after, selected_of_exact hex, h]

theorem preserves_exact {s : State} (hex : Exact s) (src dst : AccountId) (hne : src ≠ dst) :
    Exact (after s src dst) := by
  intro k a i
  have member := hex k
  by_cases hdst : a = dst
  · subst a
    by_cases moved : s.owner k i = some src <;>
      simp [after, updateBucket, selected_of_exact hex, member, moved]
  · by_cases hsrc : a = src
    · subst a
      by_cases moved : s.owner k i = some src <;>
        simp [after, updateBucket, selected_of_exact hex, member, moved, hne, Ne.symm hne]
    · by_cases moved : s.owner k i = some src <;>
        simp [after, updateBucket, selected_of_exact hex, member, moved, hdst, hsrc,
          Ne.symm hdst, Ne.symm hsrc]

/-- Repeated applications of the ownership phase preserve exact primary/index agreement. -/
inductive Reachable (initial : State) : State → Prop where
  | initial : Reachable initial initial
  | replace {s src dst} : Reachable initial s → src ≠ dst → Reachable initial (after s src dst)

theorem reachable_exact {s t : State} (hex : Exact s) (h : Reachable s t) : Exact t := by
  induction h with
  | initial => exact hex
  | replace _ hne ih => exact preserves_exact ih _ _ hne

/-- Provider owners come from the primary table and require no incoming owner-index invariant. -/
theorem provider_owners (s : State) (src dst : AccountId) (id : Nat) :
    (after s src dst).provider id = some dst ↔
      s.provider id = some src ∨ s.provider id = some dst := by
  by_cases h : s.provider id = some src <;> simp [after, h]

/-- An RWA lot cannot satisfy the assertion that *every* owned object moves in this phase.
Both its primary record and its old-owner index entry survive the complete set of object loops. -/
theorem rwa_owner_counterexample (s : State) {src dst : AccountId} (hne : src ≠ dst) (lot : Nat)
    (held : s.rwaOwner lot = some src) (indexed : s.rwasByOwner src lot = true) :
    (after s src dst).rwaOwner lot ≠ some dst ∧ (after s src dst).rwasByOwner src lot = true := by
  simp [after, held, indexed, hne]

end Iroha.Isi.Account.Rekey.Ownership
