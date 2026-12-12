import Iroha.Isi.Finance.StakingFunded

/-! Transaction slash path, with the root offence clock used by this wire. The Initial executor
restricts this wire before dispatch. Retained lane evidence, indexed consensus slashes and
operational metrics use separate entry points. -/
namespace Iroha.Isi.Finance.Staking

structure SlashRequest where
  key : VKey
  id : Nat
  offence : Nat
  amount : Nat
  plan : Plan

def inTenure (v : Validator) (height : Nat) : Bool :=
  v.deactivation.all (v.activation <= ·) &&
  (match v.status with | .pending h => v.activation == h | _ => true) &&
  v.activation <= height && v.deactivation.all (height < ·)

def sumPending (h : Nat) (z : Nat) (sh : Share) : Except Err Nat :=
  sh.pending.foldlM (init := z) fun n (id,u) => do
    check (canonicalPending id u)
    if h <= u.slashThrough then addQuantity n u.amount else pure n

def exposure (s : State) (v : Validator) (h : Nat) : Except Err (List (ShareKey × Share) × Nat) := do
  let rows := s.shares.filter fun (k,_) => validatorKey k == v.key
  check (rows.all fun (k,sh) => k == sh.key)
  check (v.stakeAccount == v.key.2)
  let (b,own,p) ← rows.foldlM (init := (0,0,0)) fun (b,own,p) (k,sh) => do
    let b ← addQuantity b sh.bonded
    let own ← if k.2.2 == v.stakeAccount then addQuantity own sh.bonded else pure own
    pure (b,own,← sumPending h p sh)
  check (b == v.totalStake && own == v.selfStake)
  return (rows,← addQuantity b p)

def debitPending (h : Nat) (rs : List (Nat × Unbond)) (remaining : Nat) :
    Except Err (List (Nat × Unbond) × Nat) := do
  let (rev,n) ← rs.foldlM (init := ([],remaining)) fun (acc,n) (id,u) => do
    if n == 0 then pure ((id,u)::acc,n) else
      check (canonicalPending id u)
      if h > u.slashThrough then pure ((id,u)::acc,n) else
        let part := min u.amount n
        let amount ← subQuantity u.amount part
        let n ← subQuantity n part
        pure (if amount == 0 then acc else (id,{u with amount})::acc,n)
  return (rev.reverse,n)

def debitGroup (rows : List (ShareKey × Share)) (v : Validator) (own pending : Bool)
    (h amount : Nat) : Except Err (List (ShareKey × Share)) := do
  let (rev,n) ← rows.foldlM (init := ([],amount)) fun (acc,n) (k,sh) => do
    if n == 0 || ((k.2.2 == v.key.2 || k.2.2 == v.stakeAccount) != own) then pure ((k,sh)::acc,n)
    else if pending then
      let (us,n) ← debitPending h sh.pending n
      pure ((k,{sh with pending := us})::acc,n)
    else if sh.bonded == 0 then pure ((k,sh)::acc,n)
    else
      let part := min sh.bonded n
      let b ← subQuantity sh.bonded part
      let n ← subQuantity n part
      pure ((k,{sh with bonded := b})::acc,n)
  check (n == 0)
  return rev.reverse

structure SlashPlan where
  validator : Validator
  rows : List (ShareKey × Share)
  src : AssetKey
  dst : AssetKey
  exposed : Nat
  limit : Nat

def inspectSlash (s : State) (l : Ledger) (x : SlashRequest) :
    Except Err (Nat × MoneyPolicy × Validator × AssetKey × AssetKey × List (ShareKey × Share) × Nat) := do
  check (owner s x.key.1)
  let boundary ← eligibleHeight s x.key.1 s.height
  let m ← s.monetary.read
  let v ← valAt s x.key
  check (inTenure v x.offence)
  let src ← retained s l x.key
  let dst := {src with account := m.sink}
  let sp ← get (l.spec src.definition)
  check (sp.admits x.amount) .spec
  let (rows,exposed) ← exposure s v x.offence
  return (boundary,m,v,src,dst,rows,exposed)

def slashChanges (s : State) (x : SlashRequest) (boundary : Nat) (m : MoneyPolicy)
    (v : Validator) (src dst : AssetKey) (rows : List (ShareKey × Share)) (exposed : Nat) : Except Err SlashPlan := do
  verifyPlan s x.plan src dst x.amount (.slash v.activation exposed)
  let ownRows := rows.filter fun (k,_) => k.2.2 == v.key.2 || k.2.2 == v.stakeAccount
  let ownPending ← ownRows.foldlM (init := 0) fun z (_,sh) => sumPending x.offence z sh
  let ownExposure ← addQuantity v.selfStake ownPending
  let own := min ownExposure x.amount
  let ownBonded := min v.selfStake own
  let ownPending ← subQuantity own ownBonded
  let other ← subQuantity x.amount own
  let otherBonded ← subQuantity v.totalStake v.selfStake
  let otherBonded := min otherBonded other
  let otherPending ← subQuantity other otherBonded
  let bonded ← addQuantity ownBonded otherBonded
  let _ ← addQuantity ownPending otherPending
  let totalStake ← subQuantity v.totalStake bonded
  let selfStake ← subQuantity v.selfStake ownBonded
  let v' ← deactivate {v with totalStake, selfStake} boundary (v.key.1 == 0)
  let rows ← debitGroup rows v true false x.offence ownBonded
  let rows ← debitGroup rows v true true x.offence ownPending
  let rows ← debitGroup rows v false false x.offence otherBonded
  let rows ← debitGroup rows v false true x.offence otherPending
  return ⟨{v' with status := .slashed x.id},rows,src,dst,exposed,m.bps⟩

def publishSlash (s : State) (key : VKey) (p : SlashPlan) : State :=
  p.rows.foldl (init := setValidator s key p.validator) (fun acc (k,sh) => storeShare acc k sh)

def slash (_authority : AccountId) (x : SlashRequest) : Prog State Unit := do
  common x.key.1
  let w ← view
  let s ← readResult (lifecycle w.fam)
  setFam s
  require (x.amount > 0) .policy
  require (x.offence > 0 && x.offence <= s.height) .policy
  let (b,m,v,src,dst,rs,n) ← readResult (inspectSlash s w.ledger x)
  require (x.amount * 10000 <= n * m.bps) .policy
  require (x.amount <= n) .policy
  let p ← readResult (slashChanges s x b m v src dst rs n)
  transfer .slash x.key.2 x.key p.src p.dst x.amount [x.id,p.exposed]
  modifyFam fun st => publishSlash st x.key p

def SlashGuards (x : SlashRequest) (w w' : World State) : Prop :=
  eligibleLane w.fam x.key.1 ∧ ∃ s, lifecycle w.fam = .ok s ∧
  x.amount > 0 ∧ x.offence > 0 ∧ x.offence <= s.height ∧
  ∃ b m v src dst rs n, inspectSlash s w.ledger x = .ok (b,m,v,src,dst,rs,n) ∧
  x.amount*10000 <= n*m.bps ∧ x.amount <= n ∧ ∃ p mid,
  slashChanges s x b m v src dst rs n = .ok p ∧
  (transfer .slash x.key.2 x.key p.src p.dst x.amount [x.id,p.exposed]).run {w with fam := s} = .ok ((),mid) ∧
  w' = {mid with fam := publishSlash mid.fam x.key p}

theorem slash_ok (a x) (w w' : World State) :
    (slash a x).run w = .ok ((),w') ↔ SlashGuards x w w' := by
  isi_ok [slash, SlashGuards, eligibleLane, common_ok, readResult_ok]
  constructor
  · rintro ⟨h1,h2,s,hs,hq,hh,he,t,ht,rest⟩
    rcases t with ⟨b,m,v,src,dst,rs,n⟩
    rcases rest with ⟨hr,hb,p,hp,⟨⟩,mid,hm,heq⟩
    exact ⟨h1,h2,s,hs,hq,hh,he,b,m,v,src,dst,rs,n,ht,hr,hb,p,hp,mid,hm,heq⟩
  · rintro ⟨h1,h2,s,hs,hq,hh,he,b,m,v,src,dst,rs,n,ht,rest⟩
    rcases rest with ⟨hr,hb,p,hp,mid,hm,heq⟩
    exact ⟨h1,h2,s,hs,hq,hh,he,⟨b,m,v,src,dst,rs,n⟩,ht,hr,hb,p,hp,(),mid,hm,heq⟩

theorem slash_within (a x) : (slash a x).Within Effects.transfers := by
  unfold slash
  effects [common_within, readResult_within, transfer_within]

theorem slash_permissionless (a : AccountId) (x) {w w' : World State} (h : SlashGuards x w w') :
    (slash a x).run w = .ok ((),w') := (slash_ok ..).mpr h

theorem slash_bounded (a x) {w w' : World State} (h : (slash a x).run w = .ok ((),w')) :
    ∃ s b m v src dst rs n, lifecycle w.fam = .ok s ∧
      inspectSlash s w.ledger x = .ok (b,m,v,src,dst,rs,n) ∧
      x.amount <= n ∧ x.amount*10000 <= n*m.bps := by
  obtain ⟨_,s,hs,_,_,_,b,m,v,src,dst,rs,n,hi,hr,hb,_⟩ := (slash_ok ..).mp h
  exact ⟨s,b,m,v,src,dst,rs,n,hs,hi,hb,hr⟩

theorem slash_conservation (a x) {w w' : World State} (h : (slash a x).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (slash_within a x).supply_eq rfl rfl rfl h

end Iroha.Isi.Finance.Staking
