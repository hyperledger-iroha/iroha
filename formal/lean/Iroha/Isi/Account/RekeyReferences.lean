import Iroha.Isi.Account.RekeyParliament

/-!
# Reference-table updates after numeric asset relocation

This module models the direct public lane, repo, citizen, citizen referendum, governance, oracle
and content updates in `multisig.rs`. Finite tables are lists of unique key/value pairs. Inputs to each
loop are in Rust map order. Outputs are read extensionally; `ordered` restores the caller's
canonical key order before the next snapshot-sensitive iteration. Stored fields outside the
projection accompany their row through overwrites.
-/

namespace Iroha.Isi.Account.Rekey.References

abbrev Table (κ υ : Type) := List (κ × υ)

def erase [DecidableEq κ] (t : Table κ υ) (k : κ) : Table κ υ :=
  t.filter (·.1 != k)

def insert [DecidableEq κ] (t : Table κ υ) (k : κ) (v : υ) : Table κ υ :=
  (k,v) :: erase t k

def ordered (le : κ → κ → Bool) (t : Table κ υ) : Table κ υ :=
  t.mergeSort fun x y => le x.1 y.1

def replace (old new a : AccountId) : AccountId := if a = old then new else a

def reown (old new : AccountId) (k : AssetKey) : AssetKey :=
  {k with account := replace old new k.account}

@[simp] theorem replace_old (a b : AccountId) : replace a b a = b := by simp [replace]

theorem replaced_ne_old {old new : AccountId} (hne : old ≠ new) (a : AccountId) :
    replace old new a ≠ old := by
  unfold replace
  split <;> simp_all [Ne.symm hne]

abbrev ValidatorKey := Nat × AccountId
abbrev ShareKey := Nat × AccountId × AccountId

structure Validator where
  lane : Nat
  validator : AccountId
  stake : AccountId
  /-- Read-only liability projections for this exact validator tenure. The first includes
  retained participant assignments and pending evidence. The second includes every
  still-liable SCCP generation and pending penalty. Invalid joins fail closed. -/
  laneHeld : Bool
  sccpHeld : Bool
  rest : Nat

structure Share where
  lane : Nat
  validator : AccountId
  staker : AccountId
  rest : Nat

structure PublicLane where
  validators : Table ValidatorKey Validator
  shares : Table ShareKey Share
  custody : Table ValidatorKey (AssetKey × Nat)
  reserves : Table AssetKey Nat

structure Order where
  /-- Key order of each Rust BTreeMap. -/
  account : AccountId → AccountId → Bool
  validator : ValidatorKey → ValidatorKey → Bool
  share : ShareKey → ShareKey → Bool
  asset : AssetKey → AssetKey → Bool

def laneAfter (order : Order) (old new : AccountId) (s : PublicLane) : PublicLane := Id.run do
  let rep := replace old new
  let vg := fun (k : ValidatorKey) (v : Validator) => k == (v.lane,v.validator)
  let iterate := ordered order.validator s.validators
  let mut validators := s.validators
  for (k,v) in iterate do
    if vg k v && k.2 == old then
      if let some cur := validators.lookup k then
        validators := insert (erase validators k) (k.1,new)
          {cur with validator := rep cur.validator, stake := rep cur.stake}
  validators := validators.map fun (k,v) => (k, if vg k v then
    {v with validator := rep v.validator, stake := rep v.stake} else v)
  let mut shares := s.shares
  for (k,v) in ordered order.share s.shares do
    if k == (v.lane,v.validator,v.staker) && (k.2.1 == old || k.2.2 == old) then
      if let some cur := shares.lookup k then
        shares := insert (erase shares k) (k.1,rep k.2.1,rep k.2.2)
          {cur with validator := rep cur.validator, staker := rep cur.staker}
  let mut custody := s.custody
  for (k,asset,amount) in ordered order.validator s.custody do
    if k.2 == old || asset.account == old then
      custody := insert (erase custody k) (k.1,rep k.2) (reown old new asset,amount)
  let mut reserves := s.reserves
  for (asset,amount) in ordered order.asset s.reserves do
    if asset.account == old then
      reserves := insert (erase reserves asset) (reown old new asset) amount
  return ⟨validators,shares,custody,reserves⟩

structure Repo where
  initiator : AccountId
  counterparty : AccountId
  custodian : Option AccountId
  rest : Nat

structure Citizen where
  owner : AccountId
  rest : Nat

structure Content where
  createdBy : AccountId
  rest : Nat

structure Proposal extends Parliament.Proposal where
  rest : Nat

structure Lock where
  owner : AccountId
  expiry : Nat
  escrow : AccountId
  definition : AssetDefId
  rest : Nat

structure Gov where
  proposals : Table Nat Proposal
  locks : Table Nat (Table AccountId Lock)
  slashes : Table Nat (Table AccountId Nat)
  /-- Membership in the per-height set of (referendum, account). -/
  expiry : Nat → Nat → AccountId → Bool

/-- BTreeMap reconstruction; the later row in the original order wins if two keys coincide. -/
def remapAccount {υ} (o : Order) (old new : AccountId) (t : Table AccountId υ)
    (f : υ → υ) : Table AccountId υ :=
  (ordered o.account t).foldl (fun out (a,v) => insert out (replace old new a) (f v)) []

def govAfter (o : Order) (old new : AccountId) (s : Gov) : Gov := Id.run do
  let rep := replace old new
  let mut locks := s.locks
  let mut expiry := s.expiry
  for (rid,prev) in s.locks do
    let next := remapAccount o old new prev (fun r => {r with owner := rep r.owner})
    let prior := expiry
    expiry := fun h refer a =>
      if refer != rid then prior h refer a else
        (next.lookup a).any (·.expiry == h) ||
          (prior h refer a && !(prev.lookup a).any (·.expiry == h))
    locks := if next.isEmpty then erase locks rid else insert locks rid next
  return {s with
    proposals := s.proposals.map (fun (k,v) => (k, if v.kind.operator.isNone then
      {v with proposer := rep v.proposer} else v))
    locks := locks
    slashes := s.slashes.map (fun (k,t) => (k,remapAccount o old new t id))
    expiry := expiry}

/-- Authorship of citizen referenda. `unclosed` holds for a selector whose referendum the executing
block has not closed, and for one without a referendum record. -/
structure Referenda where
  latest : Table AccountId Nat
  rows : Table Nat (AccountId × Nat)
  unclosed : Nat → Bool

/-- `citizen_referendum::open_referendum_of`. -/
def Referenda.openOf (s : Referenda) (a : AccountId) : Option Nat :=
  (s.latest.lookup a).filter s.unclosed

/-- `replace_account_id_in_citizen_referenda`. Every author has a row for the latest referendum. -/
def referendaAfter (old new : AccountId) (s : Referenda) : Referenda :=
  match s.latest.lookup old with
  | none => s
  | some r => {s with
      latest := insert (erase s.latest old) new r
      rows := s.rows.map fun (k,a,rest) => (k,replace old new a,rest)}

theorem lookup_erase [DecidableEq κ] (t : Table κ υ) (k j : κ) :
    (erase t k).lookup j = if j = k then none else t.lookup j := by
  induction t with
  | nil => simp [erase]
  | cons e t ih =>
    obtain ⟨x,v⟩ := e
    unfold erase at ih ⊢
    by_cases hx : x = k
    · subst hx
      simp only [List.filter_cons,bne_self_eq_false,Bool.false_eq_true,if_false,ih,List.lookup_cons]
      by_cases hj : j = x
      · simp [hj]
      · simp [hj,beq_eq_false_iff_ne.2 hj]
    · simp only [List.filter_cons,bne_iff_ne,ne_eq,hx,not_false_eq_true,if_true,List.lookup_cons,ih]
      by_cases hj : j = x
      · subst hj; simp [hx]
      · simp [beq_eq_false_iff_ne.2 hj]

theorem lookup_insert [DecidableEq κ] (t : Table κ υ) (k j : κ) (v : υ) :
    (insert t k v).lookup j = if j = k then some v else t.lookup j := by
  unfold insert
  by_cases h : j = k
  · simp [h]
  · simp [List.lookup_cons,beq_eq_false_iff_ne.2 h,h,lookup_erase]

/-- The new ID had no open referendum and takes over exactly the one of the old ID. The old ID has
none, no other account's changes, and no stored referendum names the old ID as its proposer. -/
structure Referenda.Follow (old new : AccountId) (s t : Referenda) : Prop where
  clear : s.openOf new = none
  moved : t.openOf new = s.openOf old
  gone : t.openOf old = none
  others : ∀ a, a ≠ old → a ≠ new → t.openOf a = s.openOf a
  /-- Creation gives every author a row, and only a rekey removes one. -/
  authors : (∀ r ∈ s.rows, r.2.1 = old → (s.latest.lookup old).isSome) → ∀ r ∈ t.rows, r.2.1 ≠ old

theorem referenda_open (s : Referenda) {old new : AccountId} (different : old ≠ new)
    (clear : s.openOf new = none) :
    (referendaAfter old new s).openOf new = s.openOf old ∧
      (referendaAfter old new s).openOf old = none ∧
      ∀ a, a ≠ old → a ≠ new → (referendaAfter old new s).openOf a = s.openOf a := by
  unfold referendaAfter
  cases h : s.latest.lookup old with
  | none =>
    have ho : s.openOf old = none := by simp [Referenda.openOf,h]
    exact ⟨clear.trans ho.symm,ho,fun _ _ _ => rfl⟩
  | some r =>
    refine ⟨?_,?_,fun a ha hn => ?_⟩
    · simp [Referenda.openOf,lookup_insert,h]
    · simp [Referenda.openOf,lookup_insert,lookup_erase,different]
    · simp [Referenda.openOf,lookup_insert,lookup_erase,ha,hn]

theorem authorship_follows (s : Referenda) {old new : AccountId} (different : old ≠ new)
    (indexed : ∀ r ∈ s.rows, r.2.1 = old → (s.latest.lookup old).isSome) :
    ∀ r ∈ (referendaAfter old new s).rows, r.2.1 ≠ old := by
  unfold referendaAfter
  cases h : s.latest.lookup old with
  | none => exact fun r hr he => by simpa [h] using indexed r hr he
  | some _ =>
    intro r hr
    obtain ⟨⟨k,a,rest⟩,_,rfl⟩ := List.mem_map.1 hr
    exact replaced_ne_old different a

theorem referenda_follow (s : Referenda) {old new : AccountId} (different : old ≠ new)
    (clear : s.openOf new = none) : s.Follow old new (referendaAfter old new s) :=
  have h := referenda_open s different clear
  ⟨clear,h.1,h.2.1,h.2.2,authorship_follows s different⟩

structure Stage where
  approvals : List AccountId
  rejections : List AccountId
  rest : Nat

structure Change where
  proposer : AccountId
  providers : List AccountId
  stages : List Stage
  rest : Nat

structure Oracle where
  feeds : Table Nat (List AccountId × Nat)
  changes : Table Nat Change
  disputes : Table Nat (AccountId × AccountId × Nat)
  stats : Table (Nat × AccountId) Nat
  observations : Table Nat (Table AccountId Nat)

def setAfter (old new : AccountId) (members : List AccountId) : List AccountId :=
  if old ∈ members then ((members.erase old) ++ [new]).eraseDups else members

def oracleAfter (o : Order) (old new : AccountId) (s : Oracle) : Oracle := Id.run do
  let rep := replace old new
  let stages := fun (st : Stage) =>
    {st with approvals := setAfter old new st.approvals, rejections := setAfter old new st.rejections}
  let mut stats := s.stats
  for ((feed,account),v) in s.stats do
    if account == old then stats := insert (erase stats (feed,old)) (feed,new) v
  return {s with
    feeds := s.feeds.map (fun (id,provs,rest) => (id,provs.map rep,rest))
    changes := s.changes.map (fun (id,c) =>
      (id, {c with proposer := rep c.proposer, providers := c.providers.map rep, stages := c.stages.map stages}))
    disputes := s.disputes.map (fun (id,a,b,rest) => (id,rep a,rep b,rest))
    stats := stats
    observations := s.observations.map (fun (window,t) =>
      (window, if (t.lookup old).isSome then remapAccount o old new t id else t))}

structure Tables where
  lane : PublicLane
  repos : Table Nat Repo
  citizens : Table AccountId Citizen
  referenda : Referenda
  gov : Gov
  oracle : Oracle
  content : Table Nat Content

def beforeBonds (o : Order) (old new : AccountId) (s : Tables) : Tables :=
  let rep := replace old new
  {s with
    lane := laneAfter o old new s.lane
    repos := s.repos.map (fun (k,r) => (k, {r with
      initiator := rep r.initiator, counterparty := rep r.counterparty,
      custodian := r.custodian.map rep}))}

def afterBonds (o : Order) (old new : AccountId) (s : Tables) : Tables := Id.run do
  let rep := replace old new
  let mut citizens := s.citizens
  if let some row := citizens.lookup old then
    citizens := insert (erase citizens old) new {row with owner := rep row.owner}
  return {s with
    citizens := citizens.map (fun (k,r) => (k, {r with owner := rep r.owner}))
    referenda := referendaAfter old new s.referenda
    gov := govAfter o old new s.gov
    oracle := oracleAfter o old new s.oracle
    content := s.content.map (fun (k,v) => (k, {v with createdBy := rep v.createdBy}))}

def after (o : Order) (old new : AccountId) (s : Tables) : Tables :=
  afterBonds o old new (beforeBonds o old new s)

theorem after_referenda (o : Order) (old new : AccountId) (s t : Tables) (same : t.referenda = s.referenda) :
    (afterBonds o old new t).referenda = referendaAfter old new s.referenda := by
  rw [← same]
  simp only [afterBonds]
  split <;> rfl

/-- The direct reference-table writes projected from the successful mutation phase. -/
def exec (o : Order) (old new : AccountId) : Prog Tables Unit := modifyFam (after o old new)

theorem exec_ok (o : Order) (old new : AccountId) (w w' : World Tables) :
    (exec o old new).run w = .ok ((),w') ↔ w' = {w with fam := after o old new w.fam} := by
  exact modifyFam_ok_iff

theorem exec_within (o : Order) (old new : AccountId) : (exec o old new).Within Effects.tables :=
  Prog.Within.modifyFam rfl _

theorem set_after_member (old new a : AccountId) (s : List AccountId) (unique : s.Nodup)
    (different : old ≠ new) : a ∈ setAfter old new s ↔
    (a ≠ old ∧ a ∈ s) ∨ (a = new ∧ old ∈ s) := by
  by_cases ho : old ∈ s <;> by_cases he : a = old <;> by_cases hn : a = new <;>
    simp_all [setAfter, List.Nodup.mem_erase_iff]

end Iroha.Isi.Account.Rekey.References
