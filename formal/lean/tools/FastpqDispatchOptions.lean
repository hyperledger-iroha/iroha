import FastpqDispatchCopy
import FastpqDispatchProviderWords

/-! Two separately emitted instantiations of Option predicates. The
selector asks only whether the entry index exists. Its value is never
loaded. The seal has three valid byte values, including Some(false). -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(crate) fn lifecycle_enabled(
namespace Fastpq.Security.DispatchOptions
open DispatchCopy (Bytes word)
open DispatchProviderWords (indexNonePC sealSomePC)

def Seal (m : Bytes) (p : Nat) (v : Option Bool) : Prop :=
  (m p).toNat = match v with | none => 2 | some false => 0 | some true => 1

def Index (m : Bytes) (p : Nat) (v : Option UInt64) : Prop :=
  word m p = if v.isSome then 1 else 0

/-- LDRB, UXTB, SUBS #2 and CSET NE, followed by SUBS #1 and CSET EQ. -/
def sealSome (m : Bytes) (p : Nat) : Option Bool := do
  guard (DispatchProviderWords.sealSome ==
    [0x39400008,0x53001d08,0x71000908,0x9a9f07e8,0xf1000508,0x1a9f17e0,0xd65f03c0])
  let w8 := (m p).toNat % 256
  let x8 := if w8 = 2 then 0 else 1
  return decide (x8 = 1)

/-- LDR, SUBS #1, CSET NE. A valid Option<u64> stores its
discriminant in the first word. -/
def indexNone (m : Bytes) (p : Nat) : Option Bool := do
  guard (DispatchProviderWords.indexNone == [0xf9400008,0xf1000508,0x1a9f07e0,0xd65f03c0])
  return decide (word m p ≠ 1)

theorem seal_ok {m p v} (h : Seal m p v) : sealSome m p = some v.isSome := by
  unfold Seal at h
  unfold sealSome
  rw [h]
  rcases v with _ | (_|_) <;> rfl

theorem index_ok {m p v} (h : Index m p v) : indexNone m p = some v.isNone := by
  unfold Index at h
  unfold indexNone
  rw [h]
  cases v <;> rfl

#print axioms seal_ok
#print axioms index_ok
end Fastpq.Security.DispatchOptions
