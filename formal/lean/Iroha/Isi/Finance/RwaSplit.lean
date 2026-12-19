import Iroha.Isi.Finance.RwaTypes

/-! Lot-side transfer after the receiving-account admission has succeeded. Ordinary transfer
looks up its explicit source account before admission, then validates the authority against the
post-admission roles. Forced transfer checks positivity before admission. -/
namespace Iroha.Isi.Finance.Rwa.Split

inductive Mode where
  | ordinary (source : AccountId)
  | forced

def Mode.purpose : Mode → Purpose | .ordinary _ => .transfer | .forced => .forceTransfer

structure Args where
  id : Id
  dest : AccountId
  quantity : Quantity

def whole (r : Lot) (x : Args) : Bool := x.quantity.val == r.quantity && r.held == 0

def guards (m : Mode) (a : AccountId) (s : Tables) (z : Authz) (x : Args) (r : Lot) : Guards :=
  (match m with
  | .ordinary src => [(authorized z a r,.unauthorized),(r.spec.admits x.quantity,.spec),
      (r.owner == src,.policy),(thawed z a r,.policy)]
  | .forced => [(r.controls.forceTransfer,.policy),(controller z a r,.unauthorized),
      (r.spec.admits x.quantity,.spec)]) ++ availability r x.quantity ++
    (if whole r x then [] else [(subOK r.quantity x.quantity,.arithmetic)] ++
      generatedGuards s x.id.domain m.purpose)

def child (r : Lot) (x : Args) : Lot :=
  {r with quantity := x.quantity, owner := x.dest, frozen := false, held := 0,
          parents := [⟨x.id,x.quantity⟩]}

def remainder (r : Lot) (x : Args) : Lot := {r with quantity := r.quantity - x.quantity.val}

def afterState (s : Tables) (m : Mode) (r : Lot) (x : Args) : Tables :=
  if whole r x then s.changeOwner x.id r x.dest else
    (s.next.write x.id (remainder r x)).insertFresh (s.generated x.id.domain m.purpose) (child r x)

def exec (m : Mode) (a : AccountId) (x : Args) : Prog Tables Unit := do
  let w ← view
  if let .ordinary _ := m then require (0 < x.quantity.val) .policy
  let r ← expect (w.fam.rows x.id) .notFound
  checks (guards m a w.fam w.authz x r)
  setFam (afterState w.fam m r x)

def positiveAfterReceive (m : Mode) (x : Args) : Prop :=
  match m with | .ordinary _ => 0 < x.quantity.val | .forced => True

def Success (m : Mode) (a : AccountId) (x : Args) (w w' : World Tables) : Prop :=
  positiveAfterReceive m x ∧ ∃ r, w.fam.rows x.id = some r ∧ Passed (guards m a w.fam w.authz x r) ∧
    w' = {w with fam := afterState w.fam m r x}

theorem ok (m a x w w') : (exec m a x).run w = .ok ((),w') ↔ Success m a x w w' := by
  cases m <;> isi_ok [exec, Success, positiveAfterReceive, checks_ok]

theorem effect (m a x) : (exec m a x).Within Effects.tables := by
  cases m <;> unfold exec <;> effects [checks_within]

def Authority (m : Mode) (a : AccountId) (z : Authz) (r : Lot) : Prop :=
  match m with
  | .ordinary src => authorized z a r = true ∧ r.owner = src ∧ thawed z a r = true
  | .forced => r.controls.forceTransfer = true ∧ controller z a r = true

theorem authority {m a x w w'} (h : (exec m a x).run w = .ok ((),w')) :
    ∃ r, w.fam.rows x.id = some r ∧ Authority m a w.authz r := by
  obtain ⟨_,r,he,hg,_⟩ := (ok ..).1 h
  refine ⟨r,he,?_⟩
  cases m with
  | ordinary src =>
    exact ⟨hg (authorized w.authz a r, .unauthorized) (by simp [guards]),
      eq_of_beq (hg (r.owner == src, .policy) (by simp [guards])),
      hg (thawed w.authz a r, .policy) (by simp [guards])⟩
  | forced => exact ⟨hg (r.controls.forceTransfer,.policy) (by simp [guards]),
                       hg (controller w.authz a r,.unauthorized) (by simp [guards])⟩

theorem available {m a s z x r} (hg : Passed (guards m a s z x r)) :
    r.held ≤ r.quantity ∧ x.quantity.val ≤ r.quantity - r.held := by
  have hsub := hg (subOK r.quantity r.held,.arithmetic) (by simp [guards,availability])
  simp only [subOK,Bool.and_eq_true,decide_eq_true_eq] at hsub
  exact ⟨hsub.1, of_decide_eq_true (hg (decide (x.quantity.val ≤ r.quantity-r.held),.policy)
    (by simp [guards,availability]))⟩

theorem covered {m a x w w'} (h : (exec m a x).run w = .ok ((),w')) (hc : HeldCovered w.fam) :
    HeldCovered w'.fam := by
  obtain ⟨_,r,hr,hg,rfl⟩ := (ok ..).1 h
  unfold afterState
  split
  · exact hc.changeOwner _ r hr _
  · obtain ⟨h₁,h₂⟩ := available hg
    apply HeldCovered.insertFresh _ _ _ (Nat.zero_le _)
    apply hc.next.write
    change r.held ≤ r.quantity - x.quantity.val
    omega

/-- The whole lot changes hands in place, or the exact split debits the parent and credits
a previously unused child. A controller also has to leave held units behind. -/
def Accounting (s t : Tables) (m : Mode) (x : Args) : Prop :=
  ∃ r, s.rows x.id = some r ∧ r.held ≤ r.quantity ∧ x.quantity.val ≤ r.quantity - r.held ∧
  (if whole r x then t.rows x.id = some {r with owner := x.dest} else
    let id := s.generated x.id.domain m.purpose
    s.rows id = none ∧ t.rows id = some (child r x) ∧ t.rows x.id = some (remainder r x) ∧
      (remainder r x).quantity + (child r x).quantity = r.quantity ∧ (remainder r x).held = r.held)

theorem conservation {m a x w w'} (h : (exec m a x).run w = .ok ((),w')) :
    Accounting w.fam w'.fam m x := by
  obtain ⟨_,r,hr,hg,rfl⟩ := (ok ..).1 h
  obtain ⟨ha,hb⟩ := available hg
  refine ⟨r,hr,ha,hb,?_⟩
  by_cases hw : whole r x = true
  · simp [hw,afterState,Tables.changeOwner,Tables.write,put]
  · simp only [hw]
    have hf : w.fam.rows (w.fam.generated x.id.domain m.purpose) = none := by
      have hh := hg (((w.fam.rows (w.fam.generated x.id.domain m.purpose)).isNone),.alreadyExists)
        (by simp [guards,hw,generatedGuards])
      simpa using hh
    have hd : x.id ≠ w.fam.generated x.id.domain m.purpose := fun e => by rw [← e,hr] at hf; cases hf
    exact ⟨hf,by simp [afterState,hw,Tables.insertFresh,Tables.write,put],
      by simp [afterState,hw,Tables.insertFresh,Tables.write,put,hd],
      Nat.sub_add_cancel (by omega),rfl⟩

end Iroha.Isi.Finance.Rwa.Split
