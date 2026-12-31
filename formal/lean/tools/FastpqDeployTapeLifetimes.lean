import FastpqDeployTapeDigitPool

/-! Allocation lifetimes for the retained FASTPQ tape. Owner slots are
logical identities, independent of machine addresses. Frame indices and
quantity addresses label the intended destination of a move-only value.
An empty Vec owns a charge but no bytes. Destruction releases the Vec
first, then refunds its original charge. Other owners may reuse its
address between those events.

Each step is one observed ownership change in an arbitrary interleaving.
The allocator contract applies only at allocation time and only to bytes
still owned then. The terminal condition identifies the retained owners
without requiring address inequalities or successful grant equations.

TODO: derive these observations and the mapping from ownership slots to
Rust values from the native allocator, move and destructor traces. -/

-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub struct ChargedBuffer<T> {
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::fn allocate(
-- Rust: crates/iroha_allocation/src/lib.rs::impl Drop for AllocationCharge {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn decode_payload_retained(
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn bind_complete(digits: ChargedBuffer<NativeBigDigit>, scale: u32) -> ChargedQuantity {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub struct ChargedQuantity {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub unsafe fn into_allocation_parts(self) -> (Quantity, AllocationCharge) {
namespace Fastpq.Security.DeployTapeLifetimes
open DeployTapeStorage (Region bare cover apart valid Separate)
open DeployTapeDigitPool (Requests count data Live)
open DeployTapeDigitGrant (Lease acquire grant)
open DeployTapeBacking (Input)
open DeployTapeMagnitude (active)
open DeployRefund (Credit Sample refund updates expected targets)
set_option maxHeartbeats 550000
set_option maxRecDepth 8192

inductive Block where
  | frame (index base bytes : Nat)
  | digit (address : Nat) (request : Input) (n : Nat) (lease : Lease)
  | charge (address : Nat) (request : Input) (n : Nat) (lease : Lease)
  | other (base bytes : Nat)

abbrev Heap := Nat → Option Block

def space (p n : Nat) : Region := bare p n (fun _ => none)

def span : Block → Region
  | .frame _ p n | .other p n => space p n
  | .digit _ _ _ w => space w.ptr w.bytes
  | .charge .. => space 8 0

/-- Actual archive arrays have alignment eight. For zero capacity their
dangling pointer is eight. Unrelated allocations can use other alignments. -/
def Frame (p n : Nat) := valid (space p n) ∧ (n = 0 → p = 8)

def Issued : Block → Prop
  | .frame _ p n => Frame p n
  | .digit _ x n w | .charge _ x n w => n ≤ 64 ∧ acquire x n = .ok w
  | .other p n => 0 < p ∧ 0 < n ∧ p+n ≤ 2^64 ∧ n < 2^63

def Free (h : Heap) (b : Block) :=
  ∀ k c, h k = some c → ∀ p, cover (span b) p → ¬cover (span c) p

def Fresh (h : Heap) (b : Block) := 0 < (span b).size → Free h b

def put (h : Heap) (i : Nat) (b : Option Block) : Heap :=
  fun k => if k = i then b else h k

/-- A completed charge drop uses the retained route and exact layout.
The counter observations are those at drop, independently of admission. -/
def release (x : Input) (w : Lease) (held : UInt64) (history : List Sample) :=
  refund x.reserve.m w.owner w.bytes held.toNat history

/-- Slot equality consumes the current owner. A move needs an empty
destination and preserves the allocation, original charge and field tag.
An allocator refusal installs no owner. -/
inductive Step (h : Heap) : Heap → Prop where
  | frame {i tag p n} (empty : h i = none) (bounds : Frame p n)
      (fresh : Fresh h (.frame tag p n)) :
      Step h (put h i (some (.frame tag p n)))
  | digit {i a x n w} (empty : h i = none) (bound : n ≤ 64)
      (success : acquire x n = .ok w) (fresh : Fresh h (.digit a x n w)) :
      Step h (put h i (some (.digit a x n w)))
  | other {i p n} (empty : h i = none) (bounds : Issued (.other p n))
      (fresh : Fresh h (.other p n)) :
      Step h (put h i (some (.other p n)))
  | move {i j b} (source : h i = some b) (dest : h j = none) :
      Step h (put (put h i none) j (some b))
  | unframe {i tag p n} (source : h i = some (.frame tag p n)) :
      Step h (put h i none)
  | destroy {i a x n w} (source : h i = some (.digit a x n w)) :
      Step h (put h i (some (.charge a x n w)))
  | pay {i a x n w held history receipt} (source : h i = some (.charge a x n w))
      (done : (release x w held history).outcome = some receipt) :
      Step h (put h i none)
  | free {i p n} (source : h i = some (.other p n)) :
      Step h (put h i none)
  | refuse {x n reason} (failed : acquire x n = .error reason) : Step h h

inductive Reachable : Heap → Prop where
  | empty : Reachable (fun _ => none)
  | next {h k} (past : Reachable h) (step : Step h k) : Reachable k

structure Retained (rs : List Region) (x : Requests) (h : Heap) : Prop where
  frames : ∀ i t, rs[i]? = some t → ∃ id, h id = some (.frame i t.base t.size)
  digits : ∀ a, active rs a = true → ∃ id w, h id = some (.digit a (x a) (count rs a) w)

structure Safe (h : Heap) : Prop where
  issued : ∀ i b, h i = some b → Issued b
  exclusive : ∀ i j b c, h i = some b → h j = some c → i ≠ j →
    ∀ p, cover (span b) p → ¬cover (span c) p

variable {h k : Heap} {rs : List Region} {x : Requests} {i j : Nat} {b c : Block}

theorem old (hit : put h i none j = some b) : j ≠ i ∧ h j = some b := by
  unfold put at hit
  split at hit
  · contradiction
  · exact ⟨by assumption,hit⟩

theorem remove (ok : Safe h) (i : Nat) : Safe (put h i none) := by
  refine ⟨fun j b hit => ok.issued j b (old hit).2,?_⟩
  intro j k b c one two
  exact ok.exclusive j k b c (old one).2 (old two).2

theorem freshBytes (fresh : Fresh h b) : Free h b := by
  intro j c hit p inside
  obtain ⟨lo,hi⟩ := inside
  exact fresh (by omega) j c hit p ⟨lo,hi⟩

theorem install (ok : Safe h) (i : Nat) (issued : Issued b) (fresh : Fresh h b) :
    Safe (put h i (some b)) := by
  constructor
  · intro j c hit
    unfold put at hit
    split at hit
    · cases hit; exact issued
    · have prior := ok.issued _ _ hit
      exact prior
  · intro j k c d one two diff p left right
    unfold put at one two
    split at one <;> split at two
    · omega
    · cases one
      exact freshBytes fresh _ _ two p left right
    · cases two
      exact freshBytes fresh _ _ one p right left
    · exact ok.exclusive _ _ _ _ one two diff p left right

theorem move (ok : Safe h) (hit : h i = some b) (j : Nat) :
    Safe (put (put h i none) j (some b)) := by
  apply install (remove ok i) j (ok.issued i b hit)
  intro _ k c other
  exact ok.exclusive _ _ _ _ hit (old other).2 (Ne.symm (old other).1)

theorem preserve (ok : Safe h) (step : Step h k) : Safe k := by
  cases step with
  | frame _ bounds fresh => exact install ok _ bounds fresh
  | digit _ bound success fresh => exact install ok _ ⟨bound,success⟩ fresh
  | other _ bounds fresh => exact install ok _ bounds fresh
  | move hit _ => exact move ok hit _
  | unframe | free | pay => exact remove ok _
  | destroy hit =>
    refine install ok _ ?_ ?_
    · have prior := ok.issued _ _ hit
      exact prior
    intro impossible
    exact False.elim ((Nat.lt_irrefl 0) impossible)
  | refuse => exact ok

theorem safe (reach : Reachable h) : Safe h := by
  induction reach with
  | empty => exact ⟨by intros; contradiction,by intros; contradiction⟩
  | next _ step ih => exact preserve ih step

/-- Occupied bytes imply separation of the closed-open intervals. For
a zero-size vector only the alignment and sentinel rules are needed. -/
theorem intervals {r t : Region}
    (one : Frame r.base r.size) (two : Frame t.base t.size)
    (no : ∀ p, cover r p → ¬cover t p) : apart r t := by
  change (0 < r.base ∧ r.base%8 = 0 ∧ r.base+r.size ≤ 2^64 ∧ r.size < 2^63) ∧
    (r.size = 0 → r.base = 8) at one
  change (0 < t.base ∧ t.base%8 = 0 ∧ t.base+t.size ≤ 2^64 ∧ t.size < 2^63) ∧
    (t.size = 0 → t.base = 8) at two
  have u := no r.base
  have v := no t.base
  unfold cover at u v
  unfold apart
  omega

theorem apartOf (ok : Safe h) (one : h i = some b) (two : h j = some c)
    (ne : b ≠ c) (left : Frame (span b).base (span b).size)
    (right : Frame (span c).base (span c).size) : apart (span b) (span c) := by
  have diff : i ≠ j := by
    intro eq
    subst j
    exact ne (Option.some.inj (one.symm.trans two))
  exact intervals left right (ok.exclusive i j b c one two diff)

theorem digitFrame {r : Input} {n : Nat} {w : Lease} (success : acquire r n = .ok w) :
    Frame w.ptr w.bytes ∧ w.ptr = DeployTapeBacking.base r n ∧ w.bytes = 8*n ∧
    w.owner = DeployReserve.route r.reserve := by
  obtain ⟨bound,_,_,rfl,pos,al,_,hi⟩ := grant success
  refine ⟨⟨⟨pos,al,hi,bound⟩,?_⟩,rfl,rfl,rfl⟩
  intro zero
  change 8*n = 0 at zero
  rw [show n = 0 by omega]
  rfl

theorem framed (keep : Retained rs x h) {t : Region} (mem : t ∈ rs) :
    ∃ id index, h id = some (.frame index t.base t.size) := by
  obtain ⟨index,hit⟩ := List.mem_iff_getElem?.mp mem
  obtain ⟨id,held⟩ := keep.frames index t hit
  exact ⟨id,index,held⟩

theorem separate (reach : Reachable h) (keep : Retained rs x h) : Separate rs := by
  have ok := safe reach
  constructor
  · apply List.pairwise_iff_getElem.mpr
    intro i j hi hj lt
    obtain ⟨a,left⟩ := keep.frames i rs[i] (List.getElem?_eq_getElem hi)
    obtain ⟨b,right⟩ := keep.frames j rs[j] (List.getElem?_eq_getElem hj)
    exact apartOf ok left right (by intro eq;cases eq;omega)
      (ok.issued _ _ left) (ok.issued _ _ right)
  · intro t mem
    obtain ⟨_,_,held⟩ := framed keep mem
    have good : Frame t.base t.size := ok.issued _ _ held
    exact good.1

theorem acquired (reach : Reachable h) (keep : Retained rs x h)
    {a : Nat} (on : active rs a = true) :
    ∃ id w, h id = some (.digit a (x a) (count rs a) w) ∧
      count rs a ≤ 64 ∧ acquire (x a) (count rs a) = .ok w := by
  obtain ⟨id,w,held⟩ := keep.digits _ on
  exact ⟨id,w,held,(safe reach).issued id _ held⟩

theorem live (reach : Reachable h) (keep : Retained rs x h) : Live rs x := by
  have ok := safe reach
  constructor
  · intro a on
    obtain ⟨_,w,_,_,success⟩ := acquired reach keep on
    exact ⟨w,success⟩
  · intro a on t mem
    obtain ⟨_,w,left,_,success⟩ := acquired reach keep on
    obtain ⟨_,_,right⟩ := framed keep mem
    obtain ⟨shape,base,size,_⟩ := digitFrame success
    have disj := apartOf ok left right (by nofun) shape (ok.issued _ _ right)
    change w.ptr+w.bytes ≤ t.base ∨ t.base+t.size ≤ w.ptr at disj
    rw [base,size] at disj
    exact disj
  · intro a b onA onB diff
    obtain ⟨_,u,left,_,succA⟩ := acquired reach keep onA
    obtain ⟨_,v,right,_,succB⟩ := acquired reach keep onB
    obtain ⟨al,pa,na,_⟩ := digitFrame succA
    obtain ⟨bl,pb,nb,_⟩ := digitFrame succB
    have disj := apartOf ok left right (by intro eq;cases eq;contradiction) al bl
    change u.ptr+u.bytes ≤ v.ptr ∨ v.ptr+v.bytes ≤ u.ptr at disj
    rw [pa,pb,na,nb] at disj
    exact disj

variable {a n : Nat} {r : Input} {w : Lease}

/-- A retained zero-length buffer still carries its original route.
Neither the vector nor the pending charge excludes an address. -/
theorem empty (reach : Reachable h) (source : h i = some (.digit a r 0 w)) :
    w.ptr = 8 ∧ w.bytes = 0 ∧ w.owner = DeployReserve.route r.reserve ∧
    (∀ p, ¬cover (span (.digit a r 0 w)) p) ∧
    ∀ held history, (release r w held history).outcome = some .zero ∧
      updates (release r w held history) = [] := by
  have admitted : 0 ≤ 64 ∧ acquire r 0 = .ok w := (safe reach).issued i _ source
  obtain ⟨_,_,_,rfl,_⟩ := grant admitted.2
  refine ⟨rfl,rfl,rfl,?_,fun _ _ => ⟨rfl,rfl⟩⟩
  intro p
  change ¬(8 ≤ p ∧ p < 8 + 0)
  omega

/-- Between destruction and the charge drop the original address range
is available again, even when the credit CAS has yet to complete. -/
theorem freed (reach : Reachable h) (source : h i = some (.digit a r n w)) :
    Reachable (put h i (some (.charge a r n w))) ∧
    Free (put h i (some (.charge a r n w))) (.digit a r n w) := by
  refine ⟨.next reach (.destroy source),?_⟩
  intro j c hit p inside
  unfold put at hit
  split at hit
  · cases hit
    change ¬(8 ≤ p ∧ p < 8 + 0)
    omega
  · exact (safe reach).exclusive i j _ _ source hit (by omega) p inside

theorem reuse (reach : Reachable h) (source : h i = some (.digit a r n w))
    (emptySlot : h j = none) {a' n' : Nat} {r' : Input} {w' : Lease}
    (bound : n' ≤ 64) (grant' : acquire r' n' = .ok w')
    (same : w'.ptr = w.ptr) (fits : w'.bytes ≤ w.bytes) :
    Reachable (put (put h i (some (.charge a r n w))) j (some (.digit a' r' n' w'))) := by
  have diff : j ≠ i := by
    intro eq
    subst j
    rw [source] at emptySlot
    contradiction
  obtain ⟨next,free⟩ := freed reach source
  refine .next next (.digit (by simp [put,diff,emptySlot]) bound grant' ?_)
  intro _ k b hit p overlap
  change w'.ptr ≤ p ∧ p < w'.ptr + w'.bytes at overlap
  apply free k b hit p
  change w.ptr ≤ p ∧ p < w.ptr + w.bytes
  omega

/-- A charge is consumed after its owner is destroyed. A completed
nonzero refund performs the corresponding credit update exactly once. -/
theorem refunded (reach : Reachable h) (source : h i = some (.charge a r n w))
    {held : UInt64} {history : List Sample} {receipt : Credit}
    (done : (release r w held history).outcome = some receipt) :
    Reachable (put h i none) ∧ w.owner = DeployReserve.route r.reserve ∧
    w.bytes = 8*n ∧ updates (release r w held history) = expected (some receipt) ∧
    ((n = 0 ∧ receipt = .zero) ∨
      (0 < n ∧ targets (w.owner+16) (r.reserve.m (w.owner+8)) (8*n) receipt)) := by
  have admitted : n ≤ 64 ∧ acquire r n = .ok w := (safe reach).issued i _ source
  obtain ⟨_,_,size,owner⟩ := digitFrame admitted.2
  have law := DeployRefund.single r.reserve.m w.owner w.bytes held.toNat history
  refine ⟨.next reach (.pay source done),owner,size,law.1.trans (congrArg expected done),?_⟩
  rcases law.2 receipt done with ⟨zero,credit⟩ | ⟨pos,credit⟩
  · exact .inl ⟨by omega,credit⟩
  · rw [size] at credit
    exact .inr ⟨by omega,credit⟩

theorem retainedSize (reach : Reachable h) (keep : Retained rs x h)
    (on : active rs a = true)
    (validQty : EffectQuantity.Valid
      (DeployTapeSlots.quantity DeployTapeConcrete.layout rs a)) :
    ∃ id w, h id = some (.digit a (x a) (count rs a) w) ∧
      w.owner = DeployReserve.route (x a).reserve ∧
      w.bytes = 8*count rs a ∧ w.bytes ≤ 64 ∧ (w.bytes = 0 → w.ptr = 8) := by
  obtain ⟨id,w,source,_,success⟩ := acquired reach keep on
  obtain ⟨_,_,size,owner⟩ := digitFrame success
  obtain ⟨lim,_,dangling⟩ := DeployTapeDigitGrant.finalSize validQty success
  exact ⟨id,w,source,owner,size,lim,dangling⟩

#print axioms preserve
#print axioms safe
#print axioms intervals
#print axioms separate
#print axioms live
#print axioms empty
#print axioms freed
#print axioms reuse
#print axioms refunded
#print axioms retainedSize
end Fastpq.Security.DeployTapeLifetimes
