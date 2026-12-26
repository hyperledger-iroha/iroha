import Iroha.Isi.Runtime.Common

/-! ApplyThresholdKeyLifecycleCertificateV1: tables, the exact-roster quorum certificate and the
compare-and-set on the active session. Sessions, transcripts and peers are naturals with zero as the
zero identifier. Canonical decoding, transcript validation, roster hashing and signatures are
parameters. -/

namespace Iroha.Isi.Runtime.Threshold

inductive Action | finalizeBeacon | installTle | retireTle deriving DecidableEq

structure Cert where
  version : Bool
  action : Action
  expected : Option Nat
  effective : Nat
  network : Nat
  rosterHash : Nat
  committeeSize : Nat
  quorum : Nat
  session : Nat
  transcript : Nat
  publicState : List UInt8
  /-- Signer index and signature. -/
  sigs : List (Nat × Nat)

/-- A finalized global-beacon session with its lifecycle heights. -/
structure Beacon where
  session : Nat
  transcript : Nat
  network : Nat
  generation : Nat
  attempt : Nat
  startHeight : Nat
  finalizedAt : Nat
  activated : Option Nat
  retired : Option Nat
  deriving DecidableEq

structure Tle where
  session : Nat
  transcript : Nat
  network : Nat
  rosterHash : Nat
  committeeSize : Nat
  deriving DecidableEq

/-- `TleKeySessionLifecycleV1`. -/
structure Lifecycle where
  session : Nat
  activation : Nat
  expiry : Nat
  through : Nat
  closed : Option Nat
  uses : Nat
  maxUses : Nat
  deriving DecidableEq

inductive Binding | bootstrap | installed (session transcript : Nat) | pqV1 deriving DecidableEq

/-- `current_authority`: generation and epoch authorization, already checked against each other. -/
structure Authority where
  network : Nat
  generation : Nat
  validators : List Nat
  epoch : Nat
  first : Nat
  last : Nat
  beacon : Binding

/-- A frozen committee preparation of the next epoch, already validated against its authorization. -/
structure Preparation where
  beaconSession : Nat
  transition : Nat
  generation : Nat
  selectionHeight : Nat
  firstHeight : Nat
  committee : List Nat
  finished : Bool

/-- One selection interval: activation, last selectable height, session. -/
abbrev Interval := Nat × Nat × Nat

structure State where
  network : Nat
  height : Nat
  /-- The committee the lag-2 schedule holds for this height. -/
  roster : Option (List Nat)
  authority : Option Authority
  preparations : Nat → Option Preparation
  beacons : Nat → Option Beacon
  activeBeacon : Option Nat
  tles : Nat → Option Tle
  rosters : Nat → Option (List Nat)
  lifecycles : Nat → Option Lifecycle
  intervals : List Interval
  activeTle : Option Nat
  /-- Greatest committed opening deadline retaining a session. -/
  retention : Nat → Option Nat
  lifetime : Nat
  maxBallots : Nat

structure Crypto where
  hash : List Nat → Nat
  verify : Cert → Nat → Nat → Bool
  decodeBeacon : List UInt8 → Option Beacon
  beaconValid : Beacon → Bool
  /-- `authenticated_global_threshold_beacon_roster_hash_v1`. -/
  seats : Beacon → List Nat → Bool
  decodeTle : List UInt8 → Option Tle
  tleValid : Tle → Bool
  maxState : Nat

def installing : Action → Bool
  | .retireTle => false
  | _ => true

/-- Signature loop: strictly ascending indices into the roster, each verified. -/
def sigsOk (c : Crypto) (cert : Cert) (roster : List Nat) : Option Nat → List (Nat × Nat) → Bool
  | _, [] => true
  | prev, (i, g) :: l => prev.all (fun p => decide (p < i)) &&
      (roster[i]?).any (fun peer => c.verify cert peer g) && sigsOk c cert roster (some i) l

/-- `verify_threshold_key_lifecycle_certificate_v1` against the frozen roster. -/
def certGuards (c : Crypto) (cert : Cert) (roster : List Nat) (s : State) : Guards :=
  [(cert.version && cert.effective == s.height && cert.session != 0 && cert.expected != some 0 &&
      cert.transcript != 0 && decide (cert.publicState.length ≤ c.maxState) &&
      (installing cert.action != cert.publicState.isEmpty), .malformed),
   (if installing cert.action then cert.expected != some cert.session else cert.expected == some cert.session, .malformed),
   (!roster.isEmpty && (roster.length - 1) % 3 == 0 && decide (roster.length < 65536), .malformed),
   (cert.network == s.network && cert.rosterHash == c.hash roster && cert.committeeSize == roster.length &&
      cert.quorum == 2 * ((roster.length - 1) / 3) + 1, .policy),
   (cert.sigs.length == cert.quorum, .verification), (sigsOk c cert roster none cert.sigs, .verification)]

def activeOf (s : State) : Action → Option Nat
  | .finalizeBeacon => s.activeBeacon
  | _ => s.activeTle

/-- Checks every action shares. -/
def commonGuards (c : Crypto) (cert : Cert) (s : State) : Guards :=
  (s.roster.isSome, .verification) ::
  (match s.roster with | some r => certGuards c cert r s | none => []) ++
  [(cert.expected == activeOf s cert.action, .policy), (decide (s.height + 1 ≤ u64Max), .arithmetic)]

/-- The certificate verified against the frozen roster `r`, and the predecessor is unchanged. -/
structure Certified (c : Crypto) (cert : Cert) (r : List Nat) (s : State) : Prop where
  roster : s.roster = some r
  valid : ∀ g ∈ certGuards c cert r s, g.1 = true
  predecessor : cert.expected = activeOf s cert.action
  next : s.height + 1 ≤ u64Max

theorem commonGuards_ok {c cert} {s : State} :
    (∀ g ∈ commonGuards c cert s, g.1 = true) ↔ ∃ r, Certified c cert r s := by
  simp only [commonGuards, List.cons_append, List.forall_mem_cons, List.forall_mem_append,
    List.not_mem_nil, false_implies, implies_true, and_true, beq_iff_eq, decide_eq_true_eq]
  cases h : s.roster with
  | none =>
    simp only [Option.isSome_none, Bool.false_eq_true, false_and, false_iff, not_exists]
    intro r k; have := k.roster; rw [h] at this; cases this
  | some r =>
    simp only [Option.isSome_some, true_and]
    constructor
    · rintro ⟨h1, h2, h3⟩; exact ⟨r, h, h1, h2, h3⟩
    · rintro ⟨r', k⟩
      have e : r' = r := by have := k.roster; rw [h] at this; cases this; rfl
      subst e; exact ⟨k.valid, k.predecessor, k.next⟩

theorem sigsOk_spec {c cert roster} : ∀ {l : List (Nat × Nat)} {prev : Option Nat},
    sigsOk c cert roster prev l = true →
      (l.map Prod.fst).Nodup ∧ (∀ p, prev = some p → ∀ x ∈ l, p < x.1) ∧
      ∀ x ∈ l, ∃ peer, roster[x.1]? = some peer ∧ c.verify cert peer x.2 = true
  | [], _, _ => ⟨List.nodup_nil, (fun _ _ _ h => by cases h), (fun _ h => by cases h)⟩
  | (i, g) :: l, prev, h => by
    simp only [sigsOk, Bool.and_eq_true, Option.all_eq_true, decide_eq_true_eq, Option.any_eq_true] at h
    obtain ⟨⟨h1, peer, h2, h3⟩, h4⟩ := h
    obtain ⟨n, up, v⟩ := sigsOk_spec h4
    refine ⟨?_, ?_, ?_⟩
    · refine List.nodup_cons.2 ⟨?_, n⟩
      intro hm
      obtain ⟨x, hx, e⟩ := List.mem_map.1 hm
      have := up i rfl x hx
      simp only at e; omega
    · intro p hp x hx
      have a := h1 p hp
      rcases List.mem_cons.1 hx with rfl | hx
      · exact a
      · have := up i rfl x hx; omega
    · intro x hx
      rcases List.mem_cons.1 hx with rfl | hx
      · exact ⟨peer, h2, h3⟩
      · exact v x hx

/-- Authority: exactly `2f+1` distinct members of the frozen `3f+1` roster signed this certificate
for this height, network and roster. -/
theorem certified_quorum {c cert r} {s : State} (k : Certified c cert r s) :
    cert.effective = s.height ∧ cert.network = s.network ∧
      cert.sigs.length = 2 * ((r.length - 1) / 3) + 1 ∧ (cert.sigs.map Prod.fst).Nodup ∧
      ∀ x ∈ cert.sigs, ∃ peer, r[x.1]? = some peer ∧ c.verify cert peer x.2 = true := by
  have v := k.valid
  simp only [certGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true, Bool.and_eq_true, beq_iff_eq] at v
  obtain ⟨v1, _, _, v4, v5, v6⟩ := v
  have sp := sigsOk_spec v6
  exact ⟨v1.1.1.1.1.1.2, v4.1.1.1, by rw [v5, v4.2], sp.1, sp.2.2⟩

end Iroha.Isi.Runtime.Threshold
