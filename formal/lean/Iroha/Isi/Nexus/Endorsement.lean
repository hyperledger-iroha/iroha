import Iroha.Isi.Nexus.Base

/-! # Domain committees, endorsement policies and endorsements

`smartcontracts/isi/world.rs`: `RegisterDomainCommittee`, `SetDomainEndorsementPolicy` and
`SubmitDomainEndorsement`. Public keys, hashes and identifiers are numbers; the body hash and the
signature check are opaque. -/

namespace Iroha.Isi.Nexus.Endorsement

structure KeyRec where
  endorsement : Bool
  disabled : Bool
  activation : Nat
  expiry : Option Nat
  publicKey : Nat
  deriving DecidableEq

structure Committee where
  id : Nat
  members : List Nat
  quorum : Nat
  metadata : Nat
  deriving DecidableEq

structure Policy where
  committee : Nat
  maxAge : Nat
  required : Bool
  deriving DecidableEq

structure Body where
  version : Nat
  domain : Nat
  committee : Nat
  statement : Nat
  issued : Nat
  expires : Nat
  dataspace : Option Nat
  blockStart : Option Nat
  blockEnd : Option Nat
  metadata : Nat
  deriving DecidableEq

structure Endorsement where
  body : Body
  /-- (signer, signature) pairs. -/
  signatures : List (Nat × Nat)
  deriving DecidableEq

structure State where
  height : Nat
  /-- `key_overlap_grace_blocks` and `key_expiry_grace_blocks`. -/
  overlap : Nat
  grace : Nat
  /-- `nexus.endorsement`. -/
  defaultQuorum : Nat
  defaultKeys : List Nat
  dataspaces : List Nat
  domains : Nat → Bool
  keysByPk : Nat → List Nat
  keys : Nat → Option KeyRec
  committees : Table Nat Committee
  policies : Table Nat Policy
  /-- `domain_endorsements`: body hash to (endorsement, accepted height). -/
  records : Table Nat (Endorsement × Nat)
  byDomain : Table Nat (List Nat)

structure Crypto where
  domainHash : Nat → Nat
  bodyHash : Body → Nat
  /-- signature, public key, message. -/
  verify : Nat → Nat → Nat → Bool

abbrev W := World State

def manageKeys : Perm := ⟨"CanManageConsensusKeys", []⟩

/-- `ConsensusKeyRecord::is_live_at`. -/
def KeyRec.live (r : KeyRec) (s : State) : Bool :=
  !r.disabled && decide (r.activation ≤ s.height) &&
    r.expiry.all (fun e => decide (s.height < min (e + max s.grace s.overlap) u64Max))

/-- `DomainCommittee::is_valid`; the member count saturates at `u16::MAX`. -/
def Committee.valid (c : Committee) : Bool :=
  !c.members.isEmpty && decide (0 < c.quorum) && decide (c.quorum ≤ min c.members.length u16Max)

/-- Live endorsement records registered under a public key. -/
def State.liveKeys (s : State) (pk : Nat) : List KeyRec :=
  (s.keysByPk pk).filterMap (fun k => (s.keys k).bind (fun r =>
    if r.endorsement && r.live s then some r else none))

def distinct : List Nat → Bool
  | [] => true
  | x :: t => !t.contains x && distinct t

/-! ## RegisterDomainCommittee -/

def Register.guards (a : AccountId) (c : Committee) (w : W) : Guards :=
  [(w.authz.holds a manageKeys, .unauthorized), (c.valid, .malformed),
   (distinct c.members && c.members.all (fun m => !(w.fam.liveKeys m).isEmpty), .policy),
   ((w.fam.committees.get c.id).isNone, .alreadyExists)]

def Register.after (c : Committee) (s : State) : State :=
  { s with committees := s.committees.put c.id c }

def Register.exec (a : AccountId) (c : Committee) : Prog State Unit := do
  let w ← view
  checkAll (Register.guards a c w)
  setFam (Register.after c w.fam)

theorem Register.ok_iff (a : AccountId) (c : Committee) (w w' : W) :
    (Register.exec a c).run w = .ok ((), w') ↔
      (Register.guards a c w).hold ∧ w' = { w with fam := Register.after c w.fam } := by
  isi_ok [Register.exec, checkAll_ok]

theorem Register.within (a : AccountId) (c : Committee) :
    (Register.exec a c).Within Effects.tables := by
  unfold Register.exec; effects [checkAll_within]

theorem Register.authority {a c w w'} (h : (Register.exec a c).run w = .ok ((), w')) :
    w.authz.holds a manageKeys = true := ((ok_iff ..).1 h).1.nth 0 rfl

/-- A committee is registered once, with distinct live members and a reachable quorum. -/
theorem Register.sound {a c w w'} (h : (Register.exec a c).run w = .ok ((), w')) :
    w.fam.committees.get c.id = none ∧ w'.fam.committees.get c.id = some c ∧
      0 < c.quorum ∧ c.quorum ≤ c.members.length ∧ distinct c.members = true ∧
      ∀ m ∈ c.members, w.fam.liveKeys m ≠ [] := by
  obtain ⟨hg, rfl⟩ := (ok_iff ..).1 h
  have h1 := hg.nth 1 rfl
  have h2 := hg.nth 2 rfl
  have h3 := hg.nth 3 rfl
  simp only [Committee.valid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true,
    Option.isNone_iff_eq_none, Bool.not_eq_true'] at h1 h2 h3
  refine ⟨h3, by simp [after], h1.1.2, by omega, h2.1, fun m hm => ?_⟩
  have := h2.2 m hm
  intro e
  rw [e] at this
  cases this

/-! ## SetDomainEndorsementPolicy -/

def SetPolicy.guards (a : AccountId) (d : Nat) (p : Policy) (w : W) : Guards :=
  [(w.authz.holds a manageKeys, .unauthorized), (w.fam.domains d, .notFound),
   (p.maxAge != 0, .malformed), ((w.fam.committees.get p.committee).isSome, .notFound),
   ((w.fam.committees.get p.committee).any (·.valid), .policy)]

/-- The stored policy carries the committee's own identifier. -/
def SetPolicy.stored (p : Policy) (s : State) : Policy :=
  { p with committee := ((s.committees.get p.committee).map (fun c => c.id)).getD p.committee }

def SetPolicy.after (d : Nat) (p : Policy) (s : State) : State :=
  { s with policies := s.policies.put d (SetPolicy.stored p s) }

def SetPolicy.exec (a : AccountId) (d : Nat) (p : Policy) : Prog State Unit := do
  let w ← view
  checkAll (SetPolicy.guards a d p w)
  setFam (SetPolicy.after d p w.fam)

theorem SetPolicy.ok_iff (a : AccountId) (d : Nat) (p : Policy) (w w' : W) :
    (SetPolicy.exec a d p).run w = .ok ((), w') ↔
      (SetPolicy.guards a d p w).hold ∧ w' = { w with fam := SetPolicy.after d p w.fam } := by
  isi_ok [SetPolicy.exec, checkAll_ok]

theorem SetPolicy.within (a : AccountId) (d : Nat) (p : Policy) :
    (SetPolicy.exec a d p).Within Effects.tables := by
  unfold SetPolicy.exec; effects [checkAll_within]

theorem SetPolicy.authority {a d p w w'} (h : (SetPolicy.exec a d p).run w = .ok ((), w')) :
    w.authz.holds a manageKeys = true := ((ok_iff ..).1 h).1.nth 0 rfl

/-- The policy names a registered valid committee and a positive age bound. -/
theorem SetPolicy.sound {a d p w w'} (h : (SetPolicy.exec a d p).run w = .ok ((), w')) :
    p.maxAge ≠ 0 ∧ ∃ c, w.fam.committees.get p.committee = some c ∧ c.valid = true ∧
      w'.fam.policies.get d = some { p with committee := c.id } := by
  obtain ⟨hg, rfl⟩ := (ok_iff ..).1 h
  have h2 := hg.nth 2 rfl
  have h4 := hg.nth 4 rfl
  cases hc : w.fam.committees.get p.committee with
  | none => rw [hc] at h4; cases h4
  | some c =>
    rw [hc] at h4
    exact ⟨by simpa using h2, c, rfl, h4, by simp [after, stored, hc]⟩

/-! ## Approval counting -/

/-- A signature by a live endorsement key of this signer. -/
def State.approves (s : State) (C : Crypto) (msg : Nat) (sig : Nat × Nat) : Bool :=
  (s.liveKeys sig.1).any (fun r => C.verify sig.2 r.publicKey msg)

/-- `count_endorsement_approvals` before the `u16` saturation. Only the first signature of each
committee signer is examined. -/
def State.count (s : State) (C : Crypto) (msg : Nat) (members : List Nat) :
    List (Nat × Nat) → List Nat → Nat
  | [], _ => 0
  | sig :: t, seen =>
    if sig.1 ∉ members ∨ sig.1 ∈ seen then s.count C msg members t seen
    else (if s.approves C msg sig then 1 else 0) + s.count C msg members t (sig.1 :: seen)

/-- The counted approvals come from that many distinct committee members, each of whom signed with a
live endorsement key. -/
theorem State.count_distinct (s : State) (C : Crypto) (msg : Nat) (members : List Nat) :
    ∀ (sigs : List (Nat × Nat)) (seen : List Nat), ∃ S : List Nat, S.Nodup ∧
      S.length = s.count C msg members sigs seen ∧
      ∀ m ∈ S, m ∈ members ∧ m ∉ seen ∧ ∃ sig ∈ sigs, sig.1 = m ∧ s.approves C msg sig = true
  | [], _ => ⟨[], List.nodup_nil, rfl, fun m h => by cases h⟩
  | sig :: t, seen => by
    unfold State.count
    split
    · obtain ⟨S, hn, hl, hS⟩ := State.count_distinct s C msg members t seen
      refine ⟨S, hn, hl, fun m hm => ?_⟩
      obtain ⟨h1, h2, x, hx, h3⟩ := hS m hm
      exact ⟨h1, h2, x, List.mem_cons_of_mem _ hx, h3⟩
    · rename_i hne
      have hne : sig.1 ∈ members ∧ sig.1 ∉ seen := by
        constructor
        · exact Classical.byContradiction fun e => hne (Or.inl e)
        · exact fun e => hne (Or.inr e)
      obtain ⟨S, hn, hl, hS⟩ := State.count_distinct s C msg members t (sig.1 :: seen)
      have hS' : ∀ m ∈ S, m ∈ members ∧ m ∉ seen ∧
          ∃ x ∈ sig :: t, x.1 = m ∧ s.approves C msg x = true := by
        intro m hm
        obtain ⟨h1, h2, x, hx, h3⟩ := hS m hm
        exact ⟨h1, fun e => h2 (List.mem_cons_of_mem _ e), x, List.mem_cons_of_mem _ hx, h3⟩
      by_cases ha : s.approves C msg sig = true
      · refine ⟨sig.1 :: S, List.nodup_cons.2 ⟨fun hm => (hS _ hm).2.1 List.mem_cons_self, hn⟩,
          by simp [ha, hl]; omega, fun m hm => ?_⟩
        rcases List.mem_cons.1 hm with rfl | hm
        · exact ⟨hne.1, hne.2, sig, List.mem_cons_self, rfl, ha⟩
        · exact hS' m hm
      · exact ⟨S, hn, by simp [ha, hl], hS'⟩

end Iroha.Isi.Nexus.Endorsement
