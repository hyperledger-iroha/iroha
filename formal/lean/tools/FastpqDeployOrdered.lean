import FastpqDigest

/-! Ordered transaction commitments in an output proposal. Each argument is
the complete adaptive entrypoint body, before the one-byte version is
written. The two traversals may disagree. Counting and streaming agree on
lengths or the writer fails, and the actual bytes come from traversal two.
The proof covers successful codec calls. Allocation and codec failures,
the prepared-proposal cache and its registry checks are separate.

TODO: derive the adaptive bodies and cache validity from the live block. -/

-- Rust: crates/iroha_data_model/src/nexus/axt.rs::fn axt_ordered_transaction_set_digest_with_limits<I>(
-- Rust: crates/iroha_data_model/src/nexus/axt.rs::fn try_axt_transfer_digest(
-- Rust: crates/iroha_data_model/src/block/consensus.rs::pub const MAX_EXECUTED_BLOCK_WIRE_BYTES: u64
-- Rust: crates/iroha_data_model/src/block/output_proposal.rs::pub fn ordered_transaction_digest(
namespace Fastpq.Security.DeployOrdered
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open TransferWire (written load)
open SourceAdmission (Hash)
set_option maxHeartbeats 250000
set_option maxRecDepth 8192

def cap : Nat := 256 * 1024 * 1024
/-- ASCII iroha:axt:ordered-transaction-wire-set:v1 followed by NUL. -/
def domain : Bytes :=
  [105,114,111,104,97,58,97,120,116,58,111,114,100,101,114,101,100,45,116,114,97,
   110,115,97,99,116,105,111,110,45,119,105,114,101,45,115,101,116,58,118,49,0]
def wire (b : Bytes) : Bytes := 1 :: b
def size (b : Bytes) : Nat := (wire b).length
def cost (bodies : List Bytes) : Nat := (bodies.map size).sum

/-- The per-block count ceiling here follows from the wire budget. -/
theorem nonempty (xs : List Bytes) : xs.length ≤ cost xs := by
  induction xs with
  | nil => exact Nat.le_refl 0
  | cons x xs ih =>
    simp only [cost,List.map_cons,List.sum_cons,List.length_cons] at *
    have pos : 0 < size x := Nat.succ_pos _
    omega

def measure : Nat → Nat → List Bytes → Option (List Nat)
  | _, _, [] => some []
  | 0, _, _::_ => none
  | slots+1, left, x::xs =>
      if size x ≤ left then (measure slots (left-size x) xs).map (size x :: ·)
      else none

private theorem mapIf {α β : Type} (d : Prop) [Decidable d] (x : α) (f : α → β) :
    (if d then some x else none).map f = if d then some (f x) else none := by
  by_cases h : d <;> simp [h]

theorem measured (xs : List Bytes) (slots left : Nat) :
    measure slots left xs =
      if xs.length ≤ slots ∧ cost xs ≤ left then some (xs.map size) else none := by
  induction xs generalizing slots left with
  | nil => simp [measure,cost]
  | cons x xs ih =>
    cases slots with
    | zero => simp [measure]
    | succ slots =>
      rw [measure,ih]
      simp only [cost,List.map_cons,List.sum_cons,List.length_cons,Nat.succ_le_succ_iff]
      by_cases fit : size x ≤ left
      · have cut : size x + (xs.map size).sum ≤ left ↔
            (xs.map size).sum ≤ left - size x := by omega
        simp only [fit,↓reduceIte,cut]
        exact mapIf _ _ _
      · have bad : ¬ size x + (xs.map size).sum ≤ left := by omega
        simp [fit,bad]

def writes : List Bytes → List Bytes
  | [] => []
  | x::xs => writeLE 8 (size x) :: [1] :: x :: writes xs

def emit : List Nat → List Bytes → Option (List Bytes)
  | [], [] => some []
  | n::ns, x::xs =>
      if n = size x then (emit ns xs).map (fun ys => writeLE 8 n :: [1] :: x :: ys)
      else none
  | _, _ => none

theorem emitted (ns : List Nat) (xs : List Bytes) :
    emit ns xs = if ns = xs.map size then some (writes xs) else none := by
  induction xs generalizing ns with
  | nil => cases ns <;> simp [emit,writes]
  | cons x xs ih =>
    cases ns with
    | nil => simp [emit]
    | cons n ns =>
      by_cases same : n = size x
      · subst n
        simp [emit,writes,ih]
      · simp [emit,same]

noncomputable section
def chunks (xs : List Bytes) := domain :: writeLE 8 xs.length :: writes xs
def image (xs : List Bytes) : Bytes := (chunks xs).flatten
def digest (xs : List Bytes) := HashWriter.new PaymentDigest.payment (image xs)

def commit (first second : List Bytes) : Option Hash := do
  let ns ← measure cap cap first
  let body ← emit ns second
  return HashWriter.newFromChunks PaymentDigest.payment (domain :: writeLE 8 ns.length :: body)

/-- No assumption about the equality of the two serialized traversals.
Even a change that preserves all lengths commits the second bodies. -/
theorem twoPass (first second : List Bytes) :
    commit first second =
      if cost first ≤ cap ∧ first.map size = second.map size then some (digest second)
      else none := by
  unfold commit
  rw [measured]
  by_cases fit : cost first ≤ cap
  · have small := Nat.le_trans (nonempty first) fit
    simp only [small,fit,and_self,↓reduceIte,bind,Option.bind_some,emitted,true_and]
    by_cases same : first.map size = second.map size
    · simp only [same,List.length_map,↓reduceIte,Option.bind_some,HashWriter.marked,pure]
      rfl
    · simp only [same,↓reduceIte,Option.bind_none]
  · simp [fit]

theorem immutable (xs : List Bytes) :
    commit xs xs = if cost xs ≤ cap then some (digest xs) else none := by
  simp [twoPass]

def scratchWrites : List Bytes → List Bytes
  | [] => []
  | x::xs => writeLE 8 (size x) :: wire x :: scratchWrites xs

theorem scratchBytes (xs : List Bytes) :
    (scratchWrites xs).flatten = (writes xs).flatten := by
  induction xs with
  | nil => rfl
  | cons x xs ih => simp [scratchWrites,writes,wire,ih]

/-- The transfer scratch path emits one combined version-and-body
write per entry, under the same size budget as the original writer. -/
def scratch : Nat → List Bytes → Option (List Bytes)
  | _, [] => some []
  | left, x::xs =>
      if size x ≤ 2048 ∧ size x ≤ left then
        (scratch (left-size x) xs).map (fun ys => writeLE 8 (size x) :: wire x :: ys)
      else none

theorem scratchExact (xs : List Bytes) (left : Nat) :
    scratch left xs = if cost xs ≤ left ∧ ∀ x ∈ xs, size x ≤ 2048
      then some (scratchWrites xs) else none := by
  induction xs generalizing left with
  | nil => simp [scratch,cost,scratchWrites]
  | cons x xs ih =>
    rw [scratch,ih]
    simp only [cost,List.map_cons,List.sum_cons,List.forall_mem_cons,scratchWrites]
    by_cases ok : size x ≤ 2048 ∧ size x ≤ left
    · have pass : size x + (xs.map size).sum ≤ left ↔
          (xs.map size).sum ≤ left - size x := by omega
      simp only [ok,pass,↓reduceIte,true_and]
      exact mapIf _ _ _
    · have bad : ¬ (size x + (xs.map size).sum ≤ left ∧ size x ≤ 2048 ∧
          ∀ b ∈ xs, size b ≤ 2048) := by
        intro a
        exact ok ⟨a.2.1,by omega⟩
      simp only [ok,bad,↓reduceIte]

theorem transfer (xs : List Bytes) (out : List Bytes) (ok : scratch cap xs = some out) :
    commit xs xs = some (HashWriter.newFromChunks PaymentDigest.payment
      (domain :: writeLE 8 xs.length :: out)) := by
  rw [scratchExact] at ok
  split at ok
  · next fit =>
    cases Option.some.inj ok
    simp only [immutable,fit.1,↓reduceIte,HashWriter.marked]
    simp only [digest,image,chunks,List.flatten_cons,scratchBytes]
  · contradiction

theorem byteCount (xs : List Bytes) :
    (writes xs).flatten.length = 8*xs.length + cost xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    simp only [writes,List.flatten_cons,List.length_append,written,List.length_cons,
      List.length_nil,ih,cost,List.map_cons,List.sum_cons] at *
    unfold size wire
    simp only [List.length_cons]
    omega

theorem counterFits {xs : List Bytes} (ok : cost xs ≤ cap) : (image xs).length < 2^64 := by
  have count := nonempty xs
  have width : domain.length = 42 := rfl
  simp only [image,chunks,List.flatten_cons,List.length_append,written,byteCount,width]
  unfold cap at ok
  omega

/-- Read back the body after each version byte. Used only as a left
inverse on actual emitted preimages, never as a wire admission check. -/
def unpack : Nat → Bytes → List Bytes
  | 0, _ => []
  | n+1, b =>
    let len := little (b.take 8)
    ((b.drop 8).take len).drop 1 :: unpack n ((b.drop 8).drop len)

theorem split (n : Nat) (b : Bytes) (fit : n < 2^64) :
    little ((writeLE 8 n ++ b).take 8) = n ∧ (writeLE 8 n ++ b).drop 8 = b := by
  have width := written 8 n
  have read := load 8 n (by omega)
  have h : (writeLE 8 n ++ b).take (writeLE 8 n).length = writeLE 8 n := List.take_left
  have k : (writeLE 8 n ++ b).drop (writeLE 8 n).length = b := List.drop_left
  rw [width] at h k
  exact ⟨(congrArg little h).trans read,k⟩

theorem entries (xs : List Bytes) (fit : cost xs ≤ cap) :
    unpack xs.length (writes xs).flatten = xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    change size x + cost xs ≤ cap at fit
    have small : size x < 2^64 := by unfold cap at fit; omega
    let b := (writes xs).flatten
    change unpack (xs.length+1) (writeLE 8 (size x) ++ (wire x ++ b)) = x::xs
    have got := split (size x) (wire x ++ b) small
    rw [unpack]
    simp only [got.1,got.2]
    simp only [size,List.take_left,List.drop_left]
    exact congrArg (List.cons x) (ih (by omega))

def restore (bs : Bytes) : List Bytes :=
  let all := bs.drop domain.length
  unpack (little (all.take 8)) (all.drop 8)

theorem roundtrip (xs : List Bytes) (fit : cost xs ≤ cap) : restore (image xs) = xs := by
  have small : xs.length < 2^64 := by
    have := nonempty xs
    unfold cap at fit
    omega
  have got := split xs.length (writes xs).flatten small
  simp only [restore,image,chunks,List.flatten_cons,List.drop_left,got.1,got.2,entries xs fit]

theorem preimageUnique {xs ys : List Bytes} (left : cost xs ≤ cap) (right : cost ys ≤ cap)
    (same : image xs = image ys) : xs = ys := by
  simpa only [roundtrip xs left,roundtrip ys right] using congrArg restore same

#print axioms nonempty
#print axioms mapIf
#print axioms measured
#print axioms emitted
#print axioms twoPass
#print axioms immutable
#print axioms scratchBytes
#print axioms scratchExact
#print axioms transfer
#print axioms byteCount
#print axioms counterFits
#print axioms split
#print axioms entries
#print axioms roundtrip
#print axioms preimageUnique
end
end Fastpq.Security.DeployOrdered
