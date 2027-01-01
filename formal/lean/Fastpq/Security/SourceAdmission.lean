import Fastpq.Security.TransferAdmission

/-! The captured source and the public effect leaf have separate checks.
The authenticated block and the result of verify_source_binding are inputs.
Wire fields outside the transcript list, transcript bodies and execution
commitments are parameters compared at their full equality types. -/

-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::pub(crate) fn verify_finalized_source(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::fn offers_original(&self)
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub fn prepare_source_execution_effect_view(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn check_source_leaf(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement.rs::fn require_marked(

namespace Fastpq.Security.SourceAdmission
open DecoderRefinement
set_option maxHeartbeats 600000

abbrev Hash := Vector UInt8 32
abbrev Bundle (T : Type) := Hash × T

structure Wire (W T : Type) where
  rest : W
  transcripts : List (Bundle T)
  deriving DecidableEq

structure Source where
  network : Hash
  height : UInt64
  deriving DecidableEq

structure Block (E T : Type) where
  hash : Hash
  source : Source
  execution : E
  certified : List (Bundle T)

inductive Error where
  | witnessContent | missingNativeResult | blockIdentity | executionResult
  | transcriptInventory | transcriptContent
  deriving DecidableEq

variable {W E T : Type}

def comparePairs [DecidableEq T] : List (Bundle T × Bundle T) → Except Error Unit
  | [] => .ok ()
  | (x,y)::rest =>
    if x.1 ≠ y.1 then .error .transcriptInventory
    else if x.2 ≠ y.2 then .error .transcriptContent
    else comparePairs rest

def inventory [DecidableEq T] (xs ys : List (Bundle T)) : Except Error Unit :=
  if xs.length ≠ ys.length then .error .transcriptInventory
  else comparePairs (xs.zip ys)

theorem inventory_iff [DecidableEq T] (xs ys : List (Bundle T)) :
    inventory xs ys = .ok () ↔ xs = ys := by
  induction xs generalizing ys with
  | nil => cases ys <;> simp [inventory,comparePairs]
  | cons x xs ih =>
    cases ys with
    | nil => simp [inventory]
    | cons y ys =>
      by_cases l : xs.length = ys.length
      · have tail := ih ys
        simp [inventory,l] at tail
        simp [inventory,l,comparePairs,Prod.ext_iff]
        grind
      · simp [inventory,l,show xs ≠ ys from fun eq => l (congrArg List.length eq)]

def finalized [DecidableEq W] [DecidableEq E] [DecidableEq T]
    (binding : Bool) (wire original : Wire W T) (manifest : Source)
    (native : Option (Hash × E)) (b : Block E T) : Except Error Unit :=
  if !binding then .error .witnessContent
  else match native with
    | none => .error .missingNativeResult
    | some (block,execution) =>
      if wire ≠ original then .error .witnessContent
      else if block ≠ b.hash ∨ manifest.height ≠ b.source.height ∨
          manifest.network ≠ b.source.network then .error .blockIdentity
      else if execution ≠ b.execution then .error .executionResult
      else inventory wire.transcripts b.certified

theorem finalized_iff [DecidableEq W] [DecidableEq E] [DecidableEq T]
    (binding : Bool) (wire original : Wire W T) (manifest : Source)
    (native : Option (Hash × E)) (b : Block E T) :
    finalized binding wire original manifest native b = .ok () ↔
      binding = true ∧ wire = original ∧ native = some (b.hash,b.execution) ∧
      manifest = b.source ∧ original.transcripts = b.certified := by
  cases binding <;> cases native with
  | none => simp [finalized]
  | some pair =>
    obtain ⟨hash,execution⟩ := pair
    cases manifest
    rcases b with ⟨_,⟨_,_⟩,_,certified⟩
    have hi := inventory_iff wire.transcripts certified
    simp [finalized] <;> grind

def marked (h : Hash) : Bool := decide ((h[31] &&& 1) ≠ 0)

theorem marked_iff (h : Hash) : marked h = true ↔ h[31].toNat % 2 = 1 := by
  rw [marked,decide_eq_true_eq,Ne,← UInt8.toNat_inj,UInt8.toNat_and]
  change ¬ (h[31].toNat &&& 1) = 0 ↔ _
  rw [Nat.and_one_is_mod]
  omega

/-- A u64 in the low eight bytes of a zero-filled 16-byte field. -/
def dsid (d : UInt64) : List UInt8 := writeLE 8 d.toNat ++ List.replicate 8 0

theorem data_space (d : UInt64) :
    (dsid d).length = 16 ∧ little ((dsid d).take 8) = d.toNat ∧
      (dsid d).drop 8 = List.replicate 8 0 := by
  have len (n x : Nat) : (writeLE n x).length = n := by
    induction n generalizing x <;> simp [writeLE, *]
  have read (n x : Nat) (h : x < 256^n) : little (writeLE n x) = x := by
    induction n generalizing x with
    | zero => simp [little,writeLE]; simp at h; omega
    | succ n ih =>
      rw [Nat.pow_succ] at h
      rw [writeLE,little,ih _ (by omega),Nat.toUInt8,UInt8.toNat_ofNat']
      omega
  have left : (dsid d).take 8 = writeLE 8 d.toNat :=
    len 8 d.toNat ▸ List.take_left (l₁ := writeLE 8 d.toNat) (l₂ := List.replicate 8 0)
  have right : (dsid d).drop 8 = List.replicate 8 0 :=
    len 8 d.toNat ▸ List.drop_left (l₁ := writeLE 8 d.toNat) (l₂ := List.replicate 8 0)
  exact ⟨by simp [dsid,len],by rw [left]; exact read 8 d.toNat d.toNat_lt,right⟩

inductive Kind where
  | executionCall | protocolPurpose
  deriving DecidableEq

/-- Unrouted, or a lane id together with its full incarnation hash. -/
abbrev Route := Option (UInt32 × Hash)

structure Entry where
  hash : Hash
  kind : Kind
  route : Route
  dataSpace : UInt64
  deriving DecidableEq

structure Leaf where
  source : Source
  index : UInt32
  entryIndex : UInt32
  count : UInt32
  entry : Entry
  digest : Hash
  slot : UInt64
  permissionRoot : Hash
  txSetHash : Hash

structure Tape (A : Type) where
  source : Source
  entry : Entry
  effects : List A

/-- Only the fields compared by check_source_leaf. Roots and full
statement digests are checked by subsequent preparation. -/
structure Inputs where
  dataSpace : List UInt8
  slot : UInt64
  permissionRoot : Hash
  txSetHash : Hash
  deriving DecidableEq

def expected (s : Leaf) : Inputs :=
  ⟨dsid s.entry.dataSpace,s.slot,s.permissionRoot,s.txSetHash⟩

variable {A : Type}

/-- maxSize is the target usize maximum. The tape and public inputs
are independent of the authenticated leaf. -/
def checkSourceLeaf (maxSize : Nat) (t : Tape A) (i : Inputs) (s : Leaf) : Bool :=
  let n := s.count.toNat
  let count := if n ≤ maxSize then some n else none
  marked s.digest && decide (s.source.height ≠ 0) && decide (s.count ≠ 0) &&
    decide (count = some t.effects.length) && decide (s.index ≤ s.entryIndex) &&
    decide (t.source = s.source) && decide (t.entry.hash = s.entry.hash) &&
    decide (t.entry.kind = s.entry.kind) && decide (t.entry.route = s.entry.route) &&
    decide (t.entry.dataSpace = s.entry.dataSpace) &&
    decide (i.dataSpace = dsid s.entry.dataSpace) && decide (i.slot = s.slot) &&
    decide (i.permissionRoot = s.permissionRoot) && decide (i.txSetHash = s.txSetHash)

def Matches (maxSize : Nat) (t : Tape A) (i : Inputs) (s : Leaf) : Prop :=
  s.digest[31].toNat % 2 = 1 ∧ s.source.height ≠ 0 ∧ s.count ≠ 0 ∧
  s.count.toNat ≤ maxSize ∧ s.count.toNat = t.effects.length ∧
  s.index ≤ s.entryIndex ∧ t.source = s.source ∧ t.entry = s.entry ∧ i = expected s

theorem check_source_leaf_iff (maxSize : Nat) (t : Tape A) (i : Inputs) (s : Leaf) :
    checkSourceLeaf maxSize t i s = true ↔ Matches maxSize t i s := by
  have count (n : Nat) : (if n ≤ maxSize then some n else none) = some t.effects.length ↔
      n ≤ maxSize ∧ n = t.effects.length := by
    by_cases h : n ≤ maxSize <;> simp [h]
  have entry (x y : Entry) : x = y ↔ x.hash = y.hash ∧ x.kind = y.kind ∧
      x.route = y.route ∧ x.dataSpace = y.dataSpace := by cases x; cases y; simp
  have inputs : i = expected s ↔ i.dataSpace = dsid s.entry.dataSpace ∧ i.slot = s.slot ∧
      i.permissionRoot = s.permissionRoot ∧ i.txSetHash = s.txSetHash := by
    cases i; simp [expected]
  simp only [checkSourceLeaf,Bool.and_eq_true,decide_eq_true_eq,marked_iff,count,Matches,
    entry,inputs,and_assoc]

/-- The independent effect digest is compared after the leaf check.
The caller still authenticates the manifest position and prepares the tape. -/
def preflight (maxSize : Nat) (t : Tape A) (i : Inputs) (s : Leaf) (digest : Hash) : Bool :=
  checkSourceLeaf maxSize t i s && decide (digest = s.digest)

theorem preflight_iff (maxSize : Nat) (t : Tape A) (i : Inputs) (s : Leaf) (digest : Hash) :
    preflight maxSize t i s digest = true ↔ Matches maxSize t i s ∧ digest = s.digest := by
  simp only [preflight,Bool.and_eq_true,check_source_leaf_iff,decide_eq_true_eq]

end Fastpq.Security.SourceAdmission
