import Iroha.Isi.Custody.SettlementAtomicOpening
import Iroha.Isi.Custody.SettlementExecution

/-! The complete SettleAtomic handler: exact-consent validation, conditional opening
preparation, custody account creation, the prefunded batch, UID-checked row publication and
publication of the remaining return allowance and the receipt insertion. The native height is the numeric block height. The receipt value is
built before the first write from the validated intent; its canonical bytes are represented
by the encoding. The `EscrowEvent::Opened` and transfer events, finality telemetry and the
fee meter's classification of an already committed direct payment are outside this state. -/
namespace Iroha.Isi.Custody.Settlement.Atomic
open Iroha.Isi.Asset.Batch (ListSteps)

structure Receipt where
  authority : AccountId
  metadata : Nat
  movements : List Leg
  intent : Nat
  escrows : List Escrow.Id
  height : UInt64
  blockHash : Nat
  executedMs : UInt64

/-- The decoded link includes the part-specific business ID derived from the signed
original. A malformed or ambiguous link fails decoding. Hashes are abstract values. -/
structure ReturnLink where
  network : Nat
  original : BusinessId
  intent : Nat
  carrier : Nat
  reverse : BusinessId
  full : Bool

abbrev Allowances := Nat → Option (Nat × Nat)
abbrev ReturnWrite := Nat × Nat × Nat

structure Full where
  network : Nat
  /-- The settlement receipt table is shared with DvP and PvP. -/
  receipts : Bilateral.Receipts
  native : NativeWorld.State
  allowances : Allowances

structure Context where
  encoding : Encoding
  controls : EncodeControls
  receipt : Receipt → Nat
  height : UInt64
  blockHash : Nat
  createdMs : Nat
  /-- Only the exact externally signed singleton has a direct transaction hash. -/
  direct : Option Nat
  link : Nat → Option (Option ReturnLink)
  /-- Decode a retained atomic receipt with exactly one movement and no escrow. -/
  original : Nat → Option (AccountId × Nat × Movement)

/-- Consume only funded principal. No subsequent issuance occurs on exhaustion. -/
def consume (carrier available amount : Nat) : Option (Nat × Nat) :=
  if amount ≤ available then some (carrier, available - amount) else none

theorem consume_exact {carrier available amount next}
    (h : consume carrier available amount = some next) :
    next.1 = carrier ∧ next.2 + amount = available := by
  unfold consume at h
  split at h
  · cases h
    exact ⟨rfl, Nat.sub_add_cancel (by assumption)⟩
  · contradiction

/-- Prepare a single allowance update before any balance movement. The decoded ID
binds the part, network, original ID and successful transaction. -/
def returnWrite (c : Context) (i : Intent) (a : AccountId) (h : Nat) (f : Full) :
    Option (Option ReturnWrite) := do
  let link ← c.link i.metadata
  let direct : Option (Nat × Movement) := match c.direct, i.movements, i.escrows with
    | some tx, [m], [] =>
      if i.id.owner = a ∧ m.source.account = a ∧ m.source.scope = Scope.global
      then some (tx, m) else none
    | _, _, _ => none
  match link, direct with
  | none, none => pure none
  | none, some (tx, m) =>
    guard (f.allowances h = none)
    pure (some (h, tx, m.amount))
  | some _, none => none
  | some r, some (_, m) =>
    let some (.inr receipt) := f.receipts r.original | none
    let (owner, key, paid) ← c.original receipt
    guard (r.network = f.network ∧ key = r.intent ∧ r.reverse = i.id ∧
      owner = r.original.owner ∧ paid.source.account = owner ∧
      m.source = {paid.source with account := paid.recipient} ∧
      {m.source with account := m.recipient} = paid.source)
    guard (if r.full then m.amount = paid.amount else m.amount < paid.amount)
    let (carrier, remaining) ← f.allowances key
    guard (carrier = r.carrier ∧ remaining ≤ paid.amount)
    let row ← consume carrier remaining m.amount
    pure (some (key, row))

def publishAllowance (f : Full) : Option (Option ReturnWrite) → Allowances
  | some (some (k,row)) => fun j => if j = k then some row else f.allowances j
  | _ => f.allowances

def nativeLens : Lens Full NativeWorld.State where
  get := Full.native
  put s n := {s with native := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def projected (c : Context) (w : World Full) : World State :=
  ⟨w.ledger,w.authz,⟨w.fam.network,c.height,fun i => (w.fam.receipts i).map
    (fun r => match r with | .inl _ => 0 | .inr n => n)⟩⟩

def preflight (c : Context) (i : Intent) (a : AccountId) : Prog Full Nat := do
  let w ← view
  match (authorization c.encoding i a).run (projected c w) with
  | .error e => fail e
  | .ok (h,_) => pure h

/-- Validation of the intent against the state the handler reads. -/
structure Admitted (c : Context) (i : Intent) (a : AccountId) (h : Nat) (w : World Full) : Prop where
  shape : validate i = true
  network : i.network = w.fam.network
  unexpired : c.height ≤ i.expires.val
  fresh : w.fam.receipts i.id = none
  signer : w.ledger.account a = true
  hash : c.encoding.intentHash i = some h
  movements : ∀ m ∈ i.movements, consented w.authz c.encoding i a h m.source = true
  escrows : ∀ e ∈ i.escrows, consented w.authz c.encoding i a h e.source = true

theorem preflight_ok (c i a h) (w v : World Full) :
    (preflight c i a).run w = .ok (h,v) ↔ Admitted c i a h w ∧ v = w := by
  have key : ∀ t, (authorization c.encoding i a).run (projected c w) = .ok (t,projected c w) ↔
      Admitted c i a t w := by
    intro t
    rw [authorization_iff]
    constructor
    · rintro ⟨p,q,r,s,t,u,x,y,_⟩
      exact ⟨p,q,r,by simpa [projected] using s,t,u,x,y⟩
    · rintro ⟨p,q,r,s,t,u,x,y⟩
      exact ⟨p,q,r,by simp [projected,s],t,u,x,y,rfl⟩
  simp only [preflight,run_bind,run_view]
  cases hr : (authorization c.encoding i a).run (projected c w) with
  | error e =>
    have no : ¬ Admitted c i a h w := fun good => by
      have := (key h).2 good
      rw [hr] at this; cases this
    simp [no]
  | ok r =>
    obtain ⟨t,m⟩ := r
    have hm : m = projected c w := ((authorization_iff ..).1 hr).2.2.2.2.2.2.2.2
    subst hm
    constructor
    · intro ok
      cases ok
      exact ⟨(key _).1 hr,rfl⟩
    · rintro ⟨good,rfl⟩
      have := (key h).2 good
      rw [hr] at this; cases this; rfl

def receipt (c : Context) (i : Intent) (a : AccountId) (h : Nat) : Receipt :=
  ⟨a,i.metadata,i.movements.map movement,h,i.escrows.map EscrowLeg.id,c.height,c.blockHash,
    (min (2^64-1) c.createdMs).toUInt64⟩

def publish (c : Context) (i : Intent) (a : AccountId) (h : Nat) (f : Full) : Full :=
  {f with
    receipts := fun k => if k = i.id then some (.inr (c.receipt (receipt c i a h))) else f.receipts k
    allowances := publishAllowance f (returnWrite c i a h f)}

def exec (c : Context) (a : AccountId) (i : Intent) : Prog Full Unit := do
  let h ← preflight c i a
  let w ← view
  require (returnWrite c i a h w.fam).isSome .policy
  (executeMovements c.controls a i).lift nativeLens
  modifyFam (publish c i a h)

def Success (c : Context) (a : AccountId) (i : Intent) (w v : World Full) : Prop :=
  ∃ h, Admitted c i a h w ∧ (returnWrite c i a h w.fam).isSome = true ∧ ∃ n, Funded c.controls a i (Joined.sub nativeLens w) n ∧
    v = ⟨n.ledger,n.authz,publish c i a h {w.fam with native := n.fam}⟩

theorem ok (c a i w v) : (exec c a i).run w = .ok ((),v) ↔ Success c a i w v := by
  isi_ok [exec,Success,preflight_ok,Joined.lift_ok,funded_ok]
  constructor
  · rintro ⟨h,ha,hr,m,⟨n,hn,rfl⟩,rfl⟩
    exact ⟨h,ha,hr,n,hn,rfl⟩
  · rintro ⟨h,ha,hr,n,hn,rfl⟩
    exact ⟨h,ha,hr,_,⟨n,hn,rfl⟩,rfl⟩

theorem within (c a i) : (exec c a i).Within Escrow.openingEffects := by
  unfold exec preflight
  effects [Prog.Within.lift nativeLens (funded_within ..)]

/-- The signer debits its own buckets. Every other debited bucket, of a movement or of an
escrow opening, belongs to an owner whose one-shot consent names this exact intent hash. -/
theorem authority {c a i w v} (ok' : (exec c a i).run w = .ok ((),v)) :
    w.ledger.account a = true ∧ ∃ h, c.encoding.intentHash i = some h ∧
    ∀ k, (∃ m ∈ i.movements, m.source = k) ∨ (∃ e ∈ i.escrows, e.source = k) → k.account ≠ a →
      ∃ p, w.authz.holds a p ∧ p.name = "CanExecuteSettlement" ∧
        c.encoding.decode p.scope = some ⟨i.id,h,k⟩ := by
  obtain ⟨h,good,_⟩ := (ok ..).1 ok'
  refine ⟨good.signer,h,good.hash,fun k used foreign => ?_⟩
  have hc : consented w.authz c.encoding i a h k = true := by
    rcases used with ⟨m,hm,rfl⟩ | ⟨e,he,rfl⟩
    · exact good.movements m hm
    · exact good.escrows e he
  apply sources_authority
  simpa [consented,foreign] using hc

theorem conservation {c a i w v} (h : (exec c a i).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (within ..).supply_eq rfl rfl rfl h

/-- One-shot: the identifier was unused before and carries this receipt afterwards. -/
theorem committed {c a i w v} (h : (exec c a i).run w = .ok ((),v)) :
    w.fam.receipts i.id = none ∧ (∃ n, v.fam.receipts i.id = some (.inr n)) ∧
      ∀ k, k ≠ i.id → v.fam.receipts k = w.fam.receipts k := by
  obtain ⟨t,good,_,n,_,rfl⟩ := (ok ..).1 h
  exact ⟨good.fresh,⟨_,by simp [publish]; rfl⟩,fun k ne => by simp [publish,ne]⟩

/-- A prepared allowance is published in the same transition as the receipt. -/
theorem allowance_retained {c a i w v h k row}
    (run : (exec c a i).run w = .ok ((),v)) (hash : c.encoding.intentHash i = some h)
    (prepared : returnWrite c i a h w.fam = some (some (k,row))) :
    v.fam.allowances k = some row := by
  obtain ⟨t,good,_,n,_,rfl⟩ := (ok ..).1 run
  have same := Option.some.inj (good.hash.symm.trans hash)
  subst t
  change publishAllowance _ (returnWrite c i a h w.fam) k = some row
  rw [prepared]
  simp [publishAllowance]

/-- A committed linked return consumes exactly its reverse movement from the
original carrier's allowance. In particular even a fully funded receiver
cannot overdraw the original by splitting a return across several identities. -/
theorem linked_debit {c a i w v r} (run : (exec c a i).run w = .ok ((),v))
    (linked : c.link i.metadata = some (some r)) :
    ∃ m before after, i.movements = [m] ∧ m.source.account = a ∧
      w.fam.allowances r.intent = some (r.carrier,before) ∧
      v.fam.allowances r.intent = some (r.carrier,after) ∧
      after + m.amount = before := by
  obtain ⟨h,good,hr,_⟩ := (ok ..).1 run
  obtain ⟨write,hw⟩ := Option.isSome_iff_exists.mp hr
  have hw₀ := hw
  unfold returnWrite at hw
  rw [linked] at hw
  simp only [Option.bind_eq_bind, Option.bind_some] at hw
  split at hw <;> try contradiction
  rename_i link direct r' tx m hr' hd
  cases hr'
  split at hd <;> try contradiction
  split at hd <;> try contradiction
  cases hd
  split at hw <;> try contradiction
  simp [Option.bind_eq_some_iff,guard] at hw
  obtain ⟨_,key,_,_,⟨_,same,_⟩,_,carrier,before,prev,⟨owner,_⟩,
    next,after,taken,rfl⟩ := hw
  subst key carrier
  obtain ⟨sameCarrier,remaining⟩ := consume_exact taken
  change next = r.carrier at sameCarrier
  subst next
  have auth : i.id.owner = a ∧ m.source.account = a ∧ m.source.scope = Scope.global :=
    by assumption
  exact ⟨m,before,after,by assumption,auth.2.1,prev,
    allowance_retained run good.hash hw₀,remaining⟩

/-- Replaying the same identifier is refused whoever signs it and whatever it contains. -/
theorem no_replay {c a i w v} (h : (exec c a i).run w = .ok ((),v)) (c' b) (j : Intent)
    (same : j.id = i.id) : ∀ z, (exec c' b j).run v ≠ .ok ((),z) := by
  intro z run
  have f := (committed run).1
  obtain ⟨_,⟨n,hn⟩,_⟩ := committed h
  rw [same,hn] at f
  cases f

/-- All or nothing: a refused leg, opening or row leaves the complete state unchanged. -/
theorem rollback {c a i w} {e : Err} (h : (exec c a i).run w = .error e) :
    Tx.apply [exec c a i] w = w := by
  apply Tx.atomic (e := e)
  change ((exec c a i).bind (fun _ => Prog.ret ())).run w = _
  rw [run_bind',h]

end Iroha.Isi.Custody.Settlement.Atomic
