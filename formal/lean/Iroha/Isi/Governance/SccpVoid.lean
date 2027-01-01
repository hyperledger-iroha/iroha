import Iroha.Isi.Governance.SccpOutbound

/-! `SubmitSccpOutboundVoidV1`: a proven destination void refunds each recorded message once. -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

namespace Void

structure Limits where
  /-- `max_void_frozen_range(network)`; an expired void names one nonce. -/
  frozenRange : Nat → Nat
  /-- `inline_refund_budget`. -/
  budget : Nat
  /-- `releases_inline`: not a multisig account. -/
  inline : AccountId → Bool

def nonces (first count : Nat) : List Nat :=
  ((List.range count).map (first + ·)).filter (fun k => decide (k < min (first + count) u64Max))

/-- The record is voided with a pending refund before its refund attempt. The refund of an
attested network is enrolled like a claim: a false void would return a minted transfer. -/
def mark (i : Nat) (o : OutRec) (s : State P) : State P :=
  let k := (o.network, o.revision)
  let t := setOut s i o (.voided (some .refundDeferred))
  { t with refunds := put t.refunds k (t.refunds k + o.amount)
           pendingOut := put t.pendingOut k (t.pendingOut k + 1)
           unlock := if attested o.network then put s.unlock i (some (unlockAt s o.network)) else s.unlock }

def markChecks (i : Nat) (o : OutRec) (s : State P) : List (Bool × Err) :=
  [(decide (s.refunds (o.network, o.revision) + o.amount ≤ u128Max), .arithmetic),
   (decide (s.pendingOut (o.network, o.revision) + 1 ≤ u64Max), .arithmetic),
   (!attested o.network || decide (unlockAt s o.network ≤ u64Max), .arithmetic),
   (!attested o.network || (s.unlock i).isNone, .alreadyExists)]

/-- The range loop of `apply_void`; returns whether a record was voided. -/
def loop (e : Env P) (c : Limits) (n r : Nat) (msg : Option Nat) : List Nat → Nat → Prog (State P) Bool
  | [], _ => pure false
  | k :: ks, b => do
    let w ← view
    match w.fam.byNonce (n, r, k) with
    | none => loop e c n r msg ks b
    | some i => do
      let o ← expect (w.fam.outbound i) .notFound
      if o.status ≠ .recorded then loop e c n r msg ks b else do
        require (msg.all (· == i)) .policy
        checkAll (markChecks i o w.fam)
        modifyFam (mark i o)
        let x ← refund e i (decide (0 < b) && c.inline o.sender)
        let _ ← loop e c n r msg ks (if x.1 then b - 1 else b)
        pure true

/-- `apply_frozen_void`: the destination froze, so an open revision only drains from now on.
Anyone can prove a frozen void, so a revision that Parliament paused stays paused. -/
def freeze (n r : Nat) (s : State P) : State P :=
  let current := ((s.client n).progressRevision s.height).getD 0
  let t := { s with frozenAt := put s.frozenAt (n, r) (max (s.frozenAt (n, r)) current) }
  setRev t n r fun x => { x with
    destinationFrozen := true, activation := if x.activation == .bidirectional then .inboundOnly else x.activation }

def freezes (s : State P) (n r : Nat) : Bool :=
  decide (s.frozenAt (n, r) < ((s.client n).progressRevision s.height).getD 0) ||
  (rev s n r).any fun x => !(x.destinationFrozen && x.activation != .bidirectional)

/-- The transaction can still drain a frozen route when the next verifier is
pending. Only the authenticated revision can raise its evidence marker. -/
theorem freeze_stamp (s : State P) (n r : Nat) :
    (freeze n r s).frozenAt (n, r) =
    max (s.frozenAt (n, r)) (((s.client n).progressRevision s.height).getD 0) := by
  have unchanged (t : State P) (f : Rev → Rev) :
      (setRev t n r f).frozenAt = t.frozenAt := by
    unfold setRev; split; · rfl
    · split <;> rfl
  simp only [freeze, unchanged, put_same]

/-- A void event of this deployment over an admitted range (`check_void_range`). -/
def eventOk (c : Limits) (n deployment : Nat) : Option Event → Bool
  | some (.void d frozen _ count _) => d == deployment && count != 0 &&
      (if frozen then decide (count ≤ c.frozenRange n) else count == 1)
  | _ => false

def checks (c : Limits) (n r proof : Nat) (w : World (State P)) : List (Bool × Err) :=
  let s := w.fam
  let x := rev s n r
  [(s.params.isSome, .notFound), (x.any (fun x => x.activation != .staged), .policy),
   (admitsProof s n r proof, .policy),
   (eventOk c n ((x.map Rev.deployment).getD 0) (s.event n proof), .verification)]

def body (e : Env P) (c : Limits) (n r proof : Nat) : Prog (State P) Unit := do
  let w ← view
  checkAll (checks c n r proof w)
  modifyFam (learn n proof)
  match w.fam.event n proof with
  | some (.void _ frozen first count msg) => do
    let b ← loop e c n r msg (nonces first count) c.budget
    let m ← view
    let f := frozen && freezes m.fam n r
    require (b || f) .policy
    if f then modifyFam (freeze n r) else pure ()
  | _ => fail .verification

def exec (e : Env P) (c : Limits) (n r proof : Nat) : Prog (State P) Unit := guarded e (body e c n r proof)

/-- What the loop did, nonce by nonce. -/
inductive Voided (e : Env P) (c : Limits) (n r : Nat) (msg : Option Nat) :
    List Nat → Nat → World (State P) → World (State P) → Bool → Prop
  | done : Voided e c n r msg [] b w w false
  | unknown : w.fam.byNonce (n, r, k) = none → Voided e c n r msg ks b w w' x →
      Voided e c n r msg (k :: ks) b w w' x
  | skip : w.fam.byNonce (n, r, k) = some i → w.fam.outbound i = some o → o.status ≠ .recorded →
      Voided e c n r msg ks b w w' x → Voided e c n r msg (k :: ks) b w w' x
  | void : w.fam.byNonce (n, r, k) = some i → w.fam.outbound i = some o → o.status = .recorded →
      msg.all (· == i) = true → (∀ g ∈ markChecks i o w.fam, g.1 = true) →
      Refunded e i (decide (0 < b) && c.inline o.sender) { w with fam := mark i o w.fam } m y →
      Voided e c n r msg ks (if y.1 then b - 1 else b) m w' x →
      Voided e c n r msg (k :: ks) b w w' true

theorem loop_ok (e : Env P) (c : Limits) (n r : Nat) (msg : Option Nat) (ks : List Nat) :
    ∀ (b : Nat) (w w' : World (State P)) (x : Bool),
      (loop e c n r msg ks b).run w = .ok (x, w') ↔ Voided e c n r msg ks b w w' x := by
  induction ks with
  | nil =>
    intro b w w' x
    simp only [loop, pure_ok_iff]
    constructor
    · rintro ⟨rfl, rfl⟩; exact .done
    · intro h; cases h; exact ⟨rfl, rfl⟩
  | cons k ks ih =>
    intro b w w' x
    simp only [loop, bind_ok_iff, view_ok_iff]
    constructor
    · rintro ⟨_, _, ⟨rfl, rfl⟩, h⟩
      split at h
      · rename_i hn; exact .unknown hn ((ih ..).1 h)
      · rename_i i hi
        simp only [bind_ok_iff, expect_ok_iff, ite_ok_iff, require_ok_iff, checkAll_ok, modifyFam_ok_iff,
          refund_ok, pure_ok_iff] at h
        obtain ⟨o, _, ⟨ho, rfl⟩, h⟩ := h
        rcases h with ⟨hs, h⟩ | ⟨hs, _, _, ⟨hm, rfl⟩, _, _, ⟨hc, rfl⟩, _, _, rfl, y, m, hr, z, m', hl, rfl, rfl⟩
        · exact .skip hi ho hs ((ih ..).1 h)
        · exact .void hi ho (Classical.byContradiction hs) hm hc hr ((ih ..).1 hl)
    · intro h
      refine ⟨_, _, ⟨rfl, rfl⟩, ?_⟩
      cases h with
      | unknown hn h => rw [hn]; exact (ih ..).2 h
      | skip hi ho hs h =>
        rw [hi]
        simp only [bind_ok_iff, expect_ok_iff, ite_ok_iff]
        exact ⟨_, _, ⟨ho, rfl⟩, .inl ⟨hs, (ih ..).2 h⟩⟩
      | void hi ho hs hm hc hr h =>
        rw [hi]
        simp only [bind_ok_iff, expect_ok_iff, ite_ok_iff, require_ok_iff, checkAll_ok, modifyFam_ok_iff,
          refund_ok, pure_ok_iff]
        exact ⟨_, _, ⟨ho, rfl⟩, .inr ⟨fun hne => hne hs, (), _, ⟨hm, rfl⟩, (), _, ⟨hc, rfl⟩, (), _, rfl, _, _,
          hr, _, _, (ih ..).2 h, trivial, rfl⟩⟩

theorem loop_within (e : Env P) (c : Limits) (n r : Nat) (msg : Option Nat) (ks : List Nat) :
    ∀ b, (loop e c n r msg ks b).Within effectsOf := by
  induction ks with
  | nil => intro b; exact Prog.Within.pure _
  | cons k ks ih =>
    intro b
    unfold loop
    effects [ih, checkAll_within, refund_within e]

/-- Refunds within the range cannot substitute a different light client, block
height or deployment observation before the final freeze. -/
def progress (n r : Nat) (s : State P) := (s.client n, s.height, s.frozenAt (n, r))

theorem voided_progress {e : Env P} {c n r msg ks b w w' x} (h : Voided e c n r msg ks b w w' x) :
    progress n r w'.fam = progress n r w.fam := by
  have debit_same (s : State P) (a b q : Nat) : progress n r (debit s a b q) = progress n r s := by
    unfold debit setRev; split; · rfl
    · split <;> rfl
  have strand_same (s : State P) (a q : Nat) : progress n r (strand s a q) = progress n r s := by
    unfold strand; split <;> rfl
  have discharge_same (s : State P) (i : Nat) (o : OutRec) (b : Bool) :
      progress n r (dischargeRefund s i o b) = progress n r s := by
    unfold dischargeRefund; split <;> rfl
  have refund_same (s : State P) (i : Nat) (o : OutRec) (d : RDecision) :
      progress n r (refundAfter i o d s) = progress n r s := by
    cases d with
    | refuse | hold => rfl
    | release _ _ q =>
      exact (discharge_same (closeRefund s o q) i o true).trans (debit_same s o.network o.revision q)
    | strand q =>
      exact (discharge_same (closeRefund (strand s o.network q) o q) i o false).trans
        ((debit_same (strand s o.network q) o.network o.revision q).trans (strand_same s o.network q))
  induction h with
  | done => rfl
  | unknown _ _ ih => exact ih
  | skip _ _ _ _ ih => exact ih
  | void _ _ _ _ _ hr _ ih =>
    obtain ⟨_, _, _, ⟨_, _, _, rfl⟩, _⟩ := hr
    exact ih.trans (refund_same ..)

/-- A loop only moves records forward and never touches inbound messages. -/
theorem voided_forward {e : Env P} {c n r msg ks b w w' x} (h : Voided e c n r msg ks b w w' x) :
    w'.fam.inbound = w.fam.inbound ∧ ∀ j o, w.fam.outbound j = some o →
      ∃ o', w'.fam.outbound j = some o' ∧ outRank o.status ≤ outRank o'.status ∧
        o'.amount = o.amount ∧ o'.nonce = o.nonce := by
  induction h with
  | done => exact ⟨rfl, fun j o ho => ⟨o, ho, Nat.le_refl _, rfl, rfl⟩⟩
  | unknown _ _ ih => exact ih
  | skip _ _ _ _ ih => exact ih
  | void hi ho hs _ _ hr _ ih =>
    obtain ⟨o₁, st, h₁, _, h₂, hrk, hin⟩ := refunded_record hr
    refine ⟨ih.1.trans hin, fun j o' hj => ?_⟩
    rename_i i o _ _ _ _ _ _ _ _ _ _ _ _
    by_cases he : j = i
    · subst he
      rw [ho] at hj; cases hj
      have hm : o₁ = { o with status := .voided (some .refundDeferred) } := by
        simp only [mark, setOut, put_same, Option.some.injEq] at h₁; exact h₁.symm
      obtain ⟨o₂, h₃, hle, ha, hk⟩ := ih.2 j { o₁ with status := st } (by rw [h₂]; simp)
      refine ⟨o₂, h₃, ?_, by rw [ha, hm], by rw [hk, hm]⟩
      rw [hs]; exact Nat.zero_le _
    · exact ih.2 j o' (by rw [h₂, put_ne _ _ he]; simp only [mark, setOut, put_ne _ _ he, hj])

end Void
end Iroha.Isi.Governance.Sccp
