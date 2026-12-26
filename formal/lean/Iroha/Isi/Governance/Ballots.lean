import Iroha.Isi.Governance.Citizens
import Iroha.Isi.Governance.Tally

/-!
# `CastPlainBallot` and `UpdatePlainConviction`

Both run `execute_plain_ballot_position`. Every guard is read before the first write, except the
one-use entrypoint consumption and the referendum opening, which the later guards do not read, so
the model checks first and writes once. Events are omitted; the double-vote penalty deferred by a
rejected cast is applied by `Slash.apply` (see `Locks`).
-/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

structure Ballot where
  rid : RefId
  owner : AccountId
  amount : Nat
  duration : Nat
  direction : Nat
  /-- Identity of the exact signed instruction. -/
  tag : Nat
  deriving DecidableEq

inductive Action where | cast | update deriving DecidableEq

/-- `PlainBallotRight`: a permission that names the selector, or citizenship alone. -/
inductive Right where | permission | citizenship deriving DecidableEq

def canSubmitBallot (r : RefId) : Perm := ⟨"CanSubmitGovernanceBallot", [r]⟩

def policyOf (s : State P) (r : RefId) : Option Policy :=
  (s.referenda r).bind Referendum.plainPolicy

def lockAmount (s : State P) (r : RefId) (a : AccountId) : Nat :=
  ((s.locks.get (r, a)).map Lock.amount).getD 0

/-- `consume_signed_standalone_governance_ballot_v1`. -/
def entryOk (s : State P) (tag : Nat) : Bool :=
  !s.inTrigger && (!s.signed || s.entry == some (tag, false))

/-- `ensure_citizen_for_ballot`. -/
def citizenOk (s : State P) (a : AccountId) : Bool :=
  s.cfg.bondAmount == 0 || (s.citizens.get a).any (fun r => decide (s.cfg.bondAmount ≤ r.amount))

/-- `citizen_referendum::is_citizen`: a record at the bond, also when the bond is zero. -/
def isCitizen (s : State P) (a : AccountId) : Bool :=
  (s.citizens.get a).any (fun r => decide (s.cfg.bondAmount ≤ r.amount))

def rightOk (r : Right) (w : World (State P)) (a : AccountId) (rid : RefId) : Bool :=
  match r with
  | .permission => w.authz.holds a (canSubmitBallot rid)
  | .citizenship => isCitizen w.fam a

/-- `validate_conviction_update_v1`. -/
def extends' (k : Lock) (amount duration expiry : Nat) : Bool :=
  decide (k.amount ≤ amount ∧ k.duration ≤ duration ∧ k.expiry ≤ expiry) &&
  !(amount == k.amount && expiry == k.expiry)

/-- `ensure_plain_ballot_action_preconditions`. -/
def actionOk (act : Action) (p : Policy) (s : State P) (a : AccountId) (b : Ballot) (d : Nat) :
    Bool :=
  match act, s.locks.get (b.rid, a) with
  | .cast, none => true
  | .cast, some _ => false
  | .update, none => false
  | .update, some k => k.valid p && k.owner == a && k.direction == d && k.slashed == 0 &&
      decide (s.height + b.duration ≤ u64Max) &&
      extends' k b.amount b.duration (s.height + b.duration)

/-- The direction of an update is the recorded one. -/
def direction (act : Action) (s : State P) (a : AccountId) (b : Ballot) : Nat :=
  match act with
  | .cast => b.direction
  | .update => ((s.locks.get (b.rid, a)).map Lock.direction).getD 0

def weightOf (p : Policy) (b : Ballot) : Nat := (p.weight b.amount b.duration).getD 0

/-- The shortest duration with full conviction, in `u64`. -/
def Policy.fullConviction (p : Policy) : Nat := min ((p.maxConviction - 1) * p.step) u64Max

/-- `minimum_duration_blocks` of a ballot at `height`: one conviction step, the rest of the voting
window, and never less than the voter's retained lock. -/
def shortestLock (p : Policy) (hEnd height : Nat) (prev : Option Lock) : Nat :=
  max (max p.step (hEnd - height))
    ((prev.map fun k => max k.duration (k.expiry - height)).getD 0)

/-- The longest lock of a ballot in a citizen referendum: full conviction, what a ballot cast in the
first voting block needs, or the duration of the lock that an update replaces. It does not depend on
the height. -/
def longestLock (p : Policy) (f : Referendum) (prev : Option Lock) : Nat :=
  max (max p.fullConviction (shortestLock p f.hEnd f.hStart none))
    ((prev.map Lock.duration).getD 0)

/-- `ensure_lock_is_not_too_long`, which only a ballot by citizenship meets. -/
def lockOk (r : Right) (p : Policy) (f : Referendum) (s : State P) (a : AccountId) (b : Ballot) :
    Bool :=
  match r with
  | .permission => true
  | .citizenship => decide (b.duration ≤ longestLock p f (s.locks.get (b.rid, a)))

/-- The checks after the frozen policy `p` of referendum `f` was loaded. -/
def policyChecks (r : Right) (act : Action) (a : AccountId) (b : Ballot) (s : State P)
    (f : Referendum) (p : Policy) : List (Bool × Err) :=
  let d := direction act s a b
  [(b.owner == a, .unauthorized), (citizenOk s a, .unauthorized),
   (decide (p.minimumBond ≤ b.amount), .policy), ((p.units b.amount).isSome, .malformed),
   (decide (p.step ≤ b.duration), .policy), (actionOk act p s a b d, .alreadyExists),
   (lockOk r p f s a b, .policy),
   ((p.weight b.amount b.duration).isSome, .malformed),
   (capacity p s b.rid a d (weightOf p b), .arithmetic),
   (decide (f.hStart ≤ s.height ∧ s.height ≤ f.hEnd), .policy), (f.status != .closed, .policy),
   (decide (s.height + b.duration ≤ u64Max), .arithmetic),
   (decide (f.hEnd ≤ s.height + b.duration), .policy), (s.fastpq, .policy),
   (a != p.bondEscrow && a != p.slashReceiver, .policy),
   ((checkedSub b.amount (lockAmount s b.rid a)).isSome, .arithmetic)]

def checks (n : Names) (r : Right) (act : Action) (a : AccountId) (b : Ballot) (w : World (State P)) :
    List (Bool × Err) :=
  let s := w.fam
  (if act = .update then
    [(b.owner == a, .unauthorized), ((s.locks.get (b.rid, a)).isSome, .notFound)] else []) ++
  [(entryOk s b.tag, .unauthorized), (n.selectorValid b.rid, .malformed),
   (rightOk r w a b.rid, .unauthorized), (s.cfg.plainEnabled, .policy),
   (decide (direction act s a b ≤ 2), .malformed), (typed n s b.rid == some false, .policy),
   ((policyOf s b.rid).isSome, .notFound)] ++
  match s.referenda b.rid, policyOf s b.rid with
  | some f, some p => policyChecks r act a b s f p
  | _, _ => []

/-- The lock the ballot leaves behind. -/
def position (act : Action) (a : AccountId) (b : Ballot) (s : State P) (p : Policy) : Lock :=
  let prev := s.locks.get (b.rid, a)
  { owner := b.owner, amount := b.amount, slashed := (prev.map Lock.slashed).getD 0,
    expiry := max ((prev.map Lock.expiry).getD 0) (s.height + b.duration),
    direction := direction act s a b, duration := b.duration,
    custody := ⟨true, p.asset, p.bondEscrow, p.slashReceiver⟩ }

/-- The referendum is opened, the entrypoint consumed and the position stored. -/
def voted (act : Action) (a : AccountId) (b : Ballot) (f : Referendum) (p : Policy)
    (s : State P) : State P :=
  { s with
    referenda := put s.referenda b.rid (some { f with status := .open })
    entry := if s.signed then s.entry.map (fun e => (e.1, true)) else s.entry
    locks := s.locks.set (b.rid, a) (position act a b s p) }

def vote (K : Kernel P) (n : Names) (r : Right) (act : Action) (a : AccountId) (b : Ballot) :
    Prog (State P) Unit := do
  let w ← view
  checkAll (checks n r act a b w)
  let f ← expect (w.fam.referenda b.rid) .notFound
  let p ← expect (policyOf w.fam b.rid) .notFound
  if b.amount - lockAmount w.fam b.rid a = 0 then modifyFam (voted act a b f p) else do
    checkAll (specChecks w.ledger p.asset (b.amount - lockAmount w.fam b.rid a))
    transfer K slot .governanceBond a ⟨a, p.asset, .global⟩ ⟨p.bondEscrow, p.asset, .global⟩
      (b.amount - lockAmount w.fam b.rid a)
    modifyFam (voted act a b f p)

/-- Exact successor of an accepted ballot. -/
def Voted (K : Kernel P) (act : Action) (a : AccountId) (b : Ballot) (w w' : World (State P)) :
    Prop :=
  ∃ f p, w.fam.referenda b.rid = some f ∧ policyOf w.fam b.rid = some p ∧
    ((b.amount - lockAmount w.fam b.rid a = 0 ∧ w' = { w with fam := voted act a b f p w.fam }) ∨
     (b.amount - lockAmount w.fam b.rid a ≠ 0 ∧
      (∀ g ∈ specChecks w.ledger p.asset (b.amount - lockAmount w.fam b.rid a), g.1 = true) ∧
      ∃ pol l, Paid K w.authz .governanceBond a ⟨a, p.asset, .global⟩
          ⟨p.bondEscrow, p.asset, .global⟩ (b.amount - lockAmount w.fam b.rid a) w.fam.pol
          w.ledger pol l ∧
        w' = ⟨l, w.authz, voted act a b f p { w.fam with pol := pol }⟩))

theorem vote_ok (K : Kernel P) (n : Names) (r : Right) (act : Action) (a : AccountId) (b : Ballot)
    (w w' : World (State P)) :
    (vote K n r act a b).run w = .ok ((), w') ↔
      (∀ g ∈ checks n r act a b w, g.1 = true) ∧ Voted K act a b w w' := by
  unfold vote Voted
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, expect_ok_iff, ite_ok_iff, modifyFam_ok_iff,
    transfer_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, f, _, ⟨hf, rfl⟩, p, _, ⟨hp, rfl⟩,
      ⟨hz, rfl⟩ | ⟨hz, _, _, ⟨hs, rfl⟩, _, _, ⟨pol, l, hl, rfl⟩, rfl⟩⟩
    · exact ⟨hc, f, p, hf, hp, .inl ⟨hz, rfl⟩⟩
    · exact ⟨hc, f, p, hf, hp, .inr ⟨hz, hs, pol, l, hl, rfl⟩⟩
  · rintro ⟨hc, f, p, hf, hp, ⟨hz, rfl⟩ | ⟨hz, hs, pol, l, hl, rfl⟩⟩
    · exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, f, _, ⟨hf, rfl⟩, p, _, ⟨hp, rfl⟩, .inl ⟨hz, rfl⟩⟩
    · exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, f, _, ⟨hf, rfl⟩, p, _, ⟨hp, rfl⟩,
        .inr ⟨hz, (), _, ⟨hs, rfl⟩, (), _, ⟨pol, l, hl, rfl⟩, rfl⟩⟩

theorem vote_within (K : Kernel P) (n : Names) (r : Right) (act : Action) (a : AccountId) (b : Ballot) :
    (vote K n r act a b).Within Effects.transfers := by
  unfold vote
  effects [checkAll_within, transfer_within Effects.transfers rfl rfl]

/-! ## What an accepted ballot established -/
section Facts
variable {K : Kernel P} {n : Names} {r : Right} {act : Action} {a : AccountId} {b : Ballot}
  {w w' : World (State P)}

theorem vote_policy (h : (vote K n r act a b).run w = .ok ((), w')) :
    ∃ f p, w.fam.referenda b.rid = some f ∧ policyOf w.fam b.rid = some p ∧
      (∀ g ∈ policyChecks r act a b w.fam f p, g.1 = true) ∧
      ∃ pol l, w' = ⟨l, w.authz, voted act a b f p { w.fam with pol := pol }⟩ := by
  obtain ⟨hc, f, p, hf, hp, hv⟩ := (vote_ok ..).1 h
  refine ⟨f, p, hf, hp, fun g hg => hc g ?_, ?_⟩
  · simp only [checks, hf, hp, List.mem_append]; exact .inr hg
  · rcases hv with ⟨_, rfl⟩ | ⟨_, _, pol, l, _, rfl⟩
    · exact ⟨w.fam.pol, w.ledger, rfl⟩
    · exact ⟨pol, l, rfl⟩

/-- The voter signs for itself, has the right to this ballot and is a bonded citizen. -/
theorem vote_authority (h : (vote K n r act a b).run w = .ok ((), w')) :
    b.owner = a ∧ rightOk r w a b.rid = true ∧ citizenOk w.fam a = true := by
  obtain ⟨hc, _⟩ := (vote_ok ..).1 h
  obtain ⟨f, p, hf, hp, hk, _⟩ := vote_policy h
  have h₁ := hk (b.owner == a, .unauthorized) (by simp [policyChecks])
  have h₂ := hk (citizenOk w.fam a, .unauthorized) (by simp [policyChecks])
  have h₃ := hc (rightOk r w a b.rid, .unauthorized) (by simp [checks])
  exact ⟨by simpa using h₁, h₃, h₂⟩

/-- A lock always covers the rest of the voting window, so it cannot be swept before the close. -/
theorem vote_window (h : (vote K n r act a b).run w = .ok ((), w')) :
    ∃ f k, w.fam.referenda b.rid = some f ∧ w'.fam.locks.get (b.rid, a) = some k ∧
      f.hStart ≤ w.fam.height ∧ w.fam.height ≤ f.hEnd ∧ f.status ≠ .closed ∧ f.hEnd ≤ k.expiry ∧
      k.amount = b.amount := by
  obtain ⟨f, p, hf, hp, hk, pol, l, rfl⟩ := vote_policy h
  have h₁ := of_decide_eq_true (hk (decide (f.hStart ≤ w.fam.height ∧ w.fam.height ≤ f.hEnd),
    .policy) (by simp [policyChecks]))
  have h₂ := hk (f.status != .closed, .policy) (by simp [policyChecks])
  have h₃ := of_decide_eq_true (hk (decide (f.hEnd ≤ w.fam.height + b.duration), .policy)
    (by simp [policyChecks]))
  refine ⟨f, _, hf, by simp [voted, Table.get_set]; rfl, h₁.1, h₁.2, by simpa using h₂, ?_, rfl⟩
  exact Nat.le_trans h₃ (Nat.le_max_right _ _)

theorem vote_conserved (h : (vote K n r act a b).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (vote_within K n r act a b).supply_eq rfl rfl rfl h

end Facts

end Iroha.Isi.Governance.Public
