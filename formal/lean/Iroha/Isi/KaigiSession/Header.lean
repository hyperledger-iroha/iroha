import Iroha.Isi.KaigiSession.Members

/-! Instructions that change a typed call's header: the media key of a member or the host, the host's
usage statistic, the relay route and its health reports, and the tariff. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Artifacts AuthContext Action ProofBytes Lineage active
  sharesFresh need need_eq UsageArgs HealthArgs Feedback relayDomain allowed relayLeaseMs)

variable {A : Type}

/-! ## Media keys -/

/-- `SetKaigiMediaKeyV1`. The epoch must be able to advance even when the key stays the same. -/
def mediaKeyBody (ctx : Ctx A) (who : AccountId) (key : Option Nat) : Body A := fun w r => do
  need (openAt ctx.now r.call)
  let lin ← currentLineage w.fam.base.lineage w.ledger who
  need (decide (r.call.epoch < u64Max))
  if lin.contains r.call.host then
    if r.call.hostMediaKey = key then pure {}
    else pure { room := some { r with
      call := { r.call with hostMediaKey := key, epoch := r.call.epoch + 1 } } }
  else do
    let xs ← seatsInLineage r.seats lin
    let d ← liveRow xs
    let p ← d.2.page
    let e ← (Rows.get (r.pages p) d.1).filter (·.sequence == d.2.sequence)
    if e.mediaKey = key then pure {} else pure { room := some (r.setSeatKey d.1 p key) }

/-- Whose key an accepted instruction names. -/
inductive Keyed (r : Room) (lin : List AccountId) (key : Option Nat) (x : Edit) : Prop
  | same (hk : (lin.contains r.call.host = true ∧ r.call.hostMediaKey = key) ∨
      ∃ p o e, lin.contains o = true ∧ Rows.get (r.pages p) o = some e ∧ e.mediaKey = key) (hx : x = {})
  | host (hh : lin.contains r.call.host = true) (hk : r.call.hostMediaKey ≠ key)
      (hx : x = { room := some { r with
        call := { r.call with hostMediaKey := key, epoch := r.call.epoch + 1 } } })
  | member (o : AccountId) (s : Seat) (p : Nat) (e : Presence) (hh : lin.contains r.call.host = false)
      (hs : Rows.get r.seats o = some s) (hp : s.page = some p) (ho : lin.contains o = true)
      (he : Rows.get (r.pages p) o = some e) (hk : e.mediaKey ≠ key)
      (hx : x = { room := some (r.setSeatKey o p key) })

theorem mediaKeyBody_some {ctx : Ctx A} {who : AccountId} {key : Option Nat} {w : World (State A)}
    {r : Room} {x : Edit} (hs : Rows.Sorted r.seats) (h : mediaKeyBody ctx who key w r = some x) :
    openAt ctx.now r.call = true ∧ r.call.epoch < u64Max ∧
      ∃ lin, currentLineage w.fam.base.lineage w.ledger who = some lin ∧ Keyed r lin key x := by
  simp only [mediaKeyBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq,
    decide_eq_true_eq] at h
  obtain ⟨_, h1, lin, h2, _, h3, h⟩ := h
  refine ⟨h1, h3, lin, h2, ?_⟩
  split at h
  · rename_i hh
    split at h
    · rename_i hk; cases h; exact .same (.inl ⟨hh, hk⟩) rfl
    · rename_i hk; cases h; exact .host hh hk rfl
  · rename_i hh
    have hh : lin.contains r.call.host = false := by simpa using hh
    simp only [Option.bind_eq_some_iff, Option.filter_eq_some_iff, beq_iff_eq] at h
    obtain ⟨xs, h4, ⟨o, s⟩, h5, p, h6, e, ⟨h7, h8⟩, h⟩ := h
    obtain ⟨h9, h10, _⟩ := liveRow_some (seatsInLineage_ranked hs h4) h5
    split at h
    · rename_i hk; cases h; exact .same (.inr ⟨p, o, e, h10, h7, hk⟩) rfl
    · rename_i hk; cases h; exact .member o s p e hh h9 h6 h10 h7 hk rfl

/-! ## Usage statistic -/

/-- A report of a private call opens the host's commitment for exactly this segment. -/
def usageProven (ctx : Ctx A) (f : Kaigi.State) (c : Call) (a : UsageArgs) : Bool :=
  match c.hostCommitment, a.commitment with
  | none, none => a.proof.isNone
  | some h, some u => a.proof.any fun p => Kaigi.verifierOk ctx.base f.usageVerifier f.proofs p &&
      ctx.base.pure_.verifyUsage p c.id c.host c.inst c.segments a.duration a.gas h u
  | _, _ => false

def reportedCall (c : Call) (a : UsageArgs) : Call :=
  { c with duration := c.duration + a.duration, gas := c.gas + a.gas, segments := c.segments + 1 }

/-- `record_usage`. The numbers are the host's own statistic. No payment reads them. -/
def usageBody (ctx : Ctx A) (who : AccountId) (a : UsageArgs) : Body A := fun w r =>
  let c := reportedCall r.call a
  if a.duration ≠ 0 ∧ openAt ctx.now r.call = true ∧ isHost w who r.call.host = true ∧
      c.duration ≤ u64Max ∧ c.gas ≤ u64Max ∧ c.segments ≤ u32Max ∧
      c.duration ≤ ctx.now - r.call.createdAt ∧ c.gas = r.call.gasFor c.duration ∧
      usageProven ctx w.fam.base r.call a = true then
    some { room := some { r with call := c },
           base := fun f => if r.call.isPrivate then Kaigi.chargeUsage f a else f }
  else none

theorem usageBody_eq {ctx : Ctx A} {who : AccountId} {a : UsageArgs} {w : World (State A)} {r : Room}
    {x : Edit} : usageBody ctx who a w r = some x ↔
      (a.duration ≠ 0 ∧ openAt ctx.now r.call = true ∧ isHost w who r.call.host = true ∧
        (reportedCall r.call a).duration ≤ u64Max ∧ (reportedCall r.call a).gas ≤ u64Max ∧
        (reportedCall r.call a).segments ≤ u32Max ∧
        (reportedCall r.call a).duration ≤ ctx.now - r.call.createdAt ∧
        (reportedCall r.call a).gas = r.call.gasFor (reportedCall r.call a).duration ∧
        usageProven ctx w.fam.base r.call a = true) ∧
      x = { room := some { r with call := reportedCall r.call a },
            base := fun f => if r.call.isPrivate then Kaigi.chargeUsage f a else f } := by
  unfold usageBody
  dsimp only
  split
  · rename_i h; exact ⟨fun e => ⟨h, (Option.some.inj e).symm⟩, fun e => congrArg some e.2.symm⟩
  · rename_i h; exact ⟨fun e => (nomatch e), fun e => absurd e.1 h⟩

/-! ## Relay route -/

/-- `KaigiRelayRouteV1::from`: the header keeps the hash of each HPKE key. -/
def hashedRoute (ctx : Ctx A) (m : Manifest) : Manifest :=
  { m with hops := m.hops.map fun h => { h with key := ctx.keyHash h.key } }

/-- One hop of a stored route against the live registration. -/
def storedHopOk (ctx : Ctx A) (f : Kaigi.State) (l : Ledger) (expiry : Nat) (h : Hop) : Bool :=
  (relayDomain f l h.relay).any fun d => allowed f l d h.relay &&
    (f.registry.find? fun x => x.1 == h.relay).map (·.2) == some d &&
    (f.relays d h.relay).any fun r => ctx.base.pure_.keyOk r.key && r.bandwidth != 0 &&
      ctx.keyHash r.key == h.key &&
      decide (relayLeaseMs ≤ r.leaseExpiry ∧ expiry ≤ r.leaseExpiry ∧ r.leaseExpiry ≤ ctx.base.now + relayLeaseMs)

/-- `ensure_route_relays_registered` for a stored route. -/
def routeLive (ctx : Ctx A) (f : Kaigi.State) (l : Ledger) (m : Manifest) : Bool :=
  decide (ctx.base.now < m.expiry) && f.lineage.graphOk (m.hops.map (·.relay)) &&
  m.hops.all (fun h => ((active f.lineage l h.relay).bind id).isSome) &&
  decide (m.hops.map fun h => (active f.lineage l h.relay).bind id).Nodup &&
  m.hops.all (storedHopOk ctx f l m.expiry)

/-- A route that was admitted is usable: hashing its keys loses nothing the later check needs. -/
theorem routeLive_hashed {ctx : Ctx A} {f : Kaigi.State} {l : Ledger} {m : Manifest}
    (h : Kaigi.manifestLive ctx.base f l m = true) : routeLive ctx f l (hashedRoute ctx m) = true := by
  simp only [Kaigi.manifestLive, Bool.and_eq_true] at h
  obtain ⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, h5⟩ := h
  simp only [routeLive, hashedRoute, List.map_map, List.all_map, Function.comp_def, Bool.and_eq_true]
  refine ⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, ?_⟩
  rw [List.all_eq_true] at h5 ⊢
  intro x hx
  have := h5 x hx
  simp only [Kaigi.hopOk, storedHopOk, Option.any_eq_true, Bool.and_eq_true, beq_iff_eq] at this ⊢
  obtain ⟨d, hd, h6, r, hr, h7, h8⟩ := this
  exact ⟨d, hd, h6, r, hr, ⟨h7.1, congrArg ctx.keyHash h7.2⟩, h8⟩

/-- `admit_route`, or no route. -/
def admitRoute (ctx : Ctx A) (w : World (State A)) (c : Call) : Option Manifest → Option (Option Manifest)
  | none => some none
  | some m =>
    if m.valid ctx.base.pure_ = true ∧ m.expiry ≤ c.expires ∧
        Kaigi.manifestLive ctx.base w.fam.base w.ledger m = true then
      some (some (hashedRoute ctx m))
    else none

def hopsOf (m : Option Manifest) : List AccountId := m.elim [] fun m => m.hops.map (·.relay)

/-- An admitted route has three to eight hops. -/
theorem admitRoute_length {ctx : Ctx A} {w : World (State A)} {c : Call} {m n : Option Manifest}
    (h : admitRoute ctx w c m = some n) : ∀ x, n = some x → 3 ≤ x.hops.length ∧ x.hops.length ≤ 8 := by
  intro x hx
  subst hx
  unfold admitRoute at h
  split at h
  · cases h
  · split at h
    · rename_i hc
      cases h
      have := hc.1
      simp only [Manifest.valid, Bool.and_eq_true, decide_eq_true_eq] at this
      simpa [hashedRoute] using this.1.1
    · cases h

/-- `set_route`. -/
def routeBody (ctx : Ctx A) (who : AccountId) (m : Option Manifest) : Body A := fun w r => do
  need (openAt ctx.now r.call && isHost w who r.call.host)
  let n ← admitRoute ctx w r.call m
  if n = r.call.route then pure {}
  else pure {
    room := some { r with call := { r.call with route := n } }
    touched := r.call.host :: hopsOf r.call.route ++ hopsOf n }

theorem routeBody_eq {ctx : Ctx A} {who : AccountId} {m : Option Manifest} {w : World (State A)}
    {r : Room} {x : Edit} : routeBody ctx who m w r = some x ↔
      openAt ctx.now r.call = true ∧ isHost w who r.call.host = true ∧
      ∃ n, admitRoute ctx w r.call m = some n ∧
        ((n = r.call.route ∧ x = {}) ∨ (n ≠ r.call.route ∧ x = {
          room := some { r with call := { r.call with route := n } }
          touched := r.call.host :: hopsOf r.call.route ++ hopsOf n })) := by
  simp only [routeBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.and_eq_true]
  constructor
  · rintro ⟨_, ⟨h1, h2⟩, n, hn, h⟩
    refine ⟨h1, h2, n, hn, ?_⟩
    split at h
    · rename_i e; cases h; exact .inl ⟨e, rfl⟩
    · rename_i e; cases h; exact .inr ⟨e, rfl⟩
  · rintro ⟨h1, h2, n, hn, h⟩
    refine ⟨(), ⟨h1, h2⟩, n, hn, ?_⟩
    rcases h with ⟨e, rfl⟩ | ⟨e, rfl⟩
    · rw [if_pos e]; rfl
    · rw [if_neg e]; rfl

/-- `report_relay`. -/
def healthBody (ctx : Ctx A) (who : AccountId) (a : HealthArgs) : Body A := fun w r => do
  need (decide (a.notesLength ≤ 512) && openAt ctx.now r.call && isHost w who r.call.host)
  need (r.call.route.any fun m => m.hops.any (·.relay == a.relay) && routeLive ctx w.fam.base w.ledger m)
  need (decide (r.call.createdAt ≤ a.at_ ∧ a.at_ ≤ ctx.now))
  let e ← Kaigi.reported ctx.base w.fam.base w.ledger a ⟨r.call.id, who, a.status, a.at_, a.notes⟩
  pure { base := e.effect }

theorem healthBody_eq {ctx : Ctx A} {who : AccountId} {a : HealthArgs} {w : World (State A)} {r : Room}
    {x : Edit} : healthBody ctx who a w r = some x ↔
      a.notesLength ≤ 512 ∧ openAt ctx.now r.call = true ∧ isHost w who r.call.host = true ∧
      (∃ m, r.call.route = some m ∧ (∃ h ∈ m.hops, h.relay = a.relay) ∧
        routeLive ctx w.fam.base w.ledger m = true) ∧
      r.call.createdAt ≤ a.at_ ∧ a.at_ ≤ ctx.now ∧
      ∃ e, Kaigi.reported ctx.base w.fam.base w.ledger a ⟨r.call.id, who, a.status, a.at_, a.notes⟩ = some e ∧
        x = { base := e.effect } := by
  simp only [healthBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.and_eq_true,
    decide_eq_true_eq, Option.any_eq_true, List.any_eq_true, beq_iff_eq, Option.pure_def,
    Option.some.injEq]
  constructor
  · rintro ⟨_, ⟨⟨h1, h2⟩, h3⟩, _, h4, _, h5, e, he, rfl⟩; exact ⟨h1, h2, h3, h4, h5.1, h5.2, e, he, rfl⟩
  · rintro ⟨h1, h2, h3, h4, h5, h6, e, he, rfl⟩
    exact ⟨(), ⟨⟨h1, h2⟩, h3⟩, (), h4, (), ⟨h5, h6⟩, e, he, rfl⟩

/-! ## Tariff -/

/-- Decimal places to which a charge in an asset is rounded. -/
def chargeScale (spec : NumericSpec) : Nat := spec.scale.getD maxScale

/-- `KaigiTariffV1::check_charges`: the price times the milliseconds of a complete call, counted in
the asset's smallest unit, is a representable whole number. -/
def Tariff.fits (t : Tariff) (s : Nat) : Bool :=
  representable (t.price * lifetime / quantum s * quantum 0)

/-- What a first tariff must satisfy. -/
def tariffOk (w : World (State A)) (t : Tariff) : Bool :=
  t.check && w.fam.globalScoped t.asset &&
    (w.ledger.spec t.asset).any fun spec => spec.admits t.price && t.fits (chargeScale spec)

/-- `SetKaigiTariffV1`. The same tariff again changes nothing. Another one is refused. -/
def tariffBody (ctx : Ctx A) (who : AccountId) (t : Tariff) : Body A := fun w r =>
  if openAt ctx.now r.call = true ∧ isHost w who r.call.host = true then
    match r.call.tariff with
    | some c => if c = t then some {} else none
    | none => if tariffOk w t = true then
        some { room := some { r with call := { r.call with tariff := some t } } } else none
  else none

theorem tariffBody_eq {ctx : Ctx A} {who : AccountId} {t : Tariff} {w : World (State A)} {r : Room}
    {x : Edit} : tariffBody ctx who t w r = some x ↔
      openAt ctx.now r.call = true ∧ isHost w who r.call.host = true ∧
      ((r.call.tariff = some t ∧ x = {}) ∨ (r.call.tariff = none ∧ tariffOk w t = true ∧
        x = { room := some { r with call := { r.call with tariff := some t } } })) := by
  unfold tariffBody
  split
  · rename_i h
    split
    · rename_i c hc
      split
      · rename_i e
        subst e
        exact ⟨fun e => ⟨h.1, h.2, .inl ⟨hc, (Option.some.inj e).symm⟩⟩, fun e => by
          rcases e.2.2 with ⟨_, rfl⟩ | ⟨h', _⟩
          · rfl
          · rw [hc] at h'; cases h'⟩
      · rename_i e
        exact ⟨fun e => (nomatch e), fun e' => by
          rcases e'.2.2 with ⟨h', _⟩ | ⟨h', _⟩
          · rw [hc] at h'; exact absurd (Option.some.inj h') e
          · rw [hc] at h'; cases h'⟩
    · rename_i hc
      split
      · rename_i ht
        exact ⟨fun e => ⟨h.1, h.2, .inr ⟨hc, ht, (Option.some.inj e).symm⟩⟩, fun e => by
          rcases e.2.2 with ⟨h', _⟩ | ⟨_, _, rfl⟩
          · rw [hc] at h'; cases h'
          · rfl⟩
      · rename_i ht
        exact ⟨fun e => (nomatch e), fun e => by
          rcases e.2.2 with ⟨h', _⟩ | ⟨_, h', _⟩
          · rw [hc] at h'; cases h'
          · exact absurd h' ht⟩
  · rename_i h; exact ⟨fun e => (nomatch e), fun e => absurd ⟨e.1, e.2.1⟩ h⟩

end Iroha.Isi.KaigiSession
