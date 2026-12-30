import Iroha.Isi.Runtime.ConsensusKeyReach

/-! What a rotation and a disabled key guarantee, and three counterexamples. -/

namespace Iroha.Isi.Runtime.ConsensusKeys

/-- The three instructions a consensus-key manager controls, and block boundaries. -/
inductive ManagerStep (c : Crypto) : World State → World State → Prop
  | register {w w' a id r} : (register c a id r).run w = .ok ((), w') → ManagerStep c w w'
  | rotate {w w' a id r} : (rotate c a id r).run w = .ok ((), w') → ManagerStep c w w'
  | disable {w w' a id} : (disable a id).run w = .ok ((), w') → ManagerStep c w w'
  | block {w : World State} {h lead ov cap al vs} : w.fam.height ≤ h →
      ManagerStep c w { w with fam := environment w.fam h lead ov cap al vs }

/-- The record stored under `i` is disabled. -/
def DisabledAt (i : KeyId) (w : World State) : Prop :=
  ∃ k, w.fam.keys i = some k ∧ k.status = .disabled

theorem manager_keeps_disabled {c : Crypto} {i : KeyId} {w w' : World State}
    (d : DisabledAt i w) (st : ManagerStep c w w') : DisabledAt i w' := by
  obtain ⟨k, hk, hd⟩ := d
  cases st with
  | register h =>
    obtain ⟨ok, rfl⟩ := (register_ok ..).1 h
    refine ⟨k, ?_, hd⟩
    rw [upsert_keys_ne, hk]
    intro e; have := ok.2.2.1; rw [← ok.2.1] at this; rw [e] at hk
    simp only [scheduled] at hk; rw [this] at hk; cases hk
  | rotate h =>
    obtain ⟨p, prev, ok, rfl⟩ := (rotate_ok ..).1 h
    refine ⟨k, ?_, hd⟩
    have h1 : i ≠ p := by
      intro e; subst e; rw [ok.found] at hk; cases hk; exact ok.enabled hd
    rw [upsert_keys_ne]
    · show put w.fam.keys p _ i = some k
      rw [put_ne h1, hk]
    intro e; have := ok.fresh; rw [← ok.named] at this; rw [e] at hk
    simp only [scheduled] at hk; rw [this] at hk; cases hk
  | @disable w' a id h =>
    obtain ⟨_, ⟨k', hk', _⟩, rfl⟩ := (disable_ok ..).1 h
    by_cases e : i = id
    · subst e; exact ⟨disabledRow w.fam k', by simp [disableAfter, hk'], rfl⟩
    · exact ⟨k, by simp [disableAfter, hk', put, e, hk], hd⟩
  | block => exact ⟨k, hk, hd⟩

/-- Under the key-lifecycle instructions a disabled record stays disabled forever. -/
theorem manager_disabled_forever {c : Crypto} {i : KeyId} {w w' : World State}
    (h : Reach (ManagerStep c) w w') (d : DisabledAt i w) : DisabledAt i w' :=
  h.invariant (P := DisabledAt i) (manager_keeps_disabled (c := c)) d

theorem rotate_keeps_disabled {c a id r i} {w w' : World State} (d : DisabledAt i w)
    (h : (rotate c a id r).run w = .ok ((), w')) : DisabledAt i w' := manager_keeps_disabled d (.rotate h)
theorem register_keeps_disabled {c a id r i} {w w' : World State} (d : DisabledAt i w)
    (h : (register c a id r).run w = .ok ((), w')) : DisabledAt i w' := manager_keeps_disabled d (.register h)
theorem disable_keeps_disabled {c : Crypto} {a id i} {w w' : World State} (d : DisabledAt i w)
    (h : (disable a id).run w = .ok ((), w')) : DisabledAt i w' :=
  manager_keeps_disabled (c := c) d (.disable h)

/-- Without an earlier expiry the replaced key is dead from `activation + overlap + grace` on. -/
theorem rotate_old_dies {c a id r} {w w' : World State}
    (h : (rotate c a id r).run w = .ok ((), w')) (p : KeyId) (prev : Key)
    (hp : r.replaces = some p) (hf : w.fam.keys p = some prev) (he : prev.expiry = none)
    (height grace : Nat)
    (late : satAdd (satAdd r.activation w.fam.overlap) grace ≤ height) :
    ∃ k, w'.fam.keys p = some k ∧ live k height grace = false := by
  obtain ⟨p', prev', e1, e2, e3, _⟩ := rotate_retires h
  rw [hp] at e1; cases e1
  rw [hf] at e2; cases e2
  refine ⟨_, e3, ?_⟩
  simp [live, retired, he, Nat.not_lt.2 late]

/-! ## Counterexamples -/

section Examples

def exCrypto : Crypto :=
  { algorithm := fun _ => some .blsNormal, popConsensus := fun _ _ => true, popSmall := fun _ _ => true,
    committeeId := fun p => ⟨.committee, p⟩, validatorId := fun p => ⟨.validator, p⟩ }

def oldId : KeyId := ⟨.validator, 1⟩
def newId : KeyId := ⟨.validator, 2⟩
def cmtId : KeyId := ⟨.committee, 7⟩
def mgr : AccountId := ⟨1⟩
def peerMgr : AccountId := ⟨2⟩

/-- One manager for each permission, height 10, lead 5, overlap 1. -/
def exWorld (keys : KeyId → Option Key) (byPk : Nat → Option (List KeyId)) : World State :=
  { ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩
    authz := ⟨fun a => if a = mgr then [manage] else if a = peerMgr then [managePeers] else [],
      fun _ => [], fun _ => none⟩
    fam := { height := 10, noHistory := false, lead := 5, overlap := 1, allowed := [.blsNormal],
             batchCap := 1, validators := [], peers := [], keys := keys, byPk := byPk } }

def longKey : Key := ⟨oldId, 7, some [], 1, some 1000000, none, .active⟩
def nextKey : Key := ⟨newId, 8, some [], 15, none, some oldId, .active⟩

def longWorld : World State :=
  exWorld (fun i => if i = oldId then some longKey else none) (fun p => if p = 7 then some [oldId] else none)

/-- Rotation keeps an existing expiry, however late: the overlap is one block, yet the replaced
key and its replacement are both live 985 blocks after the replacement's activation, with no
grace at all. -/
theorem rotate_overlap_counterexample : ∃ w', (rotate exCrypto mgr newId nextKey).run longWorld = .ok ((), w') ∧
    ∃ o n, w'.fam.keys oldId = some o ∧ w'.fam.keys newId = some n ∧
      live o 1000 0 = true ∧ live n 1000 0 = true ∧ w'.fam.overlap = 1 ∧ n.activation = 15 := by
  refine ⟨_, (rotate_ok ..).2 ⟨oldId, longKey, ⟨by decide, rfl, rfl, by decide, by decide, by decide,
    rfl, by decide, ?_, by decide⟩, rfl⟩, retired longWorld.fam nextKey longKey,
    scheduled longWorld.fam nextKey, by decide, by decide, by decide, by decide, rfl, rfl⟩
  intro e he; cases he; decide

def deadKey : Key := ⟨oldId, 7, some [], 1, some 10, none, .disabled⟩
def againKey : Key := ⟨newId, 7, some [], 15, none, none, .active⟩

def deadWorld : World State :=
  exWorld (fun i => if i = oldId then some deadKey else none) (fun p => if p = 7 then some [oldId] else none)

/-- A disabled public key returns: registering it again under another name makes it live. -/
theorem register_returns_counterexample : ∃ w', (register exCrypto mgr newId againKey).run deadWorld = .ok ((), w') ∧
    DisabledAt oldId deadWorld ∧ PubLive w'.fam 7 15 0 := by
  refine ⟨_, (register_ok ..).2 ⟨⟨by decide, rfl, by decide, by decide⟩, rfl⟩,
    ⟨deadKey, by decide, rfl⟩, newId, scheduled deadWorld.fam againKey, by decide, by decide, rfl, by decide⟩

def deadCommittee : Key := ⟨cmtId, 7, some [], 1, some 10, none, .disabled⟩
def evictedWorld : World State :=
  exWorld (fun i => if i = cmtId then some deadCommittee else none) (fun p => if p = 7 then some [cmtId] else none)

/-- A peer manager without CanManageConsensusKeys overwrites a disabled committee record: after
`Unregister<Peer>` the same peer registers again and the same identifier is live. -/
theorem committee_returns_counterexample :
    ∃ w', (registerCommittee exCrypto peerMgr ⟨7, [], none⟩).run evictedWorld = .ok ((), w') ∧
      evictedWorld.authz.holds peerMgr manage = false ∧
      DisabledAt cmtId evictedWorld ∧ ¬ DisabledAt cmtId w' ∧ PubLive w'.fam 7 15 0 := by
  refine ⟨_, (registerCommittee_ok ..).2 ⟨⟨Or.inr ⟨rfl, by decide⟩, by decide, rfl, rfl, by decide,
    Or.inl (by decide), (fun h => by cases h), fun _ => ⟨by decide, ?_, by decide⟩⟩, rfl⟩, by decide,
    ⟨deadCommittee, by decide, rfl⟩, ?_, cmtId, committeeKey exCrypto evictedWorld.fam ⟨7, [], none⟩,
    by decide, by decide, rfl, by decide⟩
  · intro k hk; cases hk; rfl
  · rintro ⟨k, hk, hd⟩
    have : k = committeeKey exCrypto evictedWorld.fam ⟨7, [], none⟩ := by
      have hk' : some (committeeKey exCrypto evictedWorld.fam ⟨7, [], none⟩) = some k := hk
      cases hk'; rfl
    rw [this] at hd; revert hd; decide

end Examples
end Iroha.Isi.Runtime.ConsensusKeys
