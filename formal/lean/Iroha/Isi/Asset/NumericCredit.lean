import Iroha.Isi.Asset.MintCache

/-! Exact projected-balance credit and one-token mintability consumption. The successful
Core.mint branch requires its live balance to agree with the projection after maintenance.
This is the coherence condition for interpreting the Rust absolute credit as issuance. -/
namespace Iroha.Isi.Asset.Numeric

def useMintability (d : AssetDefId) : Prog State Unit :=
  mutate fun w => MintCache.checkMint w.ledger w.fam d

theorem token_spent (h : (useMintability d).run w = .ok ((),w'))
    (coherent : MintCache.Coherent w.fam) {n : Nat} (hn : remaining (w.fam.mintability d) = some n) :
    ∃ m, remaining (w'.fam.mintability d) = some m ∧ n = m+1 := by
  obtain ⟨s,hs,rfl⟩ := mutate_ok.mp h
  exact (MintCache.checked hs coherent).2 _ hn

theorem token_cache_preserved (h : (useMintability d).run w = .ok ((),w'))
    (coherent : MintCache.Coherent w.fam) : MintCache.Coherent w'.fam := by
  obtain ⟨s,hs,rfl⟩ := mutate_ok.mp h
  exact (MintCache.checked hs coherent).1

def creditPre (w : W) (s : AssetKey) (q : Nat) : Except Err (AssetKey × Nat × Nat) := do
  let k ← Routing.resolve w.fam.routing w.ledger s
  check (w.fam.custody.games k.account).isNone
  check (w.ledger.account k.account) .notFound
  let sp ← lookup (w.ledger.spec k.definition)
  check (sp.admits q) .spec
  let proj ← Maintenance.plan (mw w) k
  let current := (proj.map (fun p => p.after.balance * Maintenance.minorUnit)).getD (w.ledger.amount k)
  check (sp.admits current) .spec
  let candidate ← lookup (checkedAdd current q) .arithmetic
  check (sp.admits candidate) .spec
  holding w.fam.maintenance w.ledger k candidate
  Uid.checkCredit w.fam.uid w.fam.activity w.ledger k candidate
  return (k,current,candidate)

def credit (s : AssetKey) (q : Nat) : Prog State Unit := do
  let result ← read fun w => creditPre w s q
  let k := result.1
  let current := result.2.1
  let candidate := result.2.2
  settle k
  let w ← view
  require (w.ledger.amount k == current) .policy
  mint k q
  modifyFam (fun f => holdIndex f w.ledger k (w.ledger.bal k).isSome candidate)
  observe k

def CreditSuccess (src : AssetKey) (q : Nat) (w v : W) : Prop :=
  ∃ x m l, creditPre w src q = .ok x ∧
    (settle x.1).run w = .ok ((),m) ∧ m.ledger.amount x.1 = x.2.1 ∧ m.ledger.mint x.1 q = .ok l ∧
    (observe x.1).run ⟨l,m.authz,holdIndex m.fam m.ledger x.1 (m.ledger.bal x.1).isSome x.2.2⟩ = .ok ((),v)

theorem credit_ok (s q w v) : (credit s q).run w = .ok ((),v) ↔ CreditSuccess s q w v := by
  isi_ok [credit, CreditSuccess, read_ok]
  grind

theorem credit_within (c : Effects) (hf : c.fam = true) (hm : c.moves = true) (hi : c.mints = true) (k q) :
    (credit k q).Within c := by
  unfold credit observe
  effects [read_within, settle_within c hf hm, mutate_within c hf, Prog.Within.modifyFam hf,
    fun k q => Prog.Within.mint (σ := State) (c := c) k q hi]

end Iroha.Isi.Asset.Numeric
