import FastpqDeployTapeLifetimes
import FastpqDeployTapeUnified

/-! The same digit allocation appears in the decoded value's header,
the direct serializer read and the charged owner's lifetime. Separate
heap and header inequalities are conclusions of this construction. -/

-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn bind_complete(digits: ChargedBuffer<NativeBigDigit>, scale: u32) -> ChargedQuantity {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct QuantityDestination {
namespace Fastpq.Security.DeployTapeOwner
open DeployTapeDigitPool (Requests count ptr)
open DeployTapeDigitGrant (Lease acquire)
open DeployTapeLifetimes (Heap Reachable Retained)
open DeployTapeStorage (Region Memory)
open DeployTapeOverlay (bytes initial)
open DeployTapeConcrete (layout)
open DeployTapeSlots (quantity)
open DeployTapeMagnitude (active amount body)
open DeployTapeDigits (pack)
open DeployTapeHeap (State regions)
open DeployArchiveRead (Full Media)
open DeployTapeUnified (Ready)
open DeployTapeNumeric (Prepared)
set_option maxRecDepth 16384
set_option maxHeartbeats 680000

variable {rs : List Region} {x : Requests} {h : Heap} {a : Nat}
  {s : State} {r : Full} {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media}

theorem ready (reach : Reachable h) (held : Retained (regions s r) x h)
    (read : DeployArchiveRead.recover c lim file = some r) : Ready (regions s r) x :=
  DeployTapeUnified.prepare (DeployTapeLifetimes.separate reach held)
    (DeployTapeLifetimes.live reach held) read

structure Bound (rs : List Region) (x : Requests) (h : Heap) (m : Memory)
    (a id : Nat) (w : Lease) : Prop where
  held : h id = some (.digit a (x a) (count rs a) w)
  issued : acquire (x a) (count rs a) = .ok w
  owner : w.owner = DeployReserve.route (x a).reserve
  exactSize : w.bytes = 8*count rs a
  bounded : w.bytes ≤ 64
  dangling : w.bytes = 0 → w.ptr = 8
  header : Prepared (bytes rs x m) a w.ptr (pack (quantity layout rs a))
    (quantity layout rs a).scale.val.toUInt32
  span : DeployTapeNumeric.span (bytes rs x m) a = (w.ptr,count rs a)
  address : ∀ i, i < count rs a → w.ptr+8*i+7 < 2^64 ∧ (w.ptr+8*i)%8 = 0
  decoded : amount (bytes rs x m) a = some (quantity layout rs a)
  canonical : body (bytes rs x m) a = some (EffectQuantity.body (quantity layout rs a))

theorem bound (reach : Reachable h) (held : Retained rs x h)
    (ok : Ready rs x) (m : Memory) (onA : active rs a = true) :
    ∃ id w, Bound rs x h m a id w := by
  obtain ⟨id,w,source,_,got⟩ := DeployTapeLifetimes.acquired reach held onA
  obtain ⟨_,point,size,owner⟩ := DeployTapeLifetimes.digitFrame got
  obtain ⟨small,_,zero⟩ := DeployTapeDigitGrant.finalSize (ok.valid a) got
  have header : Prepared (bytes rs x m) a w.ptr (pack (quantity layout rs a))
      (quantity layout rs a).scale.val.toUInt32 := by
    rw [point]
    exact DeployTapeMagnitude.placed (DeployTapeDigitPool.separate ok.ok ok.whole ok.live)
      (initial rs m) onA (DeployTapeBacking.baseFits _ _)
  obtain ⟨value,wire,_⟩ := DeployTapeUnified.loaded ok m onA
  exact ⟨id,w,source,got,owner,size,small,zero,header,DeployTapeNumeric.backing header,
    fun _ lt => DeployTapeNumeric.noWrap header lt,value,wire⟩

#print axioms ready
#print axioms bound
end Fastpq.Security.DeployTapeOwner
