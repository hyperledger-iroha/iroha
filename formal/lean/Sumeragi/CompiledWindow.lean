import Sumeragi.CompiledWindowProgram
import Sumeragi.CompiledApplied

/-! The sequential Vec iterator preserves list order and BTreeMap insertion
replaces the old value at its key. The MIR frame check confines the header
helper's mutable Core borrows to the recent-header queue. -/
namespace Sumeragi.CompiledWindow
open AppliedNotice

theorem insertAll_eq (w : Window) (xs : List (UInt64 × Slot)) :
    insertAll w xs = xs.foldl (fun (m : Window) kv i => if i = kv.1 then some kv.2 else m i) w := by
  induction xs generalizing w with
  | nil => rfl
  | cons kv tail ih => exact ih _

/-- No constraints on duplicate keys, applied/tip ordering or map contents
are needed. Saturating subtraction at a zero tip retains every height. -/
theorem run_eq (s : State) (a : UInt64) (h : Nat) (xs : List (UInt64 × Slot)) :
    run s a h xs = (⟨a, s.tip, install s.tip.height s.slots xs⟩, h) := by
  have bounded : s.tip.height.toNat - 1 < 2^64 :=
    Nat.lt_of_le_of_lt (Nat.sub_le ..) s.tip.height.toNat_lt_size
  have keep (i : UInt64) :
      i ≥ UInt64.ofNat (s.tip.height.toNat - 1) ↔ s.tip.height.toNat - 1 ≤ i.toNat := by
    change UInt64.ofNat _ ≤ i ↔ _
    rw [UInt64.le_iff_toNat_le, UInt64.toNat_ofNat', Nat.mod_eq_of_lt bounded]
  simp only [run,install,insertAll_eq,keep]

/-- At a repeated height the final insertion wins precisely when the retain
predicate keeps that height. This also covers both UInt64 endpoints. -/
theorem lastWrite (s : State) (a : UInt64) (h : Nat) (xs : List (UInt64 × Slot))
    (key : UInt64) (old new : Slot) :
    (run s a h (xs ++ [(key,old),(key,new)])).1.slots key =
      if s.tip.height.toNat - 1 ≤ key.toNat then some new else none := by
  rw [run_eq]
  simp [install,List.foldl_append]

def applyNotice (s : State) (hd : Headers) (valid : Config → Bool) (e : AppliedNotice.Event) :=
  (CompiledApplied.firstWrite hd valid s e).map fun (applied, xs) => run s applied e.header xs

/-- Join the compiled guard's watermark and exact validator result to the
compiled install loop. The returned header is the original event's header. -/
theorem consume_eq (s : State) (hd : Headers) (valid : Config → Bool) (e : AppliedNotice.Event) :
    applyNotice s hd valid e =
      (consume hd valid s e).map (fun xs => (publish s e (some xs), e.header)) := by
  rw [applyNotice, CompiledApplied.firstWrite_eq]
  cases consume hd valid s e <;> simp [run_eq,publish]

end Sumeragi.CompiledWindow
