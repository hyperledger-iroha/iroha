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

def sumLots (h : Nat) (z : Nat) (lots : Lots) : Except Err Nat :=
  (lots.takeWhile (·.1 <= h)).foldlM (init := z) fun n (_,q) => addQuantity n q

def sumPending (h : Nat) (z : Nat) (sh : Share) : Except Err Nat :=
  sh.pending.foldlM (init := z) fun n (id,u) => do
    check (canonicalPending id u)
    if h <= u.slashThrough then sumLots h n u.lots else pure n

def shareExposure (h : Nat) (sh : Share) : Except Err Nat := do
  addQuantity (← sumLots h 0 sh.lots) (← sumPending h 0 sh)

def exposure (s : State) (v : Validator) (h : Nat) : Except Err (List (ShareKey × Share) × Nat) := do
  let rows := s.shares.filter fun (k,_) => validatorKey k == v.key
  check (rows.all fun (k,sh) => k == sh.key)
  check (v.stakeAccount == v.key.2)
  let (b,own,eligible,p) ← rows.foldlM (init := (0,0,0,0)) fun (b,own,eligible,p) (k,sh) => do
    check (validLots sh.lots sh.bonded)
    let b ← addQuantity b sh.bonded
    let own ← if k.2.2 == v.stakeAccount then addQuantity own sh.bonded else pure own
    pure (b,own,← sumLots h eligible sh.lots,← sumPending h p sh)
  check (b == v.totalStake && own == v.selfStake)
  return (rows,← addQuantity eligible p)

/-- At an offence height the eligible lots form a prefix in the canonical height order. -/
def debitLots (h loss : Nat) (lots : Lots) : Except Err (Lots × Nat) := do
  let left ← get (remainingAfterLots (lots.takeWhile (·.1 <= h)) loss) .arithmetic
  return ((takeLots lots (loss - left)).2, left)

def debitPending (h : Nat) (rs : List (Nat × Unbond)) (remaining : Nat) :
    Except Err (List (Nat × Unbond)) := do
  let (rev,n) ← rs.foldlM (init := ([],remaining)) fun (acc,n) (id,u) => do
    if n == 0 || h > u.slashThrough then pure ((id,u)::acc,n) else
      let (lots,left) ← debitLots h n u.lots
      let amount ← subQuantity u.amount (← subQuantity n left)
      pure (if amount == 0 then acc else (id,{u with amount, lots})::acc,left)
  check (n == 0)
  return rev.reverse

/-- Floor cumulative losses in nano-XOR, using the same canonical order as the share map. -/
def cumulativeLoss (loss cumulative total : Nat) : Nat :=
  loss * cumulative / (total * nanoXor) * nanoXor

structure Debits where
  rows : List (ShareKey × Share) := []
  cumulative : Nat := 0
  allocated : Nat := 0
  bonded : Nat := 0
  ownBonded : Nat := 0

def debitShares (rows : List (ShareKey × Share)) (v : Validator) (h amount exposed : Nat) :
    Except Err Debits := do
  let own ← match rows.lookup (v.key.1,v.key.2,v.key.2) with
    | none => pure 0
    | some sh => shareExposure h sh
  let ownLoss := min own amount
  let loss ← subQuantity amount ownLoss
  let total ← subQuantity exposed own
  let d ← rows.foldlM (init := ({} : Debits)) fun d (k,sh) => do
    let self := k.2.2 == v.key.2
    let (part,d) ← if self then pure (ownLoss,d) else if loss == 0 then pure (0,d) else do
      let cumulative ← addQuantity d.cumulative (← shareExposure h sh)
      check (total > 0) .arithmetic
      let allocated := cumulativeLoss loss cumulative total
      -- The rounded quotient must fit before subtracting the previous quotient.
      check (representable allocated) .arithmetic
      let part ← subQuantity allocated d.allocated
      pure (part,{d with cumulative, allocated})
    let (lots,left) ← debitLots h part sh.lots
    let delta ← subQuantity part left
    let bonded ← subQuantity sh.bonded delta
    let pending ← debitPending h sh.pending left
    check (validLots lots bonded && pending.all fun (id,u) => canonicalPending id u)
    let sum ← addQuantity d.bonded delta
    let row := (k,{sh with bonded, lots, pending})
    pure {d with rows := row :: d.rows, bonded := sum, ownBonded := if self then delta else d.ownBonded}
  check (d.allocated == loss)
  return {d with rows := d.rows.reverse}

structure SlashPlan where
  validator : Validator
  rows : List (ShareKey × Share)
  src : AssetKey
  dst : AssetKey
  exposed : Nat
  limit : Nat

def inspectSlash (s : State) (l : Ledger) (x : SlashRequest) :
    Except Err (Nat × MoneyPolicy × Validator × AssetKey × AssetKey × List (ShareKey × Share) × Nat) := do
  let p ← admissionPolicy s
  check (s.height - x.offence <= sat64 (p.horizon + p.delay))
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
  let d ← debitShares rows v x.offence x.amount exposed
  let totalStake ← subQuantity v.totalStake d.bonded
  let selfStake ← subQuantity v.selfStake d.ownBonded
  let v' ← deactivate {v with totalStake, selfStake} boundary (v.key.1 == 0)
  let replacement := {v' with status := .slashed x.id}
  -- This transaction always carries a signed monetary plan. Native consensus
  -- penalties are determined by the parent block on their own path.
  check (preservesOpening s v replacement)
  return ⟨replacement,d.rows,src,dst,exposed,m.bps⟩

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

theorem slash_preserves_opening (a x) {w w' : World State} (h : (slash a x).run w = .ok ((),w')) :
    ∃ s b m v src dst rs n p, lifecycle w.fam = .ok s ∧
      inspectSlash s w.ledger x = .ok (b,m,v,src,dst,rs,n) ∧
      slashChanges s x b m v src dst rs n = .ok p ∧ preservesOpening s v p.validator := by
  obtain ⟨_,s,hs,_,_,_,b,m,v,src,dst,rs,n,hi,_,_,p,_,hp,_,_⟩ := (slash_ok ..).mp h
  refine ⟨s,b,m,v,src,dst,rs,n,p,hs,hi,hp,?_⟩
  simp only [slashChanges, exceptBindOk, Pure.pure, Except.pure, Except.ok.injEq] at hp
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,hg,rfl⟩ := hp
  simpa [check] using hg

theorem slash_conservation (a x) {w w' : World State} (h : (slash a x).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (slash_within a x).supply_eq rfl rfl rfl h

end Iroha.Isi.Finance.Staking
