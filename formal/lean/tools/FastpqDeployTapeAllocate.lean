import FastpqDeployTapeBacking
import FastpqDeployTapeVerify

/-! Build the destination handles from the original allocation results.
The lengths are those of the completed buffers. The reverse operation
permutes tape elements and leaves the header unchanged. The manifest's
source context occupies the first 40 bytes at +800 in the destination.

The nested arrays use the effective verified bound. Every accepted
effect count fits both the usize policy and its leaf's u32 count.
TODO: derive the allocator observations and nonoverlap from a single
native run, including the other live objects and nested custodians. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::macro_rules! fixed_sequence {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::impl DecodeField<5, Vec<FastpqExecutionEffectsV1>> for SourceDestination {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::pub(super) fn take_complete(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl DecodeField<1, Vec<FastpqExecutionEffectV1>> for PendingFastpqEffectsDecodeV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn finish(&mut self) -> Result<AllocatedFastpqEffectsV1, Error> {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
namespace Fastpq.Security.DeployTapeAllocate
open DeployResult (Image)
open DeployContext (read64 encode)
open DeployTapeBacking (Kind Backing)
open DeployTapeStorage (Memory same Separate apart valid view)
open DeployTapeHeader (atByte)
open DeployTapeHeap (State regions record memory)
open DeployArchiveRead (Full Tape Media recover)
open DeployArchiveRecord (Limits)
open DeployPrepare (maxWord)
set_option maxHeartbeats 950000
set_option maxRecDepth 16384
noncomputable section

structure Allocation (k : Kind) where
  backing : Backing k
  owner : Nat
  input : DeployTapeBacking.Input

def Granted {k : Kind} (a : Allocation k) (limit : UInt32) (n : Nat) :=
  DeployTapeBacking.new k limit n a.input = .success a.backing a.owner

variable {k : Kind} {a : Allocation k} {limit : UInt32} {n : Nat}

theorem count (g : Granted a limit n) : a.backing.capacity = n :=
  (DeployTapeBacking.allocated g).1

theorem route (g : Granted a limit n) :
    a.owner = DeployReserve.route a.input.reserve ∧ a.owner < 2^64 := by
  have eq := (DeployTapeBacking.allocated g).2.2.1
  exact ⟨eq,by rw [eq];exact a.input.routeFits⟩

def filled (a : Allocation k) := DeployTapeBacking.header a.backing a.owner a.backing.capacity

theorem fill (g : Granted a limit n) :
    DeployTapeBacking.fill k n (DeployTapeBacking.header a.backing a.owner 0) = some (filled a) := by
  rw [← count g]
  exact DeployTapeBacking.complete _ _

theorem fields (g : Granted a limit n) :
    read64 (filled a) 0 = n ∧ read64 (filled a) 8 = a.backing.base ∧
    read64 (filled a) 16 = n ∧ read64 (filled a) 24 = 8 ∧
    read64 (filled a) 32 = k.stride * n ∧ read64 (filled a) 40 = a.owner ∧
    read64 (filled a) 48 = n := by
  obtain ⟨cap,ptr,len,max⟩ := DeployTapeBacking.words a.backing a.owner _ (Nat.le_refl _)
  obtain ⟨align,bytes,owner⟩ := DeployTapeBacking.chargeWords a.backing a.owner
    a.backing.capacity (route g).2
  rw [← count g]
  exact ⟨cap,ptr,len,align,bytes,owner,max⟩

theorem present (a : Allocation k) :
    (∀ i, i < 56 → (filled a i).isSome = true) ∧ read64 (filled a) 0 ≠ maxWord :=
  ⟨DeployTapeBacking.initialized _ _ _,DeployTapeBacking.noSentinel _ _ _ (Nat.le_refl _)⟩

structure Supply where
  prior : DeployBinding.Context
  initial : Memory
  reader : Image
  localData : Image
  entries : Allocation .entry
  leaves : Allocation .leaf
  tapes : Allocation .tape
  effects : Nat → Allocation .effect
  ledgers : Nat → Allocation .ledger

def ceiling (lim : Limits) := (min lim.effects (2^32-1)).toUInt32

theorem ceiling_iff (lim : Limits) (n : Nat) :
    n ≤ (ceiling lim).toNat ↔ n ≤ lim.effects ∧ n < 2^32 := by
  have h : min lim.effects (2^32-1) < 2^32 := by omega
  rw [ceiling,Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt h]
  omega

structure Issued (s : Supply) (r : Full) (lim : Limits) : Prop where
  entries : Granted s.entries lim.entries r.entries.length
  leaves : Granted s.leaves lim.statements r.leaves.length
  tapes : Granted s.tapes lim.statements r.tapes.length
  nested : ∀ i t, r.tapes[i]? = some t →
    Granted (s.effects i) (ceiling lim) t.effects.length ∧
    Granted (s.ledgers i) (ceiling lim) t.effects.length
  lengths : r.tapes.length = r.leaves.length
  ownerFits : s.prior.producer + 79400 ≤ 2^64

variable {s : Supply} {r : Full} {lim : Limits} {P : Type} [DecidableEq P]
  {c : DeployArchiveRecord.Context P} {file : Media}

/-- Equality of the independently decoded counts is a result of
verify_record. No equality of the header words is an input. -/
theorem issue (success : recover c lim file = some r)
    (entries : Granted s.entries lim.entries r.entries.length)
    (leaves : Granted s.leaves lim.statements r.leaves.length)
    (tapes : Granted s.tapes lim.statements r.tapes.length)
    (nested : ∀ i t, r.tapes[i]? = some t →
      Granted (s.effects i) (ceiling lim) t.effects.length ∧
      Granted (s.ledgers i) (ceiling lim) t.effects.length)
    (ownerFits : s.prior.producer + 79400 ≤ 2^64) : Issued s r lim :=
  ⟨entries,leaves,tapes,nested,
    (DeployArchiveRecord.verify_iff.mp (DeployArchiveRead.accepted.mp success).verified).lengths,
    ownerFits⟩

def localImage (s : Supply) (r : Full) : Image := fun i =>
  if 576 ≤ i ∧ i < 632 then filled s.entries (i-576)
  else if 632 ≤ i ∧ i < 688 then filled s.leaves (i-632)
  else if 744 ≤ i ∧ i < 800 then filled s.tapes (i-744)
  else if 800 ≤ i ∧ i < 840 then DeployTapeHeader.source r.manifest.source (i-800)
  else s.localData i

theorem placed (s : Supply) (r : Full) :
    same (atByte (localImage s r) 576) (filled s.entries) 56 ∧
    same (atByte (localImage s r) 632) (filled s.leaves) 56 ∧
    same (atByte (localImage s r) 744) (filled s.tapes) 56 ∧
    same (atByte (localImage s r) 800) (DeployTapeHeader.source r.manifest.source) 40 := by
  refine ⟨?_,?_,?_,?_⟩
  all_goals
    intro i lt
    simp only [localImage,atByte,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

theorem word {x y : Image} {start off size : Nat}
    (bytes : same (atByte x start) y size) (bound : off+8 ≤ size) :
    read64 x (start+off) = read64 y off := by
  exact (DeployTapeHeader.shift x start off 8).symm.trans (DeployTapeStorage.load bytes bound)

theorem counts (h : Issued s r lim) :
    s.tapes.backing.capacity = s.leaves.backing.capacity :=
  (count h.tapes).trans (h.lengths.trans (count h.leaves).symm)

def plan (h : Issued s r lim) : DeployArchiveMount.Plan where
  prior := s.prior
  reader := s.reader
  localData := localImage s r
  heap := s.initial.bytes
  leaves := DeployTapeBacking.leaves s.leaves.backing
  tapes := s.tapes.backing.base
  initialized := by
    intro i lt
    have eq : localImage s r (576+i) = filled s.entries i := (placed s r).1 i (by omega)
    rw [eq]
    exact (present _).1 i (by omega)
  nonempty := by
    have eq := word (placed s r).1 (off := 0) (by decide)
    rw [Nat.add_zero] at eq
    rw [eq]
    exact (present _).2
  tapeLive := s.tapes.backing.live
  tapeAligned := s.tapes.backing.aligned
  tapeFits := by
    change s.tapes.backing.base + 232 * s.leaves.backing.capacity ≤ 2^64
    rw [← counts h]
    exact s.tapes.backing.fits
  ownerFits := h.ownerFits

def state (h : Issued s r lim) : State where
  plan := plan h
  entries := s.entries.backing.base
  nested := fun i => (s.effects i).backing.base
  ledger := fun i => DeployTapeBacking.tail (s.effects i).owner (s.ledgers i).backing
    (s.ledgers i).owner
  initial := s.initial

theorem ready (h : Issued s r lim) (ok : recover c lim file = some r) :
    DeployArchiveMount.Ready c lim file r (DeployTapeHeap.plan (state h) r) :=
  ⟨ok,(count h.leaves).symm⟩

private theorem pointerBytes {x : Image} {start : Nat}
    (p : same (atByte x start) (filled a) 56) (i : Nat) (h : start+8 ≤ i ∧ i < start+16) :
    x i = encode a.backing.base (i-(start+8)) := by
  have eq := p (i-start) (by omega)
  unfold atByte at eq
  rw [Nat.add_sub_of_le (by omega)] at eq
  rw [eq,filled,DeployTapeBacking.header]
  simp only [show ¬i-start < 8 by omega,show i-start < 16 by omega,↓reduceIte,
    Nat.sub_sub]

private theorem lengthBytes {x : Image} {start : Nat}
    (p : same (atByte x start) (filled a) 56) (i : Nat) (h : start+16 ≤ i ∧ i < start+24) :
    x i = encode a.backing.capacity (i-(start+16)) := by
  have eq := p (i-start) (by omega)
  unfold atByte at eq
  rw [Nat.add_sub_of_le (by omega)] at eq
  rw [eq,filled,DeployTapeBacking.header]
  simp only [show ¬i-start < 8 by omega,show ¬i-start < 16 by omega,
    show i-start < 24 by omega,↓reduceIte,Nat.sub_sub]

/-- The earlier destination projection writes the same four words
already provided by the completed charged headers. -/
theorem unchanged (h : Issued s r lim) :
    DeployArchiveMount.destination (state h).plan = localImage s r := by
  obtain ⟨_,leaves,tapes,_⟩ := placed s r
  funext i
  rw [DeployArchiveMount.destination]
  split
  · next eq => exact (pointerBytes leaves i eq).symm
  split
  · next eq => exact (lengthBytes leaves i eq).symm
  split
  · next eq => exact (pointerBytes tapes i eq).symm
  split
  · next eq =>
    have same := lengthBytes tapes i eq
    rw [counts h] at same
    exact same.symm
  · rfl

theorem tables (h : Issued s r lim) :
    same (atByte (record (state h)) 0) (filled s.entries) 56 ∧
    same (atByte (record (state h)) 56) (filled s.leaves) 56 ∧
    same (atByte (record (state h)) 112) (filled s.tapes) 56 := by
  rw [record,unchanged h]
  obtain ⟨e,l,t,_⟩ := placed s r
  refine ⟨?_,?_,?_⟩
  · intro i hi
    rw [atByte,Nat.zero_add]
    exact (DeployCustody.handles (localImage s r) ⟨i,hi⟩).1.trans (e i hi)
  · intro i hi
    exact (DeployCustody.handles (localImage s r) ⟨i,hi⟩).2.1.trans (l i hi)
  · intro i hi
    exact (DeployCustody.handles (localImage s r) ⟨i,hi⟩).2.2.trans (t i hi)

theorem source (h : Issued s r lim) :
    same (atByte (record (state h)) 168) (DeployTapeHeader.source r.manifest.source) 40 := by
  rw [record,unchanged h]
  intro i hi
  refine Eq.trans ?_ ((placed s r).2.2.2 i hi)
  simp only [atByte,DeployCustody.record,DeployCustody.spans,
    DeployCustody.field,Nat.add_sub_cancel_left]
  repeat' first | rfl | omega | split

theorem handles (h : Issued s r lim) : DeployTapeVerify.Handles (state h) r := by
  obtain ⟨entry,leaf,tape⟩ := tables h
  obtain ⟨_,ep,en,_⟩ := fields h.entries
  obtain ⟨_,lp,ln,_⟩ := fields h.leaves
  obtain ⟨_,tp,tn,_⟩ := fields h.tapes
  have id := (DeployTapeHeader.shift (record (state h)) 168 32 8).symm.trans
    (DeployTapeHeader.identity (source h)).2
  exact ⟨(word entry (off:=8) (by decide)).trans ep,
    (word entry (off:=16) (by decide)).trans en,id,
    (word leaf (off:=8) (by decide)).trans lp,
    (word leaf (off:=16) (by decide)).trans ln,
    (word tape (off:=8) (by decide)).trans tp,
    (word tape (off:=16) (by decide)).trans tn⟩

def Live (x : Image) (start : Nat) :=
  (∀ i, i < 56 → (x (start+i)).isSome = true) ∧ read64 x start ≠ maxWord

theorem live {x : Image} {start : Nat} (eq : same (atByte x start) (filled a) 56) :
    Live x start := by
  refine ⟨?_,?_⟩
  · intro i hi
    change (atByte x start i).isSome = true
    rw [eq i hi]
    exact (present a).1 i hi
  · have e := word eq (off:=0) (by decide)
    rw [Nat.add_zero] at e
    rw [e]
    exact (present a).2

/-- Including zero-capacity buffers. No nonzero statement count is
needed to distinguish Some(Vec::new()) from the missing variant. -/
theorem initialized (h : Issued s r lim) :
    Live (record (state h)) 0 ∧ Live (record (state h)) 56 ∧ Live (record (state h)) 112 := by
  obtain ⟨a,b,c⟩ := tables h
  exact ⟨live a,live b,live c⟩

theorem validTable (g : Granted a limit n) (m : Memory) :
    valid ⟨a.backing.base,k.stride*n,m⟩ := by
  rw [← count g]
  exact ⟨a.backing.live,a.backing.aligned,a.backing.fits,DeployTapeBacking.extent a.backing⟩

theorem separate (h : Issued s r lim) (aligned : s.prior.producer % 8 = 0)
    (disjoint : (regions (state h) r).Pairwise apart) :
    Separate (regions (state h) r) := by
  refine ⟨disjoint,?_⟩
  intro reg mem
  simp only [regions,List.mem_cons] at mem
  rcases mem with rfl | rfl | rfl | rfl | nested
  · change 0 < s.prior.producer+65104 ∧ (s.prior.producer+65104)%8 = 0 ∧
      s.prior.producer+65104+13984 ≤ 2^64 ∧ 13984 < 2^63
    have := h.ownerFits
    exact ⟨by omega,by omega,by omega,by decide⟩
  · exact validTable h.entries _
  · exact validTable h.leaves _
  · exact validTable h.tapes _
  · obtain ⟨⟨t,i⟩,atIndex,rfl⟩ := List.mem_map.mp nested
    have hit := List.mk_mem_zipIdx_iff_getElem?.mp atIndex
    exact validTable (h.nested i t hit).1 _

variable {i : Nat} {t : Tape}

theorem effective (ok : recover c lim file = some r) (hit : r.tapes[i]? = some t) :
    0 < t.effects.length ∧ t.effects.length ≤ (ceiling lim).toNat := by
  have verified := (DeployArchiveRead.accepted.mp ok).verified
  have len := (DeployArchiveRecord.verify_iff.mp verified).lengths
  have lt : i < r.leaves.length := by
    rw [← len]
    exact (List.getElem?_eq_some_iff.mp hit).1
  obtain ⟨u,row,_,_,_,_,_,_,_,nz,size,small,_⟩ :=
    DeployArchiveRecord.selected verified (List.getElem?_eq_getElem lt)
  cases Option.some.inj (row.symm.trans hit)
  rw [size,ceiling_iff]
  exact ⟨Nat.pos_of_ne_zero fun eq => nz (UInt32.toNat_inj.mp eq),
    size ▸ small,UInt32.toNat_lt _⟩

/-- On a completed move the effects Vec occupies bytes 0..23 and the
charge occupies bytes 152..175. The ledger remains a charged buffer. -/
theorem nested (h : Issued s r lim) (hit : r.tapes[i]? = some t) :
    let tape := DeployTapeHeap.funded (state h) i t
    same tape (filled (s.effects i)) 24 ∧
    same (atByte tape 152) (atByte (filled (s.effects i)) 24) 24 ∧
    same (atByte tape 176) (filled (s.ledgers i)) 56 := by
  obtain ⟨left,right⟩ := h.nested i t hit
  have size := count left
  have sameSize := size.trans (count right).symm
  refine ⟨?_,?_,?_⟩
  · intro j lt
    simp only [DeployTapeHeap.funded,show j < 152 by omega,↓reduceIte,DeployTapeHeader.tape,
      filled,DeployTapeBacking.header,size]
    repeat' first | rfl | omega | split
  · intro j lt
    simp only [atByte,DeployTapeHeap.funded,show ¬152+j < 152 by omega,↓reduceIte,
      Nat.add_sub_cancel_left]
    exact DeployTapeBacking.tailCharge _ _ _ _ sameSize j lt
  · intro j lt
    simp only [atByte,DeployTapeHeap.funded,show ¬176+j < 152 by omega,↓reduceIte,
      show 176+j-152 = 24+j by omega]
    change DeployTapeBacking.tail _ _ _ _ = _
    rw [DeployTapeBacking.tail]
    simp only [Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

theorem stored (h : Issued s r lim) (ok : Separate (regions (state h) r))
    (hit : r.tapes[i]? = some t) :
    let tape := view (memory (state h) r) (s.tapes.backing.base + 232*i)
    same tape (filled (s.effects i)) 24 ∧
    same (atByte tape 152) (atByte (filled (s.effects i)) 24) 24 ∧
    same (atByte tape 176) (filled (s.ledgers i)) 56 := by
  obtain ⟨vec,charge,ledger⟩ := nested h hit
  have loaded := DeployTapeHeap.tape ok hit
  exact ⟨fun j lt => (loaded j (by omega)).trans (vec j lt),
    fun j lt => (loaded (152+j) (by omega)).trans (charge j lt),
    fun j lt => (loaded (176+j) (by omega)).trans (ledger j lt)⟩

theorem inner (h : Issued s r lim) (ok : Separate (regions (state h) r))
    (hit : r.tapes[i]? = some t) :
    let tape := view (memory (state h) r) (s.tapes.backing.base + 232*i)
    read64 tape 0 = t.effects.length ∧ read64 tape 8 = (s.effects i).backing.base ∧
    read64 tape 16 = t.effects.length ∧ read64 tape 160 = 512*t.effects.length ∧
    read64 tape 168 = (s.effects i).owner ∧ read64 tape 184 = (s.ledgers i).backing.base ∧
    read64 tape 192 = t.effects.length ∧ read64 tape 208 = 1168*t.effects.length ∧
    read64 tape 216 = (s.ledgers i).owner ∧ read64 tape 224 = t.effects.length := by
  obtain ⟨vec,charge,ledger⟩ := stored h ok hit
  obtain ⟨left,right⟩ := h.nested i t hit
  obtain ⟨cap,ptr,len,_,qty,key,_⟩ := fields left
  obtain ⟨_,base,n,_,bytes,owner,max⟩ := fields right
  have cs := word charge (off:=8) (by decide)
  have co := word charge (off:=16) (by decide)
  unfold read64 at cs co
  rw [DeployTapeHeader.shift] at cs co
  exact ⟨(DeployTapeStorage.load vec (off:=0) (w:=8) (by decide)).trans cap,
    (DeployTapeStorage.load vec (off:=8) (w:=8) (by decide)).trans ptr,
    (DeployTapeStorage.load vec (off:=16) (w:=8) (by decide)).trans len,
    cs.trans qty,co.trans key,(word ledger (off:=8) (by decide)).trans base,
    (word ledger (off:=16) (by decide)).trans n,
    (word ledger (off:=32) (by decide)).trans bytes,
    (word ledger (off:=40) (by decide)).trans owner,
    (word ledger (off:=48) (by decide)).trans max⟩

/-- The offset-40 words used by FundedRecord::belongs_to are the
original refund routes. They need not be root pool pointers. -/
theorem routes (h : Issued s r lim) :
    read64 (record (state h)) 40 = DeployReserve.route s.entries.input.reserve ∧
    read64 (record (state h)) 96 = DeployReserve.route s.leaves.input.reserve ∧
    read64 (record (state h)) 152 = DeployReserve.route s.tapes.input.reserve := by
  obtain ⟨entry,leaf,tape⟩ := tables h
  have header {k : Kind} {a : Allocation k} {n limit} (ok : Granted a limit n) :
      read64 (filled a) 40 = DeployReserve.route a.input.reserve :=
    (fields ok).2.2.2.2.2.1.trans (route ok).1
  exact ⟨(word entry (off:=40) (by decide)).trans (header h.entries),
    (word leaf (off:=40) (by decide)).trans (header h.leaves),
    (word tape (off:=40) (by decide)).trans (header h.tapes)⟩

/-- Every initialized outer header at the owning address equals the
result of filling the allocation in place. No allocation is requested
by the final reversal. -/
theorem completed (h : Issued s r lim) (ok : Separate (regions (state h) r)) :
    let x := view (memory (state h) r) (DeployArchiveMount.addr (state h).plan)
    same (atByte x 13648) (filled s.entries) 56 ∧
    same (atByte x 13704) (filled s.leaves) 56 ∧
    same (atByte x 13760) (filled s.tapes) 56 ∧
    DeployTapeBacking.fill .entry r.entries.length
      (DeployTapeBacking.header s.entries.backing s.entries.owner 0) = some (filled s.entries) ∧
    DeployTapeBacking.fill .leaf r.leaves.length
      (DeployTapeBacking.header s.leaves.backing s.leaves.owner 0) = some (filled s.leaves) ∧
    DeployTapeBacking.fill .tape r.tapes.length
      (DeployTapeBacking.header s.tapes.backing s.tapes.owner 0) = some (filled s.tapes) := by
  obtain ⟨entry,leaf,tape⟩ := tables h
  have bytes (off : Nat) (hi : off < 328) :
      view (memory (state h) r) (DeployArchiveMount.addr (state h).plan) (13648+off) =
        record (state h) off :=
    (DeployTapeHeap.owned ok _ (by omega)).trans
      (DeployCustody.payload (state h).plan.reader (record (state h)) ⟨off,hi⟩)
  refine ⟨?_,?_,?_,fill h.entries,fill h.leaves,fill h.tapes⟩
  · intro j lt
    rw [atByte,bytes _ (by omega)]
    simpa only [atByte,Nat.zero_add] using entry j lt
  · intro j lt
    rw [atByte,show 13704+j = 13648+(56+j) by omega,bytes _ (by omega)]
    exact leaf j lt
  · intro j lt
    rw [atByte,show 13760+j = 13648+(112+j) by omega,bytes _ (by omega)]
    exact tape j lt

#print axioms count
#print axioms route
#print axioms fill
#print axioms fields
#print axioms present
#print axioms ceiling_iff
#print axioms issue
#print axioms placed
#print axioms word
#print axioms counts
#print axioms ready
#print axioms pointerBytes
#print axioms lengthBytes
#print axioms unchanged
#print axioms tables
#print axioms source
#print axioms handles
#print axioms live
#print axioms initialized
#print axioms validTable
#print axioms separate
#print axioms effective
#print axioms nested
#print axioms stored
#print axioms inner
#print axioms routes
#print axioms completed
end
end Fastpq.Security.DeployTapeAllocate
