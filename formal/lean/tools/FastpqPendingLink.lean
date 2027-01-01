import FastpqCarriedAdmission

/-! Extend the captured platform map with the length and overlap tests
and the forward vector copy. The two new ranges lie strictly between
the short-copy head and tail, and do not cover the intervening code. -/
namespace Fastpq.Security.PendingCopy.Link
open IteratorMapping (Process)
open PlatformLink (Block fetch put)
open ImportLoader (entry platform)
set_option maxRecDepth 20000
set_option maxHeartbeats 720000

def choose : List Nat := [
  0xcb000024,0xeb02009f,0x54000623,0xf140105f,0x54000303]

def data : List Nat := [
  0x91008063,0x927be863,0xac400c22,0xcb000065,0x8b050021,0xac400420,
  0x91008021,0xcb050042,0xad000c02,0xf1010042,0x540000e9,0xad000460,
  0x91008063,0xac400420,0x91008021,0xf1008042,0x54ffff68,0x8b020021,
  0xac400c22,0xad000460,0x8b020063,0xad010c62,0xd65f03c0]

structure Mapped (m : Process) (cache : Nat) : Prop where
  base : PlatformLink.Mapped m cache
  choose : Block m (entry cache .copy+0x18) Link.choose
  data : Block m (entry cache .copy+0x88) Link.data

variable {m n : Process} {cache s : Nat}

theorem chooseAt (h : Mapped m cache) {i w : Nat} (hit : choose[i]? = some w) :
    fetch m cache .copy (0x18+4*i) = some w := by
  rw [fetch,← Nat.add_assoc]
  exact DispatchMemcmpLink.fetched h.choose hit
    ((by decide : ∀ x ∈ choose, x < 2^32) w (List.mem_of_getElem? hit))

theorem dataAt (h : Mapped m cache) {i w : Nat} (hit : data[i]? = some w) :
    fetch m cache .copy (0x88+4*i) = some w := by
  rw [fetch,← Nat.add_assoc]
  exact DispatchMemcmpLink.fetched h.data hit
    ((by decide : ∀ x ∈ data, x < 2^32) w (List.mem_of_getElem? hit))

def install (prior : Process) (cache : Nat) : Process :=
  PlatformLink.install
    (put (put prior (entry cache .copy+0x18) choose) (entry cache .copy+0x88) data) cache

/-- Outside the two additions even the cell metadata agrees with the short-copy map. -/
theorem gap (prior : Process) (cache p : Nat)
    (first : p < entry cache .copy+0x18 ∨ entry cache .copy+0x2c ≤ p)
    (second : p < entry cache .copy+0x88 ∨ entry cache .copy+0xe4 ≤ p) :
    install prior cache p = PlatformLink.install prior cache p := by
  simp only [install,PlatformLink.install,put,show choose.length = 5 from rfl,
    show data.length = 23 from rfl,
    show ¬(entry cache .copy+0x18 ≤ p ∧ p < entry cache .copy+0x18+4*5) by omega,
    show ¬(entry cache .copy+0x88 ≤ p ∧ p < entry cache .copy+0x88+4*23) by omega,↓reduceIte]

theorem outside (prior : Process) (cache p : Nat)
    (away : p < platform cache ∨ platform cache+0x9554 ≤ p) :
    install prior cache p = prior p := by
  rw [gap prior cache p (by simp only [entry]; omega) (by simp only [entry]; omega)]
  exact PlatformLink.outside prior cache p away

private theorem middle (prior : Process) (cache p : Nat)
    (lo : entry cache .copy+0x18 ≤ p) (hi : p < entry cache .copy+0x1a4) :
    PlatformLink.install prior cache p = prior p := by
  apply PlatformLink.gap <;> simp only [entry] at * <;> omega

theorem mapped (prior : Process) (loc : DeployService.Locations s cache) :
    Mapped (install prior cache) cache := by
  have cap : s+0x118d08000 ≤ 2^64 := loc.fit
  have v : ImportLoader.Valid s cache := by
    refine ⟨⟨loc.page,?_⟩,?_,loc.pages,loc.room⟩
    · unfold ScalarLink.base ScalarLink.span; omega
    · unfold ContextStubs.dataBase; omega
  have b : PlatformLink.Mapped (install prior cache) cache := PlatformLink.mapped _ v
  have align := b.cHead.align
  have lim := b.cTail.limit
  have first : choose.length = 5 := rfl
  have second : data.length = 23 := rfl
  refine ⟨b,⟨by omega,by omega,?_⟩,⟨by omega,by omega,?_⟩⟩
  · intro j hj
    rw [install,middle _ _ _ (by omega) (by omega)]
    simp only [put,show ¬(entry cache .copy+0x88 ≤ entry cache .copy+0x18+j ∧
      entry cache .copy+0x18+j < entry cache .copy+0x88+4*data.length) by omega,
      Nat.le_add_right, Nat.add_lt_add_iff_left, hj, and_self, ↓reduceIte, Nat.add_sub_cancel_left]
  · intro j hj
    rw [install,middle _ _ _ (by omega) (by omega)]
    simp only [put, Nat.le_add_right, Nat.add_lt_add_iff_left, hj, and_self, ↓reduceIte,
      Nat.add_sub_cancel_left]

theorem retained (h : Mapped m cache)
    (same : ∀ p c, platform cache ≤ p → p < platform cache+0x9554 →
      m p = some c → IteratorMapping.writable c.perm = false → n p = m p) :
    Mapped n cache := by
  have keep (base : Nat) (ws : List Nat) (b : Block m base ws)
      (lo : platform cache ≤ base) (hi : base+4*ws.length ≤ platform cache+0x9554) :
      Block n base ws := by
    refine ⟨b.align,b.limit,?_⟩
    intro j hj
    rw [same _ _ (by omega) (by omega) (b.cells j hj)
      (by simp [PlatformLink.cell,IteratorMapping.writable]),b.cells j hj]
  refine ⟨PlatformLink.retained h.base same,keep _ _ h.choose ?_ ?_,keep _ _ h.data ?_ ?_⟩ <;>
    simp only [entry,show choose.length = 5 from rfl,show data.length = 23 from rfl] <;> omega

#print axioms chooseAt
#print axioms dataAt
#print axioms gap
#print axioms outside
#print axioms mapped
#print axioms retained
end Fastpq.Security.PendingCopy.Link
