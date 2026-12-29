import FastpqDeployArchiveMemory
import FastpqDeployRequest
import FastpqDeploySplit
import FastpqDeployRefund

/-! Fixed backing for the recovered archive on the pinned 64-bit target.
The reader enforces a u32 count limit for the outer arrays. Nested
effects and ledger use a usize limit and must match the u32 leaf count
on verified rows. Here their effective bound is the smaller limit.
Each element is nonzero-sized. Vec::from_raw_parts receives exactly the
requested capacity, even if an allocator has larger size classes.

The refund recipient is the reservation's retained route. A refund can
increase a live attempt's credit without reducing the pool counter.
TODO: derive the allocator and atomic observations, physical disjointness,
destructor completion and Rust layouts from the native execution. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::macro_rules! fixed_sequence {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::impl DecodeField<5, Vec<FastpqExecutionEffectsV1>> for SourceDestination {
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub struct ChargedBuffer<T> {
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn new(capacity: usize, budget: &AllocationBudget)
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::fn allocate(
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn push_reserved(&mut self, value: T)
-- Rust: crates/iroha_allocation/src/lib.rs::pub fn try_reserve(&self, layout: Layout)
-- Rust: crates/iroha_allocation/src/lib.rs::pub fn try_split(
-- Rust: crates/iroha_allocation/src/lib.rs::impl Drop for AllocationCharge {
namespace Fastpq.Security.DeployTapeBacking
open DeployResult (Image)
open DeployContext (read64 encode readWritten)
set_option maxHeartbeats 750000
set_option maxRecDepth 8192

inductive Kind where
  | entry | leaf | tape | pending | effect | ledger
  deriving DecidableEq

def Kind.stride : Kind → Nat
  | .entry => 88
  | .leaf => 240
  | .tape => 232
  | .pending => 1592
  | .effect => 512
  | .ledger => 1168

theorem stride (k : Kind) : 0 < k.stride ∧ k.stride % 8 = 0 ∧ k.stride ≤ 1592 := by
  cases k <;> decide

/-- The upper bound on Layout size, rounded up to alignment, is
isize::MAX. All four strides are already multiples of the alignment. -/
def layout (k : Kind) (count : Nat) : Option Nat :=
  if count ≤ (2^63-1) / k.stride then some (k.stride * count) else none

theorem overflow (k : Kind) (count : Nat) :
    layout k count = none ↔ 2^63 ≤ k.stride * count := by
  simp only [layout,Nat.le_div_iff_mul_le (stride k).1,Nat.mul_comm count k.stride]
  split <;> simp <;> omega

theorem checked (k : Kind) (limit : UInt32) (count : Nat) (small : count ≤ limit.toNat) :
    layout k count = some (k.stride * count) ∧ k.stride * count < 2^63 ∧
    (k.stride * count) % 8 = 0 := by
  have fit : k.stride * count < 2^63 := by
    have := limit.toNat_lt
    have := Nat.mul_le_mul_right count (stride k).2.2
    omega
  refine ⟨?_,fit,by rw [Nat.mul_mod,(stride k).2.1,Nat.zero_mul,Nat.zero_mod]⟩
  simp only [layout,Nat.le_div_iff_mul_le (stride k).1,Nat.mul_comm count k.stride]
  split
  · rfl
  · omega

structure Backing (k : Kind) where
  base : Nat
  capacity : Nat
  limit : UInt32
  admitted : capacity ≤ limit.toNat
  aligned : base % 8 = 0
  live : 0 < base
  addressable : base < 2^64
  fits : base + k.stride * capacity ≤ 2^64

def leaves (b : Backing .leaf) : DeployArchiveMemory.Backing :=
  ⟨b.base,b.capacity,b.limit,b.admitted,b.aligned,b.live,b.fits⟩

variable {k : Kind}

theorem capacity (b : Backing k) : b.capacity < 2^32 :=
  Nat.lt_of_le_of_lt b.admitted b.limit.toNat_lt

theorem extent (b : Backing k) : k.stride * b.capacity < 2^63 :=
  (checked k b.limit b.capacity b.admitted).2.1

theorem slot (b : Backing k) (j : Nat) (lt : j < b.capacity) :
    (b.base + k.stride * j) % 8 = 0 ∧
    b.base + k.stride * j + k.stride ≤ 2^64 ∧
    k.stride * j + k.stride < 2^63 := by
  have bound := Nat.mul_le_mul_left k.stride lt
  rw [Nat.mul_succ] at bound
  have := b.fits
  have := extent b
  refine ⟨?_,by omega,by omega⟩
  rw [Nat.add_mod,b.aligned,Nat.mul_mod,(stride k).2.1,Nat.zero_mul]

theorem byte (b : Backing k) (j i : Nat) (lt : j < b.capacity) (ok : i < k.stride) :
    b.base + k.stride * j + i < 2^64 ∧
    (b.base + k.stride * j + i) % 2^64 = b.base + k.stride * j + i := by
  have := (slot b j lt).2.1
  exact ⟨by omega,Nat.mod_eq_of_lt (by omega)⟩

/-- The pinned 56-byte layout. Vec capacity, pointer and initialized
length precede the charge's layout and owner, then the logical capacity. -/
def header (b : Backing k) (owner used : Nat) : Image := fun i =>
  if i < 8 then encode b.capacity i
  else if i < 16 then encode b.base (i-8)
  else if i < 24 then encode used (i-16)
  else if i < 32 then encode 8 (i-24)
  else if i < 40 then encode (k.stride * b.capacity) (i-32)
  else if i < 48 then encode owner (i-40)
  else if i < 56 then encode b.capacity (i-48)
  else none

private theorem someByte (n i : Nat) : (encode n i).isSome = true := by
  induction i generalizing n with
  | zero => rfl
  | succ i ih => exact ih _

theorem initialized (b : Backing k) (owner used i : Nat) (hi : i < 56) :
    (header b owner used i).isSome = true := by
  unfold header
  repeat' first | exact someByte _ _ | split | omega

theorem words (b : Backing k) (owner used : Nat) (bound : used ≤ b.capacity) :
    read64 (header b owner used) 0 = b.capacity ∧
    read64 (header b owner used) 8 = b.base ∧
    read64 (header b owner used) 16 = used ∧
    read64 (header b owner used) 48 = b.capacity := by
  have := capacity b
  have := b.addressable
  refine ⟨?_,?_,?_,?_⟩
  all_goals
    apply readWritten _ _ _ _ _ (by omega)
    intro i hi
    simp only [header,Nat.zero_add,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

theorem chargeWords (b : Backing k) (owner used : Nat) (fits : owner < 2^64) :
    read64 (header b owner used) 24 = 8 ∧
    read64 (header b owner used) 32 = k.stride * b.capacity ∧
    read64 (header b owner used) 40 = owner := by
  have := extent b
  refine ⟨?_,?_,?_⟩
  all_goals
    apply readWritten _ _ _ _ _ (by omega)
    intro i hi
    simp only [header,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

theorem noSentinel (b : Backing k) (owner used : Nat) (bound : used ≤ b.capacity) :
    read64 (header b owner used) 0 ≠ 2^64-1 := by
  rw [(words b owner used bound).1]
  have := capacity b
  omega

/-- The logical guard precedes the Vec capacity check. Only the
normal branch writes a slot and then advances the initialized length. -/
inductive Push where
  | panic
  | grow
  | store (address : Nat) (next : Image)

def pushReserved (kind : Kind) (h : Image) :=
  let len := read64 h 16
  if len ≥ read64 h 48 then Push.panic
  else if len = read64 h 0 then Push.grow
  else Push.store ((read64 h 8 + kind.stride * len) % 2^64)
    (DeployContext.write h 16 8 (encode ((len+1)%2^64)))

theorem setLength (b : Backing k) (owner used next : Nat) :
    DeployContext.write (header b owner used) 16 8 (encode next) = header b owner next := by
  funext i
  simp only [DeployContext.write,header]
  repeat' first | rfl | omega | split

theorem push (b : Backing k) (owner used : Nat) (lt : used < b.capacity) :
    pushReserved k (header b owner used) =
      .store (b.base + k.stride * used) (header b owner (used + 1)) ∧
    used + 1 ≤ b.capacity ∧
    ∀ i, i < k.stride → b.base + k.stride * used + i < 2^64 := by
  obtain ⟨cap,base,len,logical⟩ := words b owner used (Nat.le_of_lt lt)
  have bound := capacity b
  have room := (slot b used lt).2.1
  have step := (stride k).1
  refine ⟨?_,lt,fun i hi => (byte b used i lt hi).1⟩
  simp only [pushReserved,cap,base,len,logical,Nat.not_le.mpr lt,Nat.ne_of_lt lt,
    ↓reduceIte,Nat.mod_eq_of_lt (show b.base + k.stride * used < 2^64 by omega),
    Nat.mod_eq_of_lt (show used+1 < 2^64 by omega),setLength]

theorem full (b : Backing k) (owner : Nat) :
    pushReserved k (header b owner b.capacity) = .panic := by
  obtain ⟨_,_,len,logical⟩ := words b owner b.capacity (Nat.le_refl _)
  simp [pushReserved,len,logical]

theorem noGrowth (b : Backing k) (owner used : Nat) (bound : used ≤ b.capacity) :
    pushReserved k (header b owner used) ≠ .grow := by
  rcases Nat.eq_or_lt_of_le bound with rfl | lt
  · rw [full]; nofun
  · rw [(push b owner used lt).1]; nofun

def fill (kind : Kind) : Nat → Image → Option Image
  | 0, h => some h
  | n+1, h =>
    match pushReserved kind h with
    | .store _ next => fill kind n next
    | _ => none

theorem filled (b : Backing k) (owner used n : Nat) (bound : used ≤ b.capacity) :
    fill k n (header b owner used) =
      if used+n ≤ b.capacity then some (header b owner (used+n)) else none := by
  induction n generalizing used with
  | zero => simp [fill,bound]
  | succ n ih =>
    rcases Nat.eq_or_lt_of_le bound with eq | lt
    · subst used
      simp [fill,full]
    · rw [fill,(push b owner used lt).1]
      dsimp only
      rw [ih (used+1) lt,show used+1+n = used+(n+1) by omega]

theorem complete (b : Backing k) (owner : Nat) :
    fill k b.capacity (header b owner 0) = some (header b owner b.capacity) := by
  simp [filled b owner 0 b.capacity (Nat.zero_le _)]

/-! The single Layout::array request reuses the existing reservation,
split and refund programs, including their observed loop histories. -/

structure Input where
  reserve : DeployReserve.Inputs
  locking : DeployRequest.Calls
  splitStrong : UInt64
  pointer : UInt64
  routeFits : DeployReserve.route reserve < 2^64
  refundStart : UInt64
  refunds : List DeployRefund.Sample

def request (x : Input) (bytes : Nat) :=
  { x.reserve with bytes := bytes.toUInt64 }

def reserve (x : Input) (bytes : Nat) := DeployRequest.run (request x bytes) x.locking

def account (x : Input) (bytes : Nat) : DeploySplit.Account :=
  let reply := DeployReserve.reply (request x bytes) .grant
  ⟨read64 reply 8,read64 reply 16⟩

theorem granted (x : Input) (bytes : Nat) (fit : bytes < 2^64) :
    account x bytes = ⟨DeployReserve.route x.reserve,bytes⟩ := by
  obtain ⟨ptr,len⟩ := DeployReserve.granted (request x bytes) x.routeFits
  rw [account,ptr,len]
  change DeploySplit.Account.mk _ bytes.toUInt64.toNat = _
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt fit]
  rfl

def splitStep (x : Input) (bytes : Nat) :=
  DeploySplit.step (account x bytes) (.split 8 bytes) x.splitStrong.toNat

def charge (x : Input) (bytes : Nat) :=
  DeploySplit.decode (.split 8 bytes) (splitStep x bytes)

theorem splitExact (x : Input) (bytes : Nat) (fit : bytes < 2^64)
    (low : x.splitStrong.toNat < 9223372036854775807) :
    charge x bytes = .charge ⟨DeployReserve.route x.reserve,bytes⟩ ∧
    (splitStep x bytes).account = ⟨DeployReserve.route x.reserve,0⟩ ∧
    (splitStep x bytes).result = some ⟨8,bytes,DeployReserve.route x.reserve⟩ := by
  rw [charge,splitStep,granted x bytes fit,
    DeploySplit.issued ⟨DeployReserve.route x.reserve,bytes⟩ (.split 8 bytes) x.splitStrong.toNat
      (Nat.le_refl bytes) low]
  simp only [DeploySplit.Request.bytes,Nat.sub_self]
  refine ⟨?_,?_,?_⟩ <;> first | rfl | trivial

theorem splitAbort (x : Input) (bytes : Nat) (fit : bytes < 2^64)
    (high : 9223372036854775807 ≤ x.splitStrong.toNat) :
    charge x bytes = .abort := by
  rw [charge,splitStep,granted x bytes fit,DeploySplit.abort
    ⟨DeployReserve.route x.reserve,bytes⟩ (.split 8 bytes) x.splitStrong.toNat
      (Nat.le_refl bytes) high]
  rfl

theorem noShortSplit (x : Input) (bytes : Nat) (fit : bytes < 2^64) (ask left : Nat) :
    charge x bytes ≠ .refused ask left := by
  by_cases low : x.splitStrong.toNat < 9223372036854775807
  · rw [(splitExact x bytes fit low).1]; nofun
  · rw [splitAbort x bytes fit (Nat.le_of_not_gt low)]; nofun

def refund (x : Input) (owner bytes : Nat) :=
  DeployRefund.refund x.reserve.m owner bytes x.refundStart.toNat x.refunds

inductive Failure where
  | countLimit
  | demandOverflow
  | exceeds (bytes limit : Nat)
  | capacity (bytes visible limit : Nat)
  | pending
  | raised
  | abort
  | shortSplit
  | invalidPointer
  | allocator (bytes : Nat) (credit : DeployRefund.Credit)
  deriving DecidableEq

/-- A pending lock, a process abort and an exceptional exit do not
construct an allocation error in Rust. Distinguish all three. -/
def issue (x : Input) (bytes : Nat) : Except Failure DeploySplit.Account :=
  match (reserve x bytes).exit with
  | .pending => .error .pending
  | .raised => .error .raised
  | .abort => .error .abort
  | .returned .exceeds => .error (.exceeds bytes (DeployReserve.limit x.reserve))
  | .returned (.capacity visible) =>
    .error (.capacity bytes visible (DeployReserve.limit x.reserve))
  | .returned .grant =>
    match charge x bytes with
    | .abort => .error .abort
    | .refused .. => .error .shortSplit
    | .charge paid => .ok paid

theorem issue_iff {x : Input} {bytes : Nat} {paid : DeploySplit.Account} (fit : bytes < 2^64) :
    issue x bytes = .ok paid ↔
      (reserve x bytes).exit = .returned .grant ∧ x.splitStrong.toNat < 9223372036854775807 ∧
      paid = ⟨DeployReserve.route x.reserve,bytes⟩ := by
  by_cases low : x.splitStrong.toNat < 9223372036854775807
  · rw [issue,(splitExact x bytes fit low).1]
    cases (reserve x bytes).exit with
    | returned a => cases a <;> simp [low,eq_comm]
    | _ => simp
  · rw [issue,splitAbort x bytes fit (Nat.le_of_not_gt low)]
    cases (reserve x bytes).exit with
    | returned a => cases a <;> simp [low]
    | _ => simp

inductive Result (k : Kind) where
  | success (b : Backing k) (owner : Nat)
  | failure (why : Failure)

/-- Vec::new uses its aligned dangling pointer for an empty allocation.
Only nonzero requests observe a result from the global allocator. -/
def base (x : Input) (count : Nat) := if count = 0 then 8 else x.pointer.toNat

theorem baseFits (x : Input) (count : Nat) : base x count < 2^64 := by
  unfold base
  split
  · decide
  · exact x.pointer.toNat_lt

def failed (x : Input) (paid : DeploySplit.Account) : Failure :=
  match (refund x paid.owner paid.remaining).outcome with
  | none => .pending
  | some c => .allocator paid.remaining c

/-- A non-null return outside the allocator contract is separated
from Rust's null refusal. It does not enter the Vec model. -/
def create (k : Kind) (lim : UInt32) (count : Nat) (x : Input)
    (bound : count ≤ lim.toNat) (paid : DeploySplit.Account) : Result k :=
  if zero : base x count = 0 then .failure (failed x paid)
  else if ok : base x count % 8 = 0 ∧ base x count + k.stride * count ≤ 2^64 then
    .success ⟨base x count,count,lim,bound,ok.1,Nat.pos_of_ne_zero zero,baseFits x count,ok.2⟩
      paid.owner
  else .failure .invalidPointer

def new (k : Kind) (lim : UInt32) (count : Nat) (x : Input) : Result k :=
  if bound : count ≤ lim.toNat then
    match layout k count with
    | none => .failure .demandOverflow
    | some bytes =>
      match issue x bytes with
      | .error cause => .failure cause
      | .ok paid => create k lim count x bound paid
  else .failure .countLimit

variable {lim : UInt32} {count owner : Nat} {x : Input} {b : Backing k}

theorem limited (large : lim.toNat < count) :
    new k lim count x = .failure .countLimit := by
  simp only [new,Nat.not_le.mpr large,↓reduceDIte]

theorem admitted (bound : count ≤ lim.toNat) :
    new k lim count x =
      match issue x (k.stride*count) with
      | .error cause => .failure cause
      | .ok paid => create k lim count x bound paid := by
  simp only [new,bound,↓reduceDIte,(checked k lim count bound).1]

theorem allocated (ok : new k lim count x = .success b owner) :
    b.capacity = count ∧ b.limit = lim ∧ owner = DeployReserve.route x.reserve ∧
    b.base = base x count ∧
    (reserve x (k.stride*count)).exit = .returned .grant ∧
    x.splitStrong.toNat < 9223372036854775807 := by
  by_cases bound : count ≤ lim.toNat
  · rw [admitted bound] at ok
    split at ok
    · contradiction
    · rename_i paid issued
      have fit := (checked k lim count bound).2.1
      obtain ⟨grant,low,rfl⟩ := (issue_iff (by omega)).mp issued
      unfold create at ok
      split at ok
      · contradiction
      · split at ok
        · cases ok
          exact ⟨rfl,rfl,rfl,rfl,grant,low⟩
        · contradiction
  · rw [limited (Nat.lt_of_not_ge bound)] at ok
    contradiction

theorem succeeds :
    new k lim count x = .success b owner ↔
    b.capacity = count ∧ b.limit = lim ∧ owner = DeployReserve.route x.reserve ∧
    b.base = base x count ∧
    (reserve x (k.stride*count)).exit = .returned .grant ∧
    x.splitStrong.toNat < 9223372036854775807 := by
  refine ⟨allocated,?_⟩
  rintro ⟨rfl,rfl,rfl,ptr,grant,low⟩
  have fit : k.stride * b.capacity < 2^64 := by have := extent b; omega
  have paid := (issue_iff (x:=x) fit).mpr ⟨grant,low,rfl⟩
  rw [admitted b.admitted,paid]
  dsimp only
  unfold create
  split
  · have := b.live
    omega
  · split
    · cases b
      simp only at ptr
      cases ptr
      rfl
    · next bad => exact False.elim (bad (ptr ▸ ⟨b.aligned,b.fits⟩))

theorem refusal (bound : count ≤ lim.toNat) {why : Failure}
    (error : issue x (k.stride*count) = .error why) :
    new k lim count x = .failure why := by
  rw [admitted bound,error]

theorem exceeds (bound : count ≤ lim.toNat)
    (deny : (reserve x (k.stride*count)).exit = .returned .exceeds) :
    new k lim count x = .failure (.exceeds (k.stride*count) (DeployReserve.limit x.reserve)) ∧
    DeployReserve.limit x.reserve < k.stride * count := by
  have fit : k.stride * count < 2^64 := by have := (checked k lim count bound).2.1; omega
  have large := ((DeployRequest.exceeds _ _).mp deny).2.2
  change DeployReserve.limit x.reserve < (k.stride*count).toUInt64.toNat at large
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt fit] at large
  exact ⟨refusal bound (by rw [issue,deny]),large⟩

theorem shortfall (bound : count ≤ lim.toNat) {visible : Nat}
    (deny : (reserve x (k.stride*count)).exit = .returned (.capacity visible)) :
    let q := request x (k.stride * count)
    new k lim count x =
      .failure (.capacity (k.stride*count) visible (DeployReserve.limit x.reserve)) ∧
    ∃ old, DeployReserve.needed q > DeployReserve.limit q - old ∧
      visible = old - DeployReserve.retained q ∧
      (reserve x (k.stride * count)).events =
        [.observe (DeployReserve.root q+16),.store (.capacity visible),
          .unlock (DeployReserve.root q+48)] :=
  ⟨refusal bound (by rw [issue,deny]),DeployRequest.capacityFields _ _ _ deny⟩

theorem empty (x : Input) (lim : UInt32) (k : Kind)
    (grant : (reserve x 0).exit = .returned .grant)
    (low : x.splitStrong.toNat < 9223372036854775807) :
    ∃ b : Backing k, new k lim 0 x = .success b (DeployReserve.route x.reserve) ∧
      b.capacity = 0 ∧ b.base = 8 := by
  let z : Backing k := ⟨8,0,lim,Nat.zero_le _,rfl,by decide,by decide,by simp⟩
  refine ⟨z,succeeds.mpr ⟨rfl,rfl,rfl,rfl,?_,low⟩,rfl,rfl⟩
  rwa [Nat.mul_zero]

theorem refundLaw (x : Input) (owner bytes : Nat) :
    let t := refund x owner bytes
    DeployRefund.updates t = DeployRefund.expected t.outcome ∧
    ∀ c, t.outcome = some c →
      (bytes = 0 ∧ c = .zero) ∨ (bytes ≠ 0 ∧
        DeployRefund.targets (owner+16) (x.reserve.m (owner+8)) bytes c) :=
  DeployRefund.single _ _ _ _ _

theorem allocator (bound : count ≤ lim.toNat) (positive : 0 < count)
    (grant : (reserve x (k.stride*count)).exit = .returned .grant)
    (low : x.splitStrong.toNat < 9223372036854775807) (null : x.pointer = 0)
    {c : DeployRefund.Credit}
    (done : (refund x (DeployReserve.route x.reserve) (k.stride*count)).outcome = some c) :
    let route := DeployReserve.route x.reserve
    new k lim count x = .failure (.allocator (k.stride*count) c) ∧
    DeployRefund.updates (refund x route (k.stride*count)) = DeployRefund.expected (some c) ∧
    DeployRefund.targets (route+16) (x.reserve.m (route+8)) (k.stride*count) c := by
  have fit : k.stride * count < 2^64 := by have := (checked k lim count bound).2.1; omega
  have paid := (issue_iff (x:=x) fit).mpr ⟨grant,low,rfl⟩
  have zero : base x count = 0 := by simp [base,Nat.ne_of_gt positive,null]
  have law := refundLaw x (DeployReserve.route x.reserve) (k.stride*count)
  refine ⟨?_,law.1.trans (by rw [done]),?_⟩
  · simp only [admitted bound,paid,create,zero,↓reduceDIte,failed,done]
  · rcases law.2 c done with no | yes
    · exact False.elim ((Nat.ne_of_gt (Nat.mul_pos (stride k).1 positive)) no.1)
    · exact yes.2

/-- Splitting leaves an empty reservation. Its own drop cannot refund
the issued charge, including after an allocator refusal. -/
theorem remainder (ok : new k lim count x = .success b owner) :
    let after := (splitStep x (k.stride*count)).account
    after = ⟨owner,0⟩ ∧
      refund x after.owner after.remaining = ⟨[],some .zero⟩ := by
  obtain ⟨cap,_,rfl,_,_,low⟩ := allocated ok
  have fit : k.stride * count < 2^64 := by rw [← cap]; have := extent b; omega
  dsimp only
  rw [(splitExact x _ fit low).2.1]
  exact ⟨rfl,rfl⟩

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub struct AllocatedFastpqEffectsV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl DecodeField<1, Vec<FastpqExecutionEffectV1>> for PendingFastpqEffectsDecodeV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn finish(&mut self) -> Result<AllocatedFastpqEffectsV1, Error> {
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub unsafe fn into_allocation_parts(self) -> (Vec<T>, AllocationCharge)

/-- Equal counts on the two nested buffers follow from preparing one
sequence, admitting each buffer for that count and completing the tape. -/
theorem paired {effects : Backing .effect} {ledger : Backing .ledger}
    {y : Input} {other : Nat}
    (left : new .effect lim count x = .success effects owner)
    (right : new .ledger lim count y = .success ledger other) :
    effects.capacity = ledger.capacity ∧
    fill .effect count (header effects owner 0) = some (header effects owner count) ∧
    fill .ledger count (header ledger other 0) = some (header ledger other count) := by
  have l := (allocated left).1
  have r := (allocated right).1
  exact ⟨l.trans r.symm,by rw [← l]; exact complete _ _,
    by rw [← r];exact complete _ _⟩

/-- Tail at tape offset 152. The effects Vec has moved to offset zero.
Its exact original charge remains here, followed by the ledger header. -/
def tail (owner : Nat) (ledger : Backing .ledger) (ledgerOwner : Nat) : Image := fun i =>
  if i < 8 then encode 8 i
  else if i < 16 then encode (512 * ledger.capacity) (i-8)
  else if i < 24 then encode owner (i-16)
  else header ledger ledgerOwner ledger.capacity (i-24)

theorem tailInitialized (owner : Nat) (ledger : Backing .ledger) (ledgerOwner i : Nat)
    (lt : i < 80) : (tail owner ledger ledgerOwner i).isSome = true := by
  unfold tail
  repeat' first | exact someByte _ _ | exact initialized _ _ _ _ (by omega) | split

theorem tailCharge (effects : Backing .effect) (owner : Nat)
    (ledger : Backing .ledger) (ledgerOwner : Nat) (same : effects.capacity = ledger.capacity)
    (i : Nat) (hi : i < 24) :
    tail owner ledger ledgerOwner i = header effects owner effects.capacity (24+i) := by
  simp only [tail,header,Kind.stride,same]
  repeat' first | rfl | omega | split | (congr 1 <;> omega)

theorem tailLedger (owner : Nat) (ledger : Backing .ledger) (ledgerOwner offset size : Nat) :
    DeployContext.read (tail owner ledger ledgerOwner) (24+offset) size =
      DeployContext.read (header ledger ledgerOwner ledger.capacity) offset size := by
  induction size generalizing offset with
  | zero => rfl
  | succ n ih =>
    have head : tail owner ledger ledgerOwner (24+offset) =
        header ledger ledgerOwner ledger.capacity offset := by
      simp only [tail,Nat.add_sub_cancel_left]
      repeat' first | rfl | omega | split
    rw [DeployContext.read,DeployContext.read,head,Nat.add_assoc,ih]

theorem tailWords (owner : Nat) (ledger : Backing .ledger) (ledgerOwner : Nat)
    (fit : owner < 2^64) (fits : ledgerOwner < 2^64) :
    read64 (tail owner ledger ledgerOwner) 16 = owner ∧
    read64 (tail owner ledger ledgerOwner) 32 = ledger.base ∧
    read64 (tail owner ledger ledgerOwner) 40 = ledger.capacity ∧
    read64 (tail owner ledger ledgerOwner) 64 = ledgerOwner ∧
    read64 (tail owner ledger ledgerOwner) 72 = ledger.capacity := by
  obtain ⟨_,ptr,len,cap⟩ := words ledger ledgerOwner ledger.capacity (Nat.le_refl _)
  have chargeOwner := (chargeWords ledger ledgerOwner ledger.capacity fits).2.2
  have eq := tailLedger owner ledger ledgerOwner
  refine ⟨readWritten _ _ _ _ ?_ fit,(eq 8 8).trans ptr,(eq 16 8).trans len,
    (eq 40 8).trans chargeOwner,(eq 48 8).trans cap⟩
  intro i h
  simp only [tail,Nat.add_sub_cancel_left]
  repeat' first | rfl | omega | split

/-- Admission consumes retained credits first. The fresh portion uses
the successful observed pool transition, including the zero-byte case. -/
theorem debited (ok : new k lim count x = .success b owner) :
    let q := request x (k.stride * b.capacity)
    DeployReserve.retained q + DeployReserve.needed q = k.stride * b.capacity ∧
    k.stride * b.capacity ≤ DeployReserve.limit q ∧
    ((DeployReserve.prepaid q ∧ DeployReserve.needed q = 0) ∨
     ∃ old next, DeployReserve.race q = some (.won old next) ∧
       next = old + DeployReserve.needed q ∧ next < 2^64 ∧
         (next ≤ DeployReserve.limit q ∨ (DeployReserve.needed q = 0 ∧ next = old))) := by
  obtain ⟨rfl,_,_,_,grant,_⟩ := allocated ok
  let q := request x (k.stride * b.capacity)
  have fit : k.stride * b.capacity < 2^64 := by have := extent b; omega
  have qty : q.bytes.toNat = k.stride * b.capacity := by
    change (k.stride * b.capacity).toUInt64.toNat = _
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt fit]
  obtain ⟨_,_,limit,_,enough⟩ := (DeployRequest.success q x.locking).mp grant
  have h := DeployReserve.balance q
  refine ⟨(Nat.add_comm _ _).trans (h.1.trans qty),qty ▸ limit,?_⟩
  rcases enough with fast | ⟨_,_,_,a,z,run⟩
  · exact .inl ⟨fast,(h.2.mp fast).2⟩
  · exact .inr ⟨a,z,run,DeployReserve.peakBound q a z run⟩

/-- The allocator refusal path above drops the unattached charge. On
success, deallocation precedes the charge drop. Read both arguments back
out of the original initialized buffer header. The current pool memory
and atomic refund observations can differ from admission. -/
def returnCredit (h : Image) (m : DeployRefund.Load) (initial : Nat)
    (events : List DeployRefund.Sample) :=
  DeployRefund.refund m (read64 h 40) (read64 h 32) initial events

theorem dropped (ok : new k lim count x = .success b owner) (used : Nat)
    (m : DeployRefund.Load) (initial : Nat) (events : List DeployRefund.Sample) :
    let t := returnCredit (header b owner used) m initial events
    DeployRefund.updates t = DeployRefund.expected t.outcome ∧
      ∀ c, t.outcome = some c →
        (k.stride*count = 0 ∧ c = .zero) ∨ (k.stride*count ≠ 0 ∧
          DeployRefund.targets (owner+16) (m (owner+8)) (k.stride*count) c) := by
  obtain ⟨rfl,_,rfl,_⟩ := allocated ok
  obtain ⟨_,size,ptr⟩ := chargeWords b _ used x.routeFits
  dsimp only [returnCredit]
  rw [ptr,size]
  exact DeployRefund.single _ _ _ _ _

/-! Instruction sequence at 0x104a08640. A tape argument occupies its
own storage. Each pair of vector loads/stores transfers 32 bytes. The
single load/store transfers the last eight. Padding is copied as-is. -/

def chunks : List (Nat × Nat) :=
  [(192,32),(224,8),(128,32),(160,32),(64,32),(96,32),(0,32),(32,32)]

def scatter (mem : Image) (addr : Nat) (item : Image) : Image :=
  chunks.foldl (fun m p => DeploySealIR.copy m (addr+p.1) item p.1 p.2) mem

theorem transferred (mem : Image) (addr : Nat) (item : Image) :
    scatter mem addr item = DeploySealIR.copy mem addr item 0 232 := by
  funext i
  simp only [scatter,chunks,List.foldl_cons,List.foldl_nil,DeploySealIR.copy,
    Nat.zero_add,Nat.add_zero]
  repeat' first | rfl | omega | (congr 1 <;> omega) | split

theorem tapePush (b : Backing .tape) (owner used : Nat) (lt : used < b.capacity)
    (mem item : Image) :
    let addr := b.base + 232*used
    pushReserved .tape (header b owner used) = .store addr (header b owner (used+1)) ∧
    ∀ i, i < 232 → addr+i < 2^64 ∧ scatter mem addr item (addr+i) = item i := by
  obtain ⟨written,_,safe⟩ := push b owner used lt
  refine ⟨written,fun i hi => ⟨safe i hi,?_⟩⟩
  rw [transferred,DeploySealIR.copied _ _ _ _ _ _ hi,Nat.zero_add]

#print axioms stride
#print axioms overflow
#print axioms checked
#print axioms capacity
#print axioms extent
#print axioms slot
#print axioms byte
#print axioms someByte
#print axioms initialized
#print axioms words
#print axioms chargeWords
#print axioms noSentinel
#print axioms setLength
#print axioms push
#print axioms full
#print axioms noGrowth
#print axioms filled
#print axioms complete
#print axioms granted
#print axioms splitExact
#print axioms splitAbort
#print axioms noShortSplit
#print axioms issue_iff
#print axioms baseFits
#print axioms limited
#print axioms admitted
#print axioms allocated
#print axioms succeeds
#print axioms refusal
#print axioms exceeds
#print axioms shortfall
#print axioms empty
#print axioms refundLaw
#print axioms allocator
#print axioms remainder
#print axioms paired
#print axioms tailInitialized
#print axioms tailCharge
#print axioms tailLedger
#print axioms tailWords
#print axioms debited
#print axioms dropped
#print axioms transferred
#print axioms tapePush
end Fastpq.Security.DeployTapeBacking
