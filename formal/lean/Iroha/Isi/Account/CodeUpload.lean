import Iroha.Isi.Account.CodeBytes

/-! Per-account chunk staging. Repeated identical chunks and registration that raced with staging
use the existing byte image. Descriptor and chunk conflicts reject before that check. -/
namespace Iroha.Isi.Account.Code

def chunkBytes : Nat := 65536

def descriptorChecks (s : State) (d : Descriptor) : Checks :=
  let expected := (d.size - 1) / chunkBytes + 1
  [(d.size != 0, .malformed), (d.size ≤ portableMax, .policy), (d.size ≤ cap s, .policy),
   (expected ≤ 2^32-1, .arithmetic), (d.count == expected, .malformed),
   (d.size ≤ s.pointerMax, .arithmetic)]

def chunkChecks (s : State) (d : Descriptor) (i : Nat) (b : Bytes) : Checks :=
  let off := i*chunkBytes
  let len := min (d.size - off) chunkBytes
  [(i < d.count, .malformed), (off ≤ u64Max, .arithmetic), (off ≤ d.size, .malformed),
   (len ≤ s.pointerMax, .arithmetic), (b.length == len, .malformed)]

/-- All summands are nonnegative. Overflow of any cumulative count/sum implies overflow of
the final count/sum. Both arithmetic refusals precede the quota checks. -/
def quotaChecks (s : State) (a : AccountId) (k : Artifact) (d : Descriptor) : Checks :=
  let rows := s.descriptors a
  let fresh := !rows.contains k
  let count := rows.size + (if fresh then 1 else 0)
  let size := (rows.toList.map (fun row => row.2.size)).sum + (if fresh then d.size else 0)
  [(count ≤ s.pointerMax, .arithmetic), (size ≤ u64Max, .arithmetic),
   (count ≤ 4, .policy), (size ≤ cap s, .policy)]

def clearUpload (s : State) (a : AccountId) (k : Artifact) : State :=
  {s with descriptors := put s.descriptors a ((s.descriptors a).erase k)
          chunks := put s.chunks a (put (s.chunks a) k (fun _ => none))}

namespace Upload

def checks (a : AccountId) (k : Artifact) (d : Descriptor) (i : Nat) (b : Bytes)
    (w : World State) : Checks :=
  let s := w.fam
  [(w.ledger.account a, .notFound)] ++ descriptorChecks s d ++ chunkChecks s d i b ++
    [(((s.descriptors a).get? k).all (· == d), .policy),
     ((s.chunks a k i).all (· == b), .policy)] ++
    match s.code k with
    | some bytes =>
      let off := i*chunkBytes
      [(bytes.length == d.size, .policy), (off ≤ s.pointerMax, .arithmetic),
       (off + b.length ≤ s.pointerMax, .arithmetic),
       (off + b.length ≤ bytes.length && (bytes.drop off).take b.length == b, .policy)]
    | none => quotaChecks s a k d

def afterState (s : State) (a : AccountId) (k : Artifact) (d : Descriptor) (i : Nat)
    (b : Bytes) : State :=
  let hasDescriptor := (s.descriptors a).contains k
  let writeDescriptor := (s.code k).isNone && !hasDescriptor
  let writeChunk := ((s.code k).isNone || hasDescriptor) && (s.chunks a k i).isNone
  {s with
    descriptors := if writeDescriptor then put s.descriptors a ((s.descriptors a).insert k d)
                   else s.descriptors
    chunks := if writeChunk then put s.chunks a (put (s.chunks a) k (put (s.chunks a k) i (some b)))
              else s.chunks}

def exec (a : AccountId) (k : Artifact) (d : Descriptor) (i : Nat) (b : Bytes) : Prog State Unit :=
  checked (checks a k d i b) (afterState · a k d i b)

theorem ok_iff (a k d i b w t) : (exec a k d i b).run w = .ok ((),t) ↔
    (checks a k d i b w).all Prod.fst ∧ t = {w with fam := afterState w.fam a k d i b} :=
  checked_ok ..

theorem within (a k d i b) : (exec a k d i b).Within Effects.tables := checked_within _ _

theorem authority (a k d i b w t) (h : (exec a k d i b).run w = .ok ((),t)) :
    w.ledger.account a = true := by
  have hc := ((ok_iff ..).mp h).1
  unfold checks at hc
  simp only [List.cons_append, List.all_cons, Bool.and_eq_true] at hc
  exact hc.1

/-- Staging cannot overwrite any previously submitted chunk, even when code already exists. -/
theorem existing_chunk (a k d i b w t who key idx prior)
    (h : (exec a k d i b).run w = .ok ((),t)) (stored : w.fam.chunks who key idx = some prior) :
    t.fam.chunks who key idx = some prior := by
  obtain ⟨_,rfl⟩ := (ok_iff ..).mp h
  simp only [afterState]
  split
  · rename_i cond
    by_cases ha : who = a <;> by_cases hk : key = k <;> by_cases hi : idx = i <;>
      simp_all [put]
  · exact stored

isi "iroha.instruction.v1::smart_contract_code::UploadSmartContractCodeChunk" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::UploadSmartContractCodeChunk",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_contract_artifact_creation_authority(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn contract_code_cap_bytes(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_contract_upload_descriptor(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_contract_upload_chunk(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_contract_upload_quota("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [existing_chunk]

end Upload

namespace CancelUpload

def exec (a : AccountId) (k : Artifact) : Prog State Unit := modifyFam (clearUpload · a k)

theorem ok_iff (a k w t) : (exec a k).run w = .ok ((),t) ↔ t = {w with fam := clearUpload w.fam a k} :=
  modifyFam_ok_iff

theorem within (a k) : (exec a k).Within Effects.tables := Prog.Within.modifyFam rfl _

theorem cancel_permissionless (a k w) : ∃ t, (exec a k).run w = .ok ((),t) :=
  ⟨_,(ok_iff ..).mpr rfl⟩

theorem clears_only_own (a k w t) (h : (exec a k).run w = .ok ((),t)) :
    (∀ i, t.fam.chunks a k i = none) ∧
    (∀ other, other ≠ a → t.fam.chunks other = w.fam.chunks other ∧
      t.fam.descriptors other = w.fam.descriptors other) := by
  obtain rfl := (ok_iff ..).mp h
  simp +contextual [clearUpload, put]

isi "iroha.instruction.v1::smart_contract_code::CancelSmartContractCodeUpload" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::CancelSmartContractCodeUpload",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn clear_contract_code_upload("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [cancel_permissionless]
  invariant := [clears_only_own]

end CancelUpload
end Iroha.Isi.Account.Code
