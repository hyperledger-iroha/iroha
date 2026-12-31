import FastpqDeployMach

/-! A successful command walk partitions the entire input. No framing
byte can be skipped or shared by neighboring commands, and each length
comes from that command's own little-endian length field. -/
namespace Fastpq.Security.DeployMach
set_option maxRecDepth 24000
set_option maxHeartbeats 1400000

def cmdSize (r : List UInt8) : Nat :=
  ((r.drop 4).take 4).foldr (fun x y => x.toNat + 256*y) 0

def Framed (b : List UInt8) (n : Nat) : Prop :=
  ∃ rows, scan n b = some rows ∧ rows.length = n ∧ rows.flatten = b ∧
    ∀ r ∈ rows, 8 ≤ r.length ∧ r.length % 8 = 0 ∧ r.length = cmdSize r

private theorem checked {p : Prop} [Decidable p] {u : Unit}
    (h : guard p = some u) : p := by
  by_cases yes : p
  · exact yes
  · simp [guard,yes] at h

theorem scan_exact {b : List UInt8} {n : Nat} {rows : List (List UInt8)}
    (h : scan n b = some rows) :
    rows.length = n ∧ rows.flatten = b ∧
      ∀ r ∈ rows, 8 ≤ r.length ∧ r.length % 8 = 0 ∧ r.length = cmdSize r := by
  induction n generalizing b rows with
  | zero =>
    obtain ⟨rfl,rfl⟩ : b = [] ∧ rows = [] := by simpa [scan] using h
    simp
  | succ n ih =>
    simp only [scan,List.splitAt_eq,bind,pure,Option.bind_eq_some_iff,Option.some.injEq] at h
    obtain ⟨_,a,_,size,tail,rest,rfl⟩ := h
    have positive : 8 ≤ cmdSize b ∧ cmdSize b % 8 = 0 := checked a
    have width : (b.take (cmdSize b)).length = cmdSize b := checked size
    obtain ⟨len,bytes,valid⟩ := ih rest
    change tail.flatten = b.drop (cmdSize b) at bytes
    change tail.length + 1 = n+1 ∧ b.take (cmdSize b) ++ tail.flatten = b ∧
      ∀ r ∈ b.take (cmdSize b) :: tail, 8 ≤ r.length ∧ r.length % 8 = 0 ∧ r.length = cmdSize r
    refine ⟨congrArg Nat.succ len,by rw [bytes,List.take_append_drop],?_⟩
    intro r mem
    rcases List.mem_cons.mp mem with rfl | hr
    · rw [width]
      refine ⟨positive.1,positive.2,?_⟩
      have eq : min 4 (cmdSize b - 4) = 4 := by omega
      unfold cmdSize at eq ⊢
      rw [List.drop_take,List.take_take,eq]
    · exact valid r hr

theorem framed : Framed (header.drop 32) image.count := by
  have ok : (scan image.count (header.drop 32)).isSome = true := rfl
  obtain ⟨rows,h⟩ := Option.isSome_iff_exists.mp ok
  exact ⟨rows,h,scan_exact h⟩

#print axioms scan_exact
#print axioms framed
end Fastpq.Security.DeployMach
