import Iroha.Isi.Nexus.FeeState
import Iroha.Isi.Runtime.ObligationTypes

/-! Additional guards for the independently signed private root selection. The
Global catalog's lease, self-funding and stranded-program examples use its own
handlers. These lemmas cover the private guards and the principal posting after
maintenance. They assume an authenticated immutable root, checked authorization
and a successful kernel movement. They do not establish those assumptions. -/

namespace Iroha.Isi.Nexus.Fee.Private

open Iroha.Isi.Runtime.Obligation in
/-- The handler comes from the resolved implementation. The current selection is
read again before entering any typed handler. `program` is the release lookup
for the sponsorship module and `wires` includes the forbidden relay allocation. -/
def dispatch (programHandler : Bool) (program : Nat → Bool) (s : Selection)
    (wires : List Nat) : Bool :=
  match programHandler, wires with
  | true, first :: rest =>
    (bindingOf s first).any fun owner =>
      program owner.implementation && s.active.contains owner.implementation &&
      (first :: rest).all fun wire =>
        (bindingOf s wire).any fun b =>
          b.implementation == owner.implementation && s.active.contains b.interface
  | _, _ => false

open Iroha.Isi.Runtime.Obligation in
theorem dispatch_complete {handler program s wires}
    (pass : dispatch handler program s wires = true) :
    handler = true ∧ ∃ id, program id = true ∧ id ∈ s.active ∧
      ∀ wire ∈ wires, ∃ b, bindingOf s wire = some b ∧
        b.implementation = id ∧ b.interface ∈ s.active := by
  have any {α : Type} (x : Option α) (p : α → Bool) :
      x.any p = true ↔ ∃ a, x = some a ∧ p a = true := by cases x <;> simp
  cases handler <;> cases wires <;> simp [dispatch, any, List.all_eq_true] at pass
  obtain ⟨owner, _, ⟨hp, ha⟩, first, rest⟩ := pass
  exact ⟨rfl, owner.implementation, hp, ha, by simpa using And.intro first rest⟩

structure Root where
  space : DataSpaceId
  currency : AssetDefId
  custody : AccountId

def Root.key (r : Root) (a : AccountId) : AssetKey :=
  ⟨a, r.currency, .dataspace r.space⟩

/-- Both ambient reads and the live definition must agree with the signed policy. -/
def resolve (r : Root) (s : State) (world : Option DataSpaceId) (d : AssetDefId) : Option AssetKey :=
  if s.dataspace = some r.space ∧ world = some r.space ∧ s.custody = some r.custody ∧
      d = r.currency ∧ s.global d = false then some (r.key r.custody) else none

theorem exact_bucket {r s world d k} (h : resolve r s world d = some k) :
    s.dataspace = some r.space ∧ world = some r.space ∧ d = r.currency ∧
      s.global d = false ∧ k = ⟨r.custody, d, .dataspace r.space⟩ := by
  unfold resolve at h
  split at h
  · rename_i valid
    obtain ⟨tx, w, _, asset, restricted⟩ := valid
    exact ⟨tx, w, asset, restricted, by cases h; rw [asset]; rfl⟩
  · cases h

def ordinary (r : Root) (k : AssetKey) : Prop :=
  k.account ≠ r.custody ∨ k.definition ≠ r.currency

theorem ordinary_frame {r : Root} {l l' : Ledger} {x y q}
    (src : ordinary r x) (dst : ordinary r y) (h : l.move x y q = .ok l') :
    l'.amount (r.key r.custody) = l.amount (r.key r.custody) := by
  have ne (k) (ok : ordinary r k) : r.key r.custody ≠ k := by
    rintro rfl
    simp [ordinary, Root.key] at ok
  obtain ⟨_, _, _, _, _, _, _, _, change⟩ := Ledger.move_ok h
  simp [change, ne x src, ne y dst]

/-- The sponsor is the sole legal payout and cannot itself be custody. -/
def separate (r : Root) (p : Program) : Prop :=
  p.id.sponsor ≠ r.custody ∧ p.payout = p.id.sponsor

theorem funding_covered {r : Root} {p : Program} {l l' : Ledger} {q claims : Nat}
    (created : separate r p) (covered : claims ≤ l.amount (r.key r.custody))
    (posted : l.move (r.key p.id.sponsor) (r.key r.custody) q = .ok l') :
    claims + q ≤ l'.amount (r.key r.custody) := by
  have diff : r.key p.id.sponsor ≠ r.key r.custody :=
    fun h => created.1 (congrArg AssetKey.account h)
  obtain ⟨_, _, _, _, _, _, _, _, change⟩ := Ledger.move_ok posted
  rw [change, if_neg diff, if_neg (Ne.symm diff), if_pos rfl]
  exact Nat.add_le_add_right covered q

theorem withdrawal_covered {r : Root} {p : Program} {l l' : Ledger} {q remaining : Nat}
    (created : separate r p) (covered : remaining + q ≤ l.amount (r.key r.custody))
    (posted : l.move (r.key r.custody) (r.key p.payout) q = .ok l') :
    remaining ≤ l'.amount (r.key r.custody) := by
  have diff : r.key r.custody ≠ r.key p.payout :=
    fun h => created.1 (created.2.symm.trans (congrArg AssetKey.account h.symm))
  obtain ⟨_, _, _, _, _, _, _, _, change⟩ := Ledger.move_ok posted
  rw [change, if_neg diff, if_pos rfl]
  omega

/-- Revision checks shared by staging and activation, after the previous
active revision and its single budget have been read successfully. -/
def acceptsBudget (r : Root) (previous : Option Budget) (v : Revision) : Prop :=
  v.enrolledOnly = true ∧ ∃ b, v.budgets = [b] ∧ b.asset = r.currency ∧
    ∀ old, previous = some old → old.asset = b.asset ∧ old.epoch = b.epoch

theorem stable_window {r old v} (ok : acceptsBudget r (some old) v) (height : Nat) :
    v.enrolledOnly = true ∧ ∃ b, v.budgets = [b] ∧ b.asset = r.currency ∧
      height / old.epoch = height / b.epoch := by
  obtain ⟨enrolled, b, singleton, currency, prior⟩ := ok
  exact ⟨enrolled, b, singleton, currency, by rw [(prior old rfl).2]⟩

def beginClose (p : Program) : Option Program :=
  if p.lifecycle = .paused ∨ p.lifecycle = .staged then
    some {p with lifecycle := .closing, staged := none, scheduled := none}
  else none

theorem staged_exit {p : Program} (staged : p.lifecycle = .staged) :
    ∃ q, beginClose p = some q ∧ q.lifecycle = .closing ∧ q.staged = none ∧
      q.scheduled = none ∧ q.id = p.id ∧ q.payout = p.payout := by
  unfold beginClose
  rw [if_pos (Or.inr staged)]
  exact ⟨_, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- Removal retains the payout and rekey retains the sponsor. Creation
ensures these checks retain the same identity. -/
def mayRetire (programs : Table ProgramId Program) (a : AccountId) : Prop :=
  ∀ id p, (id, p) ∈ programs → p.lifecycle ≠ .closed → id.sponsor ≠ a ∧ p.payout ≠ a

theorem retain_endpoints {programs id p} (live : (id, p) ∈ (programs : Table ProgramId Program))
    (openProgram : p.lifecycle ≠ .closed) :
    ¬ mayRetire programs id.sponsor ∧ ¬ mayRetire programs p.payout :=
  ⟨fun h => (h id p live openProgram).1 rfl, fun h => (h id p live openProgram).2 rfl⟩

theorem no_third_party_lock {r : Root} {p : Program} {other : AccountId}
    (created : separate r p) (different : p.id.sponsor ≠ other) :
    mayRetire [(p.id, p)] other := by
  intro id row member _
  obtain ⟨rfl, rfl⟩ := Prod.mk.inj (List.mem_singleton.mp member)
  exact ⟨different, fun h => different (created.2.symm.trans h)⟩

/-- `localAsset` checks the restricted definition's live owning domain.
The runtime exposes a settlement asset only for one direct atomic payment. -/
def nativeAllowed (transfer settlement log registration wire : Nat) (localAsset : AssetDefId → Bool)
    (asset : Option AssetDefId) : Bool :=
  match asset with
  | some d => (wire == transfer || wire == settlement) && localAsset d
  | none => wire == log || wire == registration

theorem typed_payment {transfer settlement log registration wire localAsset asset}
    (accepted : nativeAllowed transfer settlement log registration wire localAsset asset = true) :
    ((wire = log ∨ wire = registration) ∧ asset = none) ∨ ((wire = transfer ∨ wire = settlement) ∧
      ∃ d, asset = some d ∧ localAsset d = true) := by
  cases asset with
  | none => exact Or.inl ⟨by simpa [nativeAllowed] using accepted, rfl⟩
  | some d =>
    simp [nativeAllowed] at accepted
    exact Or.inr ⟨accepted.1, d, rfl, accepted.2⟩

/-- The classifier projects an asset only from one direct SettleAtomic.
`sole` requires the original instruction list with one atomic instruction.
`network` represents equality of both network identifiers to the root's. -/
def paymentAsset (r : Root) (sole network : Bool) (escrows : Nat)
    (owner signer : AccountId) (sources : List AssetKey) : Option AssetDefId :=
  match sources with
  | [k] =>
    if sole = true ∧ network = true ∧ escrows = 0 ∧ owner = signer ∧
        k.account = signer ∧ k.scope = .dataspace r.space then some k.definition else none
  | _ => none

theorem direct_payment {r sole network escrows owner signer sources d}
    (h : paymentAsset r sole network escrows owner signer sources = some d) :
    sole = true ∧ network = true ∧ escrows = 0 ∧ owner = signer ∧
      sources = [⟨signer, d, .dataspace r.space⟩] := by
  unfold paymentAsset at h
  split at h
  · rename_i k
    split at h
    · rename_i valid
      obtain ⟨single, net, noEscrow, same, payer, scope⟩ := valid
      cases h
      exact ⟨single, net, noEscrow, same, by cases k; simp_all⟩
    · cases h
  · cases h

/-- A registration is the sole instruction, with no optional account properties. -/
def registerSelf (signer account : AccountId) (sole bare : Bool) : Prop :=
  signer = account ∧ sole = true ∧ bare = true

theorem no_foreign_registration {signer account sole bare}
    (accepted : registerSelf signer account sole bare) : account = signer :=
  accepted.1.symm

/-- Bounded payments need an exact recipient and a single principal at most the approved value.
A beneficiary limit tightens the epoch ceiling and cannot itself authorize an operation. -/
def boundedPayment (recipient target : AccountId) (amount ceiling : Nat) (sole : Bool) : Prop :=
  sole = true ∧ recipient = target ∧ amount ≤ ceiling

theorem bounded_payment {recipient target amount ceiling sole}
    (h : boundedPayment recipient target amount ceiling sole) :
    recipient = target ∧ amount ≤ ceiling := h.2

/-- How a payment selector meets a sole payment. The approved value bounds only what an
allow grants: a deny names its recipient at every amount. -/
def paymentMatches (deny : Bool) (recipient target : AccountId) (amount ceiling : Nat) : Prop :=
  recipient = target ∧ (deny = true ∨ (0 < amount ∧ amount ≤ ceiling))

theorem deny_at_every_amount {recipient target amount ceiling} :
    paymentMatches true recipient target amount ceiling ↔ recipient = target := by
  simp [paymentMatches]

/-- Changing the principal cannot turn a payment to a denied recipient into an unmatched one. -/
theorem deny_survives_amount {recipient target amount amount' ceiling}
    (h : paymentMatches true recipient target amount ceiling) :
    paymentMatches true recipient target amount' ceiling :=
  deny_at_every_amount.2 (deny_at_every_amount.1 h)

theorem allow_is_bounded {recipient target amount ceiling}
    (h : paymentMatches false recipient target amount ceiling) :
    boundedPayment recipient target amount ceiling true ∧ 0 < amount := by
  obtain ⟨same, denied | ⟨positive, below⟩⟩ := h
  · cases denied
  · exact ⟨⟨rfl, same, below⟩, positive⟩

theorem beneficiary_cap {spent charge base personal : Nat}
    (accepted : spent + charge ≤ min base personal) :
    spent + charge ≤ base ∧ spent + charge ≤ personal := by omega

/-- At a due height both paths check the same enrollment, minimum vault balance
and live selectors. Lapse clears only the schedule. -/
def due (p : Program) (n : Nat) (b : Budget) (balance : Nat) (eligible live : Bool) : Program :=
  if p.staged = some n ∧ eligible = true ∧ live = true ∧ b.reserve + b.perTx ≤ balance then
    {p with active := some n, staged := none, scheduled := none, lifecycle := .active}
  else {p with scheduled := none}

theorem due_lapses {p n} {b : Budget} {balance eligible live}
    (h : eligible = false ∨ live = false ∨ balance < b.reserve + b.perTx) :
    due p n b balance eligible live = {p with scheduled := none} := by
  unfold due
  rw [if_neg]
  rintro ⟨_, e, l, enough⟩
  rcases h with he | hl | ht
  · simp [e] at he
  · simp [l] at hl
  · omega

/-- The private close instruction handles one page after monetary obligations
and enrollments drain. Only an empty remainder permits the final tombstone. -/
def closePage (rows : Nat) : Lifecycle × Nat :=
  if rows ≤ 64 then (.closed, 0) else (.closing, rows - 64)

theorem close_progress (rows : Nat) :
    (closePage rows = (.closed, 0)) ∨
    ((closePage rows).1 = .closing ∧ (closePage rows).2 < rows) := by
  unfold closePage
  split
  · exact Or.inl rfl
  · exact Or.inr ⟨rfl, by simp; omega⟩

/-- The rebind from a private program to custody-only mode may retain closed
history, never a live owner or money belonging to an active program. -/
def drained (programs : List Program) (physical vaults enrollments counters : Nat) : Prop :=
  physical = 0 ∧ vaults = 0 ∧ enrollments = 0 ∧ counters = 0 ∧
    ∀ p ∈ programs, p.lifecycle = .closed ∧ p.scheduled = none

theorem no_live_retirement {programs physical vaults enrollments counters p}
    (ready : drained programs physical vaults enrollments counters)
    (existsRow : p ∈ programs) : p.lifecycle = .closed ∧ p.scheduled = none :=
  ready.2.2.2.2 p existsRow

end Iroha.Isi.Nexus.Fee.Private
