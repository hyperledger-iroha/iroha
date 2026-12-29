import FastpqFundedStorage
import FastpqFundedInsert
import FastpqFundedRemove

/-! The two observed neighbours are removed from the indexed tree before
the new interval is inserted. Each recursive operation returns a root
index. It becomes the next operation's root even after a double rotation.
The depth cap of 256 follows from the physical UInt8 root height. -/
namespace Fastpq.Security.FundedIndexed
open FundedTree FundedMerge
open FundedArena (Arena Edits)
open FundedStorage (Holds)
open FundedIntervals (Table top)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

def install (result : Nat × Arena) := {result.2 with root := result.1}

def drop (a : Arena) : Option Span → Option Arena
  | none => some a
  | some x => (FundedRemove.remove a a.root x.lo 256).map install

def put (a : Arena) (x : Span) := (FundedInsert.run 256 a a.root x).map install

def commit (a : Arena) (p : Nat) (l r : Option Span) : Option Arena := do
  let b ← drop a l
  let c ← drop b r
  put c ⟨(l.map Span.lo).getD p,(r.map Span.hi).getD p⟩

structure Changed (a b : Arena) (u : Tree) : Prop where
  holds : Holds b u
  backing : b.backing = a.backing
  edits : ∀ {start}, Edits start a → Edits start b

variable {a b : Arena} {t : Tree} {x : Span} {p : Nat} {tab : Table}

theorem dropped (h : Holds a t) (v : Option Span) (present : ∀ x, v = some x → x ∈ items t) :
    ∃ b, drop a v = some b ∧ Changed a b (cut t v) := by
  cases v with
  | none => exact ⟨a,rfl,h,rfl,fun seq => seq⟩
  | some y =>
    obtain ⟨fs,ids,valid,view⟩ := h.stored
    have hit := present _ rfl
    have fuel : height t ≤ 256 := Nat.le_of_lt (FundedRotations.fits view)
    obtain ⟨i,b,js,d,run,sub,shrunk⟩ := FundedRemove.removed valid view h.avl h.ordered hit fuel
    have live : b.live = (items (erase t y.lo)).length := by
      have before := h.live
      have freed := shrunk.live
      have size := FundedSize.erased h.ordered hit
      omega
    have next := FundedStorage.rooted shrunk.valid sub live
      (FundedBalance.erased t y.lo h.avl).1 (FundedContents.erased h.ordered y.lo).1
    exact ⟨_,by rw [drop,run];rfl,next,shrunk.backing,fun seq => .root (shrunk.edits seq)⟩

theorem placed (h : Holds a t) (fresh : ∀ z ∈ items t, z.lo ≠ x.lo)
    (lo : x.lo ≤ top) (hi : x.hi ≤ top) (room : a.live < a.backing.capacity) :
    ∃ b, put a x = some b ∧ Changed a b (add t x) := by
  obtain ⟨fs,ids,valid,view⟩ := h.stored
  obtain ⟨i,b,js,run,taken⟩ :=
    FundedInsert.inserted valid view h.avl h.ordered fresh lo hi room (FundedRotations.fits view)
  have live : b.live = (items (add t x)).length := by
    rw [taken.live,h.live,FundedSize.added h.ordered x fresh]
  have next := FundedStorage.rooted taken.valid taken.view live taken.avl taken.ordered
  exact ⟨_,by rw [put,run];rfl,next,taken.backing,fun seq => .root (taken.edits seq)⟩

theorem committed (h : Holds a t) (cov : Covers t tab) (ok : FundedIntervals.Valid tab)
    (free : tab.raw p = none) (fit : p ≤ top)
    (guard : (items (coalesce t p)).length ≤ a.backing.capacity) :
    ∃ out, commit a p (before t p) (after t p) = some out ∧ Changed a out (coalesce t p) := by
  have adj := FundedCover.adjacent cov ok free
  have left : ∀ z, before t p = some z → z ∈ items t := fun z e => ((adj.left z).mp e).1
  obtain ⟨u,first,one⟩ := dropped h _ left
  obtain ⟨v,second,two⟩ := dropped one.holds (after t p)
    (fun z e => FundedUpdate.second cov adj e)
  have fresh := FundedUpdate.absent cov adj free
  have size := FundedSize.added (FundedUpdate.kept cov adj).1 _ fresh
  have room : v.live < v.backing.capacity := by
    rw [two.holds.live,two.backing,one.backing]
    change (items (remaining t p)).length < a.backing.capacity
    change (items (add (remaining t p) (merged t p))).length ≤ _ at guard
    omega
  have lower := Nat.le_trans adj.start.1 fit
  have upper : (merged t p).hi ≤ top := by
    rw [adj.finish,FundedIntervals.upper]
    split
    · exact fit
    rename_i hit
    obtain ⟨k,hk⟩ := Option.ne_none_iff_exists'.mp hit
    exact (ok.extent _ _ hk).2.1
  obtain ⟨b,third,three⟩ := placed two.holds fresh lower upper room
  refine ⟨b,?_,three.holds,three.backing.trans (two.backing.trans one.backing),
    fun s => three.edits (two.edits (one.edits s))⟩
  simp only [commit,first,Option.bind_eq_bind,Option.bind_some,second]
  exact third

end Fastpq.Security.FundedIndexed
