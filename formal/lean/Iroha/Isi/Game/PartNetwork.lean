import Iroha.Isi.Game.PartLookup

/-! A network of independent roots. Every root runs the thirteen partition instructions against its
own State; a foreign record is accepted only if that root really wrote it (the finality assumption
of `certifies`). Unit identities are injective in origin and nonce. -/

namespace Iroha.Isi.Game.Partition

/-- Each root's own State, keyed by its signed instance. -/
abbrev Net := Nat → World State

/-- One successful instruction of the family on one root. -/
inductive RootStep (ctx : Ctx) (w v : World State) : Prop
  | install (who world kernel) (h : (install ctx who world kernel).run w = .ok ((), v))
  | peer (who a) (h : (registerPeer ctx who a).run w = .ok ((), v))
  | seed (who a) (h : (seed ctx who a).run w = .ok ((), v))
  | advance (who world id) (h : (advance ctx who world id).run w = .ok ((), v))
  | exportUnit (who a) (h : (exportUnit ctx who a).run w = .ok ((), v))
  | importUnit (x) (h : (importUnit ctx x).run w = .ok ((), v))
  | request (who a) (h : (request ctx who a).run w = .ok ((), v))
  | reserve (x) (h : (reserve ctx x).run w = .ok ((), v))
  | exportReserved (x) (h : (exportReserved ctx x).run w = .ok ((), v))
  | importReserved (x) (h : (importReserved ctx x).run w = .ok ((), v))
  | acknowledge (x) (h : (acknowledge ctx x).run w = .ok ((), v))
  | cancelRequest (who t) (h : (cancelRequest ctx who t).run w = .ok ((), v))
  | cancelReservation (x) (h : (cancelReservation ctx x).run w = .ok ((), v))

theorem rootStep_evolves {ctx : Ctx} {w v : World State} (hl : Local ctx w.fam)
    (hr : RowsLocal ctx w.fam) (h : RootStep ctx w v) : Evolves ctx w.fam v.fam := by
  cases h with
  | install _ _ _ h => exact install_evolves h
  | peer _ _ h => exact registerPeer_evolves hl h
  | seed _ _ h => exact seed_evolves hl h
  | advance _ _ _ h => exact advance_evolves hl h
  | exportUnit _ _ h => exact exportUnit_evolves hl h
  | importUnit _ h => exact importUnit_evolves hl h
  | request _ _ h => exact request_evolves h
  | reserve _ h => exact reserve_evolves hl h
  | exportReserved _ h => exact exportReserved_evolves hl h
  | importReserved _ h => exact importReserved_evolves hl hr h
  | acknowledge _ h => exact acknowledge_evolves h
  | cancelRequest _ _ h => exact cancelRequest_evolves h
  | cancelReservation _ h => exact cancelReservation_evolves h

/-- One root advances. Its context names it, shares the unit-identity function, and its finality
verifier accepts only records the named root wrote. -/
inductive NetStep (U : Nat → Nat → Nat → Nat) (N : Net) : Net → Prop
  | mk (ctx : Ctx) (v : World State) (hu : ctx.unitId = U)
      (hc : ∀ j e r, ctx.certifies j e r = true → r ∈ (N j).fam.written)
      (hs : RootStep ctx (N ctx.inst) v) : NetStep U N (put N ctx.inst v)

/-! Projections of world `g`. -/

def liveAt (N : Net) (g u i : Nat) : Option Nat := ((N i).fam.parts g).bind (·.liveSeq u)
def knownAt (N : Net) (g u i : Nat) : Bool := ((N i).fam.parts g).any fun p => (p.seq? u).isSome
def exportsAt (N : Net) (g i : Nat) : List Export := ((N i).fam.parts g).elim [] (·.exports)
def importsAt (N : Net) (g i : Nat) : List Receipt := ((N i).fam.parts g).elim [] (·.imported)

def Consumed (N : Net) (g : Nat) (e : Export) : Prop := e.receipt ∈ importsAt N g e.destination

/-- The unit was seeded at some root, which remembers it. -/
def Born (U : Nat → Nat → Nat → Nat) (N : Net) (g u : Nat) : Prop :=
  ∃ r n, u = U g r n ∧ knownAt N g u r = true

/-- Where a unit is: nowhere yet, live on exactly one root with every receipt consumed, or in
transit under exactly one unconsumed receipt. -/
inductive Place (U : Nat → Nat → Nat → Nat) (N : Net) (g u : Nat) : Prop
  | unborn (hk : ∀ i, knownAt N g u i = false) (hl : ∀ i, liveAt N g u i = none)
      (he : ∀ i, ∀ e ∈ exportsAt N g i, e.unit.id ≠ u)
  | live (i s : Nat) (hb : Born U N g u) (hi : liveAt N g u i = some s)
      (ho : ∀ j, j ≠ i → liveAt N g u j = none)
      (he : ∀ k, ∀ e ∈ exportsAt N g k, e.unit.id = u → e.unit.seq ≤ s ∧ Consumed N g e)
  | transit (k : Nat) (x : Export) (hb : Born U N g u) (hl : ∀ j, liveAt N g u j = none)
      (hx : x ∈ exportsAt N g k) (hu : x.unit.id = u) (hn : ¬ Consumed N g x)
      (he : ∀ j, ∀ e ∈ exportsAt N g j, e.unit.id = u →
        e = x ∨ (e.unit.seq < x.unit.seq ∧ Consumed N g e))

/-- The invariant of a network. -/
structure Coherent (U : Nat → Nat → Nat → Nat) (N : Net) (g : Nat) : Prop where
  stored : ∀ i w p, (N i).fam.parts w = some p → p.world = w ∧ p.inst = i ∧ p.valid = true
  rows : ∀ i, ∀ r ∈ (N i).fam.rows, r.role = .destination → r.intent.destination = i
  written : ∀ i, ∀ r ∈ (N i).fam.written, ∀ e, Certifies r e → ∃ p, (N i).fam.parts e.world = some p ∧
    e ∈ p.exports
  imports : ∀ j, ∀ x ∈ importsAt N g j, ∃ e ∈ exportsAt N g x.source, e.receipt = x
  place : ∀ u, Place U N g u

/-- A stored export names its own root and world. -/
theorem Coherent.export_source {U : Nat → Nat → Nat → Nat} {N : Net} {g : Nat}
    (h : Coherent U N g) {i : Nat} {e : Export} (he : e ∈ exportsAt N g i) :
    e.source = i ∧ e.world = g := by
  unfold exportsAt at he
  cases hp : (N i).fam.parts g with
  | none => simp [hp] at he
  | some p =>
    simp only [hp, Option.elim_some] at he
    obtain ⟨h1, h2, h3⟩ := h.stored i g p hp
    simp only [Part.valid, Bool.and_eq_true, List.all_eq_true, beq_iff_eq] at h3
    have := h3.1.1.2 e he
    exact ⟨this.1.1.1.1.1.1.1.2.trans h2, this.1.1.1.1.1.1.1.1.trans h1⟩

/-- The safety property: a unit is never live on two roots. -/
theorem Coherent.one_root {U : Nat → Nat → Nat → Nat} {N : Net} {g u i j s t : Nat}
    (h : Coherent U N g) (hi : liveAt N g u i = some s) (hj : liveAt N g u j = some t) : i = j := by
  cases h.place u with
  | unborn _ hl _ => rw [hl i] at hi; cases hi
  | live k _ _ _ ho _ =>
    by_cases h1 : i = k
    · by_cases h2 : j = k
      · exact h1.trans h2.symm
      · rw [ho j h2] at hj; cases hj
    · rw [ho i h1] at hi; cases hi
  | transit _ _ _ hl _ _ _ _ => rw [hl i] at hi; cases hi

/-- A live unit has no receipt left to import anywhere: transport can be neither duplicated nor
replayed. -/
theorem Coherent.live_consumed {U : Nat → Nat → Nat → Nat} {N : Net} {g u i s : Nat}
    (h : Coherent U N g) (hi : liveAt N g u i = some s) :
    ∀ k, ∀ e ∈ exportsAt N g k, e.unit.id = u → Consumed N g e := by
  intro k e he hu
  cases h.place u with
  | unborn _ hl _ => rw [hl i] at hi; cases hi
  | live _ _ _ _ _ hc => exact (hc k e he hu).2
  | transit _ _ _ hl _ _ _ _ => rw [hl i] at hi; cases hi

end Iroha.Isi.Game.Partition
