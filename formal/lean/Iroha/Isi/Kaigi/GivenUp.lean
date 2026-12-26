import Iroha.Isi.Witness.KaigiBase

/-! An account ID that a rekey gave up and that is registered again. Registration by instruction refuses
such an ID, but the frozen baseline creates an account for whoever receives an asset. The baseline
resolution then finds two registered IDs in one lineage and refuses. `iroha.kaigi.sessions.v1` closes
the path: see `Admission.prepare` for the receipt and `Rekey.Preflight.scan` for a later rekey. -/

namespace Iroha.Isi.Kaigi.GivenUp
open Iroha.Isi.Witness.Kaigi

/-- `account` belongs to a lineage in which an ID other than the last one is registered. -/
structure CameBack (g : Lineage) (l : Ledger) (account former : AccountId) : Prop where
  member : former ∈ g.component account
  registered : l.account former = true
  superseded : former ≠ g.terminal account

theorem persisted_refuses {g : Lineage} {l : Ledger} {a x : AccountId} (h : CameBack g l a x) :
    persisted g l a = none := by
  have hx : x ∈ (g.component a).eraseDups.filter fun y => l.account y := by
    simp [List.mem_filter, h.member, h.registered]
  dsimp only [persisted]
  split
  · rename_i he
    rw [List.isEmpty_iff.1 he] at hx
    cases hx
  · split
    · rename_i he
      rw [he] at hx
      exact absurd (List.mem_singleton.1 hx) h.superseded
    · rfl

theorem active_refuses {g : Lineage} {l : Ledger} {a x : AccountId} (h : CameBack g l a x) :
    active g l a = none := by
  unfold active
  rw [persisted_refuses h]
  cases g.live a <;> rfl

theorem shares_refuses {g : Lineage} {l : Ledger} {a b x : AccountId} (h : CameBack g l b x) :
    shares g l a b = none := by
  unfold shares
  rw [active_refuses h]
  cases active g l a <;> rfl

/-- While a former ID of the host is registered, no ID of the host's lineage can change the call, end
it, record its usage, set its route or report on a relay. -/
theorem lineage_locked_out {ctx : Ctx} {id : CallId} {who former : AccountId} {body : Body}
    {w w' : World State} {r : Record} (hr : stored ctx w.fam id = some r)
    (own : r.host ∈ w.fam.lineage.component who)
    (h : CameBack w.fam.lineage w.ledger r.host former) :
    (edit ctx id who false body).run w ≠ .ok ((), w') := by
  intro ok
  obtain ⟨s, a, e, k⟩ := edit_ok.1 ok
  have hs : s = r := Option.some.inj (k.record.symm.trans hr)
  subst hs
  have hc : (w.fam.lineage.component who).contains s.host = true := List.contains_iff_mem.2 own
  have back : CameBack (w.fam.lineage.seeded who) w.ledger s.host former :=
    ⟨by simp only [Lineage.seeded, hc, if_true]; exact h.member, h.registered,
      by simp only [Lineage.seeded, hc, if_true]; exact h.superseded⟩
  have ha := k.assoc
  simp [association, shares_refuses back] at ha

/-- The host cannot invite anybody either: `sharesFresh` decides that. -/
theorem host_check_refuses {g : Lineage} {l : Ledger} {who host former : AccountId}
    (h : CameBack g l host former) : sharesFresh g l who host = none := by
  unfold sharesFresh
  rw [shares_refuses h]
  split <;> rfl

/-- After a second successor of one ID the history cannot be followed, and every handler refuses each
account of the lineage. -/
theorem ambiguous_refuses {ctx : Ctx} {id : CallId} {who : AccountId} {open_ : Bool} {body : Body}
    {w w' : World State} (h : w.fam.lineage.graphOk [who] = false) :
    (edit ctx id who open_ body).run w ≠ .ok ((), w') := by
  intro ok
  obtain ⟨_, _, _, k⟩ := edit_ok.1 ok
  rw [k.graph] at h
  cases h

/-! ## Example: the host replaced its key, and somebody sent one unit to the former ID -/

def successor : AccountId := ⟨3⟩

/-- `host` was rekeyed to `successor`. `back` says that the former ID is registered again, and `alias_`
that the lease of the alias in the rekey record is active: the live resolution then finds two targets
for the former ID and fails. -/
def moved (back alias_ : Bool) : Lineage :=
  { lineage with
    component := fun a => if a = host ∨ a = successor then [host, successor] else [a]
    terminal := fun a => if a = host then successor else a
    live := fun a =>
      if a = host then if alias_ then if back then none else some (some successor)
        else some (if back then some host else none)
      else some (some a) }

def world (back alias_ : Bool) : World State :=
  { base with
    ledger := { kledger with account := fun a => if a = host then back else kledger.account a }
    fam := { kstate with lineage := moved back alias_ } }

def ends (back alias_ : Bool) (now : Nat) (who : AccountId) : Bool :=
  (endCall { ctx with now := now } who ⟨callId, none, noArtifacts⟩).succeeds (world back alias_)

/-- The present host can end its call until somebody registers the former ID by a receipt. From then on
neither ID of the host can, not even after the deadline. While the alias lease is active nobody can.
After it an account outside the lineage can finalize the expired call. -/
theorem former_id_counterexample :
    ends false true 100 successor = true ∧
      (∀ alias_ who, who = host ∨ who = successor →
        ends true alias_ 100 who = false ∧ ends true alias_ (callExpiry callRec) who = false) ∧
      ends true true (callExpiry callRec) guest = false ∧
      ends true false (callExpiry callRec) guest = true := by
  refine ⟨by decide +kernel, ?_, by decide +kernel, by decide +kernel⟩
  rintro (_ | _) who (rfl | rfl) <;> decide +kernel

end Iroha.Isi.Kaigi.GivenUp
