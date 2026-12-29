import FastpqDispatchCapture

/-! The meter receives an ExecutionFeeInput pointer in X3. Follow the
pointer through the spill, reload and transaction read. The mutable
meter scratch word ends at byte 815, just before the transaction slot.
The projection retains the private slots across omitted intervals.
TODO: derive preservation by intervening calls and writes from the
loaded machine execution and prove Rust reference validity. -/

-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
namespace Fastpq.Security.DispatchFee
open DispatchCapture
open DispatchNative (Data)
set_option maxRecDepth 8192
set_option maxHeartbeats 700000

structure Saved (sp : Nat) (h r : Heap) (m : Data) : Prop where
  inputs : Spilled sp r m.slot
  fee : m.reg 3 = r 3
  context : m.reg 6 = r 6
  byte : m.slot 812 = h (r 6 + 128) % 256
  transaction : m.slot 816 = h (r 3)

theorem capture {sp : Nat} {h r a : Heap} {saved : Data}
    (save : exec sp h (meterOrigin ++ meterSpill) ⟨r,a⟩ = some saved) :
    ∃ m, exec sp h meterFee saved = some m ∧ Saved sp h r m := by
  have refs : saved.slot 792 = r 3 ∧ saved.slot 784 = r 6 := by
    let v := (exec sp h (meterOrigin ++ meterSpill) ⟨r,a⟩).getD ⟨r,a⟩
    have eq : saved = v := by simp [v,save]
    rw [eq]
    exact ⟨rfl,rfl⟩
  obtain ⟨m,ran,keep⟩ := spills sp h r a
  obtain rfl := Option.some.inj (ran.symm.trans save)
  let z := (exec sp h meterFee m).getD m
  refine ⟨z,rfl,⟨keep.origin,keep.executor,keep.state,keep.signer,keep.first,
    keep.count,keep.custody⟩,refs.1,refs.2,?_,?_⟩
  · change h (m.slot 784 + 128) % 256 % 2^32 = _
    rw [refs.2, Nat.mod_eq_of_lt (show h (r 6 + 128) % 256 < 2^32 by omega)]
  · change h (m.slot 792) = _
    rw [refs.1]

#print axioms capture

end Fastpq.Security.DispatchFee
