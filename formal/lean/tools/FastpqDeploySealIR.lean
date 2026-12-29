import Std

/-! Projection of the successful ordered digest transfer at e3ab3bf1dc1a.
Core 39 publishes an 88-byte local PreparedProposal, Core 04 moves the
104-byte owner twice, Data Model 15 selects the cached hash or the writer,
and Core 04 repacks a returned hash and assigns it in StateBlock.

Each register containing a scalar denotes its object representation, with
the same width and endianness on the load and store. The caller supplies
the actual call returns, defined fields and valid nonaliasing memory.
Unwritten storage has value none. The 16-byte stamp contains the registry
address, the i16 chain discriminant and six bytes of padding. Only the
ten initialized bytes are read for profile comparison.

TODO: refine the callback results, scheduler and aliasing semantics, Arc
lifetime, unwinding and linked execution. No successful codec call or
particular hash is inferred from the placement of bytes. -/

-- Rust: crates/iroha_data_model/src/block/output_proposal.rs::impl OrderedDigest
-- Rust: crates/iroha_data_model/src/block/output_proposal.rs::pub fn prepare_ordered_digest_during<T>(
-- Rust: crates/iroha_data_model/src/block/output_proposal.rs::pub fn ordered_transaction_digest(
-- Rust: crates/iroha_core/src/state/output_seal.rs::fn attach_execution_outputs
-- Rust: crates/iroha_core/src/state.rs::pub(crate) fn set_fastpq_tx_set_hash(
namespace Fastpq.Security.DeploySealIR

abbrev Image := Nat → Option UInt8
set_option maxHeartbeats 500000
set_option maxRecDepth 8192

/-- The saved and current registry addresses use zero for a null pointer.
Blocks 23 and 21 distinguish the two absent cases before block 28 can
compare two nonnull allocations. The normal drop paths rejoin at 34. -/
def current (unmetered flags : Bool) (saved live old now : Nat) : Bool :=
  if unmetered then
    if flags then false else
    if saved = live then
      if old = 0 then decide (now = 0) else
      if now = 0 then false else decide (old = now)
    else false
  else false

theorem profile (unmetered flags : Bool) (saved live old now : Nat) :
    current unmetered flags saved live old now = true ↔
      unmetered = true ∧ flags = false ∧ saved = live ∧ old = now := by
  cases unmetered <;> cases flags <;> simp [current]
  repeat' first | split | omega

/-- The legal state ranges come from the two load metadata records and
the assume in block 15. An all-ones plan bypasses the switch entirely. -/
def setter (outer inner plan : Nat) : Bool :=
  if outer = 2 then
    if inner = 2 then false else
    if plan = 2^64-1 then true else
    let key := if plan > 1 then plan - 2 else 7
    !(key == 4 || key == 5 || key == 7 || key == 8)
  else false

theorem permitted (outer inner plan : Nat) (legal : plan = 2^64-1 ∨ plan < 11 ∧ plan ≠ 9) :
    setter outer inner plan = true ↔ outer = 2 ∧ inner ≠ 2 ∧
      (plan = 2^64-1 ∨ plan = 2 ∨ plan = 3 ∨ plan = 4 ∨ plan = 5 ∨ plan = 8) := by
  simp [setter]
  split <;> omega

def copy (out : Image) (start : Nat) (src : Image) (off size : Nat) : Image :=
  fun i => if start ≤ i ∧ i < start + size then src (off + (i-start)) else out i

theorem copied (out src : Image) (start off size i : Nat) (bound : i < size) :
    copy out start src off size (start+i) = src (off+i) := by
  simp only [copy]
  split
  · congr 1 <;> omega
  · omega

def empty : Image := fun _ => none

/-- Worker %88, %112, %125, then the normal-return copies %69, %82.
The digest and stamp become adjacent fields of the local candidate. -/
def publish (proposal compared worker stamp : Image) : Image :=
  let candidate := copy (copy empty 0 worker 1 32) 32 stamp 0 16
  let pair := copy (copy empty 32 candidate 0 48) 0 compared 0 32
  let ready := copy (fun i => if i = 0 then some 1 else some 0) 8 pair 0 80
  copy proposal 0 (copy empty 0 ready 0 88) 0 88

theorem publication (proposal compared worker stamp : Image) (i : Fin 32) :
    publish proposal compared worker stamp (40+i.val) = worker (1+i.val) := by
  simp only [publish,copy]
  repeat' first | split | omega | (congr 1 <;> omega)

theorem stampBytes (proposal compared worker stamp : Image) (i : Fin 10) :
    publish proposal compared worker stamp (72+i.val) = stamp i.val := by
  simp only [publish,copy]
  repeat' first | split | omega | (congr 1 <;> omega)

/-- Little-endian i64 and i16 loads. A missing byte denotes unobserved
storage. Numeric interpretations apply only to fully initialized fields. -/
def select (x : Image) (offset : Nat) : Nat → Nat
  | 0 => 0
  | k+1 => ((x offset).getD 0).toNat + 256 * select x (offset+1) k

theorem selectEq (x y : Image) (a b n : Nat)
    (same : ∀ i, i < n → x (a+i) = y (b+i)) :
    select x a n = select y b n := by
  induction n generalizing a b with
  | zero => rfl
  | succ k ih =>
    rw [select, select, show x a = y b from same 0 (by omega), ih (a+1) (b+1)]
    intro i h
    rw [show a+1+i = a+(i+1) by omega, show b+1+i = b+(i+1) by omega]
    exact same _ (by omega)

theorem stampWords (proposal compared worker stamp : Image) :
    select (publish proposal compared worker stamp) 72 8 = select stamp 0 8 ∧
    select (publish proposal compared worker stamp) 80 2 = select stamp 8 2 := by
  constructor
  · apply selectEq
    intro i h
    rw [Nat.zero_add]
    exact stampBytes _ _ _ _ ⟨i,by omega⟩
  · apply selectEq
    intro i h
    rw [show 80+i = 72+(8+i) by omega]
    exact stampBytes _ _ _ _ ⟨8+i,by omega⟩

/-- %26 and %99 are local copies of the same proposal. The cache-hit
branch in unit 15 writes exactly the digest and the Result tag. -/
def hit (old proposal : Image) : Image :=
  let owner := copy empty 0 (copy empty 0 proposal 0 104) 0 104
  let payload := copy old 1 owner 40 32
  fun i => if i = 0 then some 0 else payload i

theorem hitBytes (old proposal : Image) (i : Fin 32) :
    hit old proposal (1+i.val) = proposal (40+i.val) := by
  simp only [hit,copy]
  repeat' first | split | omega | (congr 1 <;> omega)

def choose (tag unmetered flags : Bool) (saved live old now : Nat)
    (prior proposal writer : Image) :=
  if tag then
    if current unmetered flags saved live old now then hit prior proposal else writer
  else writer

theorem choice (tag unmetered flags : Bool) (saved live old now : Nat)
    (prior proposal writer : Image) :
    choose tag unmetered flags saved live old now prior proposal writer =
    if tag = true ∧ unmetered = true ∧ flags = false ∧ saved = live ∧ old = now
    then hit prior proposal else writer := by
  cases tag <;> simp [choose,profile]

/-- Destination offset, source offset and width from Core 04 block 620.
Scalar loads into %623, %625, %627 and %629 feed four adjacent stores. -/
def parts : List (Nat × Nat × Nat) := [(0,1,7),(7,8,8),(15,16,8),(23,24,8),(31,32,1)]

def pack (reply : Image) : Image :=
  parts.foldl (fun dst p => copy dst p.1 reply p.2.1 p.2.2) empty

theorem packed (reply : Image) (i : Fin 32) : pack reply i.val = reply (1+i.val) := by
  simp only [pack,parts,List.foldl_cons,List.foldl_nil,copy]
  repeat' first | split | omega | (congr 1 <;> omega)

def writeState (before reply : Image) : Image :=
  let withTag := fun i => if i = 55205 then some 1 else before i
  copy withTag 55206 (pack reply) 0 32

theorem success (before reply : Image) (i : Fin 32) :
    writeState before reply (55206+i.val) = reply (1+i.val) := by
  unfold writeState
  rw [copied _ _ _ _ _ _ i.isLt, Nat.zero_add, packed]

theorem stateTag (before reply : Image) : writeState before reply 55205 = some 1 := by
  simp [writeState,copy]

theorem frame (before reply : Image) (i : Nat) (outside : i < 55205 ∨ 55238 ≤ i) :
    writeState before reply i = before i := by
  simp only [writeState,copy]
  split
  · omega
  split
  · omega
  rfl

theorem cached (before old proposal : Image) (i : Fin 32) :
    writeState before (hit old proposal) (55206+i.val) = proposal (40+i.val) := by
  exact (success _ _ i).trans (hitBytes _ _ i)

theorem installed (before old proposal compared worker stamp : Image) (i : Fin 32) :
    writeState before (hit old (publish proposal compared worker stamp)) (55206+i.val) =
      worker (1+i.val) := by
  exact (cached _ _ _ i).trans (publication _ _ _ _ i)

/-- Normal assignment is reachable only on the Ok edge and through the
StateBlock dereference guards. Other cases do not take the copy path. -/
def assign (before reply : Image) (outer inner plan : Nat) : Option Image :=
  if reply 0 = some 0 ∧ setter outer inner plan = true then some (writeState before reply)
  else none

theorem assigned (before reply out : Image) (outer inner plan : Nat)
    (ok : assign before reply outer inner plan = some out) :
    reply 0 = some 0 ∧ setter outer inner plan = true ∧ out 55205 = some 1 ∧
    ∀ i : Fin 32, out (55206+i.val) = reply (1+i.val) := by
  unfold assign at ok
  split at ok
  · rename_i gate
    cases ok
    exact ⟨gate.1,gate.2,stateTag _ _,success _ _⟩
  · contradiction
#print axioms profile
#print axioms permitted
#print axioms copied
#print axioms publication
#print axioms stampBytes
#print axioms selectEq
#print axioms stampWords
#print axioms hitBytes
#print axioms choice
#print axioms packed
#print axioms success
#print axioms stateTag
#print axioms frame
#print axioms cached
#print axioms installed
#print axioms assigned
end Fastpq.Security.DeploySealIR
