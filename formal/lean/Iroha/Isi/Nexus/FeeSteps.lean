import Iroha.Isi.Nexus.FeeDebit

/-! Every transition that can change a fee-sponsor table: the eleven instructions, the fee charge,
the block-start activation pass, and the rest of the node (`env`), which leaves the family's tables
alone and does not debit the custody balance. The last assumption is discussed in the findings. -/

namespace Iroha.Isi.Nexus.Fee

/-- `apply_block_start_world_transitions` for one program. -/
def blockStart (s : State) (p : ProgramId) : State :=
  match s.programs.get p with
  | none => s
  | some r =>
    match r.scheduled with
    | none => s
    | some (n, at_) =>
      if at_ ≤ s.height then
        match s.safeHeight p n s.height with
        | none => s
        | some h =>
          if s.height < h then s.setProgram p { r with scheduled := some (n, h) }
          else if (s.revisions.get (p, n)).isNone then s
          else s.setProgram p
            { r with
              active := some n
              staged := if r.staged = some n then none else r.staged
              scheduled := none
              lifecycle := .active }
      else s

/-- The node changes its context, and other instructions change the ledger. -/
structure Env (c : AccountId) (w w' : W) : Prop where
  custody : w'.fam.custody = w.fam.custody
  programs : w'.fam.programs = w.fam.programs
  revisions : w'.fam.revisions = w.fam.revisions
  vaults : w'.fam.vaults = w.fam.vaults
  enrollments : w'.fam.enrollments = w.fam.enrollments
  balance : ∀ d, w.ledger.amount (custodyKey c d) ≤ w'.ledger.amount (custodyKey c d)

inductive Step (K : Kernel) (C : Crypto) (c : AccountId) (w w' : W) : Prop
  | create (a r) (hne : r.id.sponsor ≠ c) (h : (Create.exec a r).run w = .ok ((), w'))
  | stage (a r) (h : (Stage.exec a r).run w = .ok ((), w'))
  | activate (a p n q) (h : (Activate.exec a p n q).run w = .ok ((), w'))
  | pause (a p) (h : (Pause.exec a p).run w = .ok ((), w'))
  | beginClose (a p) (h : (BeginClose.exec a p).run w = .ok ((), w'))
  | close (a p) (h : (Close.exec a p).run w = .ok ((), w'))
  | enroll (a p b) (h : (Enroll.exec a p b).run w = .ok ((), w'))
  | unenroll (a p b) (h : (Unenroll.exec a p b).run w = .ok ((), w'))
  | register (a m) (h : (Register.exec C a m).run w = .ok ((), w'))
  | fund (a p d q) (h : (Fund.exec K a p d q).run w = .ok ((), w'))
  | withdraw (a p d q) (h : (Withdraw.exec K a p d q).run w = .ok ((), w'))
  | charge (x el) (h : (Charge.exec K x el).run w = .ok ((), w'))
  | block (p) (h : w' = { w with fam := blockStart w.fam p })
  | env (h : Env c w w')

inductive Reachable (K : Kernel) (C : Crypto) (c : AccountId) (start : W) : W → Prop
  | start : Reachable K C c start start
  | step {w w'} : Reachable K C c start w → Step K C c w w' → Reachable K C c start w'

/-! ## Frames of the steps -/

/-- The tables custody solvency depends on. -/
structure Same (w w' : W) : Prop where
  custody : w'.fam.custody = w.fam.custody
  vaults : w'.fam.vaults = w.fam.vaults

theorem Register.frame {C a m w w'} (h : (Register.exec C a m).run w = .ok ((), w')) :
    Same w w' ∧ w'.fam.programs = w.fam.programs ∧ w'.fam.revisions = w.fam.revisions := by
  obtain ⟨p, v, e, b, _, hr⟩ := (Register.ok_iff ..).1 h
  unfold Register.Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact ⟨⟨rfl, rfl⟩, rfl, rfl⟩
  · obtain ⟨_, _, _, _, _, _, _, _, _, _, rfl⟩ := hr; exact ⟨⟨rfl, rfl⟩, rfl, rfl⟩

theorem Enroll.frame {a p b w w'} (h : (Enroll.exec a p b).run w = .ok ((), w')) :
    Same w w' ∧ w'.fam.programs = w.fam.programs ∧ w'.fam.revisions = w.fam.revisions := by
  obtain ⟨_, r, _, _, rfl⟩ := (Enroll.ok_iff ..).1 h
  unfold Enroll.after
  split <;> exact ⟨⟨rfl, rfl⟩, rfl, rfl⟩

theorem blockStart_frame (s : State) (p : ProgramId) : (blockStart s p).custody = s.custody ∧
    (blockStart s p).vaults = s.vaults ∧ (blockStart s p).revisions = s.revisions := by
  unfold blockStart
  repeat' split
  all_goals exact ⟨rfl, rfl, rfl⟩

/-- Settling a charge changes only the ledger and the asset family's tables. -/
theorem Charge.settle_ok {K x cust} {w w' : W} (h : (Charge.settle K x cust).run w = .ok ((), w')) :
    ∃ l t, w' = { w with ledger := l, fam := (w.fam.withAssets t) } ∧
      ((∀ d, K.Spares (custodyKey cust d)) → ∀ d, w.ledger.amount (custodyKey cust d) ≤
        l.amount (custodyKey cust d) + if d = x.asset then x.amount else 0) := by
  unfold Charge.settle at h
  split at h
  · obtain ⟨l, t, hp, rfl⟩ := pay_ok.1 h
    refine ⟨l, t, rfl, fun hs d => ?_⟩
    by_cases hd : d = x.asset
    · subst hd; simpa using hp.debit (hs _)
    · have hne : custodyKey cust x.asset ≠ custodyKey cust d :=
        fun e => hd (congrArg AssetKey.definition e).symm
      simpa [hd] using hp.other (hs d) hne
  · simp only [bind_ok_iff, view_ok_iff, expect_ok_iff, emitAll_ok, burn_ok_iff,
      modifyFam_ok_iff] at h
    obtain ⟨_, _, ⟨rfl, rfl⟩, r, _, ⟨hk, rfl⟩, _, _, ⟨l, hl, rfl⟩, _, _, ⟨l', hl', rfl⟩, rfl⟩ := h
    refine ⟨l', r.2, rfl, fun hs d => ?_⟩
    have h1 := replay_moves_ge (hs d _ _ _ _ _ _ _ hk) hl
    obtain ⟨hle, _, _, _, _, _, _, ham⟩ := Ledger.burn_ok hl'
    have e := ham (custodyKey cust d)
    dsimp only at hle e
    by_cases hd : d = x.asset
    · subst hd; rw [if_pos rfl] at e; rw [if_pos rfl]; omega
    · have hne : custodyKey cust d ≠ custodyKey cust x.asset :=
        fun e => hd (congrArg AssetKey.definition e)
      rw [if_neg hne] at e; rw [if_neg hd]; omega

end Iroha.Isi.Nexus.Fee
