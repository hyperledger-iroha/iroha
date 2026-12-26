import Iroha.Isi.Privacy.SettlementGovernance

/-! Public Prepare material and the exact staged-lock records. The proof predicates below
authenticate committee signatures and proofs of possession. A committee signs in the suite of its
validators' keys: one BLS-normal aggregate with a proof of possession per member, or three
individual ML-DSA-65 signatures without any. The suite, roster selection, bitmap quorum, phase
body, manifest bindings, ciphertext framing, ordinals and resource keys are explicit. -/

namespace Iroha.Isi.Privacy.Settlement

structure FeeIntent where
  sponsorProgram : Option (Nat × Nat)
  limits : List (Nat × AssetDefId × Nat)
  gas : Option Nat
  deriving DecidableEq

structure Leg where
  ordinal : Nat
  key : PoolKey
  asset : Nat
  audit : Nat
  payload : Nat
  delta : Nat
  availability : Nat
  deriving DecidableEq

structure Manifest where
  version : Nat
  network : Nat
  bundle : Nat
  context : Nat
  expiry : Nat
  sponsor : AccountId
  /-- The carried sponsor policy (an identity of the policy value), absent for a single-key
  sponsor (`specs/account_id_commitment.md` section 6.2). -/
  sponsorPolicy : Option Nat
  fee : FeeIntent
  feeDigest : Nat
  reimbursement : Nat
  reimbursementLeg : Nat
  legs : List Leg
  deriving DecidableEq

structure Encrypted where
  recipient : Nat
  ephemeral : Nat
  commitment : Nat
  ciphertext : List UInt8
  deriving DecidableEq

structure Delta where
  version : Nat
  bundle : Nat
  ordinal : Nat
  key : PoolKey
  asset : Nat
  /-- The retained root the spends prove membership under, and its epoch. A delta names no
  successor: finalization appends its outputs to whatever head is current. -/
  anchorRoot : Nat
  anchorEpoch : Nat
  nullifiers : List Nat
  outputs : List Nat
  encrypted : List Encrypted
  statement : Nat
  proof : Nat
  capsule : Nat
  audit : Nat
  auditEpoch : Nat
  /-- `account_batch_digest`: the ordinary-account plan this leg was proved against, if any.
  The delta digest covers it. -/
  account : Option Nat
  deriving DecidableEq

/-- `PrivateSettlementCommitteeSuiteV1`: the signature suite of a validator's consensus key. -/
inductive Suite where | bls | mldsa
  deriving DecidableEq

structure Roster where
  hash : Nat
  validators : List Nat
  /-- One proof of possession per member of a BLS-normal roster, none for ML-DSA-65. -/
  pops : List (List UInt8)
  deriving DecidableEq

structure Catalog where
  rosters : List Roster
  slots : List Nat
  deriving DecidableEq

structure Body where
  network : Nat
  bundle : Nat
  manifest : Nat
  ordinal : Nat
  route : Route
  delta : Nat
  authority : Nat
  prepared : Nat
  commit : Bool
  context : Nat
  expiry : Nat
  deriving DecidableEq

/-- `PrivateSettlementQuorumSignatureV1`: a same-message BLS-normal aggregate, or the signers'
ML-DSA-65 signatures in ascending committee order. -/
inductive Quorum where
  | bls (aggregate : List UInt8)
  | mldsa (signatures : List (List UInt8))
  deriving DecidableEq

structure Cert where
  index : Nat
  body : Body
  bitmap : Nat
  signature : Quorum
  deriving DecidableEq

structure Barrier where
  version : Nat
  manifest : Manifest
  catalog : Catalog
  deltas : List Delta
  prepares : List Cert
  prepared : Nat
  deriving DecidableEq

structure Wire where
  feeHash : FeeIntent → Option Nat
  /-- The callback receives the bundle-ID preimage with the bundle id and final sidecar
  digests removed. -/
  bundleHash : Manifest → Option Nat
  manifestHash : Manifest → Option Nat
  deltaHash : Delta → Option Nat
  rosterHash : List Nat → Nat
  authorityHash : Route → Roster → Option Nat
  /-- The committee suite of a validator key; none for every other algorithm. -/
  keySuite : Nat → Option Suite
  verifiesPop : Nat → List UInt8 → Bool
  /-- The aggregate BLS check over the signers' keys and proofs of possession. -/
  verifyAggregate : Body → List (Nat × List UInt8) → List UInt8 → Bool
  /-- One member's ML-DSA-65 check. -/
  verifyMember : Body → Nat → List UInt8 → Bool
  preparedHash : Manifest → Catalog → List Delta → List (Nat × Body) → Option Nat

def routeOrder (r : Route) : List Nat := [r.space,r.lane,r.incarnation]

def Manifest.intentMaterial (m : Manifest) : Manifest :=
  {m with
    bundle := 0
    version := 0
    fee := ⟨none,[],none⟩
    legs := m.legs.map (fun l => {l with payload := 0, delta := 0, availability := 0})}

def Manifest.valid (c : Wire) (m : Manifest) : Bool :=
  decide (2 ≤ m.legs.length ∧ m.legs.length ≤ 255) && m.version == 1 && m.context != 0 &&
  decide (m.context < m.expiry ∧ m.reimbursementLeg < m.legs.length) &&
  m.fee.sponsorProgram.all (fun (_,revision) => revision != 0) &&
  m.fee.limits.all (fun (_,_,amount) => amount != 0) &&
  decide ((m.fee.limits.map Prod.fst).Pairwise (· < ·)) &&
  m.feeDigest != 1 && m.reimbursement != 1 && c.feeHash m.fee == some m.feeDigest &&
  m.legs.zipIdx.all (fun (l,i) => l.ordinal == i) &&
  decide ((m.legs.map (fun l => routeOrder l.key.route)).Pairwise (· < ·)) &&
  decide ((m.legs.map (fun l => l.key.route.space)).Nodup) &&
  m.legs.all (fun l => l.key.route.incarnation != 1 && l.key.id != 0 && l.asset != 1 && l.audit != 1) &&
  c.bundleHash m.intentMaterial == some m.bundle &&
  m.legs.all (fun l => l.payload != 1 && l.delta != 1 && l.availability != 1)

def Delta.valid (d : Delta) : Bool :=
  d.version == 1 &&
  [d.bundle,d.key.route.incarnation,d.asset,d.statement,d.proof,d.capsule,d.audit].all (· != 1) &&
  [d.key.id,d.anchorRoot,d.anchorEpoch,d.auditEpoch].all (· != 0) &&
  d.nullifiers.length == 2 && d.outputs.length == 3 && d.encrypted.length == 3 &&
  !d.nullifiers.contains 0 && !d.outputs.contains 0 && decide d.nullifiers.Nodup &&
  decide d.outputs.Nodup && decide (d.encrypted.map Encrypted.recipient).Nodup &&
  (d.outputs.zip d.encrypted).all fun (v,o) =>
    o.recipient != 0 && o.ephemeral != 0 && o.commitment == v &&
    hybridNote o.ciphertext
where
  /-- `private_settlement_encrypted_output_has_codec_shape_v1`: the 1,312-byte hybrid note,
  `IPH1`, ML-KEM-768 ciphertext, nonce and AEAD ciphertext, none of the last three all zero. -/
  hybridNote (b : List UInt8) : Bool :=
    b.length == 1312 && b.take 4 == [73,80,72,49] && ((b.drop 4).take 1088).any (· != 0) &&
    ((b.drop 1092).take 24).any (· != 0) && (b.drop 1116).any (· != 0)

/-- `PrivateSettlementCommitteeSuiteV1::of_validators`: the one suite every member's key has. -/
def Roster.suite (c : Wire) (r : Roster) : Option Suite := do
  let first ← r.validators.head?
  let suite ← c.keySuite first
  if r.validators.all (c.keySuite · == some suite) then some suite else none

/-- Whether the roster carries exactly the proofs of possession its suite needs. -/
def Suite.popsShape (pops : List (List UInt8)) : Suite → Bool
  | .bls => pops.length == 4 && pops.all (·.length == 96)
  | .mldsa => pops.isEmpty

def Roster.shape (c : Wire) (r : Roster) : Bool :=
  r.validators.length == 4 && decide r.validators.Nodup && (r.suite c).any (Suite.popsShape r.pops) &&
  r.hash == c.rosterHash r.validators

def Roster.signedKeys (c : Wire) (r : Roster) : Bool :=
  r.shape c && (r.validators.zip r.pops).all (fun (k,p) => c.verifiesPop k p)

def Catalog.atLeg (cat : Catalog) (i : Nat) : Option Roster := do
  let idx ← cat.slots[i]?
  cat.rosters[idx]?

def Catalog.valid (c : Wire) (cat : Catalog) (m : Manifest) : Bool :=
  cat.slots.length == m.legs.length && !cat.rosters.isEmpty && decide (cat.rosters.length ≤ m.legs.length) &&
  cat.rosters.all (Roster.shape c) && decide (cat.rosters.map Roster.hash).Nodup &&
  cat.slots.eraseDups == List.range cat.rosters.length

def Quorum.suite : Quorum → Suite
  | .bls _ => .bls
  | .mldsa _ => .mldsa

/-- The exact widths both decoders enforce. -/
def Quorum.shape : Quorum → Bool
  | .bls aggregate => aggregate.length == 96
  | .mldsa signatures => signatures.length == 3 && signatures.all (·.length == 3309)

def Cert.shape (ord : Nat) (body : Body) (q : Cert) : Bool :=
  q.index == ord && q.body == body && decide (q.bitmap < 16) &&
  ((List.range 4).filter q.bitmap.testBit).length == 3 &&
  q.signature.shape && q.body.bundle != 1 && q.body.manifest != 1 && q.body.delta != 1 &&
  q.body.authority != 1 && q.body.commit == (q.body.prepared != 1)

/-- The entries of a committee-ordered list whose bit is set, in ascending order. -/
def selected {α : Type} (bitmap : Nat) (l : List α) : List α :=
  l.zipIdx.filterMap fun (x,i) => if bitmap.testBit i then some x else none

/-- `PrivateSettlementQuorumSignatureV1::verify` over a well-formed certificate. The roster holds
four distinct keys of the signature's suite, and each of the three selected members signed. -/
def Cert.verify (c : Wire) (r : Roster) (ord : Nat) (body : Body) (q : Cert) : Bool :=
  let members := selected q.bitmap r.validators
  q.shape ord body && r.validators.length == 4 && decide r.validators.Nodup &&
  r.suite c == some q.signature.suite && members.length == 3 &&
  match q.signature with
  | .bls aggregate => r.pops.length == 4 &&
      c.verifyAggregate q.body (selected q.bitmap (r.validators.zip r.pops)) aggregate
  | .mldsa signatures => r.pops.isEmpty &&
      (members.zip signatures).all (fun (k,s) => c.verifyMember q.body k s)

def phaseBody (c : Wire) (m : Manifest) (r : Roster) (l : Leg) (d : Delta)
    (commit : Bool) (prepared : Nat) : Option Body := do
  if d.bundle != m.bundle || d.ordinal != l.ordinal || d.key != l.key || d.asset != l.asset ||
      d.audit != l.audit || c.deltaHash d != some l.delta then none else
  let mh ← c.manifestHash m
  let authority ← c.authorityHash l.key.route r
  return ⟨m.network,m.bundle,mh,d.ordinal,d.key.route,l.delta,authority,prepared,commit,m.context,m.expiry⟩

def Barrier.statements (b : Barrier) : List (Nat × Body) := b.prepares.map (fun q => (q.index,q.body))

def Barrier.equivalent (a b : Barrier) : Bool :=
  a.version == b.version && a.manifest == b.manifest && a.catalog == b.catalog &&
  a.deltas == b.deltas && a.statements == b.statements && a.prepared == b.prepared

def Barrier.valid (c : Wire) (b : Barrier) : Bool :=
  let m := b.manifest
  b.version == 1 && m.valid c && b.deltas.length == m.legs.length && b.prepares.length == m.legs.length &&
  b.prepared != 1 && b.catalog.valid c m &&
  decide ((b.deltas.flatMap (fun d => d.encrypted.map Encrypted.recipient)).Nodup) &&
  m.legs.zipIdx.all (fun (l,i) => (do
    let d ← b.deltas[i]?
    let q ← b.prepares[i]?
    let r ← b.catalog.atLeg i
    let body ← phaseBody c m r l d false 1
    return d.valid && r.signedKeys c && q.verify c r i body).getD false) &&
  c.preparedHash m b.catalog b.deltas b.statements == some b.prepared

/-- Staged-lock keys. No key names a pool head: registered legs on one pool share it, and
each appends at finalization. -/
inductive Resource where
  | bundle (id : Nat)
  | nullifier (key : PoolKey) (n : Nat)
  | output (key : PoolKey) (v : Nat)
  | recipient (id : Nat)
  /-- `AccountLock`: an ordinary-account funding lock, by escrow id, pinned by a bridge bundle. -/
  | accountLock (id : Nat)
  deriving DecidableEq

inductive Lock where
  /-- The bundle row: the registered barrier, its height and the escrow ids of the funding locks
  its plan pins, in debit order (`pinned_locks`). -/
  | barrier (original : Barrier) (registered : Nat) (pins : List Nat)
  /-- An owned row; a pin row's ordinal is its debit's position in the plan. -/
  | resource (bundle prepared ordinal : Nat)
  deriving DecidableEq

/-- Some delta binds an ordinary-account plan. -/
def Barrier.bridged (b : Barrier) : Bool := b.deltas.any (·.account.isSome)

/-- `private_settlement_staged_lock_records_v1`: the bundle row, each leg's resource rows and one
row per pinned funding lock, all derived from the stored bundle row alone. -/
def Barrier.resourceRows (b : Barrier) (h : Nat) (pins : List Nat) : List (Resource × Lock) :=
  (.bundle b.manifest.bundle, .barrier b h pins) :: ((b.deltas.zipIdx.flatMap fun (d,i) =>
    let owner := Lock.resource b.manifest.bundle b.prepared i
    (d.nullifiers.map (Resource.nullifier d.key) ++
      d.outputs.map (Resource.output d.key) ++ d.encrypted.map (fun o => Resource.recipient o.recipient)).map (·,owner)) ++
    pins.zipIdx.map fun (id,i) => (Resource.accountLock id, Lock.resource b.manifest.bundle b.prepared i))

/-- A bridge bundle pins exactly one lock per leg (the plan has one debit per leg); any other
bundle pins none. -/
def Barrier.lockable (c : Wire) (b : Barrier) (h : Nat) (pins : List Nat) : Bool :=
  b.valid c && h != 0 && decide (b.manifest.context ≤ h ∧ h < b.manifest.expiry) &&
  pins.length == (if b.bridged then b.deltas.length else 0) &&
  decide ((b.resourceRows h pins).map Prod.fst).Nodup

def lookupLock (rows : List (Resource × Lock)) (k : Resource) : Option Lock :=
  (rows.find? (fun e => e.1 == k)).map Prod.snd

/-- The bundle a row counts toward. A barrier row counts toward its barrier's bundle wherever it
is stored, and a resource row toward its recorded owner. This is the owner used by the node's
per-bundle row count (`rebuild_private_settlement_lock_indexes_v1`). The node keeps that count in
a derived index. Registration and every release update the index in the same transaction as the
table, and load rebuilds it from the table for both World generations. The model reads the
table directly. Its refinement hypothesis is that the index equals `ownedCount` on every
reachable World generation. An index entry for `b` then exists exactly when some row is owned by
`b`. -/
def owned (b : Nat) (row : Resource × Lock) : Bool :=
  match row.2 with | .barrier old _ _ => old.manifest.bundle == b | .resource id .. => id == b

/-- The number of rows owned by `b`: the value of the node's derived count index. -/
def ownedCount (rows : List (Resource × Lock)) (b : Nat) : Nat :=
  (rows.filter (owned b)).length

/-- `exact_staged_lock_keys_v1`: every row derived from the stored bundle row, the pinned funding
locks included, must be present with its exact value, and the bundle must own exactly as many rows
as it expects. The expected keys are distinct and every expected row is owned by the bundle, so the
count rules out any extra owned row, including a barrier row stored elsewhere. -/
def exactLocks (c : Wire) (rows : List (Resource × Lock)) (b : Barrier) : Option (List Resource) := do
  let .barrier old h pins ← lookupLock rows (.bundle b.manifest.bundle) | none
  if !old.equivalent b || !old.lockable c h pins then none else
  let expected := old.resourceRows h pins
  if ownedCount rows b.manifest.bundle != expected.length ||
      !expected.all (fun (k,v) => lookupLock rows k == some v) then
    none else some (expected.map Prod.fst)

/-! The node decides "no extra row" by count equality. On a table with distinct keys, as the
node's map has, that is the scan over every row the bundle owns. -/

private theorem nodup_length_le {α : Type} [DecidableEq α] :
    ∀ {l₁ l₂ : List α}, l₁.Nodup → l₁ ⊆ l₂ → l₁.length ≤ l₂.length
  | [], _, _, _ => Nat.zero_le _
  | a :: t, l₂, nd, s => by
    have ⟨ha, nt⟩ := List.nodup_cons.1 nd
    have mem : a ∈ l₂ := s List.mem_cons_self
    have st : t ⊆ l₂.erase a := fun x hx => by
      have hne : x ≠ a := fun e => ha (e ▸ hx)
      exact (List.mem_erase_of_ne hne).2 (s (List.mem_cons_of_mem a hx))
    have := nodup_length_le nt st
    rw [List.length_erase_of_mem mem] at this
    have := List.length_pos_of_mem mem
    simp only [List.length_cons]
    omega

private theorem nodup_of_keys {rows : List (Resource × Lock)} (keys : (rows.map Prod.fst).Nodup) :
    rows.Nodup :=
  List.Pairwise.of_map Prod.fst (fun _ _ h e => h (congrArg Prod.fst e)) keys

private theorem key_unique : ∀ {rows : List (Resource × Lock)}, (rows.map Prod.fst).Nodup →
    ∀ {x y : Resource × Lock}, x ∈ rows → y ∈ rows → x.1 = y.1 → x = y
  | [], _, _, _, hx, _, _ => nomatch hx
  | a :: t, keys, x, y, hx, hy, h => by
    rw [List.map_cons, List.nodup_cons] at keys
    cases List.mem_cons.1 hx with
    | inl ex =>
      cases List.mem_cons.1 hy with
      | inl ey => rw [ex, ey]
      | inr yt => exact absurd (List.mem_map.2 ⟨y, yt, by rw [← h, ex]⟩) keys.1
    | inr xt =>
      cases List.mem_cons.1 hy with
      | inl ey => exact absurd (List.mem_map.2 ⟨x, xt, by rw [h, ey]⟩) keys.1
      | inr yt => exact key_unique keys.2 xt yt h

/-- Take a table with distinct keys and expected rows with distinct keys, each present in the
table and owned by `b`. Then `b` owns exactly as many rows as are expected iff every row owned by
`b` has an expected key. -/
theorem ownedCount_eq_length_iff {rows expected : List (Resource × Lock)} {b : Nat}
    (keys : (rows.map Prod.fst).Nodup) (expectedKeys : (expected.map Prod.fst).Nodup)
    (present : ∀ r ∈ expected, r ∈ rows) (own : ∀ r ∈ expected, owned b r = true) :
    ownedCount rows b = expected.length ↔
      ∀ r ∈ rows, owned b r = true → r.1 ∈ expected.map Prod.fst := by
  have hexp : expected.Nodup := nodup_of_keys expectedKeys
  have hF : (rows.filter (owned b)).Nodup := (nodup_of_keys keys).filter _
  have sub : expected ⊆ rows.filter (owned b) := fun r hr =>
    List.mem_filter.2 ⟨present r hr, own r hr⟩
  have le := nodup_length_le hexp sub
  unfold ownedCount
  constructor
  · intro h r hr ho
    refine Classical.byContradiction fun hk => ?_
    have hr' : r ∈ rows.filter (owned b) := List.mem_filter.2 ⟨hr, ho⟩
    have sub' : expected ⊆ (rows.filter (owned b)).erase r := fun e he => by
      have hne : e ≠ r := fun heq => hk (List.mem_map.2 ⟨e, he, by rw [heq]⟩)
      exact (List.mem_erase_of_ne hne).2 (sub he)
    have := nodup_length_le hexp sub'
    rw [List.length_erase_of_mem hr'] at this
    have := List.length_pos_of_mem hr'
    omega
  · intro h
    have sub2 : rows.filter (owned b) ⊆ expected := fun r hr => by
      obtain ⟨hr, ho⟩ := List.mem_filter.1 hr
      obtain ⟨e, he, hek⟩ := List.mem_map.1 (h r hr ho)
      have : e = r := key_unique keys (present e he) hr hek
      exact this ▸ he
    have := nodup_length_le hF sub2
    omega


/-- Every row of a registration, each pin row included, is owned by its bundle. -/
theorem resourceRows_owned (old : Barrier) (h : Nat) (pins : List Nat) :
    ∀ r ∈ old.resourceRows h pins, owned old.manifest.bundle r = true := by
  intro r hr
  simp only [Barrier.resourceRows, List.mem_cons, List.mem_append, List.mem_flatMap,
    List.mem_map] at hr
  rcases hr with rfl | ⟨_, _, k, _, rfl⟩ | ⟨_, _, rfl⟩
  · simp [owned]
  · simp [owned]
  · simp [owned]

/-- On a table with distinct keys, the count check of `exactLocks` is the scan "no row owned by
the bundle lies outside its expected keys". -/
theorem exactLocks_scan (c : Wire) (rows : List (Resource × Lock)) (b : Barrier)
    (keys : (rows.map Prod.fst).Nodup) :
    exactLocks c rows b = (do
      let .barrier old h pins ← lookupLock rows (.bundle b.manifest.bundle) | none
      if !old.equivalent b || !old.lockable c h pins then none else
      let expected := old.resourceRows h pins
      if !expected.all (fun (k,v) => lookupLock rows k == some v) ||
          rows.any (fun r => owned b.manifest.bundle r && !(expected.map Prod.fst).contains r.1) then
        none else some (expected.map Prod.fst)) := by
  unfold exactLocks
  cases hl : lookupLock rows (.bundle b.manifest.bundle) with
  | none => rfl
  | some l =>
    cases l with
    | resource => rfl
    | barrier old h pins =>
      simp only [Option.bind_eq_bind, Option.bind_some]
      by_cases g : (!old.equivalent b || !old.lockable c h pins) = true
      · simp only [g, if_true]
      · simp only [g, Bool.false_eq_true, if_false]
        simp only [Bool.or_eq_true, Bool.not_eq_true', not_or, Bool.not_eq_false] at g
        obtain ⟨eqv, lock⟩ := g
        have same : old.manifest = b.manifest := by
          simp only [Barrier.equivalent, Bool.and_eq_true, beq_iff_eq] at eqv
          exact eqv.1.1.1.1.2
        have nd : ((old.resourceRows h pins).map Prod.fst).Nodup := by
          simp only [Barrier.lockable, Bool.and_eq_true, decide_eq_true_eq] at lock
          exact lock.2
        by_cases all : (old.resourceRows h pins).all (fun (k,v) => lookupLock rows k == some v) = true
        · have present : ∀ r ∈ old.resourceRows h pins, r ∈ rows := by
            intro r hr
            have := List.all_eq_true.1 all r hr
            simp only [beq_iff_eq, lookupLock, Option.map_eq_some_iff] at this
            obtain ⟨e, he, hv⟩ := this
            have mem := List.mem_of_find?_eq_some he
            have k := List.find?_some he
            simp only [beq_iff_eq] at k
            exact (Prod.ext k hv) ▸ mem
          have own : ∀ r ∈ old.resourceRows h pins, owned b.manifest.bundle r = true :=
            same ▸ resourceRows_owned old h pins
          have iff := ownedCount_eq_length_iff keys nd present own
          have all' : (old.resourceRows h pins).all (fun x => lookupLock rows x.fst == some x.snd) = true :=
            all
          have hany : (rows.any fun r => owned b.manifest.bundle r &&
                !((old.resourceRows h pins).map Prod.fst).contains r.1) =
              (ownedCount rows b.manifest.bundle != (old.resourceRows h pins).length) := by
            by_cases cnt : ownedCount rows b.manifest.bundle = (old.resourceRows h pins).length
            · rw [cnt, bne_self_eq_false, List.any_eq_false]
              intro r hr
              cases ho : owned b.manifest.bundle r
              · simp
              · simp [iff.1 cnt r hr ho]
            · rw [bne_iff_ne.2 cnt]
              refine Classical.byContradiction fun nn => cnt (iff.2 fun r hr ho => ?_)
              simp only [Bool.not_eq_true, List.any_eq_false] at nn
              have := nn r hr
              simp only [ho, Bool.true_and, Bool.not_eq_false', List.elem_eq_mem,
                decide_eq_true_eq] at this
              exact this
          rw [all', hany]
          cases (ownedCount rows b.manifest.bundle != (old.resourceRows h pins).length) <;> rfl
        · simp [all]

/-- The funding locks the bundle row under `bundle` pins. -/
def pinsOf (rows : List (Resource × Lock)) (bundle : Nat) : List Nat :=
  match lookupLock rows (.bundle bundle) with
  | some (.barrier _ _ pins) => pins
  | _ => []

/-- `private_settlement_lock_pinned_v1`: a registered bundle pins this escrow. -/
def pinned (rows : List (Resource × Lock)) (id : Nat) : Bool :=
  (lookupLock rows (.accountLock id)).isSome

end Iroha.Isi.Privacy.Settlement
