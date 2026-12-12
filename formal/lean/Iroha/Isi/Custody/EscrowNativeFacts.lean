import Iroha.Isi.Custody.EscrowNativeOperations

/-! Exact composition of typed native account creation, individual movements, row writes,
and fallible capture/scope updates. The projections passed to each helper are explicit. -/
namespace Iroha.Isi.Custody.EscrowNative
open Escrow
open NativeWorld (nl el synced)

def NumericRun (m : EscrowNumeric.Mode) (a : AccountId) (src dst : AssetKey)
    (q : Nat) (i : EscrowNumeric.Identity) (w v : W) : Prop :=
  ∃ n, EscrowNumeric.Success m a src dst q i (Joined.sub NativeWorld.numericLens (synced w)) n ∧
    v = synced (Joined.merge NativeWorld.numericLens (synced w) n)

theorem numeric_ok {m a src dst q i w v} {u : Unit} :
    (nl (EscrowNumeric.execute m a src dst q i)).run w = .ok (u,v) ↔ NumericRun m a src dst q i w v := by
  cases u
  simp only [nl,NativeWorld.liftSync_ok,EscrowNumeric.execute_ok,NumericRun]

def Funded (r : Row) (w v : W) : Prop :=
  ∃ bs, fundingTerms w.fam r = some bs ∧ NumericRun .funding r.seller (sourceKey r r.seller)
    (sourceKey r r.custody) r.amount ⟨w.fam.codec,bs⟩ w v

theorem fund_ok {r w v} {u : Unit} : (fund r).run w = .ok (u,v) ↔ Funded r w v := by
  isi_ok [fund,Funded,numeric_ok]

def Paid (r : Row) (a : AccountId) (q : Nat) (w v : W) : Prop :=
  ∃ t, retention w.fam r a q = some t ∧ NumericRun t.mode t.signer (sourceKey r r.custody)
    (sourceKey r a) q ⟨w.fam.codec,t.bytes⟩ w v

theorem pay_ok {r a q w v} {u : Unit} : (pay r a q).run w = .ok (u,v) ↔ Paid r a q w v := by
  isi_ok [pay,Paid,numeric_ok]

def PaidAll (r : Row) : Legs → W → W → Prop
  | [], w, v => v = w
  | (a,q) :: ls,w,v => ∃ mid, Paid r a q w mid ∧ PaidAll r ls mid v

theorem legs_ok (r : Row) (ls : Legs) {w v : W} {u : Unit} :
    (legs r ls).run w = .ok (u,v) ↔ PaidAll r ls w v := by
  induction ls generalizing w with
  | nil => isi_ok [legs,PaidAll]
  | cons x xs ih => cases x; isi_ok [legs,PaidAll,pay_ok,ih]

def Published (r : Row) (pr : Option (Option Capture.Retained)) (w v : W) : Prop :=
  ∃ e, written (localView w).fam r pr = some e ∧
    v = synced (Joined.merge NativeWorld.escrowLens (synced w) {(localView w) with fam := e})

theorem publish_ok {r pr w v} {u : Unit} : (el (write r pr)).run w = .ok (u,v) ↔ Published r pr w v := by
  simp only [el,NativeWorld.liftSync_ok,write_ok,Published]
  constructor
  · rintro ⟨_,⟨s,hs,rfl⟩,rfl⟩; exact ⟨s,hs,rfl⟩
  · rintro ⟨s,hs,rfl⟩; exact ⟨_,⟨s,hs,rfl⟩,rfl⟩

theorem finish_ok {r n ls w v} {u : Unit} :
    (finish r n ls).run w = .ok (u,v) ↔ ∃ mid, PaidAll r ls w mid ∧ Published n none mid v := by
  isi_ok [finish,legs_ok,publish_ok]

theorem generic_el {s id w v} {u : Unit} :
    (el (generic s id)).run w = .ok (u,v) ↔ s.controls id = none ∧ v = synced w := by
  simp only [el,NativeWorld.liftSync_ok,generic_ok]
  constructor
  · rintro ⟨_,⟨hs,rfl⟩,rfl⟩; exact ⟨hs,rfl⟩
  · rintro ⟨hs,rfl⟩; exact ⟨_,⟨hs,rfl⟩,rfl⟩

def Ensured (a : AccountId) (w v : W) : Prop :=
  (∃ xs, (localView w).fam.context.allowedAlgorithms = some xs ∧ "Ed25519" ∈ xs) ∧
     v = {(synced w) with ledger := withAccount w.ledger a}

theorem ensured_ok {a w v} {u : Unit} : (el (ensureAccount a)).run w = .ok (u,v) ↔ Ensured a w v := by
  simp only [el,NativeWorld.liftSync_ok,ensure_ok,Ensured]
  constructor
  · rintro ⟨_,⟨hs,rfl⟩,rfl⟩; exact ⟨hs,rfl⟩
  · rintro ⟨hs,rfl⟩; exact ⟨_,⟨hs,rfl⟩,rfl⟩

def Fresh (m : Mode) (t : Terms) (a : AccountId) (w v : W) : Prop :=
  ∃ p, prepareFresh (localView w) m t a = some p ∧ ∃ before, Ensured p.row.custody w before ∧
    ∃ mid, Funded p.row before mid ∧
      (!p.checkUid || checkOpening (localView mid).fam.uid (localView mid).fam.tables
        (localView mid).ledger p.row p.limit) = true ∧ Published p.row (some p.cap) mid v

theorem fresh_ok {m t a w v} {u : Unit} :
    (fresh m t a).run w = .ok (u,v) ↔ Fresh m t a w v := by
  isi_ok [fresh,Fresh,ensured_ok,fund_ok,publish_ok]

theorem exit_ok {x id a w v} {u : Unit} : (exitExec x id a).run w = .ok (u,v) ↔
    (localView w).fam.controls id = none ∧ x.prePermission w.authz a = true ∧
    ∃ r, (localView w).fam.tables.rows id = some r ∧ ∃ out, x.plan (localView w).fam.context.now a r = some out ∧
      ∃ mid, PaidAll r out.2 (synced w) mid ∧ Published out.1 none mid v := by
  isi_ok [exitExec,generic_el,finish_ok]
  rfl

theorem attest_ok {id e a w v} {u : Unit} : (attest id e a).run w = .ok (u,v) ↔
    (localView w).fam.controls id = none ∧ ∃ r, (localView w).fam.tables.rows id = some r ∧
    ∃ o, evidenceAdmitted r (localView w).fam.context.now e = some o ∧
    ∃ n, attested r (localView w).fam.context.now e a o = some n ∧
    ∃ out, attestPlan n (localView w).fam.context.now = some out ∧
    ∃ mid, PaidAll r out.2 (synced w) mid ∧ Published out.1 none mid v := by
  isi_ok [attest,generic_el,finish_ok]

end Iroha.Isi.Custody.EscrowNative
