import Iroha.Isi.Governance.BallotCatalog
import Iroha.Isi.Governance.LockDuration

/-!
# Citizen referenda (`iroha.governance.referenda.v1` and `iroha.governance.referenda.keyless.v1`)

`CreateCitizenReferendumV1`, and the two ballot instructions on a referendum of the citizen table.
Titles and questions are their Unicode scalar values. A selector is an opaque number, as in
`PublicState`: `Names.alias` holds exactly for a selector shaped like a typed fingerprint.
`Config.voting` supplies the network policy template. On a root selecting protocol custody,
`State.keylessRoles` contains the profile-derived escrow and slash receiver and the ballot uses
the citizenship asset. Both implementations read the chosen asset's fixed scale from the ledger.
Selection and account ID derivation are inputs to this model.
-/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

/-- `citizen_referendum::dispatch` for a selected root: the citizen table picks the right. -/
def ballotRight (s : State P) (r : RefId) : Right :=
  if s.selected && (s.citizenRows r).isSome then .citizenship else .permission

namespace CreateCitizenReferendum

/-! ## The words -/

/-- `CITIZEN_REFERENDUM_TITLE_MAX_BYTES_V1`. -/
def titleMax : Nat := 160
/-- `CITIZEN_REFERENDUM_QUESTION_MAX_BYTES_V1`. -/
def questionMax : Nat := 2000

/-- Length of the UTF-8 encoding. -/
def utf8 (t : List Char) : Nat := (t.map Char.utf8Size).sum

/-- `is_displayable`: no C0 or C1 control, line or paragraph separator or direction character. -/
def displayable (multiline : Bool) (c : Char) : Bool :=
  if c = '\n' then multiline else
    !decide (c.toNat ≤ 0x1f ∨ (0x7f ≤ c.toNat ∧ c.toNat ≤ 0x9f) ∨ c.toNat = 0x61c ∨
      (0x200e ≤ c.toNat ∧ c.toNat ≤ 0x200f) ∨ (0x2028 ≤ c.toNat ∧ c.toNat ≤ 0x202e) ∨
      (0x2066 ≤ c.toNat ∧ c.toNat ≤ 0x2069))

/-- A space or a line break at one end. -/
def padding (c : Option Char) : Bool := c == some ' ' || c == some '\n'

/-- The rules of `validate_citizen_referendum_text_v1` for one text. -/
def textOk (most : Nat) (multiline : Bool) (t : List Char) : Bool :=
  !t.isEmpty && decide (utf8 t ≤ most) && !padding t.head? && !padding t.getLast? &&
  t.all (displayable multiline)

/-! ## The instruction -/

structure Draft where
  rid : RefId
  title : List Char
  question : List Char
  details : Option Nat
  hStart : Nat
  hEnd : Nat
  deriving DecidableEq

def notice (c : Config) : Nat := max c.delay 1
def longest (c : Config) : Nat := max c.span 1
/-- `u64::saturating_add`. -/
def sat (n m : Nat) : Nat := min u64Max (n + m)

/-- `CitizenReferendumWindows::check`: the first voting height, and the number of voting heights. -/
def windowOk (c : Config) (height : Nat) (d : Draft) : Bool :=
  decide (sat height (notice c) ≤ d.hStart ∧ d.hStart ≤ sat height (max (longest c) (notice c)) ∧
    d.hStart ≤ d.hEnd ∧ min (notice c) (longest c) ≤ d.hEnd - d.hStart + 1 ∧
    d.hEnd - d.hStart + 1 ≤ longest c)

/-- `creation_refusal`. -/
def mayCreate (s : State P) (a : AccountId) : List (Bool × Err) :=
  [(s.selected, .closed), (s.cfg.plainEnabled, .policy), (isCitizen s a, .unauthorized),
   (previousClosed s a, .policy)]

def unused (s : State P) (r : RefId) : Bool :=
  (s.referenda r).isNone && (s.citizenRows r).isNone && !s.elections r &&
  !s.locks.any (fun e => e.1.1 == r)

def record (p : Policy) (d : Draft) : Referendum :=
  ⟨true, some p, none, .proposed, d.hStart, d.hEnd⟩

/-- An unknown definition or a specification without a fixed scale yields no policy. -/
def fixedScale (l : Ledger) (asset : AssetDefId) : Option Nat :=
  (l.spec asset).bind NumericSpec.scale

/-- `frozen_policy` chooses the asset before resolving its scale. Only the keyless
implementation uses the citizenship denomination and the two protocol roles. -/
def frozen (l : Ledger) (s : State P) : Option Policy :=
  match s.cfg.voting with
  | none => none
  | some p =>
    match s.keylessRoles with
    | none => (fixedScale l p.asset).map fun scale => { p with scale }
    | some (e, r) => (fixedScale l s.cfg.citizenAsset).map fun scale =>
      { p with asset := s.cfg.citizenAsset, scale, bondEscrow := e, slashReceiver := r }

def rolesValid (s : State P) : Bool :=
  match s.keylessRoles with
  | none => true
  | some (e, r) => decide (e ≠ r) && s.protocolRole e && s.protocolRole r

def checks (n : Names) (a : AccountId) (d : Draft) (w : World (State P)) : List (Bool × Err) :=
  mayCreate w.fam a ++
  [(n.selectorValid d.rid, .malformed), ((n.alias d.rid).isNone, .malformed),
   (textOk titleMax false d.title && textOk questionMax true d.question, .malformed),
   (windowOk w.fam.cfg w.fam.height d, .policy), (unused w.fam d.rid, .alreadyExists),
   (rolesValid w.fam, .policy), ((frozen w.ledger w.fam).any (fun p => (record p d).valid), .policy)]

def created (a : AccountId) (d : Draft) (l : Ledger) (s : State P) : State P :=
  { s with
    referenda := put s.referenda d.rid ((frozen l s).map (record · d))
    citizenRows := put s.citizenRows d.rid (some ⟨a, d.title, d.question, d.details, s.height⟩)
    proposers := put s.proposers a (some d.rid) }

/-- The ledger projects an account to its presence, so ensuring it sets that bit idempotently. -/
def install : Option (AccountId × AccountId) → Prog (State P) Unit
  | none => pure ()
  | some (e, r) => do
    ledger (.account e true)
    ledger (.account r true)

def registered (l : Ledger) : Option (AccountId × AccountId) → AccountId → Bool
  | none => l.account
  | some (e, r) => put (put l.account e true) r true

theorem install_ok {roles} {w w' : World (State P)} {u : Unit} :
    (install roles).run w = .ok (u, w') ↔
      w' = { w with ledger := { w.ledger with account := registered w.ledger roles } } := by
  cases u
  rcases roles with _ | ⟨e, r⟩ <;>
    isi_ok [install, registered, LedgerEvent.apply, Except.ok.injEq]
  rfl

def exec (n : Names) (a : AccountId) (d : Draft) : Prog (State P) Unit := do
  let w ← view
  checkAll (checks n a d w)
  install w.fam.keylessRoles
  setFam (created a d w.ledger w.fam)

theorem ok_iff (n : Names) (a : AccountId) (d : Draft) (w w' : World (State P)) :
    (exec n a d).run w = .ok ((), w') ↔
      (∀ g ∈ checks n a d w, g.1 = true) ∧
        w' = { w with fam := created a d w.ledger w.fam
                      ledger := { w.ledger with account := registered w.ledger w.fam.keylessRoles } } := by
  isi_ok [exec, checkAll_ok, install_ok]

def footprint : Effects := { fam := true, registers := true }

theorem install_within (roles) : (install roles : Prog (State P) Unit).Within footprint := by
  rcases roles with _ | ⟨e, r⟩
  · exact Prog.Within.pure _
  · exact Prog.Within.bind (Prog.Within.ledger (.account e true) rfl)
      (fun _ => Prog.Within.ledger (.account r true) rfl)

theorem within (n : Names) (a : AccountId) (d : Draft) :
    (exec n a d : Prog (State P) Unit).Within footprint := by
  unfold exec
  effects [checkAll_within, install_within]

section
variable {n : Names} {a : AccountId} {d : Draft} {w w' : World (State P)}

theorem holds (h : (exec n a d).run w = .ok ((), w')) {g : Bool × Err} (hg : g ∈ checks n a d w) :
    g.1 = true := ((ok_iff ..).1 h).1 g hg

/-- Only a bonded citizen creates a referendum, only where the root selects the addition and public
ballots are on, and the citizen is its recorded proposer. -/
theorem authority (h : (exec n a d).run w = .ok ((), w')) :
    w.fam.selected = true ∧ w.fam.cfg.plainEnabled = true ∧ isCitizen w.fam a = true ∧
      w'.fam.citizenRows d.rid = some ⟨a, d.title, d.question, d.details, w.fam.height⟩ ∧
      w'.fam.proposers a = some d.rid := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  exact ⟨hc (w.fam.selected, .closed) (by simp [checks, mayCreate]),
    hc (w.fam.cfg.plainEnabled, .policy) (by simp [checks, mayCreate]),
    hc (isCitizen w.fam a, .unauthorized) (by simp [checks, mayCreate]), put_same .., put_same ..⟩

/-- The title has one line of 1 to 160 bytes and the question 1 to 2,000 bytes. Both show what they
commit, and nothing pads them. -/
theorem words (h : (exec n a d).run w = .ok ((), w')) :
    (d.title ≠ [] ∧ utf8 d.title ≤ 160 ∧ ∀ c ∈ d.title, displayable false c = true) ∧
      (d.question ≠ [] ∧ utf8 d.question ≤ 2000 ∧ ∀ c ∈ d.question, displayable true c = true) ∧
      ∀ t ∈ [d.title, d.question], padding t.head? = false ∧ padding t.getLast? = false := by
  have ht := holds h (g := (textOk titleMax false d.title && textOk questionMax true d.question,
    .malformed)) (by simp [checks])
  simp only [textOk, titleMax, questionMax, Bool.and_eq_true, Bool.not_eq_true',
    List.isEmpty_eq_false_iff, decide_eq_true_eq, List.all_eq_true] at ht
  obtain ⟨⟨⟨⟨⟨h₁, h₂⟩, h₃⟩, h₄⟩, h₅⟩, ⟨⟨⟨h₆, h₇⟩, h₈⟩, h₉⟩, h₀⟩ := ht
  refine ⟨⟨h₁, h₂, h₅⟩, ⟨h₆, h₇, h₀⟩, fun t hm => ?_⟩
  simp only [List.mem_cons, List.not_mem_nil, or_false] at hm
  rcases hm with rfl | rfl
  · exact ⟨h₃, h₄⟩
  · exact ⟨h₈, h₉⟩

/-- Creation takes a selector that no referendum, election or lock uses, and stores a valid,
undecided public referendum with the policy of this block. -/
theorem fresh (h : (exec n a d).run w = .ok ((), w')) :
    w.fam.referenda d.rid = none ∧ w.fam.citizenRows d.rid = none ∧
      w.fam.elections d.rid = false ∧ (∀ who, w.fam.locks.get (d.rid, who) = none) ∧
      ∃ p, (frozen w.ledger w.fam) = some p ∧ w'.fam.referenda d.rid = some (record p d) ∧
        (record p d).valid = true := by
  have hu := holds h (g := (unused w.fam d.rid, .alreadyExists)) (by simp [checks])
  have hv := holds h (g := ((frozen w.ledger w.fam).any (fun p => (record p d).valid), .policy))
    (by simp [checks])
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  simp only [unused, Bool.and_eq_true, Option.isNone_iff_eq_none, Bool.not_eq_true'] at hu
  obtain ⟨⟨⟨h₁, h₂⟩, he⟩, h₃⟩ := hu
  refine ⟨h₁, h₂, he, fun who => ?_, ?_⟩
  · generalize w.fam.locks = t at h₃
    induction t with
    | nil => rfl
    | cons e t ih =>
      obtain ⟨⟨r, o⟩, v⟩ := e
      simp only [List.any_cons, Bool.or_eq_false_iff, beq_eq_false_iff_ne, ne_eq] at h₃
      have hn : ¬((d.rid, who) = (r, o)) := fun e => h₃.1 (congrArg Prod.fst e).symm
      simp only [Table.get, if_neg hn]
      exact ih h₃.2
  · cases hp : (frozen w.ledger w.fam) with
    | none => rw [hp] at hv; cases hv
    | some p =>
      rw [hp] at hv
      exact ⟨p, rfl, by simp [created, hp], by simpa using hv⟩

/-- The five limits of the voting window. The notice is at least one block, so voting starts after
the creating block. -/
theorem window (h : (exec n a d).run w = .ok ((), w')) :
    sat w.fam.height (notice w.fam.cfg) ≤ d.hStart ∧
      d.hStart ≤ sat w.fam.height (max (longest w.fam.cfg) (notice w.fam.cfg)) ∧
      d.hStart ≤ d.hEnd ∧
      min (notice w.fam.cfg) (longest w.fam.cfg) ≤ d.hEnd - d.hStart + 1 ∧
      d.hEnd - d.hStart + 1 ≤ longest w.fam.cfg ∧
      (w.fam.height < u64Max → w.fam.height < d.hStart) := by
  have hw := of_decide_eq_true
    (holds h (g := (windowOk w.fam.cfg w.fam.height d, .policy)) (by simp [checks]))
  refine ⟨hw.1, hw.2.1, hw.2.2.1, hw.2.2.2.1, hw.2.2.2.2, fun hh => ?_⟩
  have h₁ := hw.1
  simp only [sat, notice] at h₁
  omega

/-- The selector passes every selector rule of a ballot, and the ballot needs citizenship only. -/
theorem voteable (h : (exec n a d).run w = .ok ((), w')) :
    n.selectorValid d.rid = true ∧ typed n w'.fam d.rid = some false ∧
      policyOf w'.fam d.rid = (frozen w.ledger w.fam) ∧ ballotRight w'.fam d.rid = .citizenship := by
  have hs := holds h (g := (n.selectorValid d.rid, .malformed)) (by simp [checks])
  have ha := holds h (g := ((n.alias d.rid).isNone, .malformed)) (by simp [checks])
  obtain ⟨hsel, _, _, hrow, _⟩ := authority h
  obtain ⟨_, _, _, _, p, hp, hr, hv⟩ := fresh h
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  simp only [Option.isNone_iff_eq_none] at ha
  refine ⟨hs, by simp [typed, ha], ?_, ?_⟩
  · rw [policyOf, hr, hp]
    show Referendum.plainPolicy (record p d) = some p
    rw [Referendum.plainPolicy, hv]; rfl
  · have : (created a d w.ledger w.fam).selected = true := hsel
    rw [ballotRight, this, hrow]; rfl

/-! ### One referendum at a time -/

/-- A created referendum before its close: ballots change nothing of it but its status. -/
def Live (a : AccountId) (d : Draft) (p : Policy) (s : State P) : Prop :=
  s.proposers a = some d.rid ∧
    ∃ st, st ≠ Status.closed ∧ s.referenda d.rid = some { record p d with status := st }

theorem live (h : (exec n a d).run w = .ok ((), w')) :
    ∃ p, (frozen w.ledger w.fam) = some p ∧ Live a d p w'.fam := by
  obtain ⟨_, _, _, _, hq⟩ := authority h
  obtain ⟨_, _, _, _, p, hp, hr, _⟩ := fresh h
  exact ⟨p, hp, hq, .proposed, by decide, hr⟩

/-- Whatever anybody votes, here or elsewhere, the policy, the window and the proposer stay. -/
theorem ballots_keep {K : Kernel P} {r : Right} {act : Action} {x : AccountId} {b : Ballot}
    {p : Policy} (hl : Live a d p w.fam) (h : (vote K n r act x b).run w = .ok ((), w')) :
    Live a d p w'.fam := by
  obtain ⟨hq, st, hs, hr⟩ := hl
  obtain ⟨f, _, hf, _, _, _, _, rfl⟩ := vote_policy h
  refine ⟨hq, ?_⟩
  by_cases he : d.rid = b.rid
  · rw [← he, hr] at hf
    obtain rfl := Option.some.inj hf
    refine ⟨.open, by decide, ?_⟩
    show put w.fam.referenda b.rid _ d.rid = _
    rw [he, put_same]
  · exact ⟨st, hs, (put_ne _ _ he).trans hr⟩

/-- Another citizen's creation takes another selector. -/
theorem creations_keep {x : AccountId} {e : Draft} {p : Policy} (hx : a ≠ x)
    (hl : Live a d p w.fam) (h : (exec n x e).run w = .ok ((), w')) : Live a d p w'.fam := by
  obtain ⟨hq, st, hs, hr⟩ := hl
  have hn := (fresh h).1
  have he : d.rid ≠ e.rid := fun he => by rw [← he, hr] at hn; cases hn
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  exact ⟨(put_ne _ _ hx).trans hq, st, hs, (put_ne _ _ he).trans hr⟩

/-- Until its last voting height is over, the proposer cannot create another referendum. -/
theorem one_open {p : Policy} (hl : Live a d p w.fam) (hh : w.fam.height ≤ d.hEnd) (e : Draft) :
    (exec n a e).run w ≠ .ok ((), w') := by
  intro hv
  have hc := holds hv (g := (previousClosed w.fam a, .policy)) (by simp [checks, mayCreate])
  obtain ⟨hq, st, hs, hr⟩ := hl
  simp only [previousClosed, hq, hr, Option.any_some, record] at hc
  cases st with
  | closed => exact hs rfl
  | proposed => simp only [Referendum.closedAt, decide_eq_true_eq] at hc; omega
  | «open» => simp only [Referendum.closedAt, decide_eq_true_eq] at hc; omega

/-- The original implementation uses the original voting asset's scale and custody. -/
theorem original (h : (exec n a d).run w = .ok ((), w'))
    (hk : w.fam.keylessRoles = none) :
    ∃ p scale, w.fam.cfg.voting = some p ∧ fixedScale w.ledger p.asset = some scale ∧
      policyOf w'.fam d.rid = some { p with scale } := by
  have hp := (voteable h).2.2.1
  obtain ⟨_, _, _, _, _, hf, _⟩ := fresh h
  cases hg : w.fam.cfg.voting with
  | none => simp [frozen, hg] at hf
  | some p =>
    cases hs : fixedScale w.ledger p.asset with
    | none => simp [frozen, hk, hg, hs] at hf
    | some scale => exact ⟨p, scale, rfl, hs, by simpa [frozen, hk, hg, hs] using hp⟩

/-- The selected protocol roles exist. The policy uses the citizenship asset's fixed
scale and keeps the configured conviction, thresholds and minimums. -/
theorem keyless {e r : AccountId} (h : (exec n a d).run w = .ok ((), w'))
    (hk : w.fam.keylessRoles = some (e, r)) :
    e ≠ r ∧ w.fam.protocolRole e = true ∧ w.fam.protocolRole r = true ∧
      w'.ledger.account e = true ∧ w'.ledger.account r = true ∧
      ∃ p scale, w.fam.cfg.voting = some p ∧
        fixedScale w.ledger w.fam.cfg.citizenAsset = some scale ∧
        policyOf w'.fam d.rid = some
          { p with asset := w.fam.cfg.citizenAsset, scale, bondEscrow := e, slashReceiver := r } := by
  have hv := holds h (g := (rolesValid w.fam, .policy)) (by simp [checks])
  simp only [rolesValid, hk, Bool.and_eq_true, decide_eq_true_eq] at hv
  have hp := (voteable h).2.2.1
  obtain ⟨_, _, _, _, p, hf, _⟩ := fresh h
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  refine ⟨hv.1.1, hv.1.2, hv.2, ?_, ?_, ?_⟩
  · simp [registered, hk, put]
  · simp [registered, hk]
  · cases hg : w.fam.cfg.voting with
    | none => simp [frozen, hg] at hf
    | some q =>
      cases hs : fixedScale w.ledger w.fam.cfg.citizenAsset with
      | none => simp [frozen, hk, hg, hs] at hf
      | some scale => exact ⟨q, scale, rfl, rfl, by simpa [frozen, hk, hg, hs] using hp⟩

/-- Every balance, other referendum, proposer, lock and bond stays. -/
theorem others_kept (h : (exec n a d).run w = .ok ((), w')) :
    w'.ledger.bal = w.ledger.bal ∧ w'.ledger.supply = w.ledger.supply ∧
      w'.ledger.spec = w.ledger.spec ∧ w'.authz = w.authz ∧ w'.fam.locks = w.fam.locks ∧
      w'.fam.citizens = w.fam.citizens ∧
      (∀ r, r ≠ d.rid → w'.fam.referenda r = w.fam.referenda r ∧
        w'.fam.citizenRows r = w.fam.citizenRows r) ∧
      ∀ x, x ≠ a → w'.fam.proposers x = w.fam.proposers x := by
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, fun r hr => ⟨put_ne _ _ hr, put_ne _ _ hr⟩, fun x hx => put_ne _ _ hx⟩

end

isi "iroha.governance.citizen_referendum.create.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::impl Execute for CreateCitizenReferendumV1",
    "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub fn creation_refusal(",
    "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub fn open_referendum_of<'world>(",
    "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub fn is_citizen(",
    "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::impl CitizenReferendumWindows",
    "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::fn frozen_policy(",
    "crates/iroha_core/src/runtime/catalog/citizen_referenda.rs::pub fn citizen_referenda_enabled(",
    "crates/iroha_core/src/runtime/catalog/citizen_referenda.rs::fn selected_referenda_module(",
    "crates/iroha_core/src/runtime/catalog/citizen_referenda.rs::pub fn citizen_referenda_keyless_custody(",
    "crates/iroha_config/src/profile.rs::pub fn keyless_role_account(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn ensure_custody_account(",
    "crates/iroha_core/src/state.rs::pub fn is_closed_at(",
    "crates/iroha_data_model/src/governance/citizen_referendum.rs::pub fn validate_citizen_referendum_text_v1(",
    "crates/iroha_data_model/src/governance/citizen_referendum.rs::const fn is_displayable(",
    "crates/iroha_data_model/src/governance/citizen_referendum.rs::pub const CITIZEN_REFERENDUM_TITLE_MAX_BYTES_V1",
    "crates/iroha_data_model/src/governance/citizen_referendum.rs::pub const CITIZEN_REFERENDUM_QUESTION_MAX_BYTES_V1"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [words, fresh, window, voteable, live, creations_keep, one_open, original, keyless, others_kept]

end CreateCitizenReferendum

/-! ## Ballots on a citizen referendum -/

/-- A ballot as a root executes it, with or without the addition. -/
def routed (K : Kernel P) (n : Names) (act : Action) (a : AccountId) (b : Ballot) :
    Prog (State P) Unit := do
  let w ← view
  vote K n (ballotRight w.fam b.rid) act a b

theorem routed_run (K : Kernel P) (n : Names) (act : Action) (a : AccountId) (b : Ballot)
    (w : World (State P)) :
    (routed K n act a b).run w = (vote K n (ballotRight w.fam b.rid) act a b).run w := rfl

theorem routed_ok (K : Kernel P) (n : Names) (act : Action) (a : AccountId) (b : Ballot)
    (w w' : World (State P)) :
    (routed K n act a b).run w = .ok ((), w') ↔
      (∀ g ∈ checks n (ballotRight w.fam b.rid) act a b w, g.1 = true) ∧ Voted K act a b w w' := by
  rw [routed_run]; exact vote_ok ..

theorem routed_within (K : Kernel P) (n : Names) (act : Action) (a : AccountId) (b : Ballot) :
    (routed K n act a b).Within Effects.transfers := by
  unfold routed; effects [vote_within]

section
variable {K : Kernel P} {n : Names} {act : Action} {a : AccountId} {b : Ballot}
  {w w' : World (State P)}

/-- Without the addition, and for every other selector, the baseline ballot runs. -/
theorem routed_baseline (h : (w.fam.selected && (w.fam.citizenRows b.rid).isSome) = false) :
    (routed K n act a b).run w = (vote K n .permission act a b).run w := by
  rw [routed_run, ballotRight, h]; rfl

/-- In a citizen referendum the voter signs for itself and has a citizenship record at the bond,
also when the bond is zero. No permission is read. -/
theorem routed_authority (h : (routed K n act a b).run w = .ok ((), w'))
    (hc : (w.fam.selected && (w.fam.citizenRows b.rid).isSome) = true) :
    b.owner = a ∧ isCitizen w.fam a = true := by
  rw [routed_run, ballotRight, hc] at h
  obtain ⟨h₁, h₂, _⟩ := vote_authority h
  exact ⟨h₁, h₂⟩

/-- The guards of a ballot by citizenship are the same whatever permissions anybody holds. -/
theorem citizenship_checks (z : Authz) :
    checks n .citizenship act a b { w with authz := z } = checks n .citizenship act a b w := rfl

theorem routed_conserved (h : (routed K n act a b).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := vote_conserved (routed_run .. ▸ h)

theorem routed_window (h : (routed K n act a b).run w = .ok ((), w')) :
    ∃ f k, w.fam.referenda b.rid = some f ∧ w'.fam.locks.get (b.rid, a) = some k ∧
      f.hStart ≤ w.fam.height ∧ w.fam.height ≤ f.hEnd ∧ f.status ≠ .closed ∧ f.hEnd ≤ k.expiry ∧
      k.amount = b.amount := vote_window (routed_run .. ▸ h)

theorem routed_longest (h : (routed K n act a b).run w = .ok ((), w'))
    (hc : (w.fam.selected && (w.fam.citizenRows b.rid).isSome) = true) :
    ∃ f p k, w.fam.referenda b.rid = some f ∧ policyOf w.fam b.rid = some p ∧
      w'.fam.locks.get (b.rid, a) = some k ∧ k.duration = b.duration ∧
      k.duration ≤ longestLock p f (w.fam.locks.get (b.rid, a)) := by
  rw [routed_run, ballotRight, hc] at h
  exact vote_longest h

end

namespace CitizenCast

def exec (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) : Prog (State P) Unit :=
  routed K n .cast a b

theorem ok_iff (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) (w w' : World (State P)) :
    (exec K n a b).run w = .ok ((), w') ↔
      (∀ g ∈ checks n (ballotRight w.fam b.rid) .cast a b w, g.1 = true) ∧ Voted K .cast a b w w' :=
  routed_ok ..

theorem within (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) :
    (exec K n a b).Within Effects.transfers := routed_within K n _ a b

theorem authority {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w'))
    (hc : (w.fam.selected && (w.fam.citizenRows b.rid).isSome) = true) :
    b.owner = a ∧ isCitizen w.fam a = true := routed_authority h hc

theorem baseline {K : Kernel P} {n a b} {w : World (State P)}
    (h : (w.fam.selected && (w.fam.citizenRows b.rid).isSome) = false) :
    (exec K n a b).run w = (CastPlainBallot.exec K n a b).run w := routed_baseline h

theorem conserved {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := routed_conserved h

/-- A citizen has one ballot in a citizen referendum too. -/
theorem first {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    w.fam.locks.get (b.rid, a) = none := by
  obtain ⟨f, p, hf, hp, hk, _⟩ := vote_policy (routed_run .. ▸ h)
  exact action_cast (hk _ (show (actionOk .cast p w.fam a b (direction .cast w.fam a b),
    Err.alreadyExists) ∈ _ by simp [policyChecks]))

theorem window {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    ∃ f k, w.fam.referenda b.rid = some f ∧ w'.fam.locks.get (b.rid, a) = some k ∧
      f.hStart ≤ w.fam.height ∧ w.fam.height ≤ f.hEnd ∧ f.status ≠ .closed ∧ f.hEnd ≤ k.expiry ∧
      k.amount = b.amount := routed_window h

/-- A ballot leaves every created referendum its policy, window and proposer. -/
theorem keeps {K : Kernel P} {n x d p a b w w'} (hl : CreateCitizenReferendum.Live x d p w.fam)
    (h : (exec K n a b).run w = .ok ((), w')) : CreateCitizenReferendum.Live x d p w'.fam :=
  CreateCitizenReferendum.ballots_keep hl (routed_run .. ▸ h)

/-- A transaction that signs this ballot does not stop its block. The tail knows the ballot before it
runs, and an accepted one leaves every lock under its owner, so the next ballot is known too. -/
theorem signed {K : Kernel P} {n a b w w'} (ho : Owned w.fam)
    (h : (exec K n a b).run w = .ok ((), w')) :
    tail w.fam a (some (.cast b)) ≠ .fault ∧ Owned w'.fam :=
  ⟨tail_known ho a rfl, vote_owned ho (routed_run .. ▸ h)⟩

/-- In a citizen referendum the lock lasts no longer than its limit. -/
theorem longest {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w'))
    (hc : (w.fam.selected && (w.fam.citizenRows b.rid).isSome) = true) :
    ∃ f p k, w.fam.referenda b.rid = some f ∧ policyOf w.fam b.rid = some p ∧
      w'.fam.locks.get (b.rid, a) = some k ∧ k.duration = b.duration ∧
      k.duration ≤ longestLock p f (w.fam.locks.get (b.rid, a)) :=
  routed_longest h hc

isi "iroha.instruction.v1::governance::CastPlainBallot" / "citizen" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::fn dispatch_citizen_referenda(", "crates/iroha_core/src/runtime/catalog/citizen_referenda.rs::pub fn citizen_referenda_enabled(", "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub(super) fn dispatch(", "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub fn is_citizen(", "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::fn shortest_lock(", "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::fn longest_lock(", "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub(super) fn ensure_lock_is_not_too_long(", "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(in crate::smartcontracts::isi) fn cast_plain_ballot(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn execute_plain_ballot_position("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [conserved]
  invariant := [baseline, first, window, keeps, longest, signed]

end CitizenCast

namespace CitizenUpdate

def exec (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) : Prog (State P) Unit :=
  routed K n .update a b

theorem ok_iff (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) (w w' : World (State P)) :
    (exec K n a b).run w = .ok ((), w') ↔
      (∀ g ∈ checks n (ballotRight w.fam b.rid) .update a b w, g.1 = true) ∧
        Voted K .update a b w w' := routed_ok ..

theorem within (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) :
    (exec K n a b).Within Effects.transfers := routed_within K n _ a b

theorem authority {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w'))
    (hc : (w.fam.selected && (w.fam.citizenRows b.rid).isSome) = true) :
    b.owner = a ∧ isCitizen w.fam a = true := routed_authority h hc

theorem baseline {K : Kernel P} {n a b} {w : World (State P)}
    (h : (w.fam.selected && (w.fam.citizenRows b.rid).isSome) = false) :
    (exec K n a b).run w = (UpdatePlainConviction.exec K n a b).run w := routed_baseline h

theorem conserved {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := routed_conserved h

theorem window {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    ∃ f k, w.fam.referenda b.rid = some f ∧ w'.fam.locks.get (b.rid, a) = some k ∧
      f.hStart ≤ w.fam.height ∧ w.fam.height ≤ f.hEnd ∧ f.status ≠ .closed ∧ f.hEnd ≤ k.expiry ∧
      k.amount = b.amount := routed_window h

/-- A ballot leaves every created referendum its policy, window and proposer. -/
theorem keeps {K : Kernel P} {n x d p a b w w'} (hl : CreateCitizenReferendum.Live x d p w.fam)
    (h : (exec K n a b).run w = .ok ((), w')) : CreateCitizenReferendum.Live x d p w'.fam :=
  CreateCitizenReferendum.ballots_keep hl (routed_run .. ▸ h)

/-- A transaction that signs this ballot does not stop its block. The tail knows the ballot before it
runs, and an accepted one leaves every lock under its owner, so the next ballot is known too. -/
theorem signed {K : Kernel P} {n a b w w'} (ho : Owned w.fam)
    (h : (exec K n a b).run w = .ok ((), w')) :
    tail w.fam a (some (.update b)) ≠ .fault ∧ Owned w'.fam :=
  ⟨tail_known ho a rfl, vote_owned ho (routed_run .. ▸ h)⟩

/-- In a citizen referendum the lock lasts no longer than its limit. -/
theorem longest {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w'))
    (hc : (w.fam.selected && (w.fam.citizenRows b.rid).isSome) = true) :
    ∃ f p k, w.fam.referenda b.rid = some f ∧ policyOf w.fam b.rid = some p ∧
      w'.fam.locks.get (b.rid, a) = some k ∧ k.duration = b.duration ∧
      k.duration ≤ longestLock p f (w.fam.locks.get (b.rid, a)) :=
  routed_longest h hc

isi "iroha.instruction.v1::governance::UpdatePlainConviction" / "citizen" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::fn dispatch_citizen_referenda(", "crates/iroha_core/src/runtime/catalog/citizen_referenda.rs::pub fn citizen_referenda_enabled(", "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub(super) fn dispatch(", "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub fn is_citizen(", "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::fn shortest_lock(", "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::fn longest_lock(", "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub(super) fn ensure_lock_is_not_too_long(", "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(in crate::smartcontracts::isi) fn update_plain_conviction(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn execute_plain_ballot_position("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [conserved]
  invariant := [baseline, window, keeps, longest, signed]

end CitizenUpdate

end Iroha.Isi.Governance.Public
