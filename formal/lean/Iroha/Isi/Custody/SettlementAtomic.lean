import Iroha.Isi.Custody.SettlementBilateral
import Iroha.Isi.Custody.EscrowTypes

/-! Atomic whole-intent consent and prefunding. Incoming legs never enter the pre-debit budget.
Integer identities in ordered keys denote their rank in the corresponding Rust identity order. -/

namespace Iroha.Isi.Custody.Settlement.Atomic

structure Movement where
  source : AssetKey
  recipient : AccountId
  amount : Nat

structure EscrowLeg where
  source : AssetKey
  id : Escrow.Id
  beneficiary : AccountId
  amount : Nat
  conditions : List Escrow.Condition
  expiry : UInt64
  evidence : List Nat

structure Intent where
  network : Nat
  id : BusinessId
  movements : List Movement
  escrows : List EscrowLeg
  expires : {h : UInt64 // h ≠ 0}
  metadata : Nat

structure Encoding where
  decode : DecodeConsent
  intentHash : Intent → Option Nat

structure State where
  network : Nat
  height : UInt64
  receipts : BusinessId → Option Nat

def movementKey (m : Movement) : List Nat :=
  let scope := match m.source.scope with
    | .global => 0
    | .dataspace d => d.id + 1
  [m.source.account.id, m.source.definition.id, scope, m.recipient.id]

def increasing [Ord κ] (key : α → κ) : List α → Bool
  | [] | [_] => true
  | x :: y :: rest => compare (key x) (key y) == .lt && increasing key (y :: rest)

def validate (i : Intent) : Bool :=
  i.movements.length ≤ 255 &&
  i.movements.all (fun m => m.amount != 0 && m.source.account != m.recipient) &&
  increasing movementKey i.movements &&
  i.escrows.length ≤ 16 &&
  i.escrows.all (fun e => e.amount != 0 && e.source.scope == .global) &&
  increasing EscrowLeg.id i.escrows &&
  i.movements.length + i.escrows.length ≥ 1 &&
  (i.movements.any (fun m => m.source.account == i.id.owner) ||
    i.escrows.any (fun e => e.source.account == i.id.owner))

def consented (auth : Authz) (e : Encoding) (i : Intent) (a : AccountId) (h : Nat) (k : AssetKey) : Bool :=
  k.account == a || (sources e.decode auth a i.id h).contains k

def authorization (enc : Encoding) (i : Intent) (a : AccountId) : Prog State Nat := do
  let w ← view
  require (validate i) .malformed
  require (i.network == w.fam.network) .policy
  require (w.fam.height ≤ i.expires.val) .policy
  expectNone (w.fam.receipts i.id) .policy
  require (w.ledger.account a) .notFound
  let h ← expect (enc.intentHash i) .malformed
  require (i.movements.all (fun m => consented w.authz enc i a h m.source)) .unauthorized
  require (i.escrows.all (fun u => consented w.authz enc i a h u.source)) .unauthorized
  pure h

theorem authorization_iff (enc : Encoding) (i : Intent) (a : AccountId) (w w' : World State) (h : Nat) :
    (authorization enc i a).run w = .ok (h, w') ↔ validate i = true ∧ i.network = w.fam.network ∧
      w.fam.height ≤ i.expires.val ∧ w.fam.receipts i.id = none ∧ w.ledger.account a = true ∧
      enc.intentHash i = some h ∧
      (∀ m ∈ i.movements, consented w.authz enc i a h m.source) ∧
      (∀ u ∈ i.escrows, consented w.authz enc i a h u.source) ∧ w' = w := by
  isi_ok [authorization, List.all_eq_true]
  grind

/-- A sponsor may submit the carrier. Every foreign source still needs an exact match
for the complete intent, including every escrow term, in the sponsor's direct grants or roles. -/
theorem foreign_authority {enc : Encoding} {i : Intent} {a : AccountId} {w w' : World State} {h : Nat}
    (ok : (authorization enc i a).run w = .ok (h, w')) {k : AssetKey} (foreign : k.account ≠ a)
    (debited : (∃ m ∈ i.movements, m.source = k) ∨ (∃ e ∈ i.escrows, e.source = k)) :
    ∃ p, w.authz.holds a p ∧ p.name = "CanExecuteSettlement" ∧
      enc.decode p.scope = some ⟨i.id,h,k⟩ := by
  obtain ⟨_, _, _, _, _, _, hm, he, _⟩ := (authorization_iff ..).1 ok
  have hc : consented w.authz enc i a h k := by
    rcases debited with ⟨m,hin,rfl⟩ | ⟨e,hin,rfl⟩
    · exact hm m hin
    · exact he e hin
  apply sources_authority
  simpa [consented, foreign] using hc

def Budget := AssetKey → Nat

/-- Aggregate each ordinary and funding movement at its *exact* source key with checked sums.
The output is a read-only map accumulated before any ledger writes. -/
def aggregate : List Leg → Budget → Option Budget
  | [], m => some m
  | l :: ls, m => do
    let n ← checkedAdd (m l.source) l.amount
    aggregate ls (fun k => if k = l.source then n else m k)

def outbound (k : AssetKey) : List Leg → Nat
  | [] => 0
  | l :: ls => (if k = l.source then l.amount else 0) + outbound k ls

theorem aggregate_exact {legs : List Leg} {m total : Budget} (h : aggregate legs m = some total)
    (k : AssetKey) : total k = m k + outbound k legs := by
  induction legs generalizing m with
  | nil => cases h; simp [outbound]
  | cons l ls ih =>
    simp only [aggregate] at h
    cases ha : checkedAdd (m l.source) l.amount with
    | none => simp [ha] at h
    | some n =>
      simp only [ha] at h
      have v := ih h
      obtain ⟨_, rfl⟩ := checkedAdd_eq_some.mp ha
      by_cases hk : k = l.source <;> simp_all [outbound, Nat.add_assoc]

def prefunded (ledger : Ledger) (legs : List Leg) (budget : Budget) : Bool :=
  legs.all (fun leg => match ledger.bal leg.source with
    | none => false
    | some before => (checkedSub before (budget leg.source)).isSome)

/-- The pre-debit test implies coverage by starting money even for a source that receives an
earlier payment or occurs in both the ordinary and escrow funding portions of the batch. -/
theorem initial_coverage {legs : List Leg} {l : Ledger} {budget : Budget}
    (ha : aggregate legs (fun _ => 0) = some budget) (hf : prefunded l legs budget) (k : AssetKey) :
    outbound k legs ≤ l.amount k := by
  by_cases hm : ∃ leg ∈ legs, leg.source = k
  · obtain ⟨leg, hm, rfl⟩ := hm
    have hc := List.all_eq_true.mp hf leg hm
    cases hb : l.bal leg.source with
    | none => simp [hb] at hc
    | some before =>
      simp only [hb, Option.isSome_iff_exists] at hc
      obtain ⟨after, sub⟩ := hc
      have hx := (checkedSub_eq_some.mp sub).1
      simpa [aggregate_exact ha leg.source, Ledger.amount, hb] using hx
  · have hz : outbound k legs = 0 := by
      clear ha hf
      induction legs with
      | nil => rfl
      | cons x xs ih =>
        have ne : k ≠ x.source := fun e => hm ⟨x, List.mem_cons_self, e.symm⟩
        have ht : ¬ ∃ t ∈ xs, t.source = k := fun ⟨t,hin,eq⟩ => hm ⟨t,List.mem_cons_of_mem _ hin,eq⟩
        simp [outbound, ne, ih ht]
    simp [hz]

end Iroha.Isi.Custody.Settlement.Atomic
