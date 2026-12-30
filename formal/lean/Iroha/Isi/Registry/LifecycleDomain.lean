import Iroha.Isi.Registry.MetadataCommon

/-! Raw domain creation under Initial admission. The tables contain decoded images of stored
records. Malformed encodings have a distinct representation. Only canonical identifier,
address and record codecs, cryptographic hashes and signature verification are parameters.
The consensus-visible DomainCreated event has no projection write in World::emit_events. -/

namespace Iroha.Isi.Registry.LifecycleDomain
open Iroha.Isi.Registry.Metadata (put checks checks_ok checks_within Guards Context Reach)

abbrev Fields := List (String × String)
abbrev Hash := Nat

structure Body where
  version : Nat
  domain : String
  committee : String
  statement : Hash
  issued : Nat
  expires : Nat
  space : Option DataSpaceId
  firstHeight : Option Nat
  lastHeight : Option Nat
  metadata : Fields
  deriving Inhabited

structure Endorsement where
  body : Body
  signatures : List (Nat × Nat)
  deriving Inhabited

structure Policy where
  committee : String
  maxAge : Nat
  required : Bool
  deriving Inhabited

structure Committee where
  members : List Nat
  quorum : Nat
  deriving Inhabited

structure Key where
  endorsementRole : Bool
  disabled : Bool
  publicKey : Nat
  activation : Nat
  expiry : Option Nat

def maxU64 : Nat := 2^64 - 1

inductive LeaseStatus where
  | active | gracePeriod | redemption
  | frozen (deadline : Nat) (details : String)
  | tombstoned (reason : String)
  deriving Inhabited

structure Lease where
  selector : String
  nameHash : Hash
  owner : AccountId
  generation : Nat
  /-- Canonical encoding of the controller list. -/
  controllers : List String
  pricingClass : Nat
  registered : Nat
  expires : Nat
  grace : Nat
  redemption : Nat
  metadata : Fields
  auction : Option String
  status : LeaseStatus
  deriving Inhabited

structure Domain where
  id : String
  owner : AccountId
  logo : Option String
  metadata : Fields

structure Input where
  rawId : String
  logo : Option String
  metadata : Fields

structure Codec where
  canonicalDomain : String → Option String
  domainSelector : String → Option String
  nameHash : String → Hash
  domainHash : String → Hash
  bodyHash : Body → Hash
  endorsement : String → Option Endorsement
  allowlist : String → Option (List AccountId)
  signValid : Nat → Nat → Hash → Bool
  accountController : AccountId → Option String

structure State where
  context : Context
  now : Nat
  codec : Codec
  domains : String → Option Domain
  byOwner : AccountId → String → Bool
  /-- At SNS domain-record storage keys: absent, present-undecodable, or a decoded record. -/
  records : Hash → Option (Option Lease)
  policies : String → Option Policy
  committees : String → Option Committee
  defaultMembers : List Nat
  defaultQuorum : Nat
  spaces : List DataSpaceId
  overlap : Nat
  expiryGrace : Nat
  keyIds : Nat → List Nat
  keys : Nat → Option Key
  endorsements : Hash → Option (Endorsement × Nat)
  byDomain : String → List Hash

def active (s : State) (r : Lease) : Bool :=
  let released := match r.status with
    | .tombstoned _ => false
    | .frozen deadline _ => decide (s.now ≥ deadline)
    | _ => true
  released && s.now < r.redemption && s.now < r.grace && s.now < r.expires

def policy (s : State) (d : String) : Policy :=
  (s.policies d).getD ⟨"default", maxU64, s.defaultQuorum > 0⟩

def committee (s : State) (p : Policy) : Option Committee :=
  (s.committees p.committee).orElse fun _ =>
    if s.defaultMembers.isEmpty then none else some ⟨s.defaultMembers, s.defaultQuorum⟩

def eligible (s : State) (signer sig : Nat) (h : Hash) : Bool :=
  (s.keyIds signer).any fun id => (s.keys id).any fun k =>
    k.endorsementRole && !k.disabled && k.activation ≤ s.context.height &&
    k.expiry.all (fun e => s.context.height < min maxU64 (e + max s.overlap s.expiryGrace)) &&
    s.codec.signValid sig k.publicKey h

/-- The first signature of each eligible member consumes that signer's slot, including when
its signature fails verification. Counting saturates at the Rust u16 maximum. -/
def approvals (s : State) (c : Committee) (e : Endorsement) : Nat :=
  let (_, n) := e.signatures.foldl (fun (acc : List Nat × Nat) (sig : Nat × Nat) =>
    if c.members.contains sig.1 && !acc.1.contains sig.1 then
      (sig.1 :: acc.1, if eligible s sig.1 sig.2 (s.codec.bodyHash e.body)
        then min 65535 (acc.2 + 1) else acc.2)
    else acc) ([], 0)
  n

def keyValue (m : Fields) (k : String) : Option String := m.lookup k

def endorsementGuards (s : State) (d : String) (m : Fields) : Guards :=
  let p := policy s d
  if !p.required then [] else
  let raw := keyValue m "endorsement"
  let opt := raw.bind s.codec.endorsement
  let e := opt.getD default
  let b := e.body
  let c := committee s p
  let members := c.getD default
  [(raw.isSome, .malformed), (opt.isSome, .malformed),
   (b.domain == d, .policy), (b.statement == s.codec.domainHash d, .verification),
   (b.version == 1, .policy), (b.committee == p.committee, .policy),
   (b.expires > s.context.height, .policy), (b.issued ≤ s.context.height, .policy),
   (s.context.height - b.issued ≤ p.maxAge, .policy),
   (b.firstHeight.all (fun lo => b.lastHeight.all (lo ≤ ·)), .policy),
   (b.firstHeight.all (· ≤ s.context.height) && b.lastHeight.all (s.context.height ≤ ·), .policy),
   (b.space.all s.spaces.contains, .policy), (c.isSome, .notFound),
   (!members.members.isEmpty && members.quorum > 0 &&
      members.quorum ≤ min 65535 members.members.length, .policy),
   ((s.endorsements (s.codec.bodyHash b)).isNone, .alreadyExists),
   (approvals s members e ≥ members.quorum, .verification)]

def afterEndorse (s : State) (d : String) (m : Fields) : State :=
  if !(policy s d).required then s else
  let e := ((keyValue m "endorsement").bind s.codec.endorsement).getD default
  let h := s.codec.bodyHash e.body
  {s with endorsements := put s.endorsements h (some (e, s.context.height)),
          byDomain := if (s.byDomain d).contains h then s.byDomain
            else put s.byDomain d (s.byDomain d ++ [h])}

def allowlistGuards (s : State) (m : Fields) : Guards :=
  match keyValue m "kaigi_relay_allowlist" with
  | none => []
  | some v =>
    let rs := s.codec.allowlist v
    [(v.utf8ByteSize ≤ 1048576, .malformed), (rs.isSome, .malformed),
     ((rs.getD []).length ≤ 500, .malformed)]

def liveOwner (s : State) (selector : String) : Option AccountId := do
  let r ← (s.records (s.codec.nameHash selector)).join
  if active s r then some r.owner else none

def initialGuards (s : State) (a : AccountId) (i : Input) : Guards :=
  let domain := s.codec.canonicalDomain i.rawId
  let d := domain.getD ""
  let sel := s.codec.domainSelector d
  let selector := sel.getD ""
  let raw := s.records (s.codec.nameHash selector)
  let owner := liveOwner s selector
  [(s.context.genesis, .unauthorized), (domain.isSome, .malformed),
   (d != "genesis.universal", .policy), ((s.domains d).isNone, .alreadyExists),
   (sel.isSome, .malformed), (raw.all Option.isSome, .malformed),
   (raw.join.all (fun r => r.selector == selector && r.nameHash == s.codec.nameHash selector),
     .malformed),
   (owner.elim (s.context.committedHashes == 0) (· == a), .unauthorized)] ++
   i.metadata.map (fun (_, v) => (s.context.fits v, .policy)) ++
   [(!i.metadata.any (fun (k, _) => k.startsWith "kaigi__" || k.startsWith "kaigi_relay__" ||
       k.startsWith "kaigi_relay_lease__" || k.startsWith "kaigi_relay_feedback__"), .policy)] ++
   allowlistGuards s i.metadata ++ endorsementGuards s d i.metadata

def insert (s : State) (d : String) (a : AccountId) (i : Input) : State :=
  {s with domains := put s.domains d (some ⟨d, a, i.logo, i.metadata⟩),
          byOwner := put s.byOwner a (put (s.byOwner a) d true)}

def seed (s : State) (selector : String) (a : AccountId) : State :=
  let hash := s.codec.nameHash selector
  let record : Lease := ⟨selector, hash, a, 1, [(s.codec.accountController a).getD ""],
    0, 0, maxU64, maxU64, maxU64, [], none, .active⟩
  {s with records := put s.records hash (some (some record))}

def seedGuards (s : State) (d : String) (a : AccountId) : Guards :=
  [((s.codec.domainSelector d).isSome, .malformed), ((s.codec.accountController a).isSome, .malformed)]

def exec (a : AccountId) (i : Input) : Prog State Unit := do
  let w ← view
  let s := w.fam
  let d := (s.codec.canonicalDomain i.rawId).getD ""
  let selector := (s.codec.domainSelector d).getD ""
  checks (initialGuards s a i)
  let endorsed := afterEndorse s d i.metadata
  setFam endorsed
  require (endorsed.domains d).isNone .alreadyExists
  let created := insert endorsed d a i
  setFam created
  if (liveOwner s selector).isNone then
    checks (seedGuards created d a)
    setFam (seed created selector a)

def accepted (s : State) (a : AccountId) (i : Input) : Prop :=
  let d := (s.codec.canonicalDomain i.rawId).getD ""
  let sel := (s.codec.domainSelector d).getD ""
  let endorsed := afterEndorse s d i.metadata
  (∀ p ∈ initialGuards s a i, p.1 = true) ∧
  (endorsed.domains d).isNone = true ∧
  ((liveOwner s sel).isNone = true → ∀ p ∈ seedGuards (insert endorsed d a i) d a, p.1 = true)

def after (s : State) (a : AccountId) (i : Input) : State :=
  let d := (s.codec.canonicalDomain i.rawId).getD ""
  let sel := (s.codec.domainSelector d).getD ""
  let created := insert (afterEndorse s d i.metadata) d a i
  if (liveOwner s sel).isNone then seed created sel a else created

theorem exec_ok (a : AccountId) (i : Input) (w w' : World State) :
    (exec a i).run w = .ok ((), w') ↔ accepted w.fam a i ∧ w' = {w with fam := after w.fam a i} := by
  by_cases h : (liveOwner w.fam ((w.fam.codec.domainSelector
    ((w.fam.codec.canonicalDomain i.rawId).getD "")).getD "")).isNone = true
  all_goals isi_ok [exec, accepted, after, checks_ok, h, true_implies, false_implies, if_true, if_false, Bool.false_eq_true]

theorem exec_within (a : AccountId) (i : Input) : (exec a i).Within Effects.tables := by
  unfold exec
  effects [checks_within]

theorem authority {i : Input} {a : AccountId} {w w' : World State}
    (h : (exec a i).run w = .ok ((), w')) :
    w.fam.context.genesis = true ∧
    (liveOwner w.fam ((w.fam.codec.domainSelector
      ((w.fam.codec.canonicalDomain i.rawId).getD "")).getD "")).all (· == a) = true := by
  have hgs := ((exec_ok _ _ _ _).1 h).1.1
  refine ⟨hgs (w.fam.context.genesis, .unauthorized) (by simp [initialGuards]), ?_⟩
  let sel := (w.fam.codec.domainSelector ((w.fam.codec.canonicalDomain i.rawId).getD "")).getD ""
  have consent := hgs ((liveOwner w.fam sel).elim (w.fam.context.committedHashes == 0) (· == a), .unauthorized)
    (by simp [initialGuards, sel])
  change (liveOwner w.fam sel).all (· == a) = true
  cases ho : liveOwner w.fam sel <;> simp_all

theorem frameDomains (s : State) (d : String) (m : Fields) :
    (afterEndorse s d m).domains = s.domains ∧ (afterEndorse s d m).codec = s.codec ∧
    (afterEndorse s d m).byOwner = s.byOwner := by unfold afterEndorse; split <;> exact ⟨rfl,rfl,rfl⟩

/-- Every old domain row survives, and the new row names exactly the signer. -/
theorem domain_image {i : Input} {a : AccountId} {w w' : World State}
    (h : (exec a i).run w = .ok ((), w')) (d : String) :
    w'.fam.domains d = if d = (w.fam.codec.canonicalDomain i.rawId).getD ""
      then some ⟨d, a, i.logo, i.metadata⟩ else w.fam.domains d := by
  obtain ⟨_, rfl⟩ := (exec_ok _ _ _ _).1 h
  unfold after
  split <;> simp [seed, insert, (frameDomains ..).1] <;> split <;> simp_all [put]

inductive Step : World State → World State → Prop
  | register (a i) (h : (exec a i).run w = .ok ((), v)) : Step w v

/-- Creation cannot replace the owner, metadata or logo of any previously registered domain,
even across an arbitrary sequence of successful registrations. -/
theorem reachable_keeps {u v : World State} (steps : Reach Step u v)
    {d : String} {old : Domain} (hx : u.fam.domains d = some old) : v.fam.domains d = some old := by
  induction steps with
  | refl => exact hx
  | @next middle _ _ step ih =>
    cases step with
    | register a i h =>
      rw [domain_image h]
      split
      · rename_i he
        have guards := ((exec_ok _ _ _ _).1 h).1.1
        have absent := guards ((middle.fam.domains d).isNone, .alreadyExists) (by
          simp [initialGuards, he])
        simp_all
      · exact ih

isi "iroha.register" / "Domain" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Register<Domain>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn is_initial_genesis_context(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_domain_endorsement(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn verify_domain_endorsement_payload(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_endorsement_identity(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn resolve_endorsement_policy(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_endorsement_scope(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn resolve_endorsement_committee(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_unique_endorsement(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn count_endorsement_approvals(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn persist_endorsement_record(",
    "crates/iroha_core/src/sns.rs::pub fn active_domain_owner(",
    "crates/iroha_core/src/sns.rs::pub fn effective_status(",
    "crates/iroha_core/src/sns.rs::pub fn record_by_selector(",
    "crates/iroha_core/src/sns.rs::fn decode_record_for_selector(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_domain_entry(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_metadata_value_sizes(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn is_reserved_kaigi_metadata_key(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn decode_kaigi_relay_allowlist(",
    "crates/iroha_data_model/src/consensus.rs::pub fn is_live_at("]
  model := exec
  characterization := [exec_ok]
  effects := [exec_within]
  authority := [authority]
  invariant := [domain_image]

end Iroha.Isi.Registry.LifecycleDomain
