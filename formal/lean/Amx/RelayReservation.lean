import Amx.RelayHistory

/-! Native pending admission before the first signature. A route's original observation
lease serializes group construction; its shorter quota lock covers inventory, each
no-replace publication and each guarded removal. The inventory and file projections
below use successfully authenticated original names and bodies under these locks.
Each lock ends with its Rust owner, even while a child process still shares its descriptor.

The create model uses an owner-private directory and same-directory NOREPLACE rename
(Apple, Linux, Android), with synced temporary contents, atomic absence-or-complete-name
recovery before directory sync, and persistence after that sync. New slots begin absent.
The live approval file, staging names, and lock files are outside the pending inventory.
Canonical codec, signature, hash, capacity arithmetic, and filesystem operations which
can refuse are input boundaries. A failed visit grants no authority to dispatch. -/

-- Rust: crates/irohad/src/amx_relay.rs::fn awaiting_resident(
-- Rust: crates/irohad/src/amx_relay.rs::fn permits_visit(
-- Rust: crates/irohad/src/amx_relay.rs::fn refused(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) fn has_pending(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) fn begin_observation(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn defer_unsigned_prepare_native(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) enum PendingKind {
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) enum Progress {
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn can_defer_unsigned_prepare(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn retire_after_durable_route_result(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn handoff_group(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn admit(&mut self, key:
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn acquire_observation(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn name(&self, slot:
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn read_body(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn inventory(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn reserve(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn reserve_member(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn reserve_group(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn publish_body(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn bind_signed_identity(
-- Rust: crates/iroha_fs/src/unix.rs::pub(super) fn write_atomic_from_staging_observed(
-- Rust: crates/iroha_fs/src/unix.rs::fn remove_file_native(
-- Rust: crates/iroha_fs/src/unix.rs::fn publish_new(source: &File, temporary:
-- Rust: crates/iroha_fs/src/unix.rs::#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
-- Rust: crates/iroha_fs/src/unix.rs::pub(super) fn open_mutable(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn acquire(&self)
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::impl HeldLock {
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::impl Drop for HeldLock {

namespace Amx.RelayReservation

structure Source where
  plan : Nat
  instruction : Nat
  deriving DecidableEq

structure Group where
  source : Source
  effect : Nat
  deriving DecidableEq

inductive Key where
  | ordinary (source : Source)
  | carrier (group : Group)
  | handoff (group : Group)
  deriving DecidableEq

def groupOf : Key → Option Group
  | .ordinary _ => none
  | .carrier g | .handoff g => some g

inductive Request where
  | ordinary (source : Source)
  | pair (g : Group)
  deriving DecidableEq

def keys : Request → List Key
  | .ordinary s => [.ordinary s]
  | .pair g => [.carrier g,.handoff g]

def parse : List Key → Option Request
  | [.ordinary s] => some (.ordinary s)
  | [.carrier g,.handoff t] => if g=t then some (.pair g) else none
  | _ => none

theorem parse_exact (raw : List Key) (r : Request) : parse raw = some r ↔ raw = keys r := by
  constructor
  · intro found
    unfold parse at found
    split at found
    next => cases found; rfl
    next g t => split at found
                next eq => subst t; cases found; rfl
                next => contradiction
    next => contradiction
  · rintro rfl
    cases r <;> simp [keys,parse]

def hands (inv : List Key) := inv.filterMap groupOf
def ordinaryCount (inv : List Key) := inv.countP (fun k => (groupOf k).isNone)

def admit (cap : Nat) (inv : List Key) (key : Key) : Option (List Key) :=
  if key ∈ inv then some inv else
  match groupOf key with
  | none => if ordinaryCount inv < cap then some (key::inv) else none
  | some g => if (hands inv).length < 2 ∧ (hands inv).all (· == g) then some (key::inv) else none

/-- Front insertion records the same inventory membership and multiplicities as Rust push. -/
def stage (cap : Nat) (inv : List Key) (r : Request) : Option (List Key) :=
  (keys r).foldlM (admit cap) inv

structure Quota (cap : Nat) (inv : List Key) : Prop where
  unique : inv.Nodup
  ordinary : ordinaryCount inv ≤ cap
  pair : (hands inv).length ≤ 2
  sameGroup : ∀ g ∈ hands inv, ∀ h ∈ hands inv, g=h

private theorem retained_quota {cap inv k next} (before : Quota cap inv)
    (ok : admit cap inv k = some next) : Quota cap next := by
  by_cases present : k ∈ inv
  · simp [admit,present] at ok
    simpa [← ok] using before
  · have nodup : (k::inv).Nodup := List.nodup_cons.mpr ⟨present,before.unique⟩
    cases kind : groupOf k with
    | none =>
      by_cases room : ordinaryCount inv < cap
      · simp [admit,present,kind,room] at ok
        subst next
        refine ⟨nodup,?_,?_,?_⟩
        · simpa [ordinaryCount,List.countP_cons,kind] using Nat.succ_le_of_lt room
        · simpa [hands,kind] using before.pair
        · simpa [hands,kind] using before.sameGroup
      · simp [admit,present,kind,room] at ok
    | some g =>
      by_cases room : (hands inv).length < 2 ∧ (hands inv).all (· == g) = true
      · simp only [admit,if_neg present,kind,if_pos room,Option.some.injEq] at ok
        subst next
        have same := List.all_eq_true.mp room.2
        refine ⟨nodup,?_,?_,?_⟩
        · simpa [ordinaryCount,List.countP_cons,kind] using before.ordinary
        · simpa [hands,kind] using Nat.succ_le_of_lt room.1
        · intro x hx y hy
          have agrees (v : Group) (hv : v ∈ hands (k::inv)) : v=g := by
            simp only [hands,List.filterMap_cons,kind,List.mem_cons] at hv
            rcases hv with eq|old
            · exact eq
            · exact beq_iff_eq.mp (same _ old)
          exact (agrees x hx).trans (agrees y hy).symm
      · simp only [admit,if_neg present,kind,if_neg room] at ok
        contradiction

theorem batch_quota {cap inv r next} (before : Quota cap inv)
    (ok : stage cap inv r = some next) : Quota cap next := by
  cases r with
  | ordinary s =>
    simpa [stage,keys] using retained_quota (k := .ordinary s) before (by simpa [stage,keys] using ok : _ = some next)
  | pair g =>
    cases first : admit cap inv (.carrier g) with
    | none => simp [stage,keys,first] at ok
    | some mid =>
      have second : admit cap mid (.handoff g) = some next := by simpa [stage,keys,first] using ok
      exact retained_quota (retained_quota before first) second

/-- An observation holds the original route lease. The inventory is read under
that lease. Earlier discovery is a scheduling hint and supplies no presence
evidence. Either member suffices to repair an interrupted handoff pair. -/
def reopen (cap : Nat) (inv : List Key) (r : Request) : Option (List Key) :=
  if (keys r).any (fun k => decide (k ∈ inv)) then stage cap inv r else none

/-- A retired group cannot consume a fresh slot on the pending pass. Every
successful reopening has a present original and satisfies the usual quota. -/
theorem reopen_original {cap inv r next} (before : Quota cap inv)
    (ok : reopen cap inv r = some next) :
    (∃ k ∈ keys r, k ∈ inv) ∧ Quota cap next := by
  unfold reopen at ok
  split at ok
  next held =>
    refine ⟨?_, batch_quota before ok⟩
    simpa using held
  next => contradiction

theorem reopen_ordinary (cap : Nat) (inv : List Key) (s : Source) :
    reopen cap inv (.ordinary s) =
      if Key.ordinary s ∈ inv then some inv else none := by
  by_cases h : Key.ordinary s ∈ inv <;> simp [reopen, stage, keys, admit, h]

theorem reopen_pair (cap : Nat) (inv : List Key) (g : Group) :
    reopen cap inv (.pair g) =
      if Key.carrier g ∈ inv ∨ Key.handoff g ∈ inv then stage cap inv (.pair g) else none := by
  simp only [reopen, keys, List.any_cons, List.any_nil, Bool.or_false,
    Bool.or_eq_true, decide_eq_true_eq]

/-- Existing ordinary slots, including a full pool, cannot consume either reserved
handoff place. Each subset of the exact original pair also passes the dry run. -/
theorem handoff_priority (cap : Nat) (inv : List Key) (g : Group) (empty : hands inv = [])
    (carrierAlready effectAlready : Bool) :
    let snapshot := (if carrierAlready then [Key.carrier g] else []) ++
      (if effectAlready then [Key.handoff g] else []) ++ inv
    ∃ next, stage cap snapshot (.pair g) = some next ∧ .carrier g ∈ next ∧ .handoff g ∈ next := by
  have absent (k : Key) (kg : groupOf k = some g) : k ∉ inv := by
    intro mem
    have inHands : g ∈ hands inv := List.mem_filterMap.mpr ⟨k,mem,kg⟩
    simp [empty] at inHands
  have hc := absent (.carrier g) rfl
  have he := absent (.handoff g) rfl
  change inv.filterMap groupOf = [] at empty
  have ok (k : Key) (hk : k ∈ inv) :
      (match groupOf k with | some x => x == g | none => true) = true := by
    cases eq : groupOf k with
    | none => rfl
    | some h =>
      have mem : h ∈ inv.filterMap groupOf := List.mem_filterMap.mpr ⟨k,hk,eq⟩
      simp [empty] at mem
  cases carrierAlready <;> cases effectAlready <;>
    simp [stage,keys,admit,hands,groupOf,hc,he,empty]
  all_goals
    refine ⟨_,⟨?_,rfl⟩,by simp,by simp⟩
    intro k mem
    specialize ok k mem
    cases k <;> simp_all [groupOf]

/-- For one blocked destination in the original authenticated context, the
exception is limited to a later boundary whose original pair is still present.
Only capacity refusal of the older, absent boundary sets `capacity`. -/
def resumeBlocked (capacity boundary : Bool) (older height : Nat)
    (carrier effect : Bool) : Bool :=
  capacity && boundary && decide (older < height) && (carrier || effect)

theorem resumeBlocked_iff {capacity boundary older height carrier effect} :
    resumeBlocked capacity boundary older height carrier effect = true ↔
      capacity = true ∧ boundary = true ∧ older < height ∧
        (carrier = true ∨ effect = true) := by
  simp [resumeBlocked, and_assoc]

/-- A cold sweep can revisit even a partially published pair behind the older
capacity barrier. The ordinary quota can be full. The visit still requires
the original observation lease and grants no authority to dispatch. -/
theorem cold_pair_readmission (cap : Nat) (inv : List Key) (g : Group)
    (empty : hands inv = []) {older height : Nat} (later : older < height)
    (carrier effect : Bool) (present : carrier = true ∨ effect = true) :
    let snapshot := (if carrier then [Key.carrier g] else []) ++
      (if effect then [Key.handoff g] else []) ++ inv
    resumeBlocked true true older height carrier effect = true ∧
      ∃ next, stage cap snapshot (.pair g) = some next ∧ .carrier g ∈ next ∧ .handoff g ∈ next :=
  ⟨resumeBlocked_iff.mpr ⟨rfl,rfl,later,present⟩, handoff_priority cap inv g empty carrier effect⟩

/-- The signed-record abstraction distinguishes the empty reservation from any exact
preexisting signed carrier or native checkpoint bytes. -/
inductive Record where
  | reserved (encoding : Nat)
  | signed (id : RelayDelivery.Identity) (encoding : Nat)
  | checkpoint (encoding : Nat)
  deriving DecidableEq

def isReserved : Record → Bool
  | .reserved _ => true
  | _ => false

abbrev Files := Key → Option Record
def empty : Files := fun _ => none

def put (f : Files) (k : Key) (r : Option Record) : Files := fun x => if x=k then r else f x

/-- A successfully authenticated existing record returns its original bytes. The new
object carries only Reserved and its signature until a later bind_signed_identity CAS. -/
def member (f : Files) (encode : Key → Nat) (k : Key) : Files :=
  if (f k).isSome then f else put f k (some (.reserved (encode k)))

def fill (f : Files) (encode : Key → Nat) (ks : List Key) := ks.foldl (fun d k => member d encode k) f

theorem fill_exact (f : Files) (encode : Key → Nat) (ks : List Key) (x : Key) :
    fill f encode ks x =
      if x ∈ ks then (f x).or (some (.reserved (encode x))) else f x := by
  induction ks generalizing f with
  | nil => simp [fill]
  | cons k ks ih =>
    change fill (member f encode k) encode ks x = _
    rw [ih]
    by_cases eq : x=k <;> by_cases tail : x ∈ ks <;> cases rec : f k <;>
      simp_all [member,put,Option.or]

def missing (f : Files) (ks : List Key) := ks.filter (fun k => (f k).isNone)

private def dropReserved (f : Files) (k : Key) : Files :=
  if ((f k).map isReserved).getD false then put f k none else f

def cleanup (f : Files) (limit : Nat) (ks : List Key) :=
  (ks.take limit).foldl dropReserved f

private theorem cleanup_protects (f : Files) (xs : List Key) (k : Key) (r : Record)
    (exactFile : f k = some r) (obligation : isReserved r = false) :
    xs.foldl dropReserved f k = some r := by
  induction xs generalizing f with
  | nil => exact exactFile
  | cons x xs ih =>
    apply ih
    by_cases eq : k=x
    · subst x; simp [dropReserved,exactFile,obligation]
    · unfold dropReserved
      split <;> simp [put,eq,exactFile]

theorem cleanup_preserves_obligations (f : Files) (scope : List Key) (limit : Nat) {k r}
    (old : f k = some r) (live : isReserved r = false) : cleanup f limit scope k = some r :=
  cleanup_protects _ _ _ _ old live

private theorem cleanup_other (f : Files) (ks : List Key) {k : Key} (other : k ∉ ks) :
    ks.foldl dropReserved f k = f k := by
  induction ks generalizing f with
  | nil => rfl
  | cons x xs ih =>
    have ne : k ≠ x := fun h => other (by simp [h])
    rw [List.foldl_cons,ih _ (fun mem => other (List.mem_cons_of_mem _ mem))]
    unfold dropReserved
    split <;> simp [put,ne]

abbrev Disk := RelayHistory.Store Files

/-- Cleanup can stop before its next unlink, after an unsynced unlink, or after its
directory barrier. The prefix counts keys examined (which can include guarded skips). -/
inductive Removal where
  | stop (examined : Nat)
  | unlink (examined : Nat) (synced : Bool)

def repair (d : Disk) (scope : List Key) : Removal → Disk
  | .stop 0 => d
  | .stop (n+1) => RelayHistory.closed (cleanup d.visible (n+1) scope)
  | .unlink n synced =>
    let before := cleanup d.visible n scope
    match scope[n]? with
    | none => RelayHistory.closed before
    | some k => RelayHistory.rename (RelayHistory.closed before) (dropReserved before k) synced

/-- Rollback enumerates only this visit's confirmed keys and its uncertain current
key. Even a foreign identity-free reservation keeps its exact encoding across an
interrupted unlink when both incoming images agree on that foreign key. -/
theorem failure_preserves_foreign (d : Disk) (created : List Key) (current k : Key)
    (notCreated : k ∉ created) (other : k ≠ current) (agree : d.durable k = d.visible k)
    (cut : Removal) :
    let result := repair d (created ++ [current]) cut
    result.durable k = d.visible k ∧ result.visible k = d.visible k := by
  let scope := created ++ [current]
  have out : k ∉ scope := by simp [scope,notCreated,other]
  have prior (n : Nat) : cleanup d.visible n scope k = d.visible k :=
    cleanup_other _ _ (fun mem => out (List.mem_of_mem_take mem))
  change (repair d scope cut).durable k = _ ∧ (repair d scope cut).visible k = _
  cases cut with
  | stop n =>
    cases n with
    | zero => exact ⟨agree,rfl⟩
    | succ n => exact ⟨prior _,prior _⟩
  | unlink n synced =>
    unfold repair
    dsimp only
    split
    next => exact ⟨prior _,prior _⟩
    next x hx =>
      have ne : k ≠ x := fun eq => out (eq ▸ List.mem_of_getElem? hx)
      have keep : dropReserved (cleanup d.visible n scope) x k = d.visible k := by
        unfold dropReserved
        split <;> simp [put,ne,prior]
      cases synced <;> exact ⟨by first | exact keep | exact prior n,keep⟩

/-- `created` counts confirmed new members among the initial gaps. The current member
can fail before the name is published or after its no-replace rename. A caught error
attempts the source's rollback; process death may skip the rollback entirely. -/
inductive Cut where
  | complete
  | interrupted (created : Nat) (renamed : Bool)
  | failed (created : Nat) (renamed : Bool) (rollback : Removal)

def interruptedVisit (f : Files) (encode : Key → Nat) (todo : List Key) (n : Nat)
    (renamed : Bool) (rollback : Option Removal) : Disk :=
  let prior := fill f encode (todo.take n)
  match todo[n]? with
  | none => RelayHistory.closed prior
  | some k =>
    let window : Disk := ⟨prior, if renamed then member prior encode k else prior⟩
    match rollback with
    | none => window
    | some cut => repair window (todo.take n ++ [k]) cut

def visit (cap : Nat) (inv : List Key) (r : Request) (encode : Key → Nat)
    (d : Disk) (cut : Cut) (deniedCleanup : Removal) : Disk :=
  let f := d.visible  -- successful preflight lock/directory sync
  let todo := missing f (keys r)
  if todo.isEmpty then RelayHistory.closed f else
  match stage cap inv r with
  | none => repair (RelayHistory.closed f) (keys r) deniedCleanup
  | some _ =>
    match cut with
    | .complete => RelayHistory.closed (fill f encode todo)
    | .interrupted n renamed => interruptedVisit f encode todo n renamed none
    | .failed n renamed rollback => interruptedVisit f encode todo n renamed (some rollback)

private theorem member_preserves {f : Files} {k x : Key} {rec : Record} (enc : Key → Nat)
    (old : f x = some rec) : member f enc k x = some rec := by
  have h := fill_exact f enc [k] x
  change member f enc k x = _ at h
  rw [h]
  rw [old]
  split <;> rfl

private theorem fill_preserves {f : Files} {x : Key} {rec : Record} (enc : Key → Nat)
    (ks : List Key) (old : f x = some rec) : fill f enc ks x = some rec := by
  rw [fill_exact,old]
  split <;> rfl

def Stored (d : Disk) (k : Key) (rec : Record) : Prop :=
  d.durable k = some rec ∧ d.visible k = some rec

private theorem repair_protects {d : Disk} {k rec} (live : isReserved rec = false)
    (old : Stored d k rec) (keys : List Key) (cut : Removal) : Stored (repair d keys cut) k rec := by
  have prior (n) := cleanup_preserves_obligations d.visible keys n old.2 live
  cases cut with
  | stop n =>
    cases n with
    | zero => exact old
    | succ n => exact ⟨prior _,prior _⟩
  | unlink n synced =>
    unfold repair
    dsimp only
    split
    next => exact ⟨prior _,prior _⟩
    next key _ =>
      have next := cleanup_protects (cleanup d.visible n keys) [key] k rec (prior n) live
      change dropReserved _ key k = _ at next
      cases synced <;> exact ⟨by first | exact next | exact prior n,next⟩

private theorem interrupted_protects {f : Files} {k rec} (old : f k = some rec)
    (live : isReserved rec = false) (enc : Key → Nat) (todo : List Key) (n : Nat)
    (renamed : Bool) (cut : Option Removal) : Stored (interruptedVisit f enc todo n renamed cut) k rec := by
  have prior := fill_preserves enc (todo.take n) old
  unfold interruptedVisit
  dsimp only
  split
  next => exact ⟨prior,prior⟩
  next key _ =>
    have win : Stored ⟨fill f enc (todo.take n),if renamed then member (fill f enc (todo.take n)) enc key
          else fill f enc (todo.take n)⟩ k rec := by
      refine ⟨prior,?_⟩
      cases renamed
      · exact prior
      · exact member_preserves enc prior
    cases cut with
    | none => exact win
    | some c => exact repair_protects live win _ c

/-- For every modeled cleanup prefix, publication cut and power-loss choice, an
authenticated signed or checkpointed obligation seen under the inventory lock
keeps its exact encoding on both recoverable disk images. -/
theorem visit_preserves_obligation {d : Disk} {k rec} (old : d.visible k = some rec)
    (live : isReserved rec = false) (cap : Nat) (inv : List Key) (r : Request)
    (enc : Key → Nat) (cut : Cut) (denied : Removal) :
    Stored (visit cap inv r enc d cut denied) k rec := by
  unfold visit
  dsimp only
  split
  next => exact ⟨old,old⟩
  next =>
    split
    next => exact repair_protects (d := RelayHistory.closed d.visible) live ⟨old,old⟩ _ _
    next =>
      cases cut with
      | complete =>
        have same := fill_preserves enc (missing d.visible (keys r)) old
        exact ⟨same,same⟩
      | interrupted n renamed => exact interrupted_protects old live enc _ n renamed _
      | failed n renamed rollback => exact interrupted_protects old live enc _ n renamed _

private theorem admitted_contains {cap inv k next} (ok : admit cap inv k = some next) :
    k ∈ next ∧ ∀ a ∈ inv, a ∈ next := by
  by_cases h : k ∈ inv
  · simp [admit,h] at ok
    subst next
    exact ⟨h,fun _ mem => mem⟩
  · have added : k::inv = next := by
      cases eq : groupOf k with
      | none =>
        by_cases room : ordinaryCount inv < cap <;> simp [admit,h,eq,room] at ok
        exact ok
      | some g =>
        by_cases room : (hands inv).length < 2 ∧ (hands inv).all (· == g) = true
        · simpa only [admit,if_neg h,eq,if_pos room,Option.some.injEq] using ok
        · simp only [admit,if_neg h,eq,if_neg room] at ok
          contradiction
    subst next
    exact ⟨List.mem_cons_self,fun _ mem => List.mem_cons_of_mem _ mem⟩

private theorem staged_contains {cap inv r next} (ok : stage cap inv r = some next) :
    (∀ k ∈ inv, k ∈ next) ∧ (∀ k ∈ keys r, k ∈ next) := by
  cases r with
  | ordinary s =>
    have m := admitted_contains (show admit cap inv (.ordinary s) = some next by simpa [stage,keys] using ok)
    exact ⟨m.2,by simpa [keys] using m.1⟩
  | pair g =>
    cases first : admit cap inv (.carrier g) with
    | none => simp [stage,keys,first] at ok
    | some mid =>
      have m := admitted_contains first
      have n := admitted_contains (show admit cap mid (.handoff g) = some next by simpa [stage,keys,first] using ok)
      refine ⟨fun k mem => n.2 k (m.2 k mem),?_⟩
      simpa [keys] using And.intro (n.2 _ m.1) n.1

private theorem drop_absent {f : Files} {k : Key} (absent : f k = none) (x : Key) :
    dropReserved f x k = none := by
  unfold dropReserved
  split
  next => by_cases h : k=x <;> simp [put,h,absent]
  next => exact absent

private theorem cleanup_absent {f : Files} {k : Key} (absent : f k = none) (n : Nat) (scope : List Key) :
    cleanup f n scope k = none := by
  unfold cleanup
  generalize scope.take n = xs
  induction xs generalizing f with
  | nil => exact absent
  | cons x xs ih => exact ih (drop_absent absent x)

private theorem repair_absent {d : Disk} {k : Key} (dur : d.durable k = none) (vis : d.visible k = none)
    (scope : List Key) (cut : Removal) : (repair d scope cut).durable k = none ∧ (repair d scope cut).visible k = none := by
  cases cut with
  | stop n =>
    cases n with
    | zero => exact ⟨dur,vis⟩
    | succ n => exact ⟨cleanup_absent vis _ _,cleanup_absent vis _ _⟩
  | unlink n synced =>
    have prior := cleanup_absent vis n scope
    unfold repair
    dsimp only
    split
    next => exact ⟨prior,prior⟩
    next x _ =>
      have removed := drop_absent prior x
      cases synced <;> exact ⟨by first | exact removed | exact prior,removed⟩

private theorem partial_absent {f : Files} {k : Key} (absent : f k = none) (enc : Key → Nat)
    (todo : List Key) (out : k ∉ todo) (n : Nat) (renamed : Bool) (cut : Option Removal) :
    let d := interruptedVisit f enc todo n renamed cut
    d.durable k = none ∧ d.visible k = none := by
  have prefixOut : k ∉ todo.take n := fun mem => out (List.mem_of_mem_take mem)
  have prior : fill f enc (todo.take n) k = none := by simp [fill_exact,prefixOut,absent]
  unfold interruptedVisit
  dsimp only
  split
  next => exact ⟨prior,prior⟩
  next x atKey =>
    have ne : k ≠ x := fun eq => out (eq ▸ List.mem_of_getElem? atKey)
    have created : member (fill f enc (todo.take n)) enc x k = none := by
      have h := fill_exact (fill f enc (todo.take n)) enc [x] k
      change member _ _ _ k = _ at h
      simpa [ne,prior] using h
    have visible : (if renamed then member (fill f enc (todo.take n)) enc x else fill f enc (todo.take n)) k = none := by
      cases renamed <;> assumption
    cases cut with
    | none => exact ⟨prior,visible⟩
    | some cut => exact repair_absent (d := ⟨_,_⟩) prior visible _ cut

/-- Each recovered namespace fits an authenticated quota inventory. After a refusal
the witness is the original inventory; after an admission it is the complete staged
inventory, even when the publication or rollback stops between the two members. -/
theorem visit_quota {cap inv} (quota : Quota cap inv) (d : Disk)
    (snapshot : ∀ k, k ∉ inv → d.visible k = none) (r : Request) (enc : Key → Nat)
    (cut : Cut) (clean : Removal) :
    let res := visit cap inv r enc d cut clean
    ∃ bound, Quota cap bound ∧ ∀ k, k ∉ bound → res.durable k = none ∧ res.visible k = none := by
  unfold visit
  dsimp only
  split
  next => exact ⟨inv,quota,fun k out => ⟨snapshot k out,snapshot k out⟩⟩
  next =>
    cases attempted : stage cap inv r with
    | none => exact ⟨inv,quota,fun k out => repair_absent (d := RelayHistory.closed d.visible)
                 (snapshot k out) (snapshot k out) _ _⟩
    | some bound =>
      obtain ⟨old,requested⟩ := staged_contains attempted
      refine ⟨bound,batch_quota quota attempted,fun k out => ?_⟩
      have absent := snapshot k (fun mem => out (old k mem))
      have outTodo : k ∉ missing d.visible (keys r) := fun mem =>
        out (requested k (List.mem_filter.mp mem).1)
      cases cut with
      | complete =>
        have h : fill d.visible enc (missing d.visible (keys r)) k = none := by
          simp [fill_exact,outTodo,absent]
        exact ⟨h,h⟩
      | interrupted n b => exact partial_absent absent enc _ outTodo _ b _
      | failed n b c => exact partial_absent absent enc _ outTodo _ b _

/-- A confirmed visit preserves exact preexisting encodings and fills precisely the
absences with signed Reserved records. It also seals a still-visible predecessor. -/
theorem completed_exact {cap inv r next} (admitted : stage cap inv r = some next)
    (encode : Key → Nat) (d : Disk) (clean : Removal) (k : Key) :
    let result := visit cap inv r encode d .complete clean
    result.durable = result.visible ∧ result.durable k =
      if k ∈ keys r then (d.visible k).or (some (.reserved (encode k))) else d.visible k := by
  unfold visit
  dsimp only
  split
  next noGaps =>
    have absent := List.isEmpty_iff.mp noGaps
    refine ⟨rfl,?_⟩
    change d.visible k = _
    by_cases h : k ∈ keys r
    · cases rec : d.visible k with
      | none =>
        have mem : k ∈ missing d.visible (keys r) := by simp [missing,h,rec]
        simp [absent] at mem
      | some val => simp [h]
    · simp [h]
  next =>
    rw [admitted]
    refine ⟨rfl,?_⟩
    change fill _ _ _ k = _
    rw [fill_exact]
    by_cases h : k ∈ keys r <;> cases rec : d.visible k <;> simp [missing,h,rec]

theorem ordinary_from_absence (s : Source) (cap : Nat) (space : 0 < cap)
    (encode : Key → Nat) :
    let k := Key.ordinary s
    let d := visit cap [] (.ordinary s) encode (RelayHistory.closed empty) .complete (.stop 0)
    d.durable k = some (.reserved (encode k)) ∧ d.visible k = d.durable k := by
  have ok : stage cap [] (.ordinary s) = some [.ordinary s] := by
    simp [stage,keys,admit,ordinaryCount,groupOf,space]
  obtain ⟨eq,atKey⟩ := completed_exact ok encode (RelayHistory.closed empty) (.stop 0) (.ordinary s)
  exact ⟨by simpa [keys,RelayHistory.closed,empty] using atKey, congrFun eq.symm _⟩

theorem first_rename_window (g : Group) (encode : Key → Nat) (cap : Nat) :
    let d := visit cap [] (.pair g) encode (RelayHistory.closed empty) (.interrupted 0 true) (.stop 0)
    d.durable (.carrier g) = none ∧ d.visible (.carrier g) = some (.reserved (encode (.carrier g))) ∧
      d.visible (.handoff g) = none := by
  simp [visit,missing,keys,stage,admit,groupOf,hands,empty,interruptedVisit,fill,member,put,RelayHistory.closed]

theorem second_rename_window (g : Group) (encode : Key → Nat) (cap : Nat) :
    let d := visit cap [] (.pair g) encode (RelayHistory.closed empty) (.interrupted 1 true) (.stop 0)
    d.durable (.carrier g) = some (.reserved (encode (.carrier g))) ∧ d.durable (.handoff g) = none ∧
      d.visible (.handoff g) = some (.reserved (encode (.handoff g))) := by
  simp [visit,missing,keys,stage,admit,groupOf,hands,empty,interruptedVisit,fill,member,put,RelayHistory.closed]

/-- One route and observation group per retry stream. The inventory can vary with
unrelated quota activity; it denotes a valid locked snapshot at each visit. -/
inductive Event where
  | wait
  | power (visibleSurvives : Bool)
  | attempt (inventory : List Key) (cut : Cut) (deniedCleanup : Removal)

def step (cap : Nat) (r : Request) (encode : Key → Nat) (d : Disk) : Event → Disk
  | .wait | .power true => d
  | .power false => RelayHistory.closed d.durable
  | .attempt inv c clean => visit cap inv r encode d c clean

def atTime (cap : Nat) (r : Request) (encode : Key → Nat) (start : Disk)
    (events : Nat → Event) : Nat → Disk
  | 0 => start
  | n+1 => step cap r encode (atTime cap r encode start events n) (events n)

def Occupied (r : Request) (f : Files) : Prop := ∀ k ∈ keys r, (f k).isSome = true

private theorem no_gaps {f r} (all : Occupied r f) : missing f (keys r) = [] := by
  apply List.eq_nil_iff_forall_not_mem.mpr
  intro k h
  obtain ⟨mem,absent⟩ := List.mem_filter.mp h
  specialize all k mem
  cases eq : f k <;> simp_all

theorem occupied_retry (cap : Nat) (r : Request) (enc : Key → Nat) (f : Files)
    (full : Occupied r f) (e : Event) : step cap r enc (RelayHistory.closed f) e = RelayHistory.closed f := by
  cases e with
  | wait => rfl
  | power b => cases b <;> rfl
  | attempt inv cut clean => simp [step,visit,RelayHistory.closed,no_gaps full]

private theorem occupied_permanent {cap r enc start events f u}
    (full : Occupied r f) (first : atTime cap r enc start events u = RelayHistory.closed f) :
    ∀ n ≥ u, atTime cap r enc start events n = RelayHistory.closed f := by
  intro n after
  obtain ⟨delta,rfl⟩ := Nat.exists_eq_add_of_le after
  clear after
  induction delta with
  | zero => exact first
  | succ n ih => rw [Nat.add_succ,atTime,ih,occupied_retry _ _ _ _ full]

/-- If the final published name survives until inventory sync, that sync seals
the whole group even when neither creator received its acknowledgement. -/
theorem inventory_seals_group {cap r enc start events u inv cut clean}
    (visible : Occupied r (atTime cap r enc start events u).visible)
    (sync : events u = .attempt inv cut clean) :
    ∀ n ≥ u+1, atTime cap r enc start events n =
      RelayHistory.closed (atTime cap r enc start events u).visible := by
  apply occupied_permanent visible
  simp only [atTime, sync, step, visit, no_gaps visible]
  rfl

/-- Start with no files. Each of two visits loses its acknowledgement just
after publishing one member. If both names survive, a third inventory makes
both exact reservations permanent through all further same-group retries. -/
theorem handoff_without_ack (cap : Nat) (g : Group) (enc : Key → Nat) (events : Nat → Event)
    (first : events 0 = .attempt [] (.interrupted 0 true) (.stop 0))
    (second : events 1 = .attempt [.carrier g] (.interrupted 0 true) (.stop 0))
    (sync : ∃ cut clean, events 2 = .attempt [.carrier g, .handoff g] cut clean) :
    ∀ n ≥ 3, ∀ k ∈ keys (.pair g),
      Stored (atTime cap (.pair g) enc (RelayHistory.closed empty) events n) k (.reserved (enc k)) := by
  let disk := atTime cap (.pair g) enc (RelayHistory.closed empty) events 2
  have contents : ∀ k ∈ keys (.pair g), disk.visible k = some (.reserved (enc k)) := by
    intro k hk
    simp [keys] at hk
    rcases hk with rfl | rfl <;>
      simp [disk, atTime, first, second, step, visit, missing, keys, stage, admit, hands,
        groupOf, interruptedVisit, fill, member, empty, put, RelayHistory.closed]
  have full : Occupied (.pair g) disk.visible := fun k hk => by rw [contents k hk]; rfl
  obtain ⟨cut,clean,synced⟩ := sync
  intro n after k hk
  rw [inventory_seals_group (cap := cap) (enc := enc) (start := RelayHistory.closed empty)
    (events := events) (u := 2) full synced n after]
  exact ⟨contents k hk, contents k hk⟩

/-- Fairness refers to an admitted, uninterrupted service visit after every restart
time. From any starting disk, even entirely absent, one such visit suffices and every
subsequent cut or same-group retry preserves the exact resulting records. -/
theorem fair_reservation (cap : Nat) (r : Request) (enc : Key → Nat) (start : Disk)
    (events : Nat → Event)
    (service : ∀ t, ∃ u ≥ t, ∃ inv clean next, events u = .attempt inv .complete clean ∧
      stage cap inv r = some next) (t : Nat) :
    ∃ u ≥ t, ∃ f, Occupied r f ∧ ∀ n ≥ u, atTime cap r enc start events n = RelayHistory.closed f := by
  obtain ⟨u,ut,inv,clean,next,ev,admitted⟩ := service t
  let d := atTime cap r enc start events u
  let result := visit cap inv r enc d .complete clean
  have seen : result.durable = result.visible := (completed_exact admitted enc d clean (.ordinary ⟨0,0⟩)).1
  have full : Occupied r result.durable := by
    intro k mem
    have h := (completed_exact admitted enc d clean k).2
    change (result.durable k).isSome = true
    rw [show result.durable k = _ from h,if_pos mem]
    cases d.visible k <;> rfl
  have first : atTime cap r enc start events (u+1) = RelayHistory.closed result.durable := by
    change step cap r enc d (events u) = _
    rw [ev]
    change result = _
    show (⟨result.durable,result.visible⟩ : Disk) = ⟨result.durable,result.durable⟩
    rw [seen]
  exact ⟨u+1,by omega,result.durable,full,occupied_permanent full first⟩

/-- A cold ordinary slot can now enter the existing-slot CAS proof. Its encoding is
the digest-bound abstraction of this newly created record, and the native carrier
slot owner is supplied by the authenticated route/key derivation. -/
def reservedEnvelope (o : RelayRestart.Owner) (encoding : Nat) : RelayRestart.Envelope :=
  ⟨o.route,o.slot,.reserved,none,true,encoding⟩

/-- The authenticated route and the collision-free abstraction of canonical pending
names join the typed admission key to the existing-slot owner's route and slot. -/
structure Namespace where
  route : Nat
  trust : Nat
  slot : Key → Nat
  distinct : ∀ {k j}, slot k = slot j → k = j

def ownerFor (ns : Namespace) (k : Key) : RelayRestart.Owner := ⟨ns.route,ns.slot k,ns.trust⟩

theorem reopen_reserved_key (ns : Namespace) (k original : Key) (encoding : Nat) :
    RelayRestart.load (ownerFor ns k) (reservedEnvelope (ownerFor ns original) encoding) =
      if k=original then some .reserved else none := by
  by_cases eq : k=original
  · subst k
    simp [RelayRestart.load,guard,reservedEnvelope,ownerFor]
  · have different : ns.slot original ≠ ns.slot k := fun same => eq (ns.distinct same).symm
    simp [RelayRestart.load,guard,reservedEnvelope,ownerFor,eq,different]

theorem from_absence_to_history (s : Source) (cap : Nat) (space : 0 < cap)
    (encode : Key → Nat) (ns : Namespace) (p : RelayDelivery.Plan) (a : RelayDelivery.Archive)
    (id : RelayDelivery.Identity) (events : List RelayHistory.Event) :
    let code := encode (.ordinary s)
    let d := visit cap [] (.ordinary s) encode (RelayHistory.closed empty) .complete (.stop 0)
    let o := ownerFor ns (.ordinary s)
    let original := reservedEnvelope o code
    let signed : RelayRestart.Envelope := ⟨o.route,o.slot,.signed id,none,true,0⟩
    let later := RelayHistory.history o p a ⟨original,signed⟩ events
    d.durable (.ordinary s) = some (.reserved code) ∧
      RelayRestart.load o original = some .reserved ∧
      RelayRestart.prepare o p a original original (.select id) = some signed ∧
      RelayHistory.Chain o p a original later.durable ∧ RelayHistory.Window o p a later ∧
      RelayHistory.Chain o p a original later.visible := by
  dsimp only
  let o := ownerFor ns (.ordinary s)
  have loaded : RelayRestart.load o (reservedEnvelope o (encode (.ordinary s))) = some .reserved := by
    simp [RelayRestart.load,reservedEnvelope,guard]
  have bind : RelayRestart.prepare o p a (reservedEnvelope o (encode (.ordinary s)))
      (reservedEnvelope o (encode (.ordinary s))) (.select id) =
      some ⟨o.route,o.slot,.signed id,none,true,0⟩ := by
    simp [RelayRestart.prepare,loaded,guard]
    rfl
  exact ⟨(ordinary_from_absence s cap space encode).1,loaded,bind,
    RelayHistory.history_window (o := o) (p := p) (a := a)
      (s := ⟨reservedEnvelope o (encode (.ordinary s)),⟨o.route,o.slot,.signed id,none,true,0⟩⟩)
      (Or.inr ⟨.select id,bind⟩) events⟩

/-- After a Prepare grant refusal in the first unsigned signing step, only the
ordinary reservation has neither a carrier identity nor a handoff obligation. -/
def canDeferUnsignedPrepare (k : Key) (observed : Record) : Bool :=
  (groupOf k).isNone && isReserved observed

theorem can_defer_iff (k : Key) (observed : Record) :
    canDeferUnsignedPrepare k observed = true ↔
      ∃ s n, k = .ordinary s ∧ observed = .reserved n := by
  cases k <;> cases observed <;> simp [canDeferUnsignedPrepare, groupOf, isReserved]

/-- Inventory after a confirmed removal with the matching digest. -/
def deferInventory (inv : List Key) (k : Key) (observed : Record) : List Key :=
  if canDeferUnsignedPrepare k observed then inv.filter (· != k) else inv

structure PreSign where
  pending : Files
  journals : Source → Option Nat
  approvalFloor : Option Nat

/-- Under the runner and observation leases, a refused pre-sign Prepare still
requires an exact authenticated match in the freshly synced inventory. The two
images represent a crash across unlink and its directory barrier. -/
def deferUnsigned (s : PreSign) (k : Key) (observed : Record)
    (prepareRefused synced : Bool) : RelayHistory.Store PreSign :=
  if prepareRefused ∧ canDeferUnsignedPrepare k observed ∧ s.pending k = some observed then
    RelayHistory.rename (RelayHistory.closed s) {s with pending := put s.pending k none} synced
  else RelayHistory.closed s

/-- Neither recoverable image can change a journal, the live proof floor, another
member, either handoff slot, or a signed or proven predecessor at the same key. -/
theorem defer_preserves (s : PreSign) (k : Key) (observed : Record)
    (prepareRefused synced : Bool) :
    let d := deferUnsigned s k observed prepareRefused synced
    ∀ image ∈ [d.durable, d.visible], image.journals = s.journals ∧
      image.approvalFloor = s.approvalFloor ∧ ∀ x, image.pending x = s.pending x ∨
        (x = k ∧ prepareRefused ∧ s.pending x = some observed ∧
          (∃ src n, x = .ordinary src ∧ observed = .reserved n) ∧ image.pending x = none) := by
  unfold deferUnsigned
  split
  next ok =>
    obtain ⟨src, n, key, reserved⟩ := (can_defer_iff k observed).mp ok.2.1
    cases synced <;> simp [RelayHistory.rename, RelayHistory.closed] <;>
      intro x <;> by_cases eq : x = k <;> simp [put, eq, ok.1, ok.2.2] <;>
      exact ⟨⟨src, key⟩, ⟨n, reserved⟩⟩
  next => simp [RelayHistory.closed]

/-- With a single ordinary slot, an unrelated waiting source fails admission
until the refused reservation is durably removed. All handoff slots survive.
One completed visit then reserves the waiting key under the same quota. -/
theorem single_slot_progress (s : PreSign) (blocked waiting : Source) (n : Nat)
    (exactSlot : s.pending (.ordinary blocked) = some (.reserved n))
    (other : waiting ≠ blocked) (fresh : s.pending (.ordinary waiting) = none)
    (inv : List Key) (quota : Quota 1 inv) (noOrdinary : ordinaryCount inv = 0)
    (encode : Key → Nat) :
    let before := Key.ordinary blocked :: inv
    let after := deferInventory before (.ordinary blocked) (.reserved n)
    let d := deferUnsigned s (.ordinary blocked) (.reserved n) true true
    let result := visit 1 after (.ordinary waiting) encode (RelayHistory.closed d.durable.pending)
      .complete (.stop 0)
    stage 1 before (.ordinary waiting) = none ∧ after = inv ∧
      d.durable.pending (.ordinary blocked) = none ∧
      stage 1 after (.ordinary waiting) = some (.ordinary waiting :: inv) ∧
      Quota 1 (.ordinary waiting :: inv) ∧
      result.durable (.ordinary waiting) = some (.reserved (encode (.ordinary waiting))) := by
  have absent (src : Source) : Key.ordinary src ∉ inv := fun h =>
    List.countP_eq_zero.mp noOrdinary _ h rfl
  have kept : inv.filter (· != Key.ordinary blocked) = inv := by
    apply List.filter_eq_self.mpr
    intro x hx
    exact bne_iff_ne.mpr (fun eq => absent blocked (eq ▸ hx))
  have after : deferInventory (.ordinary blocked :: inv) (.ordinary blocked) (.reserved n) = inv := by
    simp [deferInventory, canDeferUnsignedPrepare, groupOf, isReserved, kept]
  have full : ordinaryCount (.ordinary blocked :: inv) = 1 := by
    simpa [ordinaryCount, List.countP_cons, groupOf] using congrArg Nat.succ noOrdinary
  have ok : stage 1 inv (.ordinary waiting) = some (.ordinary waiting :: inv) := by
    simp [stage, keys, admit, groupOf, absent, noOrdinary]
  dsimp only
  rw [after]
  refine ⟨?_, rfl, ?_, ok, batch_quota quota ok, ?_⟩
  · simp [stage, keys, admit, groupOf, other, absent, full]
  · simp [deferUnsigned, canDeferUnsignedPrepare, groupOf, isReserved, exactSlot,
      RelayHistory.rename, put]
  · rw [(completed_exact ok encode _ (.stop 0) (.ordinary waiting)).2]
    simp [deferUnsigned, canDeferUnsignedPrepare, groupOf, isReserved, exactSlot,
      RelayHistory.rename, RelayHistory.closed, keys, put, other, fresh]

end Amx.RelayReservation
