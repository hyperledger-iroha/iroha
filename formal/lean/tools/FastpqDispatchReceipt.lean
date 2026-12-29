import FastpqDispatchNetwork

/-! The Network candidate borrows a signed External input without the
prepared metadata. A receipt names the entire bare V1 envelope. The
signature and the execution identity use two different encodings.

This module models the four outer fields and the scratch buffer's used
prefix. A serializer refusal or a metered scope may force the streaming
path. TODO: refine the nested serializers, scratch storage and work
counters to the instructions in the loaded node. -/

-- Rust: crates/iroha_core/src/tx.rs::fn staged_receipt_envelope(
-- Rust: crates/iroha_core/src/tx.rs::fn verify_signature_for_check(
-- Rust: crates/iroha_crypto/src/hash.rs::pub fn try_new(
-- Rust: crates/norito/src/core/encoder.rs::pub(crate) fn try_scratch(
namespace Fastpq.Security.DispatchReceipt
open NoritoProof (Bytes digits)
open SourceAdmission (Hash)
open SignedWire (Envelope Valid)
open AuthenticatedExecution (Evidence)
open PaymentDigest (payment)
set_option maxRecDepth 8192
set_option maxHeartbeats 700000
noncomputable section

/-- Bodies of the signature tuple, payload, absent bundle and single
witness. Their length prefixes are produced by the encoder. -/
def fields (e : Envelope) : List Bytes :=
  [[136,1,64,0,0,0,0,0,0,0] ++ SignedWire.pairs e.signature,
   e.payload, [0], [0,0,0,0,4,0,0,0,0,40,32,0,0,0,0,0,0,0] ++ e.key]

def frame (b : Bytes) : Bytes := digits 10 b.length ++ b

def chunks (e : Envelope) := (fields e).flatMap (fun b => [digits 10 b.length,b])

theorem flatten (e : Envelope) : (chunks e).flatten = ((fields e).map frame).flatten := by
  unfold chunks
  generalize fields e = xs
  induction xs with
  | nil => rfl
  | cons b xs ih => simp only [List.flatMap_cons,List.flatten_append,ih,List.map_cons,
      List.flatten_cons,List.flatten_nil,List.append_nil,frame]

private theorem pairSize (b : Bytes) : (SignedWire.pairs b).length = 2*b.length := by
  induction b with
  | nil => rfl
  | cons b bs ih =>
    change (SignedWire.pairs bs).length + 2 = _
    simp [ih,Nat.mul_add]

theorem envelope {raw : Bytes} {e : Envelope} (wire : SignedWire.decode raw = some e) :
    (chunks e).flatten = raw.drop 1 := by
  obtain ⟨⟨sig,_,key⟩,rfl⟩ := SignedWire.decode_iff.mp wire
  have sa : ([136,1,64,0,0,0,0,0,0,0] ++ SignedWire.pairs e.signature : Bytes).length = 138 := by
    rw [List.length_append,pairSize,sig]; rfl
  have ka : ([0,0,0,0,4,0,0,0,0,40,32,0,0,0,0,0,0,0] ++ e.key : Bytes).length = 50 := by
    rw [List.length_append,key]; rfl
  simp only [flatten,fields,List.map_cons,List.map_nil,List.flatten_cons,List.flatten_nil,frame,
    sa,ka,List.append_nil,List.append_assoc]
  rfl

/-- Reserve one byte, write the body, then move the body to its final
start and fill in the compact prefix. Only the live prefix survives. -/
def backfill (capacity : Nat) (used body : Bytes) : Option Bytes := do
  let mark := used.length
  let reserved := used ++ [0]
  guard (reserved.length ≤ capacity)
  let written := reserved ++ body
  guard (written.length ≤ capacity)
  let width := digits 10 (written.length - (mark+1))
  guard (written.length + (width.length - 1) ≤ capacity)
  return written.take mark ++ width ++ written.drop (mark+1)

private theorem positive (n : Nat) : 0 < (digits 10 n).length := by
  rw [digits]
  split <;> simp

theorem field (capacity : Nat) (used body : Bytes) :
    backfill capacity used body =
      if (used ++ frame body).length ≤ capacity then some (used ++ frame body) else none := by
  have lo := positive body.length
  have saved : (used ++ [0] ++ body).take used.length = used := by
    rw [List.append_assoc,List.take_left]
  have tail : (used ++ [0] ++ body).drop (used.length+1) = body := by
    have h : used.length + 1 = (used ++ [0]).length := by simp
    rw [h,List.drop_left]
  have size : (used ++ [0] ++ body).length - (used.length+1) = body.length := by
    simp only [List.length_append,List.length_singleton,Nat.add_sub_cancel_left]
  have len : (used ++ [0] ++ body).length = used.length + 1 + body.length := by
    rw [List.length_append,List.length_append,List.length_singleton]
  have short : (used ++ [0]).length = used.length + 1 := by simp
  have total : (used ++ frame body).length =
      used.length + ((digits 10 body.length).length + body.length) := by
    rw [frame,List.length_append,List.length_append]
  simp only [backfill,size,saved,tail,guard,Option.bind_eq_bind,Option.pure_def]
  by_cases h : (used ++ frame body).length ≤ capacity
  · have h₁ : (used ++ [0]).length ≤ capacity := by omega
    have h₂ : (used ++ [0] ++ body).length ≤ capacity := by omega
    have h₃ : (used ++ [0] ++ body).length + ((digits 10 body.length).length - 1) ≤ capacity := by omega
    simp only [h,h₁,h₂,h₃,↓reduceIte,Option.bind_some]
    simp only [List.append_assoc,frame]
  · have full : ¬(used ++ [0] ++ body).length + ((digits 10 body.length).length - 1) ≤ capacity := by omega
    simp only [h,full,↓reduceIte]
    split <;> first | rfl | simp only [Option.bind_some]; split <;> rfl

def stage (capacity : Nat) (b : List Bytes) : Option Bytes :=
  b.foldlM (backfill capacity) []

theorem staged (capacity : Nat) (bs : List Bytes) (used : Bytes)
    (room : used.length ≤ capacity) :
    bs.foldlM (backfill capacity) used =
      if (used ++ (bs.map frame).flatten).length ≤ capacity then
        some (used ++ (bs.map frame).flatten) else none := by
  induction bs generalizing used with
  | nil => simp [room]
  | cons b bs ih =>
    simp only [List.foldlM_cons,field,List.map_cons,List.flatten_cons,Option.bind_eq_bind]
    split
    · rename_i fits
      rw [Option.bind_some,ih _ fits,List.append_assoc]
    · rename_i full
      have over : ¬(used ++ (frame b ++ (bs.map frame).flatten)).length ≤ capacity := by
        simp only [List.length_append] at full ⊢
        omega
      simp only [over,↓reduceIte,Option.bind_none]

theorem scratch {raw : Bytes} {e : Envelope} (wire : SignedWire.decode raw = some e)
    (capacity : Nat) :
    stage capacity (fields e) = if raw.length - 1 ≤ capacity then some (raw.drop 1) else none := by
  rw [stage,staged _ _ _ (Nat.zero_le _),← flatten,envelope wire]
  simp

/-- The ordinary path can still refuse. On a scratch miss the streaming
writer starts at the beginning of the first field with a fresh state. -/
inductive Refusal where
  | local
  | invalid
  deriving DecidableEq

structure Codec where
  unmetered : Bool
  scratchComplete : Bool
  stream : Except Refusal Unit

def key (raw : Bytes) := HashWriter.new payment (raw.drop 1)

def lookup (mode : Codec) (e : Envelope) : Except Refusal Hash :=
  match if mode.unmetered && mode.scratchComplete then stage 2048 (fields e) else none with
  | some out => .ok (HashWriter.new payment out)
  | none => HashWriter.newFromWriter payment (chunks e) mode.stream

def fits (mode : Codec) (raw : Bytes) :=
  mode.unmetered && mode.scratchComplete && decide (raw.length-1 ≤ 2048)

theorem lookup_eq {raw e} (wire : SignedWire.decode raw = some e) (mode : Codec) :
    lookup mode e = if fits mode raw then .ok (key raw) else
      mode.stream.map (fun _ => key raw) := by
  have stream : HashWriter.newFromWriter payment (chunks e) mode.stream =
      mode.stream.map (fun _ => key raw) := by
    cases mode.stream with
    | ok x =>
      cases x
      rw [HashWriter.writer_success,envelope wire]; rfl
    | error err => rfl
  rw [lookup,scratch wire]
  by_cases enabled : (mode.unmetered && mode.scratchComplete) = true
  · by_cases h : raw.length - 1 ≤ 2048 <;> simp [enabled,h,fits,key,stream]
  · simp [enabled,fits,stream]

#print axioms flatten
#print axioms envelope
#print axioms field
#print axioms staged
#print axioms scratch
#print axioms lookup_eq
end
end Fastpq.Security.DispatchReceipt
