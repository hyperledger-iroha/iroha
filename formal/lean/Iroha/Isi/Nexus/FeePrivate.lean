import Iroha.Isi.Nexus.FeeState

/-! Additional guards for the independently signed private root selection. The
Global catalog's lease, self-funding and stranded-program examples use its own
handlers. These lemmas cover the private guards and the principal posting after
maintenance. They assume an authenticated immutable root, checked authorization
and a successful kernel movement. They do not establish those assumptions. -/

namespace Iroha.Isi.Nexus.Fee.Private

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
def nativeAllowed (transfer settlement log wire : Nat) (localAsset : AssetDefId → Bool)
    (asset : Option AssetDefId) : Bool :=
  match asset with
  | some d => (wire == transfer || wire == settlement) && localAsset d
  | none => wire == log

theorem typed_payment {transfer settlement log wire localAsset asset}
    (accepted : nativeAllowed transfer settlement log wire localAsset asset = true) :
    (wire = log ∧ asset = none) ∨ ((wire = transfer ∨ wire = settlement) ∧
      ∃ d, asset = some d ∧ localAsset d = true) := by
  cases asset with
  | none => exact Or.inl ⟨beq_iff_eq.mp accepted, rfl⟩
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

end Iroha.Isi.Nexus.Fee.Private
