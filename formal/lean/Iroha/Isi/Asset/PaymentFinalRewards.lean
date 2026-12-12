import Iroha.Isi.Asset.PaymentRegistry

/-! Post-authentication reward credit of validation_fee_rewards::credit_collected_fee.
The caller supplies the registry after its Parliament proposal/attempt and pinned-network-XOR
verification. This component covers selection and custody, the closed-history cutoff and the
two checked counter writes. Pending/ and State keys are outside the immutable history journal's
prefix set. The distinct block-wide fee-evidence collector follows the credit loop. -/
namespace Iroha.Isi.Asset.PaymentFinal.Rewards
open Iroha.Isi.Registry.Metadata.Retail (Conversion Custody)

structure Counters where
  pending : Nat := 0
  reservedXor : Nat := 0
  nextAllocation : Nat := 0
  nextClaim : Nat := 0
  lastConversion : Option Nat := none
  lastAttempt : Option Nat := none
  lastAttemptHeight : Nat := 0
  day : Nat := 0
  convertedToday : Nat := 0
  serviceHeight : Nat := 0
  deriving DecidableEq, Inhabited

structure State where
  through : Except Err (Option Nat)
  totals : Nat → Except Err (Option Counters)
  perMonth : Nat → Except Err (Option Nat)
  /-- The canonical path includes contract hash, custody encoding hash and leaf suffix. -/
  totalKey : Custody → Option Nat
  monthKey : Custody → Nat → Option Nat
  totalFrame : Counters → Bool
  monthFrame : Nat → Bool

structure Credit where
  policy : Policy
  period : Nat
  collected : Nat

def writeCredit (s : State) (custody : Custody) (period n : Nat) : Except Err State := do
  let tk ← lookup (s.totalKey custody) .malformed
  let total := (← s.totals tk).getD {}
  let mk ← lookup (s.monthKey custody period) .malformed
  let amount := (← s.perMonth mk).getD 0 + n
  check (amount < 2^64) .arithmetic
  let updated := {total with pending := total.pending + n}
  check (updated.pending < 2^128) .arithmetic
  check (s.monthFrame amount) .malformed
  check (s.totalFrame updated) .malformed
  return {s with
    perMonth := replace s.perMonth mk (.ok (some amount))
    totals := replace s.totals tk (.ok (some updated))}

def credit (s : State) (accepted : Option Registry) (height : Nat) (c : Credit) : Except Err State := do
  if c.collected == 0 then return s
  check ((← s.through).all (· < c.period))
  let reg ← lookup accepted .policy
  let b ← lookup (reg.payouts.reverse.find? fun x => decide (x.cert.height.toNat < height)) .policy
  check (b.custody == c.policy.custody)
  writeCredit s b.custody c.period c.collected

def eventLoop (s : State) (accepted : Option Registry) (height : Nat) (queue : List Credit) : Except Err State :=
  queue.foldlM (init := s) fun curr c => credit curr accepted height c

theorem zero_credit (s reg h c) (nothing : c.collected = 0) : credit s reg h c = .ok s := by
  simp [credit,nothing,Pure.pure,Except.pure]

theorem write_exact {s custody period n next} (ok : writeCredit s custody period n = .ok next) :
    ∃ tk mk old m, s.totalKey custody = some tk ∧ s.monthKey custody period = some mk ∧
      s.totals tk = .ok old ∧ s.perMonth mk = .ok m ∧
      next.totals tk = .ok (some {(old.getD {}) with pending := (old.getD {}).pending + n}) ∧
      next.perMonth mk = .ok (some (m.getD 0 + n)) ∧ m.getD 0 + n < 2^64 ∧
      (old.getD {}).pending + n < 2^128 := by
  cases ht : s.totalKey custody with
  | none => simp [writeCredit,ht,lookup,Bind.bind,Except.bind] at ok
  | some tk =>
    cases ht' : s.totals tk with
    | error e => simp [writeCredit,ht,ht',lookup,Bind.bind,Except.bind] at ok
    | ok old =>
      cases hm : s.monthKey custody period with
      | none => simp [writeCredit,ht,ht',hm,lookup,Bind.bind,Except.bind] at ok
      | some mk =>
        cases hm' : s.perMonth mk with
        | error e => simp [writeCredit,ht,ht',hm,hm',lookup,Bind.bind,Except.bind] at ok
        | ok m =>
          refine ⟨tk,mk,old,m,rfl,rfl,ht',hm',?_⟩
          simp only [writeCredit,ht,ht',hm,hm',lookup,Option.elim,Bind.bind,Except.bind,
            check,Pure.pure,Except.pure] at ok
          repeat first | split at ok | contradiction
          cases ok
          simp [replace]
          grind

end Iroha.Isi.Asset.PaymentFinal.Rewards
