import FastpqCaptureLedger

/-! The three FnOnce bodies used by consume_matching. The projected MIR
tests the discriminant before projecting a variant. Retirement additionally
requires a present and identical incarnation. Equality of account, definition,
scope and token fields is interpreted on their typed ledger projections.
The functions are total on these values. An absent field or a jump outside
the table yields no result. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn consume_balance(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn consume_supply(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn consume_retirement(
namespace Fastpq.Security.PermitKey
open WritePermits (WorldKey)
open TransferWire (Definition)
open SourceAdmission (Hash)
set_option maxHeartbeats 600000

inductive Closure where
  | balance (k : GrantLookup.Key)
  | supply (d : Definition)
  | retire (d : Definition) (t : Option Hash)

inductive Block where
  | variant (id hit miss : Nat)
  | assign (result : Bool) (next : Nat)
  | balance (next : Nat)
  | supply (next : Nat)
  | retirement (next : Nat)
  | incarnation (next : Nat)
  | branch (no yes : Nat)
  | ret

def balanceCode : List Block :=
  [.variant 0 2 1,
   .assign false 5,
   .balance 3,
   .branch 1 4,
   .assign true 5,
   .ret]

def retireCode : List Block :=
  [.variant 2 2 1,
   .assign false 7,
   .retirement 3,
   .branch 1 4,
   .incarnation 5,
   .branch 1 6,
   .assign true 7,
   .ret]

def supplyCode : List Block :=
  [.variant 1 2 1,
   .assign false 5,
   .supply 3,
   .branch 1 4,
   .assign true 5,
   .ret]

def tag : WorldKey → Nat
  | .balance _ => 0
  | .supply _ => 1
  | .retire _ => 2

def run (c : Closure) (w : WorldKey) (code : List Block) : Nat → Nat → Bool → Option Bool
  | 0,_,_ => none
  | fuel+1,pc,test =>
    let step := run c w code fuel
    match code[pc]? with
    | none => none
    | some (.variant id hit miss) => step (if tag w = id then hit else miss) test
    | some (.assign b k) => step k b
    | some (.branch no yes) => step (if test then yes else no) test
    | some .ret => some test
    | some (.balance k) =>
      match c,w with
      | .balance a,.balance b =>
        step k (decide (b.account = a.account) && decide (b.definition = a.definition)
          && decide (b.scope = a.scope))
      | _,_ => none
    | some (.supply k) =>
      match c,w with
      | .supply a,.supply b => step k (decide (b = a))
      | _,_ => none
    | some (.retirement k) =>
      match c,w with
      | .retire a _,.retire b => step k (decide (b.definition = a))
      | _,_ => none
    | some (.incarnation k) =>
      match c,w with
      | .retire _ t,.retire b => step k (decide (some b.token = t))
      | _,_ => none

def eval (c : Closure) (w : WorldKey) :=
  run c w (match c with
    | .balance _ => balanceCode
    | .supply _ => supplyCode
    | .retire _ _ => retireCode) 8 0 false

def bind : WorldKey → Closure
  | .balance k => .balance k
  | .supply d => .supply d
  | .retire a => .retire a.definition (some a.token)

theorem balance (a b : GrantLookup.Key) :
    eval (.balance a) (.balance b) = some (decide (b = a)) := by
  let t := decide (b.account = a.account) && decide (b.definition = a.definition)
    && decide (b.scope = a.scope)
  have eq : t = decide (b = a) := by
    apply Bool.eq_iff_iff.mpr
    cases a; cases b
    simp only [t,Bool.and_eq_true,decide_eq_true_eq,GrantLookup.Key.mk.injEq,and_assoc]
  change run (.balance a) (.balance b) balanceCode 5 (if t then 4 else 1) t = _
  rw [eq]
  cases decide (b = a) <;> rfl

theorem supply (a b : Definition) :
    eval (.supply a) (.supply b) = some (decide (b = a)) := by
  change run (.supply a) (.supply b) supplyCode 5
    (if decide (b = a) then 4 else 1) (decide (b = a)) = _
  cases decide (b = a) <;> rfl

theorem retired (d : Definition) (t : Option Hash) (a : FundedKey.Asset) :
    eval (.retire d t) (.retire a) = some (decide (a.definition = d ∧ some a.token = t)) := by
  change run (.retire d t) (.retire a) retireCode 5
    (if decide (a.definition = d) then 4 else 1) (decide (a.definition = d)) = _
  by_cases eq : a.definition = d
  · simp only [eq,decide_true,↓reduceIte,true_and]
    change run (.retire d t) (.retire a) retireCode 3 (if decide (some a.token = t) then 6 else 1)
      (decide (some a.token = t)) = _
    cases decide (some a.token = t) <;> rfl
  · simp only [eq,decide_false,Bool.false_eq_true,↓reduceIte,false_and]
    rfl

theorem missing (d : Definition) (w : WorldKey) :
    eval (.retire d none) w = some false := by
  cases w with
  | retire a => simp [retired]
  | _ => rfl

theorem agrees (w k : WorldKey) : eval (bind k) w = some (decide (w = k)) := by
  cases k <;> cases w <;> try rfl
  · simp only [bind,balance,WorldKey.balance.injEq]
  · simp only [bind,supply,WorldKey.supply.injEq]
  · rename_i a b
    cases a;cases b
    simp only [bind,retired,Option.some.injEq,WorldKey.retire.injEq,FundedKey.Asset.mk.injEq]

end Fastpq.Security.PermitKey
