import Iroha.Isi.SorafsPin.PinOrders

/-!
# Pin approval

`ApprovePinManifest`. Envelope JSON canonicality and each signature are opaque; the roster rules,
signer order, activity windows, quorum, digest retention and status machine are concrete. No
permission is consulted: the council envelope is the authority.
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

structure Envelope where
  /-- Size, JSON shape, optional name/alias fields and each signature entry are canonical. -/
  canonical : Bool
  manifest : Nat
  chunkDigest : Nat
  profile : Nat
  /-- Signer keys in envelope order. -/
  signers : List Nat
  /-- The signature of one key over the manifest digest verifies. -/
  verifies : Nat → Bool
  /-- `blake3(envelope)`. -/
  digest : Nat

def Signer.active (s : Signer) (height : Nat) : Bool :=
  decide (s.validFrom ≤ height) && s.revokedAt.all (fun r => decide (height < r))

def increasing : List Nat → Bool
  | a :: b :: rest => decide (a < b) && increasing (b :: rest)
  | _ => true

/-- `validate_council_approval_policy`. -/
def Config.rosterOk (c : Config) (height : Nat) : Bool :=
  !c.roster.isEmpty && decide (c.roster.length ≤ 64) && decide (c.quorum ≠ 0) &&
  decide (c.quorum ≤ c.roster.length) &&
  c.roster.all (fun s => s.idOk && s.ed25519 && s.revokedAt.all (fun r => decide (s.validFrom < r)))
  && increasing (c.roster.map Signer.id) && decide ((c.roster.map Signer.key).Nodup) &&
  decide (c.quorum ≤ (c.roster.filter (fun s => s.active height)).length)

/-- `verify_council_envelope`. -/
def Envelope.ok (e : Envelope) (s : State) (digest : Nat) (p : Pin) : Bool :=
  s.cfg.rosterOk s.height && e.canonical && e.manifest == digest &&
  e.chunkDigest == p.chunkDigest && e.profile == p.profile && !e.signers.isEmpty &&
  decide (e.signers.length ≤ 64) && increasing e.signers &&
  e.signers.all (fun k => (s.cfg.roster.find? (fun r => r.key == k)).any (fun r => r.active s.height)
    && e.verifies k) &&
  decide (s.cfg.quorum ≤ e.signers.length)

/-- The envelope digest the approval stores. -/
def digestToStore (p : Pin) (epoch : Nat) (env claimed : Option Nat) : Option Nat :=
  match p.status with
  | .pending => env
  | .approved e =>
    if e ≠ epoch then none else
    match p.envelope with
    | some x => if env.all (· == x) && claimed.all (· == x) then some x else none
    | none => env
  | .retired _ => none

def approvePin (p : Pin) (epoch digest : Nat) : Pin :=
  { p with approved := some epoch, status := .approved epoch, reason := none, envelope := some digest }

/-- Automatic order of a first approval. -/
def approvalOrder (s : State) (a : AccountId) (d : Nat) (old new : Pin) (od : Nat) (enc : Bool) :
    Option (Option Order) :=
  if old.status = .pending then (autoOrder s d new a s.epoch od enc).map some else some none

def approvedState (s : State) (a : AccountId) (d : Nat) (old new : Pin) (o : Option Order) : State :=
  { s with
    aliases := match new.alias with
      | some b => bindAlias s.aliases b d a s.epoch new.retention
      | none => s.aliases
    orders := match o with | some x => s.orders.put (autoId d) x | none => s.orders
    pins := s.pins.put d new
    marker := transitionMarkers s d old.status new.status }

/-- `ApprovePinManifest`. -/
def Approve.exec (a : AccountId) (d : Nat) (e : Option Envelope) (claimed : Option Nat)
    (od : Nat) (enc : Bool) : Prog State Unit := do
  let w ← view
  let s := w.fam
  let p ← expect (s.pins.get d) .notFound
  require (decide (p.submitted ≤ s.epoch)) .policy
  require (decide (s.epoch < p.retention)) .policy
  require (transitionOk s d p.status (.approved s.epoch)) .policy
  require (e.all (fun x => x.ok s d p)) .verification
  require (e.all (fun x => claimed.all (fun c => c == x.digest))) .malformed
  let dg ← expect (digestToStore p s.epoch (e.map Envelope.digest) claimed) .policy
  require ((approvePin p s.epoch dg).alias.all (fun b => aliasUnique s b.name (some d))) .alreadyExists
  let o ← expect (approvalOrder s a d p (approvePin p s.epoch dg) od enc) .policy
  setFam (approvedState s a d p (approvePin p s.epoch dg) o)

structure Approve.Guards (s : State) (a : AccountId) (d : Nat) (e : Option Envelope)
    (claimed : Option Nat) (od : Nat) (enc : Bool) (p : Pin) (dg : Nat) (o : Option Order) :
    Prop where
  stored : s.pins.get d = some p
  after : p.submitted ≤ s.epoch
  before : s.epoch < p.retention
  transition : transitionOk s d p.status (.approved s.epoch) = true
  envelope : ∀ x, e = some x → x.ok s d p = true
  claim : ∀ x, e = some x → ∀ c, claimed = some c → c = x.digest
  digest : digestToStore p s.epoch (e.map Envelope.digest) claimed = some dg
  alias : ∀ b, p.alias = some b → aliasUnique s b.name (some d) = true
  order : approvalOrder s a d p (approvePin p s.epoch dg) od enc = some o

theorem Approve.exec_ok_iff (a : AccountId) (d : Nat) (e : Option Envelope) (claimed : Option Nat)
    (od : Nat) (enc : Bool) (w w' : World State) :
    (Approve.exec a d e claimed od enc).run w = .ok ((), w') ↔
      ∃ p dg o, Approve.Guards w.fam a d e claimed od enc p dg o ∧
        w' = { w with fam := approvedState w.fam a d p (approvePin p w.fam.epoch dg) o } := by
  isi_ok [Approve.exec]
  have h1 : ∀ p, (e.all fun x => x.ok w.fam d p) = true ↔ ∀ x, e = some x → x.ok w.fam d p = true := by
    intro p; cases e <;> simp
  have h2 : (e.all fun x => claimed.all fun c => c == x.digest) = true ↔
      ∀ x, e = some x → ∀ c, claimed = some c → c = x.digest := by
    cases e <;> cases claimed <;> simp
  have h3 : ∀ q : Pin, (q.alias.all fun b => aliasUnique w.fam b.name (some d)) = true ↔
      ∀ b, q.alias = some b → aliasUnique w.fam b.name (some d) = true := by
    intro q; cases q.alias <;> simp
  simp only [h1, h2, h3]
  constructor
  · rintro ⟨p, g1, g2, g3, g4, g5, g6, dg, g7, g8, o, g9, h⟩
    exact ⟨p, dg, o, ⟨g1, g2, g3, g4, g5, g6, g7, g8, g9⟩, h⟩
  · rintro ⟨p, dg, o, ⟨g1, g2, g3, g4, g5, g6, g7, g8, g9⟩, h⟩
    exact ⟨p, g1, g2, g3, g4, g5, g6, dg, g7, g8, o, g9, h⟩

theorem Approve.exec_within (a : AccountId) (d : Nat) (e : Option Envelope) (claimed : Option Nat)
    (od : Nat) (enc : Bool) : (Approve.exec a d e claimed od enc).Within Effects.tables := by
  unfold Approve.exec; effects

theorem increasing_nodup : ∀ {l : List Nat}, increasing l = true → l.Nodup := by
  have key : ∀ (l : List Nat) (a : Nat), increasing (a :: l) = true →
      (∀ x ∈ l, a < x) ∧ increasing l = true := by
    intro l
    induction l with
    | nil => intro a _; simp [increasing]
    | cons b l ih =>
      intro a h
      simp only [increasing, Bool.and_eq_true, decide_eq_true_eq] at h
      refine ⟨fun x hx => ?_, h.2⟩
      rcases List.mem_cons.1 hx with rfl | hx
      · exact h.1
      · exact Nat.lt_trans h.1 ((ih b h.2).1 x hx)
  intro l
  induction l with
  | nil => intro _; exact List.nodup_nil
  | cons a l ih =>
    intro h
    obtain ⟨h1, h2⟩ := key l a h
    exact List.nodup_cons.2 ⟨fun hm => Nat.lt_irrefl _ (h1 a hm), ih h2⟩

variable {a : AccountId} {d : Nat} {e : Option Envelope} {claimed : Option Nat} {od : Nat}
  {enc : Bool} {w w' : World State}

/-- A pending manifest is approved only by a quorum of distinct, active, governed signers. -/
theorem Approve.authority (h : (Approve.exec a d e claimed od enc).run w = .ok ((), w'))
    {p : Pin} (hp : w.fam.pins.get d = some p) (hs : p.status = .pending) :
    ∃ x, e = some x ∧ x.signers.Nodup ∧ w.fam.cfg.quorum ≤ x.signers.length ∧
      w.fam.cfg.quorum ≠ 0 ∧ ∀ k ∈ x.signers, x.verifies k = true ∧
        ∃ r ∈ w.fam.cfg.roster, r.key = k ∧ r.active w.fam.height = true := by
  obtain ⟨p', dg, o, g, _⟩ := (Approve.exec_ok_iff ..).1 h
  obtain rfl : p' = p := by have := g.stored; rw [hp] at this; exact (Option.some.inj this).symm
  have hd := g.digest
  simp only [digestToStore, hs] at hd
  cases e with
  | none => simp at hd
  | some x =>
    have hx := g.envelope x rfl
    simp only [Envelope.ok, Config.rosterOk, Bool.and_eq_true, decide_eq_true_eq,
      List.all_eq_true] at hx
    refine ⟨x, rfl, increasing_nodup hx.1.1.2, hx.2, ?_, fun k hk => ?_⟩
    · exact hx.1.1.1.1.1.1.1.1.1.1.1.1.1.1.2
    · have hk' := hx.1.2 k hk
      refine ⟨hk'.2, ?_⟩
      have hf := hk'.1
      cases hr : w.fam.cfg.roster.find? (fun r => r.key == k) with
      | none => rw [hr] at hf; simp at hf
      | some r =>
        rw [hr] at hf
        refine ⟨r, List.mem_of_find?_eq_some hr, ?_, by simpa using hf⟩
        have := List.find?_some hr
        simpa using this

/-- Status is monotone: only a pending manifest, or one approved in the same second, is approved. -/
theorem Approve.monotone (h : (Approve.exec a d e claimed od enc).run w = .ok ((), w')) :
    ∃ p q, w.fam.pins.get d = some p ∧ w'.fam.pins.get d = some q ∧
      (p.status = .pending ∨ p.status = .approved w.fam.epoch) ∧
      q.status = .approved w.fam.epoch ∧ w.fam.epoch < q.retention ∧
      (∀ x, p.envelope = some x → p.status = .approved w.fam.epoch → q.envelope = some x) := by
  obtain ⟨p, dg, o, g, rfl⟩ := (Approve.exec_ok_iff ..).1 h
  refine ⟨p, approvePin p w.fam.epoch dg, g.stored, by simp [approvedState], ?_, rfl, g.before, ?_⟩
  · have hd := g.digest
    unfold digestToStore at hd
    split at hd
    · rename_i hs; exact Or.inl hs
    · rename_i x hs
      split at hd
      · cases hd
      · rename_i hx; right; rw [hs]; simp at hx; rw [hx]
    · cases hd
  · intro x hx hs
    have hd := g.digest
    simp only [digestToStore, hs, hx] at hd
    simp at hd
    show some dg = some x
    rw [hd.2]

/-- A retired manifest is never approved again. -/
theorem Approve.retired_final {p : Pin} {r : Nat} (hp : w.fam.pins.get d = some p)
    (hr : p.status = .retired r) : ¬ ∃ v, (Approve.exec a d e claimed od enc).run w = .ok ((), v) := by
  rintro ⟨v, hv⟩
  obtain ⟨p', q, h1, _, h3, _⟩ := Approve.monotone hv
  rw [hp] at h1; cases h1
  rcases h3 with h | h <;> rw [hr] at h <;> cases h

end Iroha.Isi.SorafsPin.Pin
