import Iroha.Isi.Custody.SettlementBilateral
import Iroha.Isi.Custody.SettlementWorld

/-! DvP and PvP. Both perform an initial pair preparation, then prepare it again in execution
order. The first pass can settle maintenance fees. Successful execution inserts a receipt after
the asset batch commits on the same overlay. Settlement finality telemetry is omitted. -/

namespace Iroha.Isi.Custody.Settlement.Bilateral
open Iroha.Isi.Asset (Numeric.State)
open Combined (project sync assetLens)
abbrev Receipts := BusinessId → Option (Sum Receipt Nat)
abbrev Full := Combined Receipts

structure Context where
  encoding : BilateralEncoding
  transcript : AssetPair.Identity
  encodeBinding : BusinessId → Nat → Order → Atomicity → Option (List UInt8)
  height : UInt64
  createdMs : Nat

def routes (w : World Full) : Routing :=
  let r := w.fam.numeric.routing
  { definitions := fun d => (w.ledger.spec d).map fun _ =>
      ⟨r.restricted d,(r.domainHome d).map Prod.snd⟩
    directHomes := fun d => (r.directHome d).map fun (inc,ds) => ⟨ds, BitVec.ofNat 256 inc⟩
    incarnations := fun d => (r.liveIncarnation d).map (BitVec.ofNat 256)
    spaceCatalog := Iroha.Isi.Asset.Routing.byName r.worldCatalog
    ambient := r.worldRoute }

def projected (w : World Full) : World BilateralState :=
  ⟨w.ledger,w.authz,⟨routes w,w.fam.localState⟩⟩

def preflight (enc : BilateralEncoding) (k : Kind) (a : AccountId) (p : Proposal) :
    Prog Full (Leg × Leg) := do
  let w ← view
  match (prepare enc k a p).run (projected w) with
  | .error e => fail e
  | .ok (legs,_) => pure legs

def Allowed (e : BilateralEncoding) (k : Kind) (a : AccountId) (p : Proposal)
    (w : World BilateralState) (legs : Leg × Leg) : Prop :=
  (p.id.owner = p.first.sender ∨ p.id.owner = p.second.sender) ∧ w.fam.receipts p.id = none ∧
  p.first.sender = a ∧ p.first.recipient = p.second.sender ∧ p.second.recipient = p.first.sender ∧
  p.first.sender ≠ p.first.recipient ∧ p.first.definition ≠ p.second.definition ∧
  ∃ key, selectSource e.decode w.authz a p.id (e.hash k p) p.second.sender p.second.definition = some key ∧
    p.first.amount ≠ 0 ∧ p.second.amount ≠ 0 ∧ w.ledger.account p.first.sender ∧
    w.ledger.account p.first.recipient ∧ w.ledger.account p.second.sender ∧ w.ledger.account p.second.recipient ∧
    ∃ sx sy, resolve w.fam.routes ⟨p.first.sender,p.first.definition,.global⟩ none = some sx ∧
      authorizedScope w.fam.routes p.second key = some sy ∧ legs = (scopeLeg p.first sx,scopeLeg p.second sy)

theorem prepare_iff (e k a p w v legs) : (prepare e k a p).run w = .ok (legs,v) ↔
    Allowed e k a p w legs ∧ v = w := by
  isi_ok [prepare,Allowed,bne_iff_ne]
  grind

theorem preflight_ok (e k a p w v legs) : (preflight e k a p).run w = .ok (legs,v) ↔
    Allowed e k a p (projected w) legs ∧ v = w := by
  simp only [preflight,run_bind,run_view]
  cases h : (prepare e k a p).run (projected w) with
  | error err =>
    have no : ¬ Allowed e k a p (projected w) legs := by
      intro hc
      have ok := (prepare_iff e k a p (projected w) _ legs).2 ⟨hc,rfl⟩
      rw [h] at ok
      contradiction
    simp [no]
  | ok result =>
    obtain ⟨rs,m⟩ := result
    obtain ⟨got,rfl⟩ := (prepare_iff ..).1 h
    constructor
    · intro ok; cases ok; exact ⟨got,rfl⟩
    · rintro ⟨hc,heq⟩
      subst v
      have other := (prepare_iff e k a p (projected w) _ legs).2 ⟨hc,rfl⟩
      rw [h] at other
      cases other
      rfl

def receipt (c : Context) (k : Kind) (a : AccountId) (p : Proposal) (ps : Leg × Leg) : Receipt :=
  ⟨k,a,p.metadata,ps.1,p.first.metadata,ps.2,p.second.metadata,p.order,c.height,c.transcript.headerHash,
    (min (2^64-1) c.createdMs).toUInt64⟩

def publish (c : Context) (k : Kind) (a : AccountId) (p : Proposal) (ps : Leg × Leg)
    (f : Full) : Full :=
  {f with localState := fun i => if i = p.id then some (.inl (receipt c k a p ps)) else f.localState i}

def exec (k : Kind) (c : Context) (a : AccountId) (p : Proposal) : Prog Full Unit := do
  let ps ← preflight c.encoding k a p
  let _ ← (AssetPair.both ps.1 ps.2).lift assetLens
  let bytes ← expect (c.encodeBinding p.id (c.encoding.hash k p) p.order p.atomicity) .malformed
  let ls := ordered p.order ps.1 ps.2
  (AssetPair.exec c.transcript .settlement bytes a ls.1 ls.2).lift assetLens
  modifyFam (publish c k a p ps)

def Success (k : Kind) (c : Context) (a : AccountId) (p : Proposal) (w v : World Full) : Prop :=
  ∃ ps, Allowed c.encoding k a p (projected w) ps ∧
  ∃ prepared m, AssetPair.Both ps.1 ps.2 (project assetLens w) prepared m ∧
  ∃ bytes, c.encodeBinding p.id (c.encoding.hash k p) p.order p.atomicity = some bytes ∧
  let ls := ordered p.order ps.1 ps.2
  ∃ n, AssetPair.Applied c.transcript .settlement bytes a ls.1 ls.2 m n ∧
    v = ⟨n.ledger,n.authz,publish c k a p ps ⟨w.fam.localState,n.fam⟩⟩

theorem ok (k c a p w v) : (exec k c a p).run w = .ok ((),v) ↔ Success k c a p w v := by
  isi_ok [exec,Success,preflight_ok,Combined.lifted_ok,AssetPair.both_ok,AssetPair.exec_ok,project,sync,assetLens]
  constructor
  · rintro ⟨ps,hp,plans,_,⟨m,hm,rfl⟩,bs,hb,_,⟨n,hn,rfl⟩,hv⟩
    exact ⟨ps,hp,plans,m,hm,bs,hb,n,hn,hv⟩
  · rintro ⟨ps,hp,plans,m,hm,bs,hb,n,hn,hv⟩
    exact ⟨ps,hp,plans,_,⟨m,hm,rfl⟩,bs,hb,_,⟨n,hn,rfl⟩,hv⟩

theorem within (k c a p) : (exec k c a p).Within Effects.transfers := by
  unfold exec preflight
  effects [Prog.Within.lift assetLens (AssetPair.both_within ..),Prog.Within.lift assetLens (AssetPair.exec_within ..)]

theorem authority {k c a p w v} (h : (exec k c a p).run w = .ok ((),v)) :
    p.first.sender = a ∧ ∃ key, selectSource c.encoding.decode w.authz a p.id (c.encoding.hash k p)
      p.second.sender p.second.definition = some key := by
  obtain ⟨_,⟨_,_,ha,_,_,_,_,key,hs,_⟩,_⟩ := (ok ..).1 h
  exact ⟨ha,key,hs⟩

theorem committed {k c a p w v} (h : (exec k c a p).run w = .ok ((),v)) :
    w.fam.localState p.id = none ∧ ∃ ps, v.fam.localState p.id = some (.inl (receipt c k a p ps)) ∧
    ∀ i, i ≠ p.id → v.fam.localState i = w.fam.localState i := by
  obtain ⟨ps,hh,_,_,_,_,_,_,_,rfl⟩ := (ok ..).1 h
  exact ⟨hh.2.1,ps,by simp [publish],fun i hi => by simp [publish,hi]⟩

theorem conservation {k c a p w v} (h : (exec k c a p).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (within ..).supply_eq rfl rfl rfl h

theorem atomic {k c a p w} {e : Err} (h : (exec k c a p).run w = .error e) :
    Tx.apply [exec k c a p] w = w := by
  apply Tx.atomic (e := e)
  change ((exec k c a p).bind (fun _ => Prog.ret ())).run w = _
  rw [run_bind',h]

end Iroha.Isi.Custody.Settlement.Bilateral
