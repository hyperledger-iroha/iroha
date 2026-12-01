import Iroha.Isi.Musubi.Index
import Iroha.Isi.Nexus.FeePaid

/-! Namespace bindings and permanent aliases. The alias price moves from the registrant to the
treasury through the shared movement kernel; the pin fee asset is a global-balance definition. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

/-! ## Namespace binding -/

/-- `ensure_admitted`. -/
def State.admitted (s : State) (d : Option Nat) (a : AccountId) : Bool :=
  match s.policy.mode, d with
  | .open_, _ => true
  | .closed, _ => false
  | .allowlisted, some d => s.policy.allow.contains d
  | .allowlisted, none => (s.accountSpaces a).any (fun ds => ds.any s.policy.allow.contains)

/-- `namespace_owner_and_generation`. -/
def State.nsAuthority (s : State) (b : Binding) : Option (AccountId × Nat) :=
  if s.aliasSpace b.ns.alias == some b.home then s.nsOwner ⟨b.ns.alias, b.scope⟩ else none

def Bind.fresh (s : State) (a : AccountId) (b : Binding) (expected : Nat) : Guards :=
  [(s.policy.revision == expected, .policy), (s.admitted (some b.home) a, .unauthorized),
   ((s.nsAuthority b).any (fun o => o.2 != 0 && b.generation == o.2), .policy),
   ((s.nsAuthority b).any (fun o => o.1 == a), .unauthorized)]

/-- `RegisterMusubiNamespaceBindingV1`: exact replay by the current owner is a no-op. -/
def Bind.exec (a : AccountId) (b : Binding) (expected : Nat) : Prog State Unit := do
  let w ← view
  require b.valid .malformed
  match w.fam.namespaces.get b.ns with
  | some e => checkAll [(e == b, .alreadyExists),
      ((w.fam.nsAuthority e).any (fun o => o.1 == a), .unauthorized)]
  | none => do
    checkAll (Bind.fresh w.fam a b expected)
    setFam { w.fam with namespaces := w.fam.namespaces.put b.ns b }

/-- Replay or first registration. -/
def Bind.Result (a : AccountId) (b : Binding) (expected : Nat) (w w' : W) : Prop :=
  match w.fam.namespaces.get b.ns with
  | some e => Guards.hold [(e == b, .alreadyExists),
      ((w.fam.nsAuthority e).any (fun o => o.1 == a), .unauthorized)] ∧ w' = w
  | none => (Bind.fresh w.fam a b expected).hold ∧
      w' = { w with fam := { w.fam with namespaces := w.fam.namespaces.put b.ns b } }

theorem Bind.ok_iff (a : AccountId) (b : Binding) (expected : Nat) (w w' : W) :
    (Bind.exec a b expected).run w = .ok ((), w') ↔ b.valid = true ∧ Bind.Result a b expected w w' := by
  unfold Bind.Result
  simp only [Bind.exec, bind_ok_iff, view_ok_iff, require_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hv, rfl⟩, h⟩
    refine ⟨hv, ?_⟩
    split at h
    · exact checkAll_ok.1 h
    · obtain ⟨_, _, hg, hs⟩ := bind_ok_iff.1 h
      obtain ⟨hg, rfl⟩ := checkAll_ok.1 hg
      exact ⟨hg, setFam_ok_iff.1 hs⟩
  · rintro ⟨hv, h⟩
    refine ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨hv, rfl⟩, ?_⟩
    split at h
    · exact checkAll_ok.2 h
    · exact bind_ok_iff.2 ⟨(), w, checkAll_ok.2 ⟨h.1, rfl⟩, setFam_ok_iff.2 h.2⟩

theorem Bind.within (a : AccountId) (b : Binding) (expected : Nat) :
    (Bind.exec a b expected).Within Effects.tables := by
  unfold Bind.exec; effects [checkAll_within]

/-- Only the current owner of the namespace binds it or replays the binding. -/
theorem Bind.authority {a b e} {w w' : W} (h : (Bind.exec a b e).run w = .ok ((), w')) :
    ∃ g, w.fam.nsAuthority b = some (a, g) := by
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  have key : ∀ c : Binding, (w.fam.nsAuthority c).any (fun o => o.1 == a) = true →
      ∃ g, w.fam.nsAuthority c = some (a, g) := by
    intro c hc
    cases ho : w.fam.nsAuthority c with
    | none => rw [ho] at hc; cases hc
    | some o =>
      rw [ho] at hc
      simp only [Option.any_some, beq_iff_eq] at hc
      exact ⟨o.2, by rw [← hc]⟩
  unfold Bind.Result at hr
  split at hr
  · have h0 := hr.1.nth 0 rfl
    have h1 := hr.1.nth 1 rfl
    simp only [beq_iff_eq] at h0
    rw [← h0]; exact key _ h1
  · exact key b (hr.1.nth 3 rfl)

/-- A namespace binding is never changed. -/
theorem Bind.immutable {a b e} {w w' : W} (h : (Bind.exec a b e).run w = .ok ((), w')) :
    ∀ n c, w.fam.namespaces.get n = some c → w'.fam.namespaces.get n = some c := by
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold Bind.Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact fun _ _ h => h
  · rename_i hn
    obtain ⟨_, rfl⟩ := hr
    intro n c hc
    have hne : b.ns ≠ n := fun x => by rw [x, hc] at hn; cases hn
    simp [hne, hc]

/-! ## Alias -/

/-- `package_has_active_release`. -/
def Idx.active (x : Idx) (p : PackageId) : Bool :=
  x.rows.any (fun e => e.1.package == p && e.2.selectable)

@[irreducible] def wholeXor : Nat := 10 ^ 28

def pay (K : Fee.Kernel) (a : AccountId) (s t : AssetKey) (q : Nat) : Prog State Unit := do
  let w ← view
  require (q != 0) .policy
  let r ← expect (K.step (.user a) w.ledger w.fam.assetTables s t q) .policy
  Fee.emitAll (Fee.moves r.1 ++ [.move s t q])
  modifyFam fun f => { f with assetTables := r.2 }

theorem pay_ok {K : Fee.Kernel} {a : AccountId} {s t : AssetKey} {q : Nat} {w w' : W} {u : Unit} :
    (pay K a s t q).run w = .ok (u, w') ↔ ∃ l n,
      Fee.Paid K (.user a) s t q w.ledger w.fam.assetTables l n ∧
      w' = { w with ledger := l, fam := { w.fam with assetTables := n } } := by
  simp only [pay, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, Fee.emitAll_ok,
    modifyFam_ok_iff, Fee.Paid, bne_iff_ne]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hq, rfl⟩, ⟨cs, n⟩, _, ⟨hs, rfl⟩, _, _, ⟨l, hr, rfl⟩, rfl⟩
    exact ⟨l, n, ⟨hq, cs, hs, hr⟩, rfl⟩
  · rintro ⟨l, n, ⟨hq, cs, hs, hr⟩, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hq, rfl⟩, (cs, n), _, ⟨hs, rfl⟩, (), _, ⟨l, hr, rfl⟩, rfl⟩

theorem pay_within (K : Fee.Kernel) (a : AccountId) (s t : AssetKey) (q : Nat) :
    (pay K a s t q).Within Effects.transfers := by
  refine Prog.Within.bind Prog.Within.view (fun w => Prog.Within.bind (Prog.Within.require _ _)
    (fun _ => Prog.Within.bind (Prog.Within.expect _ _) (fun r => Prog.Within.bind
      (Fee.emitAll_within (fun e he => ?_)) (fun _ => Prog.Within.modifyFam rfl _))))
  simp only [Fee.moves, List.mem_append, List.mem_map, List.mem_singleton] at he
  rcases he with ⟨_, _, rfl⟩ | rfl <;> rfl

structure AliasMsg where
  alias : Nat
  target : PackageId
  pricing : Nat

def AliasMsg.price (C : Crypto) (s : State) (m : AliasMsg) : Nat := s.policy.pricing.price (C.aliasLength m.alias)

def feeKey (s : State) (a : AccountId) : AssetKey := ⟨a, s.feeAsset, .global⟩

def RegisterAlias.fresh (s : State) (a : AccountId) (m : AliasMsg) : Guards :=
  [(s.admitted (some m.target.ds) a, .unauthorized), (s.policy.pricing.revision == m.pricing, .policy),
   (s.gov.owns m.target a, .unauthorized), (s.idx.active m.target, .policy),
   (s.policy.pricing.valid, .policy), (s.height != 0, .policy)]

def RegisterAlias.record (C : Crypto) (s : State) (a : AccountId) (m : AliasMsg) : Alias :=
  ⟨m.target, a, s.policy.pricing.revision, m.price C s, s.height, 1⟩

def RegisterAlias.after (C : Crypto) (s : State) (a : AccountId) (m : AliasMsg) (n idx : Nat) : State :=
  { s with
    assetTables := n
    aliases := s.aliases.put m.alias (record C s a m)
    history := s.history.put (m.alias, 1) ⟨m.alias, 1, m.target, s.height⟩
    idx := { s.idx with revision := idx } }

/-- The paying branch. The stored record is consistent with the pricing it was checked against. -/
def RegisterAlias.first (K : Fee.Kernel) (C : Crypto) (a : AccountId) (m : AliasMsg) : Prog State Unit := do
  let w ← view
  checkAll (RegisterAlias.fresh w.fam a m)
  let idx ← expect (addMax u64Max w.fam.idx.revision 1) .arithmetic
  pay K a (feeKey w.fam a) (feeKey w.fam w.fam.treasury) (m.price C w.fam * wholeXor)
  modifyFam fun s => RegisterAlias.after C s a m s.assetTables idx

def RegisterAlias.exec (K : Fee.Kernel) (C : Crypto) (a : AccountId) (m : AliasMsg) : Prog State Unit := do
  let w ← view
  require (C.aliasOk m.alias) .malformed
  match w.fam.aliases.get m.alias with
  | some r => checkAll [(r.target == m.target, .alreadyExists), (w.fam.gov.owns m.target a, .unauthorized)]
  | none => RegisterAlias.first K C a m

def RegisterAlias.Paid (K : Fee.Kernel) (C : Crypto) (a : AccountId) (m : AliasMsg) (w w' : W) : Prop :=
  (RegisterAlias.fresh w.fam a m).hold ∧ ∃ idx, addMax u64Max w.fam.idx.revision 1 = some idx ∧
  ∃ l n, Fee.Paid K (.user a) (feeKey w.fam a) (feeKey w.fam w.fam.treasury)
      (m.price C w.fam * wholeXor) w.ledger w.fam.assetTables l n ∧
    w' = { w with ledger := l, fam := RegisterAlias.after C w.fam a m n idx }

def RegisterAlias.Result (K : Fee.Kernel) (C : Crypto) (a : AccountId) (m : AliasMsg) (w w' : W) : Prop :=
  match w.fam.aliases.get m.alias with
  | some r => Guards.hold [(r.target == m.target, .alreadyExists),
      (w.fam.gov.owns m.target a, .unauthorized)] ∧ w' = w
  | none => RegisterAlias.Paid K C a m w w'

theorem RegisterAlias.first_ok {K C a m} {w w' : W} {u : Unit} :
    (RegisterAlias.first K C a m).run w = .ok (u, w') ↔ RegisterAlias.Paid K C a m w w' := by
  cases u
  unfold RegisterAlias.Paid
  isi_ok [RegisterAlias.first, checkAll_ok, pay_ok]
  constructor
  · rintro ⟨hg, idx, hi, _, ⟨l, n, hp, rfl⟩, rfl⟩
    exact ⟨hg, idx, hi, l, n, hp, rfl⟩
  · rintro ⟨hg, idx, hi, l, n, hp, rfl⟩
    exact ⟨hg, idx, hi, _, ⟨l, n, hp, rfl⟩, rfl⟩

theorem RegisterAlias.ok_iff (K : Fee.Kernel) (C : Crypto) (a : AccountId) (m : AliasMsg) (w w' : W) :
    (RegisterAlias.exec K C a m).run w = .ok ((), w') ↔
      C.aliasOk m.alias = true ∧ RegisterAlias.Result K C a m w w' := by
  unfold RegisterAlias.Result
  simp only [RegisterAlias.exec, bind_ok_iff, view_ok_iff, require_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hv, rfl⟩, h⟩
    refine ⟨hv, ?_⟩
    split at h
    · exact checkAll_ok.1 h
    · exact RegisterAlias.first_ok.1 h
  · rintro ⟨hv, h⟩
    refine ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨hv, rfl⟩, ?_⟩
    split at h
    · exact checkAll_ok.2 h
    · exact RegisterAlias.first_ok.2 h

theorem RegisterAlias.within (K : Fee.Kernel) (C : Crypto) (a : AccountId) (m : AliasMsg) :
    (RegisterAlias.exec K C a m).Within Effects.transfers := by
  unfold RegisterAlias.exec RegisterAlias.first
  effects [checkAll_within, pay_within]

/-- Only an owner of the target package registers or replays an alias. -/
theorem RegisterAlias.authority {K C a m} {w w' : W}
    (h : (RegisterAlias.exec K C a m).run w = .ok ((), w')) : w.fam.gov.owns m.target a = true := by
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold RegisterAlias.Result at hr
  split at hr
  · exact hr.1.nth 1 rfl
  · exact hr.1.nth 2 rfl

/-- Aliases are permanent. -/
theorem RegisterAlias.immutable {K C a m} {w w' : W}
    (h : (RegisterAlias.exec K C a m).run w = .ok ((), w')) :
    ∀ n r, w.fam.aliases.get n = some r → w'.fam.aliases.get n = some r := by
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold RegisterAlias.Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact fun _ _ h => h
  · rename_i hn
    obtain ⟨_, idx, _, l, n, _, rfl⟩ := hr
    intro k r hk
    have hne : m.alias ≠ k := fun x => by rw [x, hk] at hn; cases hn
    simp [after, hne, hk]

/-- Totals are unchanged; a new alias pays exactly its price, recorded in the alias. -/
theorem RegisterAlias.conserves {K C a m} {w w' : W}
    (h : (RegisterAlias.exec K C a m).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply ∧
    (w.fam.aliases.get m.alias = none → a ≠ w.fam.treasury →
      K.Spares (feeKey w.fam w.fam.treasury) → ∃ r, w'.fam.aliases.get m.alias = some r ∧
        r.paid = m.price C w.fam ∧ w.ledger.amount (feeKey w.fam w.fam.treasury) + r.paid * wholeXor ≤
          w'.ledger.amount (feeKey w.fam w.fam.treasury)) := by
  refine ⟨(within K C a m).supply_eq rfl rfl rfl h, fun hn hne hs => ?_⟩
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold RegisterAlias.Result at hr
  rw [hn] at hr
  obtain ⟨_, idx, _, l, n, hp, rfl⟩ := hr
  refine ⟨record C w.fam a m, by simp [after], rfl, ?_⟩
  exact hp.credit hs (fun e => hne (congrArg AssetKey.account e))

end Iroha.Isi.Musubi
