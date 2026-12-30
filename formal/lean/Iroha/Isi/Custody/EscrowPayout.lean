import Iroha.Isi.Custody.EscrowState
import Iroha.Isi.Custody.ConditionalTerms

/-! Ordered custody disbursements in the movement projection. The underlying asset
kernel's outstanding modelling obligations are documented in Movement.lean. -/
namespace Iroha.Isi.Custody.Escrow

abbrev Legs := List (AccountId × Nat)

def payLegs (s : State) (r : Row) : Legs → Prog State Unit
  | [] => pure ()
  | (dst,q) :: tail => do
    retained s r dst q
    payLegs s r tail

def Payments (s : State) (r : Row) : Legs → Ledger → Ledger → Prop
  | [], l, l' => l' = l
  | (a,q)::rest, l, l' => ∃ m, Paid s r a q l m ∧ Payments s r rest m l'

theorem legs_ok {s : State} {r : Row} (ls : Legs) {w w' : World State} {u : Unit} :
    (payLegs s r ls).run w = .ok (u,w') ↔
      ∃ l, Payments s r ls w.ledger l ∧ w' = {w with ledger := l} := by
  induction ls generalizing w with
  | nil => isi_ok [payLegs,Payments]
  | cons leg ls ih =>
    obtain ⟨a,q⟩ := leg
    simp only [payLegs,bind_ok_iff,retained_ok,ih,Payments]
    constructor
    · rintro ⟨_,_,⟨m,h,rfl⟩,l,hl,rfl⟩; exact ⟨l,⟨m,h,hl⟩,rfl⟩
    · rintro ⟨l,⟨m,h,hl⟩,rfl⟩; exact ⟨(),_,⟨m,h,rfl⟩,l,hl,rfl⟩

theorem legs_within (s : State) (r : Row) (ls : Legs) :
    (payLegs s r ls).Within Effects.transfers := by
  induction ls with
  | nil => exact Prog.Within.pure _
  | cons head rest ih => cases head; unfold payLegs; effects [retained_within rfl,ih]

def finish (s : State) (old next : Row) (ls : Legs) : Prog State Unit := do
  payLegs s old ls
  write next

def Finished (w w' : World State) (old next : Row) (ls : Legs) : Prop :=
  ∃ l, Payments w.fam old ls w.ledger l ∧ ∃ s, written w.fam next none = some s ∧
    w' = ⟨l,w.authz,s⟩

theorem finish_ok {w w' : World State} {old next : Row} {ls} {u : Unit} :
    (finish w.fam old next ls).run w = .ok (u,w') ↔ Finished w w' old next ls := by
  isi_ok [finish,legs_ok,write_ok,Finished]
  constructor
  · rintro ⟨_,⟨l,hl,rfl⟩,s,hs,rfl⟩; exact ⟨l,hl,s,hs,rfl⟩
  · rintro ⟨l,hl,s,hs,rfl⟩; exact ⟨_,⟨l,hl,rfl⟩,s,hs,rfl⟩

theorem finish_within (s : State) (r n : Row) (ls) :
    (finish s r n ls).Within Effects.transfers := by
  unfold finish; effects [legs_within,write_within rfl]

def holdsNamed (auth : Authz) (a : AccountId) (name : String) : Bool :=
  (auth.direct a).any (fun p => p.name == name) || (auth.roles a).any fun role =>
    (auth.rolePerms role).any (fun ps => ps.any (fun p => p.name == name))

inductive Exit where
  | release | cancel | resolve (buyerAmount sellerAmount : Nat) (evidence : List Nat) | expire

def Exit.prePermission (x : Exit) (auth : Authz) (a : AccountId) : Bool :=
  match x with
  | .resolve .. => holdsNamed auth a "CanResolveEscrowDispute"
  | _ => true

/-- A pure validation pass, before any debit. Nonzero split legs preserve buyer-then-seller order. -/
def Exit.plan (x : Exit) (now : Nat) (a : AccountId) (r : Row) : Option (Row × Legs) := do
  match x with
  | .release =>
    guard (r.status == .paymentSent)
    guard (r.seller == a)
    let b ← r.buyer
    return (closed r .released now,[(b,r.amount)])
  | .cancel =>
    guard (r.status == .openOffer || r.status == .accepted)
    guard (r.seller == a)
    return (closed r .cancelled now,[(r.seller,r.amount)])
  | .resolve qb qs ev =>
    guard (r.status == .disputed)
    let total ← checkedAdd qb qs
    guard (total == r.amount)
    let b ← r.buyer
    let n := {(closed r .resolved now) with resolution := some ⟨a,qb,qs,ev,now⟩}
    return (n,[(b,qb),(r.seller,qs)].filter (fun p => p.2 != 0))
  | .expire =>
    guard (r.kind == .conditional && !r.conditions.isEmpty)
    guard (r.status == .locked)
    let e ← r.expires
    guard (e ≤ now)
    return (closed r .expired now,[(r.seller,r.remaining)])

def exitExec (x : Exit) (id : Id) (a : AccountId) : Prog State Unit := do
  let w ← view
  generic w.fam id
  require (x.prePermission w.authz a) .policy
  let r ← expect (w.fam.tables.rows id) .policy
  let out ← expect (x.plan w.fam.context.now a r) .policy
  finish w.fam r out.1 out.2

theorem exit_ok {x : Exit} {id a} {w w' : World State} :
    (exitExec x id a).run w = .ok ((),w') ↔
    w.fam.controls id = none ∧ x.prePermission w.authz a = true ∧
      ∃ r, w.fam.tables.rows id = some r ∧ ∃ out, x.plan w.fam.context.now a r = some out ∧
        Finished w w' r out.1 out.2 := by
  isi_ok [exitExec,generic_ok,finish_ok]

theorem exit_within (x : Exit) (id a) : (exitExec x id a).Within Effects.transfers := by
  unfold exitExec; effects [generic_within,finish_within]

theorem exit_conservation {x : Exit} {id a} {w w' : World State}
    (h : (exitExec x id a).run w = .ok ((),w')) : w'.ledger.supply = w.ledger.supply :=
  (exit_within _ _ _).supply_eq rfl rfl rfl h

theorem dispute_split {id a qb qs ev} {w w' : World State}
    (h : (exitExec (.resolve qb qs ev) id a).run w = .ok ((),w')) :
    holdsNamed w.authz a "CanResolveEscrowDispute" = true ∧
      ∃ r, w.fam.tables.rows id = some r ∧ qb + qs = r.amount := by
  obtain ⟨_,ha,r,hr,out,plan,_⟩ := exit_ok.mp h
  refine ⟨ha,r,hr,?_⟩
  by_cases hs : r.status = .disputed
  · cases hg : checkedAdd qb qs with
    | none => simp [Exit.plan,hs,hg,guard,pure] at plan
    | some total =>
      obtain ⟨_,rfl⟩ := checkedAdd_eq_some.mp hg
      by_cases hn : qb + qs = r.amount
      · exact hn
      · simp [Exit.plan,hs,hg,hn,guard,pure,failure] at plan
  · simp [Exit.plan,hs,guard,failure] at plan

end Iroha.Isi.Custody.Escrow
