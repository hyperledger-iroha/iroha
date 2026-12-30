import FastpqDeployAliasStore

/-! Synchronous canonical decode errors reaching an SNS lookup in e3ab3bf1dc1a.
A Nat handle labels the supplied original local outcome. The scoped resource
retains the captured family, attempt, observer and layer independently of that
label. The projection never manufactures a pool release event.
TODO: connect the actual TLS and allocator events, codec reply and execution
owner to the inputs below. This models classification and forwarding. -/

namespace Fastpq.Security.DeployDecodeCause
open DeployAliasStore (Read Record)
set_option maxHeartbeats 800000

-- Rust: crates/norito/src/core/decode_attempt.rs::fn next_boundary(sequence: &super::AtomicU64) -> Option<u64> {
-- Rust: crates/norito/src/core/decode_attempt.rs::fn contains(self, origin: Self) -> bool {
-- Rust: crates/norito/src/core/decode_attempt.rs::fn same(&self, other: &Self) -> bool {
-- Rust: crates/norito/src/core/decode_attempt.rs::impl Scope {
-- Rust: crates/norito/src/core/decode_attempt.rs::impl Drop for Scope {
structure Identity where
  root : UInt64
  boundary : UInt64
  deriving DecidableEq, Repr

structure Family where
  counters : Nat
  attempt : UInt64
  deriving DecidableEq, Repr

structure Observer where
  boundary : Nat
  protocolStart : Nat
  family : Option Family
  identity : Option Identity
  deriving DecidableEq, Repr

/-- One linearized observation of LAST_BOUNDARY. -/
def next (last : UInt64) : Option UInt64 :=
  if last.toNat + 1 < 2^64 then some (last.toNat + 1).toUInt64 else none

theorem increased {a b : UInt64} (h : next a = some b) :
    b.toNat = a.toNat + 1 := by
  unfold next at h
  split at h
  · cases h
    simp only [Nat.toUInt64, UInt64.toNat_ofNat', Nat.mod_eq_of_lt ‹_›]
  · contradiction

def enter (parent : Option Observer) (layers : Nat) (last : UInt64) : Observer :=
  let identity := (next last).bind fun id =>
    match parent with
    | none => some ⟨id,id⟩
    | some p => p.identity.map fun i => ⟨i.root,id⟩
  ⟨layers,(parent.map Observer.protocolStart).getD layers,
    parent.bind Observer.family,identity⟩

def leave (parent : Option Observer) (child : Observer) : Option Observer :=
  parent.map fun p => {p with family := p.family <|> child.family}

theorem nested (p : Observer) (n : Nat) (last : UInt64) (child : Observer) :
    (enter (some p) n last).protocolStart = p.protocolStart ∧
    (enter (some p) n last).family = p.family ∧
    leave (some p) child = some {p with family := p.family <|> child.family} :=
  ⟨rfl,rfl,rfl⟩

-- Rust: crates/norito/src/core/decode_attempt.rs::pub(super) fn layers_in_order<'a>(
-- Rust: crates/norito/src/core/decode_attempt.rs::pub(super) fn walk_refusal<'a>(
def order (scope : Option Observer) (n : Nat) : List Nat :=
  let split := if n ≤ 1 then 0 else min ((scope.map Observer.protocolStart).getD 0) n
  (List.range n).drop split ++ (List.range n).take split

theorem once (scope : Option Observer) (n i : Nat) :
    (order scope n).count i = if i < n then 1 else 0 := by
  have perm : (order scope n).Perm (List.range n) := by
    unfold order
    exact List.perm_append_comm.trans (by rw [List.take_append_drop])
  rw [perm.count_eq, List.count_range]

/-- The budget walk may stop early. A diagnostic probe has no charging output. -/
def probeOwn (o : Observer) (n refused : Nat) (probe : Nat → Option α) : Option (Nat × α) :=
  if refused < o.boundary then
    let rest := ((order (some o) n).dropWhile (· != refused)).drop 1
    rest.findSome? fun i => if o.boundary ≤ i then (probe i).map (i,·) else none
  else none

theorem own_layer {o : Observer} {n i j : Nat} {p : Nat → Option α} {x : α}
    (h : probeOwn o n i p = some (j,x)) :
    i < o.boundary ∧ o.boundary ≤ j ∧ p j = some x := by
  unfold probeOwn at h
  split at h
  · obtain ⟨_,a,_,_,eq,_⟩ := List.findSome?_eq_some_iff.mp h
    by_cases ha : o.boundary ≤ a
    · split at eq <;> try contradiction
      cases hp : p a with
      | none => rw [hp] at eq; contradiction
      | some v =>
        rw [hp] at eq
        cases eq
        exact ⟨by assumption,ha,hp⟩
    · simp [ha] at eq
  · contradiction

-- Rust: crates/norito/src/core.rs::pub enum DecodeResourceError {
-- Rust: crates/norito/src/core/decode_attempt.rs::pub struct ScopedDecodeResourceError {
inductive Limit where
  | archiveLength | sequenceLength | fieldLength | totalElements | totalAllocation
  | depth (context : String)
  deriving DecidableEq, Repr

inductive Resource where
  | limit (kind : Limit) (attempted ceiling : UInt64)
  | allocator (bytes : UInt64)
  | archive (length limit : UInt64)
  deriving DecidableEq, Repr

structure Origin where
  resource : Resource
  family : Family
  layer : Nat
  identity : Identity
  deriving DecidableEq, Repr

inductive Error where
  | allocator (bytes : UInt64)
  | archive (length limit : UInt64)
  | scoped (origin : Origin)
  | unsupported (name : String)
  | plain (kind : Limit) (attempted ceiling : UInt64)
  | invalid
  deriving DecidableEq, Repr

def unscoped : Resource → Error
  | .limit k n l => .plain k n l
  | .allocator b => .allocator b
  | .archive n l => .archive n l

-- Rust: crates/norito/src/core/decode_attempt.rs::pub(super) fn note_fresh_budget(counters: &CounterOwner) {
-- Rust: crates/norito/src/core/decode_attempt.rs::pub(super) fn budget_error(layer: usize, counters: &CounterOwner, error: Error) -> Error {
def note (o : Observer) (f : Family) : Observer := {o with family := o.family <|> some f}

/-- The real failing budget supplies the family only when one is not already set. -/
def emit (o : Observer) (f : Family) (i : Nat) (r : Resource) : Observer × Error :=
  match o.identity with
  | none => (o,unscoped r)
  | some id => (note o f,.scoped ⟨r,o.family.getD f,i,id⟩)

-- Rust: crates/norito/src/core/decode_attempt.rs::pub fn classify_decode_attempt<T>(
-- Rust: crates/norito/src/core/decode_attempt.rs::pub(super) fn capture(error: Error) -> DecodeAttemptError {
inductive Kind where
  | allocator | enclosingLimit | invalid
  deriving DecidableEq, Repr

structure Captured where
  error : Error
  kind : Kind
  enclosingLayer : Bool
  deriving DecidableEq, Repr

def encloses (o : Observer) (x : Origin) : Bool :=
  o.identity.any (fun id => id.root == x.identity.root && id.boundary ≤ x.identity.boundary)
    && decide (o.family = some x.family) && x.layer < o.boundary

def capture (o : Observer) (e : Error) : Captured :=
  match e with
  | .allocator _ => ⟨e,.allocator,false⟩
  | .archive .. => ⟨e,.enclosingLimit,true⟩
  | .scoped x =>
    let prior := encloses o x
    ⟨e, if prior && x.layer < o.protocolStart then .enclosingLimit else .invalid,prior⟩
  | _ => ⟨e,.invalid,false⟩

theorem encloses_iff (o : Observer) (x : Origin) :
    encloses o x = true ↔
    (∃ id, o.identity = some id ∧ id.root = x.identity.root ∧ id.boundary ≤ x.identity.boundary) ∧
      o.family = some x.family ∧ x.layer < o.boundary := by
  cases h : o.identity <;> simp [encloses,h,and_assoc]

theorem captured_emit {o : Observer} {id : Identity} (h : o.identity = some id)
    (f : Family) (i : Nat) (r : Resource) :
    let p := emit o f i r
    capture p.1 p.2 =
      ⟨.scoped ⟨r,o.family.getD f,i,id⟩,
       if i < o.boundary ∧ i < o.protocolStart then .enclosingLimit else .invalid,
       decide (i < o.boundary)⟩ := by
  cases hf : o.family <;> simp [emit,h,capture,encloses,note,hf]

-- Rust: crates/iroha_crypto/src/algorithm.rs::pub const ALL: &'static [Self] = &[
-- Rust: crates/iroha_crypto/src/algorithm.rs::pub const fn as_static_str(self) -> &'static str {
-- Rust: crates/iroha_crypto/src/implementation.rs::pub fn from_public_key_decode_error(error: &norito::Error) -> Option<Self> {
-- Rust: crates/iroha_crypto/src/implementation.rs::pub const fn require_implementation(
structure Features where
  bls : Bool
  gost : Bool
  sm : Bool
  deriving DecidableEq, Repr

/-- Only ParsePublicKey is requested. The optional signing backend is immaterial. -/
def parsers (f : Features) : List (String × Bool) :=
  [("ed25519",true),("secp256k1",true),("bls_normal",f.bls),("bls_small",f.bls),
   ("ml-dsa",true),("gost3410-2012-256-paramset-a",f.gost),
   ("gost3410-2012-256-paramset-b",f.gost),("gost3410-2012-256-paramset-c",f.gost),
   ("gost3410-2012-512-paramset-a",f.gost),("gost3410-2012-512-paramset-b",f.gost),
   ("sm2",f.sm),("ml-dsa-87",true),("aigis-sig2-sm3",true)]

inductive Cause where
  | allocator (bytes : UInt64)
  | archive (length limit : UInt64)
  | enclosing (origin : Origin)
  | crypto (name : String)
  deriving DecidableEq, Repr

structure Deferred where
  owner : Nat
  cause : Cause
  deriving DecidableEq, Repr

-- Rust: crates/norito/src/core/decode_attempt.rs::pub fn local_refusal(&self) -> Option<DecodeLocalRefusal> {
-- Rust: crates/iroha_core/src/execution_attempt.rs::impl From<norito::core::DecodeLocalRefusal> for ExecutionDeferred {
-- Rust: crates/iroha_core/src/execution_attempt.rs::pub fn crypto_public_key_decode_deferred(error: &norito::Error) -> Option<ExecutionDeferred> {
-- Rust: crates/iroha_core/src/execution_attempt.rs::fn classify_canonical_decode_deferral(
-- Rust: crates/iroha_core/src/execution_attempt.rs::pub(crate) fn canonical_decode_deferral(
def localRefusal (c : Captured) : Option Cause :=
  match c.kind,c.error with
  | .allocator,.allocator b => some (.allocator b)
  | .enclosingLimit,.scoped x => some (.enclosing x)
  | .enclosingLimit,.archive n l => some (.archive n l)
  | _,_ => none

def crypto (f : Features) : Error → Option Cause
  | .unsupported n => if (parsers f).lookup n = some false then some (.crypto n) else none
  | _ => none

def canonical (f : Features) (owner : Nat) (c : Captured) : Option Deferred :=
  (localRefusal c <|> crypto f c.error).map (Deferred.mk owner)

theorem disjoint (f : Features) (c : Captured) (h : localRefusal c ≠ none) :
    crypto f c.error = none := by
  cases c with
  | mk e k prior =>
    cases e <;> try rfl
    cases k <;> exact False.elim (h rfl)

-- Rust: crates/iroha_core/src/execution_attempt.rs::pub(crate) fn canonical_decode_attempt_error<E>(
-- Rust: crates/iroha_core/src/sns.rs::fn sns_decode_error(error: norito::core::DecodeAttemptError, context: &'static str) -> SnsError {
-- Rust: crates/iroha_core/src/sns.rs::pub fn into_attempt_error<E>(
inductive Attempt (E : Type) where
  | rejected (e : E)
  | deferred (d : Deferred)
  deriving DecidableEq, Repr

/-- Completed SNS errors are carried by E. For decode failures the
formatter's output is abstracted by its input, the original Captured. -/
inductive Sns (E : Type) where
  | completed (e : E)
  | deferred (d : Deferred)

def attemptError (f : Features) (owner : Nat) (c : Captured)
    (rejected : Captured → E) : Attempt E :=
  match canonical f owner c with
  | some d => .deferred d
  | none => .rejected (rejected c)

def snsError (f : Features) (owner : Nat) (c : Captured) : Sns Captured :=
  match attemptError f owner c Sns.completed with
  | .rejected x => x
  | .deferred d => .deferred d

def intoAttempt (rejected : E → F) : Sns E → Attempt F
  | .completed x => .rejected (rejected x)
  | .deferred d => .deferred d

theorem forwarded (f : Features) (owner : Nat) (c : Captured) (g : Captured → E) :
    intoAttempt g (snsError f owner c) = attemptError f owner c g := by
  unfold snsError attemptError
  cases canonical f owner c <;> rfl

theorem retained (f : Features) (owner : Nat) (c : Captured) (g : Captured → E) (d : Deferred) :
    intoAttempt g (snsError f owner c) = .deferred d ↔ canonical f owner c = some d := by
  rw [forwarded]
  cases h : canonical f owner c <;> simp [attemptError,h]

-- Rust: crates/iroha_core/src/sns.rs::fn decode_record_for_selector(
-- Rust: crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(
inductive Reply where
  | record (r : Record)
  | error (flags : Features) (o : Observer) (owner : Nat) (e : Error)
  | preflight

def reason : Reply → Option Deferred
  | .record _ | .preflight => none
  | .error f o h e =>
    match intoAttempt id (snsError f h (capture o e)) with
    | .deferred d => some d
    | .rejected _ => none

def read : Reply → Read
  | .record v => .record v
  | .preflight => .malformed
  | .error f o h e =>
    match intoAttempt id (snsError f h (capture o e)) with
    | .deferred d => .deferred d.owner
    | .rejected _ => .malformed

theorem original (f : Features) (o : Observer) (h : Nat) (e : Error) :
    reason (.error f o h e) = canonical f h (capture o e) := by
  rw [reason,forwarded,attemptError]
  cases canonical f h (capture o e) <;> rfl

theorem deferred_iff {r : Reply} {h : Nat} :
    read r = .deferred h ↔ ∃ d, reason r = some d ∧ d.owner = h := by
  cases r with
  | error f o n e =>
    rw [read,reason]
    cases intoAttempt id (snsError f n (capture o e)) <;> simp
  | _ => simp [read,reason]

theorem completed_iff (r : Reply) :
    reason r = none ↔ (read r).complete = true := by
  cases r with
  | error f o n e =>
    rw [read,reason]
    cases intoAttempt id (snsError f n (capture o e)) <;> simp [Read.complete]
  | _ => simp [read,reason,Read.complete]

theorem record_iff {r : Reply} {v : Record} :
    read r = .record v ↔ r = .record v := by
  cases r with
  | error f o n e =>
    rw [read]
    cases intoAttempt id (snsError f n (capture o e)) <;> simp
  | _ => simp [read]

theorem malformed_iff (r : Reply) :
    read r = .malformed ↔ reason r = none ∧ (∀ v, r ≠ .record v) := by
  cases r with
  | error f o n e =>
    rw [read,reason]
    cases intoAttempt id (snsError f n (capture o e)) <;> simp
  | _ => simp [read,reason]

theorem owner_preserved {f : Features} {o : Observer} {h : Nat} {e : Error} {d : Deferred}
    (h' : reason (.error f o h e) = some d) : d.owner = h := by
  rw [original,canonical] at h'
  obtain ⟨_,_,rfl⟩ := Option.map_eq_some_iff.mp h'
  rfl

/-- Exhaustive decision at the execution boundary, including the sole
crypto exception to the default rejection of invalid codec inputs. -/
def classify (f : Features) (o : Observer) : Error → Option Cause
  | .allocator b => some (.allocator b)
  | .archive n l => some (.archive n l)
  | .scoped x =>
    if encloses o x = true ∧ x.layer < o.protocolStart then some (.enclosing x) else none
  | .unsupported n => if (parsers f).lookup n = some false then some (.crypto n) else none
  | _ => none

theorem decision (f : Features) (o : Observer) (h : Nat) (e : Error) :
    reason (.error f o h e) = (classify f o e).map (Deferred.mk h) := by
  rw [original,canonical]
  cases e with
  | «scoped» x =>
    simp only [capture,Bool.and_eq_true,decide_eq_true_eq,classify]
    split <;> rfl
  | _ => rfl

theorem scoped_iff (f : Features) (o : Observer) (h : Nat) (x : Origin) :
    reason (.error f o h (.scoped x)) = some ⟨h,.enclosing x⟩ ↔
    (∃ id, o.identity = some id ∧ id.root = x.identity.root ∧ id.boundary ≤ x.identity.boundary) ∧
    o.family = some x.family ∧ x.layer < o.boundary ∧ x.layer < o.protocolStart := by
  rw [decision,classify]
  have eq : (encloses o x = true ∧ x.layer < o.protocolStart) ↔
      (∃ id, o.identity = some id ∧ id.root = x.identity.root ∧ id.boundary ≤ x.identity.boundary) ∧
      o.family = some x.family ∧ x.layer < o.boundary ∧ x.layer < o.protocolStart := by
    rw [encloses_iff]
    simp only [and_assoc]
  rw [← eq]
  split <;> simp_all

theorem exhausted (f : Features) (o : Observer) (h : Nat) (x : Origin)
    (gone : o.identity = none) : reason (.error f o h (.scoped x)) = none := by
  simp [decision,classify,encloses,gone]

theorem protocol (f : Features) (o : Observer) (h : Nat) (x : Origin)
    (inside : o.protocolStart ≤ x.layer) : read (.error f o h (.scoped x)) = .malformed := by
  simp [malformed_iff,decision,classify,Nat.not_lt.mpr inside]

theorem parser_iff (f : Features) (o : Observer) (h : Nat) (name : String) :
    reason (.error f o h (.unsupported name)) = some ⟨h,.crypto name⟩ ↔
    (parsers f).lookup name = some false := by
  rw [decision,classify]
  split <;> simp_all

-- Rust: crates/iroha_core/src/smartcontracts/isi/query/singular_memory.rs::pub fn singular_query_decode_limits(
-- Rust: crates/iroha_core/src/smartcontracts/isi/query/singular_memory.rs::fn singular_query_decode_limits_after_resident(
structure Limits where
  sequenceElements : Nat
  fieldBytes : Nat
  totalElements : Nat
  allocated : Nat
  depth : Nat
  deriving DecidableEq, Repr

/-- The pinned 64-bit target converts max_allocated_bytes to usize without
loss and subtracts zero resident bytes. None means no query limit is active. -/
def query (maxBytes : Option UInt64) (len : UInt64) (decode : Option Limits → Reply) : Reply :=
  match maxBytes with
  | none => decode none
  | some cap =>
    let n := len.toNat * 8
    if n < 2^64 then
      decode (some ⟨min n cap.toNat,min len.toNat cap.toNat,min n cap.toNat,cap.toNat,64⟩)
    else .preflight

theorem preflight (cap len : UInt64) (decode : Option Limits → Reply) (large : 2^61 ≤ len.toNat) :
    query (some cap) len decode = .preflight ∧
    reason (query (some cap) len decode) = none ∧ read (query (some cap) len decode) = .malformed := by
  have h : ¬len.toNat * 8 < 2^64 := by omega
  simp [query,h,reason,read]

-- Rust: crates/norito/src/core/decode_attempt.rs::pub(super) fn observe<R>(body: impl FnOnce() -> R) -> R {
/-- A callback reports the first new family, if any. A borrowed family
already present at entry takes precedence. Capture uses the inner observer
before leave restores the parent. -/
def observe (parent : Option Observer) (n : Nat) (last : UInt64) (f : Features) (h : Nat)
    (decode : Observer → Option Family × Except Error Record) : Option Observer × Reply :=
  let start := enter parent n last
  let out := decode start
  let current := {start with family := start.family <|> out.1}
  (leave parent current, match out.2 with
    | .ok r => .record r
    | .error e => .error f current h e)

theorem observed {p : Option Observer} {n : Nat} {last : UInt64} {f : Features} {h : Nat}
    {decode : Observer → Option Family × Except Error Record} {fam : Option Family} {e : Error}
    (bad : decode (enter p n last) = (fam,.error e)) :
    let start := enter p n last
    let current := {start with family := start.family <|> fam}
    let outcome := observe p n last f h decode
    outcome.1 = leave p current ∧
    reason outcome.2 = (classify f current e).map (Deferred.mk h) := by
  simp only [observe,bad,decision,and_self]

/-- For a real budget event, retain precisely the first family and the
original layer. A query-owned or protocol-owned refusal remains complete. -/
theorem refused {o : Observer} {id : Identity} (hi : o.identity = some id)
    (f : Features) (h : Nat) (fam : Family) (i : Nat) (r : Resource) :
    let p := emit o fam i r
    reason (.error f p.1 h p.2) = if i < o.boundary ∧ i < o.protocolStart then
      some ⟨h,.enclosing ⟨r,o.family.getD fam,i,id⟩⟩ else none := by
  cases hf : o.family <;> simp [decision,classify,emit,hi,note,encloses,hf,apply_ite]

#print axioms observed
#print axioms refused
#print axioms increased
#print axioms nested
#print axioms once
#print axioms own_layer
#print axioms encloses_iff
#print axioms captured_emit
#print axioms disjoint
#print axioms forwarded
#print axioms retained
#print axioms original
#print axioms deferred_iff
#print axioms completed_iff
#print axioms record_iff
#print axioms malformed_iff
#print axioms owner_preserved
#print axioms decision
#print axioms scoped_iff
#print axioms exhausted
#print axioms protocol
#print axioms parser_iff
#print axioms preflight
end Fastpq.Security.DeployDecodeCause
