import Iroha.Isi.KaigiSession.Op

/-! Relays on the route of a typed call. Registration and retirement of relays stay with the baseline
handlers, which read the typed tables through the account index. A relay that an unexpired typed route
names can neither retire nor replace its key. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest)

variable {A : Type}

/-- What the relay guard reads of the typed tables. -/
def State.uses (f : State A) : CallId → Option Kaigi.TypedUse := fun id =>
  (f.calls id).map fun c =>
    ⟨(f.room c).needs, c.route.map fun m => (m.expiry, m.hops.map (·.relay))⟩

/-- The baseline tables of the same State show its typed calls and their index entries. -/
structure Shown (f : State A) : Prop where
  typed : f.base.typed = f.uses
  index : ∀ a id, f.deps a id = true → Kaigi.Dep.typed id ∈ f.base.deps a

/-- Every relay of a stored route is indexed, whether the call is open or closed. -/
theorem route_indexed {f : State A} {now : Nat} (hs : Sound f now) {id : CallId} {c : Call}
    {m : Manifest} {a : AccountId} (hc : f.calls id = some c) (hr : c.route = some m)
    (ha : a ∈ m.hops.map (·.relay)) : f.deps a id = true := by
  rw [hs.index id c hc a]
  obtain ⟨h, hm, rfl⟩ := List.mem_map.1 ha
  have : m.hops.any (·.relay == h.relay) = true := List.any_eq_true.2 ⟨h, hm, by simp⟩
  simp [Room.needs, State.room, hr, this]

/-- An unexpired typed route blocks the guard that both relay instructions ask. -/
theorem route_blocks {ctx : Ctx A} {f : State A} {now : Nat} (hs : Sound f now) (hv : Shown f)
    {id : CallId} {c : Call} {m : Manifest} {a : AccountId} (hc : f.calls id = some c)
    (hr : c.route = some m) (ha : a ∈ m.hops.map (·.relay)) (hl : ctx.now < m.expiry) :
    Kaigi.unreferenced ctx.base f.base a = false := by
  refine Kaigi.typed_route_blocks (id := id) (hv.index a id (route_indexed hs hc hr ha))
    (c := ⟨(f.room c).needs, some (m.expiry, m.hops.map (·.relay))⟩) ?_ rfl ha hl
  rw [hv.typed]
  simp [State.uses, hc, hr]

theorem routed_relay_not_retired {ctx : Ctx A} {f : State A} {l : Ledger} {z : Authz} {now : Nat}
    (hs : Sound f now) (hv : Shown f) {id : CallId} {c : Call} {m : Manifest} {a who : AccountId}
    (hc : f.calls id = some c) (hr : c.route = some m) (ha : a ∈ m.hops.map (·.relay))
    (hl : ctx.now < m.expiry) {w' : World Kaigi.State} :
    (Kaigi.unregisterRelay ctx.base who a).run ⟨l, z, f.base⟩ ≠ .ok ((), w') := by
  intro ok
  have h := (Kaigi.unregisterRelay_authority ok).2.1
  rw [show (⟨l, z, f.base⟩ : World Kaigi.State).fam = f.base from rfl,
    route_blocks hs hv hc hr ha hl] at h
  cases h

/-- A new descriptor of a routed relay keeps its key: only the lease and the bandwidth change. -/
theorem routed_relay_keeps_key {ctx : Ctx A} {f : State A} {l : Ledger} {z : Authz} {now : Nat}
    (hs : Sound f now) (hv : Shown f) {id : CallId} {c : Call} {m : Manifest} {who : AccountId}
    {x : Kaigi.RelayArgs} (hc : f.calls id = some c) (hr : c.route = some m)
    (ha : x.relay ∈ m.hops.map (·.relay)) (hl : ctx.now < m.expiry) {w' : World Kaigi.State}
    (ok : (Kaigi.registerRelay ctx.base who x).run ⟨l, z, f.base⟩ = .ok ((), w')) :
    ∃ d, Kaigi.relayDomain f.base l x.relay = some d ∧
      ∀ r, f.base.relays d x.relay = some r → r.key = x.key := by
  obtain ⟨_, _, _, _, d, hd, h⟩ := Kaigi.registerRelay_authority ok
  refine ⟨d, hd, fun r h0 => ?_⟩
  by_cases e : r.key = x.key
  · exact e
  · have h := h r h0 e
    rw [show (⟨l, z, f.base⟩ : World Kaigi.State).fam = f.base from rfl,
      route_blocks hs hv hc hr ha hl] at h
    cases h

end Iroha.Isi.KaigiSession
