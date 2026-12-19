import Iroha.Isi.Account.AliasPolicy
import Iroha.Isi.Asset.NumericTransfer

/-! Lease rent, quote guards and fee-bearing renewal. Charging uses the native numeric
transfer program, including implicit destination admission, maintenance and its transcript.
`burnedBy` includes an implicit account-creation fee if the policy burns it. -/
namespace Iroha.Isi.Account.Alias.Rent

abbrev NumericState := Iroha.Isi.Asset.Numeric.State
abbrev moveEffects := Iroha.Isi.Asset.Numeric.transferClass

structure State where
  leases : Leases
  payment : NumericState
  /-- Canonical parsing/rendering of a selector payload under its supplied SNS namespace. -/
  canonical : Nat → String → Option String

def paymentLens : Lens State NumericState where
  get := State.payment
  put s n := {s with payment := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

structure Guard where
  deadline : Nat
  version : Nat
  asset : AssetDefId
  cap : Nat

structure Quote where
  selector : Selector
  tier : Nat
  asset : AssetDefId
  collector : AccountId
  amount : Nat
  expiry : Nat
  grace : Nat
  redemption : Nat

def pinned (w : World State) (suffix : Nat) : Check Unit := do
  let s := w.fam.leases
  let fee ← need (if s.initialGenesis then s.genesisFee else s.originalFee) .policy
  let p ← Policy.read s suffix
  let literal := s.canonicalAsset fee
  check (p.asset == literal)
  check (p.pricing.all (fun t => t.paymentAsset == literal))
  check ((w.ledger.spec fee).isSome) .notFound

def canonicalMutable (s : State) (sel : Selector) : Check Selector := do
  check (sel.version == 1) .malformed
  check ([acct,dom,ds].contains sel.suffix) .malformed
  let text ← need (s.canonical sel.suffix sel.label) .malformed
  check (sel.suffix != ds || text != "universal")
  return {sel with label := text}

def tierById (p : Policy) (sel : Selector) (id : Nat) : Check Tier := do
  let tier ← need (p.pricing.find? (·.id == id)) .policy
  check ((← need tier.regex .malformed).matches sel.label)
  return tier

def terms (p : Policy) (t : Tier) (years : Nat) : Check Unit := do
  let lo := max p.minYears t.minYears
  let hi := min p.maxYears t.maxYears
  check (lo ≤ hi)
  check (lo ≤ years && years ≤ hi)

def makeQuote (s : Leases) (sel : Selector) (p : Policy) (t : Tier)
    (years base : Nat) : Check Quote := do
  terms p t years
  let price := t.price * years
  check (representable price) .arithmetic
  let asset ← need (s.decodeAsset p.asset) .malformed
  let endTime := satTime base (years*year)
  let grace := satTime endTime (p.graceDays*86400000)
  return ⟨sel,t.id,asset,p.collector,price,endTime,grace,satTime grace (p.redemptionDays*86400000)⟩

def guardQuote (s : Leases) (q : Quote) (g : Guard) : Check Unit := do
  check (s.directory.now ≤ g.deadline)
  let p ← Policy.read s q.selector.suffix
  check (p.version == g.version)
  check (q.asset == g.asset)
  check (q.amount ≤ g.cap)

def renewQuote (s : State) (input : Selector) (old goal : Nat) : Check (Record × Quote) := do
  let l := s.leases
  let sel ← canonicalMutable s input
  let p ← Policy.read l sel.suffix
  check p.active
  let r ← need (← l.directory.record sel)
  match r.effective l.directory.now with
  | .tombstone _ | .frozen _ => throw .policy
  | _ => pure ()
  check (r.expiry == old)
  check (old ≤ goal)
  let extension := goal-old
  check (extension != 0 && extension % year == 0)
  let years := extension / year
  check (years ≤ 255)
  let t ← tierById p r.selector r.tier
  let q ← makeQuote l sel p t years old
  check (q.expiry == goal)
  return (r,q)

def charge (a : AccountId) (q : Quote) : Prog State Unit :=
  (Iroha.Isi.Asset.Numeric.Transfer.exec a ⟨a,q.asset,.global⟩ q.collector q.amount).lift paymentLens

def Charged (a : AccountId) (q : Quote) (w m : World State) : Prop :=
  ∃ v, Iroha.Isi.Asset.Numeric.Transfer.Transition a ⟨a,q.asset,.global⟩ q.collector q.amount
    ⟨w.ledger,w.authz,w.fam.payment⟩ v ∧
    m = ⟨v.ledger,v.authz,{w.fam with payment := v.fam}⟩

theorem charge_ok (a q) (w m : World State) (u : Unit) :
    (charge a q).run w = .ok (u,m) ↔ Charged a q w m := by
  cases u
  unfold charge Charged
  rw [Prog.run_lift]
  generalize he : (Iroha.Isi.Asset.Numeric.Transfer.exec a _ _ _).run _ = value
  cases value with
  | error e =>
    constructor
    · intro h; cases h
    · rintro ⟨v,h,_⟩
      have eq := (Iroha.Isi.Asset.Numeric.Transfer.ok ..).mpr h
      rw [show (Iroha.Isi.Asset.Numeric.Transfer.exec a _ _ _).run ⟨w.ledger,w.authz,w.fam.payment⟩ = _ from he] at eq
      cases eq
  | ok pair =>
    obtain ⟨u,v⟩ := pair
    cases u
    have eq : (Iroha.Isi.Asset.Numeric.Transfer.exec a _ _ _).run
        ⟨w.ledger,w.authz,w.fam.payment⟩ = .ok ((),v) := he
    constructor
    · intro h; cases h; exact ⟨v,(Iroha.Isi.Asset.Numeric.Transfer.ok ..).mp eq,rfl⟩
    · rintro ⟨v',h,rfl⟩
      have h' := (Iroha.Isi.Asset.Numeric.Transfer.ok ..).mpr h
      rw [eq] at h'; cases h'; rfl

theorem charge_within (a q) : (charge a q).Within moveEffects :=
  Prog.Within.lift paymentLens (Iroha.Isi.Asset.Numeric.Transfer.within a ⟨a,q.asset,.global⟩ q.collector q.amount)

def storeRecord (d : Directory) (r : Record) : Directory :=
  let key := d.key r.selector
  let rows := (key,some r) :: d.rows.filter (fun e => e.1 != key)
  {d with rows := rows.mergeSort (fun a b => a.1.1 < b.1.1 || (a.1.1 == b.1.1 && a.1.2 ≤ b.1.2))}

def renewed (s : State) (r : Record) (q : Quote) : State :=
  let updated := {r with expiry := q.expiry, grace := q.grace, redemption := q.redemption,
                         status := r.effective s.leases.directory.now}
  let finalRecord := {updated with status := updated.effective s.leases.directory.now}
  {s with leases := {s.leases with directory := storeRecord s.leases.directory finalRecord}}

def exec (a : AccountId) (t : Target) (old goalTime : Nat) (g : Guard) : Prog State Unit := do
  let w ← view
  let d := w.fam.leases.directory
  let row ← readResult (d.active t)
  require (row.owner == a || t.management w.authz a) .unauthorized
  require (row.expiry == old) .policy
  let sel ← readResult (d.selector t)
  readResult (pinned w sel.suffix)
  let (_,q) ← readResult (renewQuote w.fam sel old goalTime)
  readResult (guardQuote w.fam.leases q g)
  charge a q
  let m ← view
  -- The charged native payment has equal gross and net amounts and the quoted asset.
  let (r,q') ← readResult (renewQuote m.fam sel old goalTime)
  require (q.asset == q'.asset && q'.amount ≤ q.amount) .policy
  setFam (renewed m.fam r q')

def Accepted (a : AccountId) (t : Target) (old goalTime : Nat) (g : Guard)
    (w w' : World State) : Prop :=
  ∃ row sel pre m post,
    w.fam.leases.directory.active t = .ok row ∧ (row.owner = a ∨ t.management w.authz a = true) ∧
    row.expiry = old ∧ w.fam.leases.directory.selector t = .ok sel ∧ pinned w sel.suffix = .ok () ∧
    renewQuote w.fam sel old goalTime = .ok pre ∧ guardQuote w.fam.leases pre.2 g = .ok () ∧
    Charged a pre.2 w m ∧ renewQuote m.fam sel old goalTime = .ok post ∧ pre.2.asset = post.2.asset ∧
    post.2.amount ≤ pre.2.amount ∧ w' = {m with fam := renewed m.fam post.1 post.2}

theorem exec_ok (a t old goalTime g) (w w' : World State) :
    (exec a t old goalTime g).run w = .ok ((),w') ↔ Accepted a t old goalTime g w w' := by
  isi_ok [exec,Accepted,readResult_ok,charge_ok]
  have hu (v : Check Unit) : (∃ u, v = .ok u) ↔ v = .ok () := by grind
  simp only [hu, Prod.exists]

theorem within (a t old goalTime g) : (exec a t old goalTime g).Within moveEffects := by
  unfold exec; effects [readResult_within,charge_within]

theorem authority (a t old goalTime g) (w w' : World State) (h : (exec a t old goalTime g).run w = .ok ((),w')) :
    ∃ r, w.fam.leases.directory.active t = .ok r ∧ (r.owner = a ∨ t.management w.authz a = true) ∧
      r.expiry = old := by
  obtain ⟨r,_,_,_,_,hr,ha,he,_⟩ := (exec_ok ..).mp h
  exact ⟨r,hr,ha,he⟩

theorem accountSupply {σ : Type} {p : Prog σ Unit} (eff : p.Within moveEffects)
    {w w'} (h : p.run w = .ok ((),w')) (d : AssetDefId) :
    w'.ledger.supply d + burnedBy d (p.trace w) = w.ledger.supply d := by
  have allowed := eff.trace_allows w
  have noMint (xs : List LedgerEvent) (all : ∀ e ∈ xs, e.minted d = 0) : mintedBy d xs = 0 := by
    induction xs with
    | nil => rfl
    | cons e xs ih =>
      change e.minted d + mintedBy d xs = 0
      rw [all e List.mem_cons_self, ih (fun e h => all e (List.mem_cons_of_mem _ h))]
  have hm : mintedBy d (p.trace w) = 0 := by
    apply noMint
    intro e he
    have := allowed e he
    cases e <;> simp_all [moveEffects,Iroha.Isi.Asset.Numeric.transferClass,Effects.allows,LedgerEvent.minted]
  have hr : ∀ e ∈ p.trace w, e.retires d = false := by
    intro e he
    have := allowed e he
    cases e <;> simp_all [moveEffects,Iroha.Isi.Asset.Numeric.transferClass,Effects.allows,LedgerEvent.retires]
  simpa [hm] using run_supply h d hr

theorem conservation (a t old goalTime g) (w w' : World State)
    (h : (exec a t old goalTime g).run w = .ok ((),w')) (d : AssetDefId) :
    w'.ledger.supply d + burnedBy d ((exec a t old goalTime g).trace w) = w.ledger.supply d :=
  accountSupply (within ..) h d

isi "iroha.alias.lease.renew" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sns.rs::impl Execute for RenewAliasLease",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn ensure_active_alias_record(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn ensure_original_policy_payment_asset(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn charge_sns_quote(",
    "crates/iroha_core/src/sns.rs::pub fn quote_resolved_name_renewal(",
    "crates/iroha_core/src/sns.rs::pub(crate) fn renew_resolved_name(",
    "crates/iroha_core/src/sns.rs::fn lease_quote(",
    "crates/iroha_core/src/sns.rs::fn resolved_renewal_term_years(",
    "crates/iroha_core/src/alias_setup.rs::pub fn validate_alias_quote_guard(",
    "crates/iroha_core/src/sns.rs::fn validate_payment_for_term(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_user_numeric_asset_transfer("]
  model := exec
  characterization := [exec_ok]
  authority := [authority]
  effects := [within]
  conservation := [conservation]

end Iroha.Isi.Account.Alias.Rent
