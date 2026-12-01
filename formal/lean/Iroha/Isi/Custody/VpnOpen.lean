import Iroha.Isi.Custody.VpnClose

/-! Opening an authenticated lease may first refund two old leases. The second index lookup
uses the world after the first refund. Any failure drops all of these effects with the overlay. -/
namespace Iroha.Isi.Custody.Vpn

def issuerPerm : Perm := ⟨"CanIssueSoranetVpnQuote",[]⟩

def quoteAdmission (ctx : Context) (a : AccountId) (q : Quote) : Prog State Unit := do
  let c := ctx.crypto.toCodec
  require ((c.operatorKey q.operator).all c.edKey) .policy
  require (staticOK c q) .malformed
  require (verifyQuote c q) .verification
  let w ← view
  require (w.ledger.account q.operator) .notFound
  requirePerm q.operator issuerPerm
  require (q.network == ctx.network) .policy
  require (q.client == a) .unauthorized
  require (q.starts ≤ ctx.now && ctx.now < q.expires) .policy

def Admitted (ctx : Context) (a : AccountId) (q : Quote) (w : World State) : Prop :=
  let c := ctx.crypto.toCodec
  (c.operatorKey q.operator).all c.edKey = true ∧ staticOK c q = true ∧ verifyQuote c q = true ∧
    w.ledger.account q.operator = true ∧ w.authz.holds q.operator issuerPerm = true ∧ q.network = ctx.network ∧
    q.client = a ∧ q.starts ≤ ctx.now ∧ ctx.now < q.expires

theorem admission_ok {ctx a q w w'} {u : Unit} : (quoteAdmission ctx a q).run w = .ok (u,w') ↔
    Admitted ctx a q w ∧ w' = w := by isi_ok [quoteAdmission, Admitted]

def cleanup (ctx : Context) (a : AccountId) (which : State → Option Nat) : Prog State Unit := do
  let w ← view
  match which w.fam with
  | some id =>
    let old ← expect (w.fam.leases id) .notFound
    refundActive ctx a old
  | none => pure ()

def Cleaned (ctx : Context) (a : AccountId) (which : State → Option Nat) (w w' : World State) : Prop :=
  match which w.fam with
  | some id => ∃ old, w.fam.leases id = some old ∧ Refunded ctx a old w w'
  | none => w' = w

theorem cleanup_ok {ctx a which w w'} {u : Unit} : (cleanup ctx a which).run w = .ok (u,w') ↔
    Cleaned ctx a which w w' := by cases u; cases h : which w.fam <;> isi_ok [cleanup, Cleaned, h, refundActive_ok]

def custodyAccount (ctx : Context) (dst : AccountId) : Prog State Unit := do
  let allowed ← expect ctx.allowedAlgorithms .policy
  require (allowed.contains ctx.ed25519) .policy
  let w ← view
  if w.ledger.account dst then pure () else ledger (.account dst true)

def withCustody (dst : AccountId) (w : World State) : World State :=
  if w.ledger.account dst then w else
    {w with ledger := {w.ledger with account := fun a => if a = dst then true else w.ledger.account a}}

theorem custodyAccount_ok {ctx dst w w'} {u : Unit} : (custodyAccount ctx dst).run w = .ok (u,w') ↔
    (∃ algs, ctx.allowedAlgorithms = some algs ∧ algs.contains ctx.ed25519 = true) ∧ w' = withCustody dst w := by
  cases u
  cases h : w.ledger.account dst <;>
    isi_ok [custodyAccount, withCustody, h, Bool.false_eq_true, if_true, if_false, LedgerEvent.apply, Except.ok.injEq]
  all_goals grind

def fund (ctx : Context) (a : AccountId) (q : Quote) : Prog State Unit := do
  let w ← view
  expectNone (w.fam.byClient q.client) .policy
  expectNone (w.fam.bySlot q.slot) .policy
  let tx ← expect ctx.txHash .notFound
  let dst := ctx.crypto.custody q.network q.lease q.asset
  custodyAccount ctx dst
  batch ctx .funding q.lease a [⟨a,dst,q.asset,q.tariff.fee⟩]
  store ctx.crypto (openRecord q dst tx ctx.now)

def Funded (ctx : Context) (a : AccountId) (q : Quote) (w w' : World State) : Prop :=
  let dst := ctx.crypto.custody q.network q.lease q.asset
  let m := withCustody dst w
  w.fam.byClient q.client = none ∧ w.fam.bySlot q.slot = none ∧
  ∃ tx, ctx.txHash = some tx ∧ (∃ algs, ctx.allowedAlgorithms = some algs ∧ algs.contains ctx.ed25519 = true) ∧
    ∃ l, BatchResult ctx .funding q.lease a [⟨a,dst,q.asset,q.tariff.fee⟩] m l ∧
      let r := openRecord q dst tx ctx.now
      Storable ctx.crypto m.fam r ∧ w' = ⟨l,m.authz,write m.fam r⟩

theorem fund_ok {ctx a q w w'} {u : Unit} : (fund ctx a q).run w = .ok (u,w') ↔ Funded ctx a q w w' := by
  isi_ok [fund, Funded, custodyAccount_ok, batch_ok, store_ok, Storable]; grind

def openLease (ctx : Context) (a : AccountId) (q : Quote) : Prog State Unit := do
  quoteAdmission ctx a q
  let w ← view
  expectNone (w.fam.leases q.lease) .alreadyExists
  let sp ← expect (w.ledger.spec q.asset) .notFound
  require (sp.admits q.tariff.fee) .spec
  require (w.ledger.account a) .notFound
  require (w.ledger.account q.operator) .notFound
  let _ ← expect (w.ledger.spec q.asset) .notFound
  cleanup ctx a (fun s => s.byClient q.client)
  cleanup ctx a (fun s => s.bySlot q.slot)
  fund ctx a q

theorem open_ok (ctx a q w w') : (openLease ctx a q).run w = .ok ((),w') ↔
    Admitted ctx a q w ∧ w.fam.leases q.lease = none ∧
    (∃ sp, w.ledger.spec q.asset = some sp ∧ sp.admits q.tariff.fee = true) ∧
    w.ledger.account a = true ∧ w.ledger.account q.operator = true ∧
    ∃ m t, Cleaned ctx a (fun s => s.byClient q.client) w m ∧
      Cleaned ctx a (fun s => s.bySlot q.slot) m t ∧ Funded ctx a q t w' := by
  isi_ok [openLease, admission_ok, cleanup_ok, fund_ok]; grind

theorem open_authority {ctx a q w w'} (h : (openLease ctx a q).run w = .ok ((),w')) :
    q.client = a ∧ verifyQuote ctx.crypto.toCodec q = true ∧ w.authz.holds q.operator issuerPerm = true := by
  obtain ⟨⟨_,_,hs,_,hp,_,ha,_⟩,_⟩ := (open_ok ..).1 h
  exact ⟨ha,hs,hp⟩

def openEffects : Effects := {fam := true, moves := true, registers := true}

theorem admission_within {ctx a q e} : (quoteAdmission ctx a q).Within e := by unfold quoteAdmission; effects

theorem cleanup_within {ctx a which} : (cleanup ctx a which).Within openEffects := by
  unfold cleanup; effects [refundActive_within rfl rfl]

theorem account_within {ctx a} : (custodyAccount ctx a).Within openEffects := by unfold custodyAccount; effects

theorem fund_within {ctx a q} : (fund ctx a q).Within openEffects := by
  unfold fund; effects [account_within,batch_within rfl,store_within rfl]

theorem open_within (ctx a q) : (openLease ctx a q).Within openEffects := by
  unfold openLease; effects [admission_within,cleanup_within,fund_within]

end Iroha.Isi.Custody.Vpn
