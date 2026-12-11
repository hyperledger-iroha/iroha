import Iroha.Isi.Governance.Common

/-! The numeric movement boundary of the governance family (see `Common`). -/

namespace Iroha.Isi.Governance

/-- The typed purpose a movement authorization carries. -/
inductive Purpose where
  | governanceBond | governanceSlash | governanceRestitution | governanceUnlock
  | citizenshipBond (genesis : Bool) | citizenshipRelease
  | sccpLock | sccpRelease | sccpRecover
  | user
  deriving DecidableEq, Repr

/-- One maintenance charge settled while the movement is prepared or applied. -/
structure Charge where
  src : AssetKey
  dst : AssetKey
  q : Nat

/-- An admitted movement: resolved partitions, charges, and the asset family's next tables. -/
structure Plan (P : Type) where
  src : AssetKey
  dst : AssetKey
  charges : List Charge
  next : P

/-- The asset family's admission decision, abstract in its own tables `P`. -/
structure Kernel (P : Type) where
  prepare : P → Ledger → Authz → Purpose → (authority : AccountId) → (src dst : AssetKey) → Nat →
    Option (Plan P)

/-- Where a family state keeps the asset family's tables. -/
structure Slot (σ P : Type) where
  get : σ → P
  put : σ → P → σ

variable {σ P : Type}

def charges : List Charge → Prog σ Unit
  | [] => pure ()
  | c :: cs => do
    move c.src c.dst c.q
    charges cs

/-- `execute_numeric_asset_movement`: a nonzero exact movement of `q` units. -/
def transfer (K : Kernel P) (L : Slot σ P) (p : Purpose) (a : AccountId) (src dst : AssetKey)
    (q : Nat) : Prog σ Unit := do
  require (q != 0) .policy
  let w ← view
  let plan ← expect (K.prepare (L.get w.fam) w.ledger w.authz p a src dst q) .policy
  charges plan.charges
  move plan.src plan.dst q
  modifyFam (fun s => L.put s plan.next)

def chargeEvents (cs : List Charge) : List LedgerEvent := cs.map (fun c => .move c.src c.dst c.q)

theorem charges_ok (cs : List Charge) (w w' : World σ) (u : Unit) :
    (charges cs).run w = .ok (u, w') ↔
      ∃ l, replay (chargeEvents cs) w.ledger = .ok l ∧ w' = { w with ledger := l } := by
  induction cs generalizing w with
  | nil =>
    simp only [charges, chargeEvents, List.map_nil, replay, pure_ok_iff, true_and,
      Except.ok.injEq, exists_eq_left']
  | cons c cs ih =>
    simp only [charges, bind_ok_iff, move_ok_iff, chargeEvents, List.map_cons, replay,
      LedgerEvent.apply]
    constructor
    · rintro ⟨_, m, ⟨l, hl, rfl⟩, hr⟩
      obtain ⟨l', hl', rfl⟩ := (ih _).1 hr
      exact ⟨l', by rw [hl]; exact hl', rfl⟩
    · rintro ⟨l', hl', rfl⟩
      cases hc : w.ledger.move c.src c.dst c.q with
      | error e => rw [hc] at hl'; cases hl'
      | ok l => rw [hc] at hl'; exact ⟨(), _, ⟨l, rfl, rfl⟩, (ih _).2 ⟨l', hl', rfl⟩⟩

theorem charges_within {c : Effects} (hm : c.moves = true) (cs : List Charge) :
    (charges cs : Prog σ Unit).Within c := by
  induction cs with
  | nil => exact Prog.Within.pure _
  | cons x xs ih => exact Prog.Within.bind (Prog.Within.move _ _ _ hm) (fun _ => ih)

/-- The ledger and asset-table effect of one admitted movement. -/
def Paid (K : Kernel P) (z : Authz) (p : Purpose) (a : AccountId) (src dst : AssetKey) (q : Nat)
    (pol : P) (l : Ledger) (pol' : P) (l' : Ledger) : Prop :=
  q ≠ 0 ∧ ∃ plan m, K.prepare pol l z p a src dst q = some plan ∧
    replay (chargeEvents plan.charges) l = .ok m ∧ m.move plan.src plan.dst q = .ok l' ∧
    pol' = plan.next

theorem transfer_ok (K : Kernel P) (L : Slot σ P) (p : Purpose) (a : AccountId)
    (src dst : AssetKey) (q : Nat) (w w' : World σ) (u : Unit) :
    (transfer K L p a src dst q).run w = .ok (u, w') ↔
      ∃ pol' l', Paid K w.authz p a src dst q (L.get w.fam) w.ledger pol' l' ∧
        w' = ⟨l', w.authz, L.put w.fam pol'⟩ := by
  simp only [transfer, bind_ok_iff, require_ok_iff, view_ok_iff, expect_ok_iff, charges_ok,
    move_ok_iff, modifyFam_ok_iff, bne_iff_ne, ne_eq, Paid]
  constructor
  · rintro ⟨_, _, ⟨hq, rfl⟩, _, _, ⟨rfl, rfl⟩, plan, _, ⟨hp, rfl⟩, _, _, ⟨l, hl, rfl⟩, _, _,
      ⟨l', hm, rfl⟩, rfl⟩
    exact ⟨_, _, ⟨hq, plan, l, hp, hl, hm, rfl⟩, rfl⟩
  · rintro ⟨pol', l', ⟨hq, plan, m, hp, hl, hm, rfl⟩, rfl⟩
    exact ⟨(), _, ⟨hq, rfl⟩, w, _, ⟨rfl, rfl⟩, plan, _, ⟨hp, rfl⟩, (), _, ⟨m, hl, rfl⟩, (), _,
      ⟨l', hm, rfl⟩, rfl⟩

theorem transfer_within (c : Effects) (hf : c.fam = true) (hm : c.moves = true) (K : Kernel P)
    (L : Slot σ P) (p : Purpose) (a : AccountId) (src dst : AssetKey) (q : Nat) :
    (transfer K L p a src dst q).Within c := by
  unfold transfer
  effects [charges_within hm, Prog.Within.move _ _ _ hm, Prog.Within.modifyFam hf]

/-- Units a movement adds to `k`. -/
def credited (k src dst : AssetKey) (q : Nat) : Nat := if src ≠ dst ∧ k = dst then q else 0
/-- Units a movement takes from `k`. -/
def debited (k src dst : AssetKey) (q : Nat) : Nat := if src ≠ dst ∧ k = src then q else 0

/-- Environment assumption of the custody theorems: the asset family resolves every movement to
the requested partitions and settles no maintenance charge out of the custody balance `k`. -/
def Kernel.Keeps (K : Kernel P) (k : AssetKey) : Prop :=
  ∀ pol l z p a src dst q plan, K.prepare pol l z p a src dst q = some plan →
    plan.src = src ∧ plan.dst = dst ∧ ∀ c ∈ plan.charges, c.src ≠ k

theorem charges_keep {k : AssetKey} : ∀ {cs : List Charge} {l m : Ledger},
    (∀ c ∈ cs, c.src ≠ k) → replay (chargeEvents cs) l = .ok m → l.amount k ≤ m.amount k
  | [], l, m, _, h => by
    simp only [chargeEvents, List.map_nil, replay, Except.ok.injEq] at h
    rw [h]; exact Nat.le_refl _
  | c :: cs, l, m, hk, h => by
    obtain ⟨n, hn, hr⟩ := replay_cons_ok h
    have ht := charges_keep (fun c' hc' => hk c' (List.mem_cons_of_mem _ hc')) hr
    have hne := hk c List.mem_cons_self
    obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hn
    have hx := ham k
    have : l.amount k ≤ n.amount k := by
      rw [hx]; split
      · exact Nat.le_refl _
      · rw [if_neg (fun e => hne e.symm)]
        split
        · rename_i e; rw [← e]; exact Nat.le_add_right _ _
        · exact Nat.le_refl _
    omega

theorem charges_supply : ∀ {cs : List Charge} {l m : Ledger},
    replay (chargeEvents cs) l = .ok m → m.supply = l.supply := by
  intro cs l m h
  refine replay_conserves_supply h (fun e he => ?_)
  obtain ⟨c, _, rfl⟩ := List.mem_map.1 he
  rfl

/-- A movement only moves value. -/
theorem Paid.supply {K : Kernel P} {z p a src dst q pol l pol' l'}
    (h : Paid K z p a src dst q pol l pol' l') : l'.supply = l.supply := by
  obtain ⟨_, plan, m, _, hr, hm, _⟩ := h
  obtain ⟨_, _, _, _, _, hs, _⟩ := Ledger.move_ok hm
  rw [hs, charges_supply hr]

/-- Exact effect on a custody balance that no charge debits. -/
theorem Paid.custody {K : Kernel P} {z p a src dst q pol l pol' l' k}
    (hk : K.Keeps k) (h : Paid K z p a src dst q pol l pol' l') :
    l.amount k + credited k src dst q ≤ l'.amount k + debited k src dst q := by
  obtain ⟨_, plan, m, hp, hr, hm, _⟩ := h
  obtain ⟨rfl, rfl, hc⟩ := hk _ _ _ _ _ _ _ _ _ hp
  have h₁ := charges_keep hc hr
  obtain ⟨_, hle, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hm
  have h₂ := ham k
  unfold credited debited
  by_cases he : plan.src = plan.dst
  · simp only [he, if_true] at h₂
    simp only [he, ne_eq, not_true_eq_false, false_and, if_false]
    omega
  · simp only [he, if_false] at h₂
    by_cases hs : k = plan.src
    · have hd : ¬ plan.src = plan.dst := he
      subst hs
      simp only [if_true] at h₂
      simp only [ne_eq, hd, not_false_eq_true, true_and, if_true, if_false]
      omega
    · by_cases hd : k = plan.dst
      · subst hd
        simp only [hs, if_true, if_false] at h₂
        simp only [ne_eq, he, not_false_eq_true, true_and, hs, if_true, if_false]
        omega
      · simp only [hs, hd, if_false] at h₂
        simp only [hs, hd, and_false, if_false]
        omega

end Iroha.Isi.Governance
