import Iroha.Isi.Custody.VpnFullClose

/-! A new signed lease clears expired claims in index order, creates its deterministic custody
account under the crypto policy, executes exact-user funding, and publishes the lease. -/
namespace Iroha.Isi.Custody.Vpn.Full
open Joined (localLens sub merge)

theorem admission_ok' {ctx a q w v} {u : Unit} : (loc (quoteAdmission ctx a q)).run w = .ok (u,v) ↔
    Admitted ctx a q (localWorld w) ∧ v = w := by
  unfold loc localWorld
  rw [Joined.lift_ok]
  simp only [Vpn.admission_ok]
  constructor
  · rintro ⟨n,⟨h,rfl⟩,rfl⟩; exact ⟨h,rfl⟩
  · rintro ⟨h,rfl⟩; exact ⟨_,⟨h,rfl⟩,rfl⟩

def accountWorld (dst : AccountId) (w : World Tables) : World Tables :=
  merge localLens w (withCustody dst (localWorld w))

theorem account_ok' {ctx dst w v} {u : Unit} : (loc (custodyAccount ctx dst)).run w = .ok (u,v) ↔
    (∃ algs, ctx.allowedAlgorithms = some algs ∧ algs.contains ctx.ed25519 = true) ∧ v = accountWorld dst w := by
  unfold loc accountWorld localWorld; rw [Joined.lift_ok]
  simp only [custodyAccount_ok]
  grind

@[simp] theorem account_fam (dst w) : (accountWorld dst w).fam.localTables = w.fam.localTables :=
  withCustody_fam _ _

def cleanup (c : Codec) (ctx : Context) (a : AccountId) (which : Vpn.State → Option Nat) : Prog Tables Unit := do
  let w ← view
  match which w.fam.localTables with
  | none => pure ()
  | some id =>
    let old ← expect (w.fam.localTables.leases id) .notFound
    refundActive c ctx a old

def Cleaned (c : Codec) (ctx : Context) (a : AccountId) (which : Vpn.State → Option Nat) (w v : World Tables) : Prop :=
  match which w.fam.localTables with
  | none => v = w
  | some id => ∃ r, w.fam.localTables.leases id = some r ∧ Refunded c ctx a r w v

theorem cleanup_ok {c ctx a which w v} {u : Unit} : (cleanup c ctx a which).run w = .ok (u,v) ↔ Cleaned c ctx a which w v := by
  cases u; cases h : which w.fam.localTables <;> isi_ok [cleanup,Cleaned,h,refundActive_ok]

def fund (c : Codec) (ctx : Context) (a : AccountId) (q : Quote) : Prog Tables Unit := do
  let w ← view
  expectNone (w.fam.localTables.byClient q.client) .policy
  expectNone (w.fam.localTables.bySlot q.slot) .policy
  let tx ← expect ctx.txHash .notFound
  let dst := ctx.crypto.custody q.network q.lease q.asset
  loc (custodyAccount ctx dst)
  batch c ctx .funding q.lease a [⟨a,dst,q.asset,q.tariff.fee⟩]
  publish ctx.crypto (openRecord q dst tx ctx.now)

def Funded (c : Codec) (ctx : Context) (a : AccountId) (q : Quote) (w v : World Tables) : Prop :=
  let dst := ctx.crypto.custody q.network q.lease q.asset
  w.fam.localTables.byClient q.client = none ∧ w.fam.localTables.bySlot q.slot = none ∧
  ∃ tx, ctx.txHash = some tx ∧ (∃ algs, ctx.allowedAlgorithms = some algs ∧ algs.contains ctx.ed25519 = true) ∧
    ∃ m, Moved c ctx .funding q.lease a [⟨a,dst,q.asset,q.tariff.fee⟩] (accountWorld dst w) m ∧
      let row := openRecord q dst tx ctx.now
      Storable ctx.crypto m.fam.localTables row ∧ v = withRow m row

theorem fund_ok {c ctx a q w v} {u : Unit} : (fund c ctx a q).run w = .ok (u,v) ↔ Funded c ctx a q w v := by
  isi_ok [fund,Funded,account_ok',batch_ok,publish_ok]

def openLease (c : Codec) (ctx : Context) (a : AccountId) (q : Quote) : Prog Tables Unit := do
  let w ← view
  let ctx := ambient ctx w
  loc (quoteAdmission ctx a q)
  expectNone (w.fam.localTables.leases q.lease) .alreadyExists
  let sp ← expect (w.ledger.spec q.asset) .notFound
  require (sp.admits q.tariff.fee) .spec
  require (w.ledger.account a) .notFound
  require (w.ledger.account q.operator) .notFound
  let _ ← expect (w.ledger.spec q.asset) .notFound
  cleanup c ctx a (fun s => s.byClient q.client)
  cleanup c ctx a (fun s => s.bySlot q.slot)
  fund c ctx a q

def Opened (c : Codec) (ctx : Context) (a : AccountId) (q : Quote) (w v : World Tables) : Prop :=
  Admitted ctx a q (localWorld w) ∧ w.fam.localTables.leases q.lease = none ∧
    (∃ sp, w.ledger.spec q.asset = some sp ∧ sp.admits q.tariff.fee = true) ∧
    w.ledger.account a = true ∧ w.ledger.account q.operator = true ∧
    ∃ n m, Cleaned c ctx a (fun s => s.byClient q.client) w n ∧
      Cleaned c ctx a (fun s => s.bySlot q.slot) n m ∧ Funded c ctx a q m v

theorem open_ok (c ctx a q w v) : (openLease c ctx a q).run w = .ok ((),v) ↔ Opened c (ambient ctx w) a q w v := by
  isi_ok [openLease,Opened,admission_ok',cleanup_ok,fund_ok]; grind

theorem cleanup_within (c ctx a f) : (cleanup c ctx a f).Within openEffects := by
  unfold cleanup; effects [fun c ctx a r => lift_transfers (refundActive_within c ctx a r)]

theorem fund_within (c ctx a q) : (fund c ctx a q).Within openEffects := by
  unfold fund loc
  effects [Prog.Within.lift localLens account_within,fun c ctx p id a legs => lift_transfers (batch_within c ctx p id a legs),publish_within rfl]

theorem open_within (c ctx a q) : (openLease c ctx a q).Within openEffects := by
  unfold openLease loc
  effects [Prog.Within.lift localLens admission_within,cleanup_within,fund_within]

theorem open_authority {c ctx a q w v} (h : (openLease c ctx a q).run w = .ok ((),v)) :
    q.client = a ∧ verifyQuote ctx.crypto.toCodec q = true ∧ w.authz.holds q.operator issuerPerm = true := by
  obtain ⟨⟨_,_,hs,_,hp,_,ha,_⟩,_⟩ := (open_ok ..).1 h; exact ⟨ha,hs,hp⟩

theorem clean_writes {c ctx a f w v} (h : Cleaned c ctx a f w v) : Writes w.fam.localTables v.fam.localTables := by
  unfold Cleaned at h; split at h
  · rw [h]; exact .refl
  · obtain ⟨_,_,hr⟩ := h; exact refundActive_writes hr

theorem funded_writes {c ctx a q w v} (h : Funded c ctx a q w v) : Writes w.fam.localTables v.fam.localTables := by
  obtain ⟨_,_,_,_,_,m,hm,hs,rfl⟩ := h
  simp only [withRow]
  have hf := batch_frame hm
  rw [account_fam] at hf
  rw [← hf]; exact .storeRow .refl hs

theorem open_writes {c ctx a q w v} (h : (openLease c ctx a q).run w = .ok ((),v)) :
    Writes w.fam.localTables v.fam.localTables := by
  obtain ⟨_,_,_,_,_,_,_,h1,h2,h3⟩ := (open_ok ..).1 h
  exact ((clean_writes h1).trans (clean_writes h2)).trans (funded_writes h3)

theorem open_conserves {c ctx a q w v} (h : (openLease c ctx a q).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (open_within ..).supply_eq rfl rfl rfl h

end Iroha.Isi.Custody.Vpn.Full
