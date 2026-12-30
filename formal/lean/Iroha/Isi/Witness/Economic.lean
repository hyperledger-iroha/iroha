import Iroha.Core.Witness
import Iroha.Isi.Governance.EconomicCatalog
import Iroha.Isi.Witness.AnonParliament

/-!
Each positive example is a fresh operation in an explicitly hypothetical, qualified environment.
These are local transition witnesses. They neither provide a release qualification nor assert
reachability from this release's genesis. The no-qualification examples use the same frames.
-/

namespace Iroha.Isi.Witness.Economic
open Iroha.Isi.Governance.Economic

def a (n : Nat) : AccountId := ⟨n⟩

def terms : Terms :=
  { id := 7, facility := 8, root := 1, sequence := 1
    manager := a 1, auditor := a 2, custodian := a 3, appeal := a 4, publisher := a 5
    funding := .subscribed, currency := ⟨1⟩, scale := 0, escrow := a 99
    administration := 180, feeCap := 20, starts := 1, review := 80, expires := 110 }

def claim : Claim := ⟨10, 110, 800, 27, 38⟩

def application : Commitment :=
  { id := 200, order := 101, mandate := 7, title := 102
    producer := a 6, buyer := a 7, supplier := a 8, inspector := a 9
    providers := [a 11, a 12], groups := [103,104,105,106], rights := 108, dealer := 600
    quoteUntil := 15, titleUntil := 70, due := 90, principal := 800, own := 200, deposits := 200
    schedule := [claim] }

def offer : Offer := ⟨200, 108, 111, 12, none, 600, 7, 70, 50⟩

def proof : Inspection := ⟨10, 110, 51, true⟩

def row : Row := { claim }

def checked : Row := {row with inspection := some proof, settlement := some (.covered, 61)}

def quoting : Loan := { c := application, rows := [row], revision := 17 }

def replies : Loan := {quoting with quotes := [(a 11, offer)], refusals := [(a 12, 23)]}

def selected : Loan := {replies with selected := some (a 11), stage := .selected}

def approved : Loan :=
  {selected with approvals := (selected.approvers terms).map fun p => (p, 24)}

def subscribed : Loan := {approved with subscribed := true, protection := 50}

def reserved : Loan := {subscribed with stage := .reserved, undrawn := 800}

def funded : Loan := {reserved with ownerPaid := true, buyerPaid := true}

def working : Loan := {funded with stage := .working}

def reviewed : Loan := {working with rows := [checked]}

def drawn : Loan :=
  {reviewed with
    rows := [{checked with paid := true}], stage := .current, undrawn := 0, outstanding := 800}

def workout : Loan := {drawn with stage := .workout, workout := some 71}

def impaired : Loan :=
  {workout with stage := .impaired, loss := some 72, outstanding := 0, protection := 0, lost := 750}

def admission : Admission :=
  { env := Anon.economicEnv
    state := {Anon.st Anon.a0 with
      production := true, candidatePolicy := false
      freeze := fun _ => some {Anon.policy with required := monetaryPipeline}}
    request := {Anon.request with content := 29, risk := 2, pipeline := monetaryPipeline}
    intern := fun s => s.due.headD 0 }

def env (height : Nat) : Env :=
  { height, root := 1, global := true, selectedModule := true, installedStorage := true
    protocol := fun p => p == a 99
    canonical := fun _ => some 1024, qualification := some 21
    receiptReadable := fun _ => true, parentsReadable := fun _ => true
    registered := fun m => m.escrow == a 99, owner := fun _ => a 1
    certificate := fun m id => m.id == 7 && id == 31
    admit := fun old p => if old == 0 && p.content == 29 then some admission else none
    commitment := fun m c => m.id == c.mandate && c == application
    selection := fun _ _ _ => 45
    observe := fun b x => if x.quarter == 1 then some (b.totals + 1) else none
    civicNeedsAdmission := fun _ => true
    civic := fun _ signer old cmd =>
      if signer == a 6 && old == 1 && cmd == 42 then some (2, 30, some (.lock 30)) else none
    account := fun b _ _ _ => some (b.totals + 1)
    bookValid := fun b => b.current.id == 7 && b.custody ≥ b.civicBalance
    encodable := fun _ _ => true }

def state (b : Option Book) (l : Option Loan) : State :=
  { books := fun k => if k == 8 then b else none
    mandates := fun k => if k == 7 then b.map (fun v => (v.current, 31)) else none
    loans := fun k => if k == 101 then l else none
    titles := fun k => if k == 102 && l.any (fun x => encumbered x.stage) then some (8,101) else none
    claims := fun k => if l.any (fun x => encumbered x.stage && x.c.schedule.any (·.id == k)) then
        some (8,101) else none
    receipts := fun _ => none, parliament := 0 }

def assets (balance : Nat) : Ledger :=
  { spec := fun d => if d == terms.currency then some ⟨some 0⟩ else none
    bal := fun k => if k == terms.key terms.escrow then some (terms.units balance)
      else if k.definition == terms.currency && k.scope == .global && k.account.id ≤ 12 then
        some (terms.units 1000) else none
    supply := fun d => if d == terms.currency then terms.units (13000 + balance) else 0
    account := fun p => p.id ≤ 12 || p == a 99 }

def auth : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def world (order : Option Loan := none) (balance : Nat := 180)
    (funded : Bool := true) (m : Terms := terms) : World State :=
  let b : Book :=
    { current := m, funded, custody := balance, live := if order.isSome then 1 else 0
      revision := 19, civic := some 1 }
  ⟨assets balance, auth, state (some b) order⟩

def empty : World State := ⟨assets 0, auth, state none none⟩

def facility (p : Nat) : Header := ⟨a p, 8, 8, 81, 7, 19⟩

def order (p : Nat) : Header := ⟨a p, 8, 101, 81, 7, 17⟩

def initial : Header := {facility 6 with prior := 0}

def motion : Motion := ⟨29, 7, 8, 1, none, [a 6], 0⟩

def observation : Observation := ⟨31, a 5, 1, 1, 20, 70, 51⟩

def disputed : Loan := {working with rows := [{row with objection := some 88}]}

def repaid : Loan := {drawn with outstanding := 0, protection := 0}

theorem CreateEconomicAttempt_ok :
    (CreateEconomicAttempt.exec (env 4) initial motion).succeeds
      empty = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "CreateEconomicAttempt" := CreateEconomicAttempt_ok

/-- Only the dedicated, qualified path can open the economic attempt. -/
example :
    let accepts := fun (x : Admission) =>
      (CreateEconomicAttempt.exec {env 4 with admit := fun _ _ => some x} initial motion).succeeds empty
    accepts {admission with request := {admission.request with risk := 0}} = false ∧
    accepts {admission with request := {admission.request with pipeline := [.rules, .policy]}} = false ∧
    accepts {admission with state := {admission.state with limit := some 1}} = false ∧
    accepts {admission with state := {admission.state with production := false}} = false ∧
    accepts {admission with env := Anon.env} = false ∧
    accepts {admission with env := {admission.env with initialFrameBytes := fun _ => 2^40}} = false := by
  decide +kernel

example : (CreateEconomicAttempt.exec (env 4) initial {motion with attempt := 1}).succeeds
    empty = false := by decide +kernel
example : (CreateEconomicAttempt.exec (env 4) initial {motion with recusals := []}).succeeds
    empty = false := by decide +kernel

/-- A serviced book at revision 19 still has mandate 7 at sequence 1. -/
def renewal : Motion := {motion with mandate := 9, sequence := 2, predecessor := some 7}

def renewHeader : Header := {facility 6 with mandate := 9}

example : (CreateEconomicAttempt.exec (env 4) renewHeader renewal).succeeds (world) = true :=
  by decide +kernel
example : (CreateEconomicAttempt.exec (env 4) {renewHeader with prior := 1} renewal).succeeds
    (world) = false := by decide +kernel
example : (CreateEconomicAttempt.exec (env 4) renewHeader {renewal with sequence := 20}).succeeds
    (world) = false := by decide +kernel

theorem FundAdministration_ok :
    (FundAdministration.exec (env 8) (facility 1) ()).succeeds
      (world none 0 false) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "FundAdministration" := FundAdministration_ok

theorem Apply_ok :
    (Apply.exec (env 8) {order 6 with prior := 0} application).succeeds
      (world) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Apply" := Apply_ok

theorem Quote_ok :
    (Quote.exec (env 11) (order 11) offer).succeeds
      (world (some quoting)) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Quote" := Quote_ok

theorem Refuse_ok :
    (Refuse.exec (env 11) (order 12) 23).succeeds
      (world (some quoting)) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Refuse" := Refuse_ok

theorem Choose_ok :
    (Choose.exec (env 16) (order 6) (a 11)).succeeds
      (world (some replies)) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Choose" := Choose_ok

theorem Decline_ok :
    (Decline.exec (env 16) (order 6) ()).succeeds
      (world (some selected)) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Decline" := Decline_ok

theorem Approve_ok :
    (Approve.exec (env 17) (order 9) (45,24)).succeeds
      (world (some selected)) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Approve" := Approve_ok

theorem Subscribe_ok :
    (Subscribe.exec (env 18) (order 11) ()).succeeds
      (world (some approved)) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Subscribe" := Subscribe_ok

theorem Reserve_ok :
    (Reserve.exec (env 19) (order 1) ()).succeeds
      (world (some subscribed) 1030) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Reserve" := Reserve_ok

theorem Deposit_ok :
    (Deposit.exec (env 20) (order 6) ()).succeeds
      (world (some reserved) 1030) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Deposit" := Deposit_ok

theorem Start_ok :
    (Start.exec (env 21) (order 1) ()).succeeds
      (world (some funded) 1430) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Start" := Start_ok

theorem Inspect_ok :
    (Inspect.exec (env 27) (order 9) proof).succeeds
      (world (some working) 1030) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Inspect" := Inspect_ok

theorem Dispute_ok :
    (Dispute.exec (env 28) (order 8) (10,88)).succeeds
      (world (some working) 1030) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Dispute" := Dispute_ok

theorem Resolve_ok :
    (Resolve.exec (env 28) (order 4) proof).succeeds
      (world (some disputed) 1030) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Resolve" := Resolve_ok

theorem Reconcile_ok :
    (Reconcile.exec (env 29) (order 3) (10,.covered,61)).succeeds
      (world (some working) 1030) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Reconcile" := Reconcile_ok

theorem Release_ok :
    (Release.exec (env 30) (order 1) 10).succeeds
      (world (some reviewed) 1030) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Release" := Release_ok

theorem Expire_ok :
    (Expire.exec (env 39) (order 12) ()).succeeds
      (world (some working) 1030) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Expire" := Expire_ok

theorem Repay_ok :
    (Repay.exec (env 40) (order 7) 800).succeeds
      (world (some drawn) 230) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Repay" := Repay_ok

theorem PayFee_ok :
    (PayFee.exec (env 41) (order 6) ()).succeeds
      (world (some repaid)) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "PayFee" := PayFee_ok

theorem Workout_ok :
    (Workout.exec (env 91) (order 1) 71).succeeds
      (world (some drawn) 230) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Workout" := Workout_ok

theorem WriteOff_ok :
    (WriteOff.exec (env 92) (order 2) (73,800,50)).succeeds
      (world (some workout) 230) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "WriteOff" := WriteOff_ok

theorem Recover_ok :
    (Recover.exec (env 93) (order 12) (72,100)).succeeds
      (world (some impaired)) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Recover" := Recover_ok

theorem Observe_ok :
    (Observe.exec (env 30) (facility 5) observation).succeeds
      (world) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Observe" := Observe_ok

theorem Civic_ok :
    (Civic.exec (env 25) (facility 6) 42).succeeds
      (world) = true := by decide +kernel
witness "iroha.governance.economics.execute.v1" / "Civic" := Civic_ok

/-- The same immutable receipt survives a retry, including when qualification is absent. -/
def retry : World State :=
  let w := world (some reviewed) 1030
  let request := (order 1).request (.release 10)
  {w with fam := {w.fam with receipts := fun k => if k == 81 then some request else none}}

def absent : Env := {env 30 with qualification := none}

example : (CreateEconomicAttempt.exec absent initial motion).succeeds empty = false := by decide +kernel
example : (Release.exec absent (order 1) 10).succeeds (world (some reviewed) 1030) = false :=
  by decide +kernel
example : (Release.exec absent (order 1) 10).succeeds retry = true := by decide +kernel
example : (Release.exec absent (order 2) 10).succeeds retry = false := by decide +kernel
example : (Release.exec absent (order 1) 11).succeeds retry = false := by decide +kernel
example : (Release.exec {absent with selectedModule := false} (order 1) 10).succeeds retry = false :=
  by decide +kernel
example : (Release.exec {absent with installedStorage := false} (order 1) 10).succeeds retry = false :=
  by decide +kernel
example : (Release.exec (env 30) (order 2) 10).succeeds (world (some reviewed) 1030) = false :=
  by decide +kernel
example : (Release.exec (env 30) (order 1) 10).succeeds (world (some disputed) 1030) = false :=
  by decide +kernel
example : (Release.exec (env 30) (order 1) 10).succeeds (world (some reviewed) 180) = false :=
  by decide +kernel
example : (Subscribe.exec (env 18) (order 11) ()).succeeds (world (some selected)) = false :=
  by decide +kernel
example : (Deposit.exec (env 20) {order 6 with prior := 16} ()).succeeds
    (world (some reserved) 1030) = false := by decide +kernel

-- The first claim opens at 27. Neither the title nor the quote expires until 70.
example : (Subscribe.exec (env 27) (order 11) ()).succeeds (world (some approved)) = true :=
  by decide +kernel
example : (Subscribe.exec (env 28) (order 11) ()).succeeds (world (some approved)) = false :=
  by decide +kernel
example : (Reserve.exec (env 27) (order 1) ()).succeeds (world (some subscribed) 1030) = true :=
  by decide +kernel
example : (Reserve.exec (env 28) (order 1) ()).succeeds (world (some subscribed) 1030) = false :=
  by decide +kernel
example : (Expire.exec (env 27) (order 12) ()).succeeds (world (some subscribed) 1030) = false :=
  by decide +kernel
example : (Expire.exec (env 28) (order 12) ()).succeeds (world (some subscribed) 1030) = true :=
  by decide +kernel
example :
    let b : Book := { current := terms, revision := 19 }
    (expire b terms subscribed 28).map Prod.snd = some [.pay (a 11) 850] := by rfl
example :
    let short := {terms with review := 22}
    let b : Book := { current := short, revision := 19 }
    ((expire b short subscribed 22).isNone &&
      (expire b short subscribed 23).isSome) = true := by decide +kernel

def occupied : World State :=
  let w := world (some subscribed) 1030
  {w with fam := {w.fam with titles := fun _ => some (9, 20)}}

example : (Reserve.exec (env 19) (order 1) ()).succeeds occupied = false := by decide +kernel

/-- A distinct title cannot revive a claim already bound to a different order. -/
def foreignClaim (l : Loan) (balance : Nat) : World State :=
  let w := world (some l) balance
  {w with fam := {w.fam with claims := fun k => if k == 10 then some (9,20) else none}}

example : (Subscribe.exec (env 18) (order 11) ()).succeeds
    (foreignClaim approved 180) = false := by decide +kernel
example : (Reserve.exec (env 19) (order 1) ()).succeeds
    (foreignClaim subscribed 1030) = false := by decide +kernel
example : (Release.exec (env 30) (order 1) 10).succeeds
    (foreignClaim reviewed 1030) = false := by decide +kernel
example :
    (match (Reserve.exec (env 27) (order 1) ()).run (world (some subscribed) 1030) with
     | .ok (_, w) => w.fam.titles 102 == some (8,101) && w.fam.claims 10 == some (8,101)
     | .error _ => false) = true := by decide +kernel

example : (Apply.exec (env 8) {order 6 with prior := 0} application).succeeds
    (world none 180 true {terms with funding := .purchase}) = false := by decide +kernel
example : (Choose.exec (env 28) (order 6) (a 11)).succeeds
    (world (some replies)) = false := by decide +kernel
/-- Review closes admission, while the parties can still fund and start a reservation. -/
def reviewedTerms := {terms with review := 19}

example : (Expire.exec (env 20) (order 12) ()).succeeds
    (world (some subscribed) 1030 true reviewedTerms) = true := by decide +kernel
example : (Deposit.exec (env 20) (order 6) ()).succeeds
    (world (some reserved) 1030 true reviewedTerms) = true := by decide +kernel
example : (Start.exec (env 21) (order 1) ()).succeeds
    (world (some funded) 1430 true reviewedTerms) = true := by decide +kernel
example : (Reconcile.exec (env 38) (order 3) (10,.expired,61)).succeeds
    (world (some working) 1030) = false := by decide +kernel
example : (Reconcile.exec (env 39) (order 3) (10,.expired,61)).succeeds
    (world (some working) 1030) = true := by decide +kernel

/-- A missed start cancels even later milestones. Work already started keeps them live. -/
example :
    let schedule := [{claim with amount := 300}, ⟨11,111,500,40,52⟩]
    let l := {reserved with c := {application with schedule}, rows := schedule.map fun c => {claim := c}}
    let b : Book := {current := terms, revision := 19}
    (expire b terms l 39).map (·.1.undrawn) = some 0 ∧
    (expire b terms {l with stage := .working} 39).map (·.1.undrawn) = some 500 := by decide +kernel

/-- Productive principal issues only to the supplier. Repayment retires the borrowed units. -/
def productive := {terms with funding := Funding.productive}

example : (Release.exec (env 30) (order 1) 10).succeeds
    (world (some reviewed) 230 true productive) = true := by decide +kernel
example : (Release.exec {env 30 with owner := fun _ => a 3} (order 1) 10).succeeds
    (world (some reviewed) 230 true productive) = false := by decide +kernel
example : (Repay.exec (env 40) (order 7) 800).succeeds
    (world (some drawn) 230 true productive) = true := by decide +kernel

/-- Changing a productive facility's manager requires a separately terminated head. -/
example :
    let b : Book := { current := productive, revision := 19, live := 1 }
    let next := {productive with id := 9, sequence := 2}
    let other := {next with manager := a 10}
    (b.allowsManager .amend next && !b.allowsManager .amend other &&
      !b.allowsManager .transfer other &&
      ({b with terminated := true}).allowsManager .transfer other) = true := by decide +kernel

/-- A transferred facility cannot release a withdrawn predecessor's principal. Its
outstanding title can still be unwound without waiting for the old deadline. -/
def transferred : World State :=
  let w := world (some reviewed) 1030
  let successor := {terms with id := 9, sequence := 3, manager := a 10}
  let books := fun k => (w.fam.books k).map fun b =>
    {b with current := successor, terminatedThrough := 2}
  let mandates := fun k => if k == 9 then some (successor, 32) else w.fam.mandates k
  {w with fam := {w.fam with books, mandates}}

def successorEnv : Env :=
  {env 30 with
    certificate := fun m id => (m.id == 7 && id == 31) || (m.id == 9 && id == 32)
    bookValid := fun b => b.current.id == 9 && b.custody ≥ b.civicBalance}

example : (Release.exec successorEnv (order 1) 10).succeeds transferred = false := by decide +kernel
example : (Expire.exec successorEnv (order 12) ()).succeeds transferred = true := by decide +kernel

/-- Final recovery closes the order and releases its title, while preserving
the loss record. A recovery cannot earn a fee for performance. -/
example :
    (match (Recover.exec (env 93) (order 12) (72,750)).run (world (some impaired)) with
     | .ok (_, w) =>
       (w.fam.titles 102).isNone && w.fam.claims 10 == some (8,101) &&
       (w.fam.loans 101).any (fun l =>
         l.stage == .closed && l.loss == some 72 && l.recovered == 750 && l.lost == 750)
     | .error _ => false) = true := by decide +kernel

example :
    let covered := {workout with protection := 800}
    (match (WriteOff.exec (env 92) (order 2) (73,800,800)).run (world (some covered) 980) with
     | .ok (_, w) => (w.fam.titles 102).isNone &&
       (w.fam.loans 101).any (fun l => l.stage == .closed && l.loss == some 81)
     | .error _ => false) = true := by decide +kernel

example :
    let w := world (some reviewed) 230 true productive
    let l := {w.ledger with account := fun p => p != a 8 && w.ledger.account p}
    (Release.exec (env 30) (order 1) 10).succeeds {w with ledger := l} = false := by decide +kernel

/-- Only the one-unit increase consumes room when escrow moves from 12 to 13. -/
def nearLimit (gross : Nat) : World State :=
  let w := world none gross
  let books := fun k => (w.fam.books k).map fun b => {b with civicBalance := 12}
  {w with fam := {w.fam with books}}

def addOne : Env :=
  {env 25 with civic := fun _ _ _ _ => some (2, 13, some (.lock 1))}

example : (Civic.exec addOne (facility 6) 42).succeeds (nearLimit (2^64 - 2)) = true :=
  by decide +kernel
example : (Civic.exec addOne (facility 6) 42).succeeds (nearLimit (2^64 - 1)) = false :=
  by decide +kernel

/-- Deferred reads cannot be mistaken for absent rows. A retry does not need
to decode facility or order state a second time. -/
example : (Release.exec {env 30 with receiptReadable := fun _ => false} (order 1) 10).succeeds
    retry = false := by decide +kernel
example : (Release.exec {env 30 with parentsReadable := fun _ => false} (order 1) 10).succeeds
    retry = true := by decide +kernel
example : (CreateEconomicAttempt.exec {env 4 with parentsReadable := fun _ => false}
    initial motion).succeeds empty = false := by decide +kernel

end Iroha.Isi.Witness.Economic
