import Iroha.Isi.Game.PartClose

/-! How one instruction changes the partitions of its root. Every handler either leaves unit custody
alone, seeds one unit, removes one unit with a receipt, or admits one certified receipt. -/

namespace Iroha.Isi.Game.Partition

/-- Custody-relevant content is unchanged. -/
structure SameCustody (p q : Part) : Prop where
  world : q.world = p.world
  inst : q.inst = p.inst
  units : q.units.map (fun u => (u.id, u.seq)) = p.units.map (fun u => (u.id, u.seq))
  known : q.known = p.known
  exports : q.exports = p.exports
  imported : q.imported = p.imported

/-- A record that certifies the export `e`. -/
def Certifies (r : Record) (e : Export) : Prop :=
  r = .plain e ∨ ∃ x, r = .exported x ∧ x.exported = e

/-- One change of a stored partition. -/
inductive Change (ctx : Ctx) (p q : Part) : Prop
  | same (h : SameCustody p q)
  | seed (a : SeedArgs) (hw : a.world = p.world) (hn : p.seq? (ctx.unitId p.world p.inst a.nonce) = none)
      (h : seeded ctx p a = some q)
  | exported (id dst : Nat) (who : AccountId) (e : Export)
      (h : exportCandidate p id dst who ctx.height = some (q, e))
  | imported (e : Export) (r : Record) (v : Evidence) (hc : ctx.certifies e.source v r = true)
      (hr : Certifies r e) (hd : e.destination = p.inst) (hw : e.world = p.world)
      (hs : e.source ≠ p.inst) (hf : e.receipt ∉ p.imported) (h : insertImport p e = some q)

/-- Destination rows were reserved at this root. -/
def RowsLocal (ctx : Ctx) (f : State) : Prop :=
  ∀ r ∈ f.rows, r.role = .destination → r.intent.destination = ctx.inst

/-- Partition part of one successful instruction. -/
structure Evolves (ctx : Ctx) (f g : State) : Prop where
  parts : ∀ w, g.parts w = f.parts w ∨
    (∃ p q, f.parts w = some p ∧ g.parts w = some q ∧ Change ctx p q ∧ q.valid = true) ∨
    (f.parts w = none ∧ ∃ q, g.parts w = some q ∧ q.units = [] ∧ q.known = [] ∧ q.exports = [] ∧
      q.imported = [] ∧ q.inst = ctx.inst ∧ q.world = w ∧ q.valid = true)
  written : ∀ r ∈ g.written, r ∈ f.written ∨ ∀ e, Certifies r e →
    ∃ q, g.parts e.world = some q ∧ e ∈ q.exports
  mode : g.captured = f.captured
  rows : RowsLocal ctx f → RowsLocal ctx g

theorem Evolves.refl (ctx : Ctx) (f : State) : Evolves ctx f f :=
  ⟨fun _ => .inl rfl, fun _ h => .inl h, rfl, id⟩

theorem mem_putRow {rs : List Row} {r x : Row} (h : x ∈ putRow rs r) : x ∈ rs ∨ x = r := by
  unfold putRow at h
  split at h
  · obtain ⟨y, hy, rfl⟩ := List.mem_map.1 h
    split
    · exact .inr rfl
    · exact .inl hy
  · rcases List.mem_append.1 h with h | h
    · exact .inl h
    · exact .inr (by simpa using h)

/-- Replacing a row by one of the same transfer side, or adding a local one. -/
theorem rowsLocal_put {ctx : Ctx} {rs : List Row} {r : Row}
    (h : ∀ x ∈ rs, x.role = .destination → x.intent.destination = ctx.inst)
    (hr : r.role = .destination → r.intent.destination = ctx.inst) :
    ∀ x ∈ putRow rs r, x.role = .destination → x.intent.destination = ctx.inst := by
  intro x hx
  rcases mem_putRow hx with hx | rfl
  · exact h x hx
  · exact hr

theorem row_mem {f : State} {t : Transfer} {r : Row} (h : f.row t = some r) : r ∈ f.rows :=
  List.mem_of_find?_eq_some h

/-- Rows and witnesses of handlers that touch no partition. -/
theorem evolves_row (ctx : Ctx) (f : State) (r : Row) (ws : List Record)
    (h : ∀ x ∈ ws, ∀ e, ¬ Certifies x e)
    (hr : RowsLocal ctx f → r.role = .destination → r.intent.destination = ctx.inst) :
    Evolves ctx f (storeRow f r ws) := by
  refine ⟨fun _ => .inl rfl, fun x hx => ?_, rfl, fun hl => rowsLocal_put hl (hr hl)⟩
  rcases List.mem_append.1 hx with hx | hx
  · exact .inl hx
  · exact .inr fun e he => absurd he (h x hx e)

/-- Storing a changed partition of the world it was read from. -/
theorem evolves_store {ctx : Ctx} {f : State} {w : Nat} {p q : Part} {rows : List Row}
    {ws : List Record} (hp : f.parts w = some p) (hw : p.world = w) (hq : q.world = p.world)
    (hc : Change ctx p q) (hv : q.valid = true)
    (h : ∀ x ∈ ws, ∀ e, Certifies x e → e.world = w ∧ e ∈ q.exports)
    (hr : RowsLocal ctx f →
      ∀ r ∈ rows, r.role = .destination → r.intent.destination = ctx.inst) :
    Evolves ctx f { storePart f q with rows := rows, written := f.written ++ ws } := by
  refine ⟨fun g => ?_, fun x hx => ?_, rfl, hr⟩
  · by_cases hg : g = w
    · subst hg
      refine .inr (.inl ⟨p, q, hp, ?_, hc, hv⟩)
      simp [storePart, hq, hw]
    · refine .inl ?_
      simp only [storePart]
      rw [put_other _ _ (by rw [hq, hw]; exact hg)]
  · rcases List.mem_append.1 hx with hx | hx
    · exact .inl hx
    · refine .inr fun e he => ?_
      obtain ⟨h1, h2⟩ := h x hx e he
      exact ⟨q, by simp [storePart, hq, hw, h1], h2⟩

theorem seeded_frame {ctx : Ctx} {p q : Part} {a : SeedArgs} (h : seeded ctx p a = some q) :
    q.world = p.world ∧ q.inst = p.inst ∧ q.exports = p.exports ∧ q.imported = p.imported := by
  unfold seeded setWatermark at h
  simp only [Option.map_eq_some_iff] at h
  obtain ⟨r, hr, rfl⟩ := h
  split at hr
  · cases hr; exact ⟨rfl, rfl, rfl, rfl⟩
  · split at hr <;> cases hr; exact ⟨rfl, rfl, rfl, rfl⟩

theorem setWatermark_frame {p q : Part} {id s : Nat} (h : setWatermark p id s = some q) :
    q.world = p.world ∧ q.inst = p.inst ∧ q.units = p.units ∧ q.exports = p.exports ∧
    q.imported = p.imported ∧ q.kernel = p.kernel ∧ q.peers = p.peers := by
  unfold setWatermark at h
  split at h
  · cases h; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
  · split at h <;> cases h; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

theorem exportCandidate_frame {p q : Part} {id dst height : Nat} {who : AccountId} {e : Export}
    (h : exportCandidate p id dst who height = some (q, e)) :
    ∃ u, p.unit? id = some u ∧ e = exportOf p u dst height ∧ q.world = p.world ∧ q.inst = p.inst ∧
      q.units = p.units.filter (fun x => x.id != id) ∧ q.exports = p.exports ++ [e] ∧
      q.imported = p.imported ∧ q.valid = true ∧ (p.peer? dst).isSome = true := by
  obtain ⟨u, r, hu, _, hd, _, _, he, hr, rfl, hv⟩ := exportCandidate_eq h
  obtain ⟨h1, h2, h3, h4, h5, _⟩ := setWatermark_frame hr
  exact ⟨u, hu, he, h1, h2, h3, by simp [h4], h5, hv, hd⟩

theorem insertImport_frame {p q : Part} {e : Export} (h : insertImport p e = some q) :
    p.unit? e.unit.id = none ∧ q.world = p.world ∧ q.inst = p.inst ∧
      q.units = insertUnit e.unit p.units ∧ q.exports = p.exports ∧
      q.imported = p.imported ++ [e.receipt] ∧ q.valid = true := by
  unfold insertImport at h
  split at h
  · cases h
  · rename_i hn
    simp only [Option.bind_eq_some_iff] at h
    obtain ⟨r, hr, h⟩ := h
    split at h
    · rename_i hv
      simp only [Option.some.injEq] at h
      subst h
      obtain ⟨h1, h2, h3, h4, h5, _⟩ := setWatermark_frame hr
      exact ⟨by simpa using hn, h1, h2, by simp [h3], h4, by simp [h5], hv⟩
    · cases h

/-- Stored partitions are keyed by their world, belong to the executing root and are valid. -/
def Local (ctx : Ctx) (f : State) : Prop :=
  ∀ w p, f.parts w = some p → p.world = w ∧ p.inst = ctx.inst ∧ p.valid = true

theorem writeGuards_valid {f : State} {p : Part} (h : Passed (writeGuards f p)) :
    p.valid = true := by
  simp only [writeGuards, passed_cons] at h
  exact h.1

theorem install_evolves {ctx : Ctx} {who : AccountId} {world kernel : Nat} {w w' : World State}
    (h : (install ctx who world kernel).run w = .ok ((), w')) : Evolves ctx w.fam w'.fam := by
  obtain ⟨hg, hv, rfl⟩ := install_ok.1 h
  simp only [installGuards, passed_cons, Bool.and_eq_true, Option.isNone_iff_eq_none] at hg
  refine ⟨fun g => ?_, fun _ hr => .inl hr, rfl, id⟩
  by_cases hx : g = world
  · subst hx
    exact .inr (.inr ⟨hg.2.2.1.1, _, by simp [storePart, newPart], rfl, rfl, rfl, rfl, rfl, rfl,
      writeGuards_valid hv⟩)
  · refine .inl ?_
    simp only [storePart]
    exact put_other _ _ hx

theorem registerPeer_evolves {ctx : Ctx} {who : AccountId} {a : PeerArgs} {w w' : World State}
    (hl : Local ctx w.fam) (h : (registerPeer ctx who a).run w = .ok ((), w')) :
    Evolves ctx w.fam w'.fam := by
  obtain ⟨_, p, t, hp, _, _, _, hv, rfl⟩ := registerPeer_ok.1 h
  have := evolves_store (ctx := ctx) (ws := []) (rows := w.fam.rows) hp (hl _ _ hp).1
    (q := withPeer p a t) rfl (.same ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩) (writeGuards_valid hv)
    (by simp) id
  simpa [storePart] using this

theorem seed_evolves {ctx : Ctx} {who : AccountId} {a : SeedArgs} {w w' : World State}
    (hl : Local ctx w.fam) (h : (seed ctx who a).run w = .ok ((), w')) :
    Evolves ctx w.fam w'.fam := by
  obtain ⟨_, p, q, hp, hg, hq, hv, rfl⟩ := seed_ok.1 h
  have hw := (hl _ _ hp).1
  simp only [seedGuards, passed_cons, Option.isNone_iff_eq_none, seedUnit] at hg
  have := evolves_store (ctx := ctx) (ws := []) (rows := w.fam.rows) hp hw
    (seeded_frame hq).1 (.seed a hw.symm (by rw [hw]; exact hg.2.1) hq) (writeGuards_valid hv)
    (by simp) id
  simpa [storePart] using this

theorem advance_evolves {ctx : Ctx} {who : AccountId} {world id : Nat} {w w' : World State}
    (hl : Local ctx w.fam) (h : (advance ctx who world id).run w = .ok ((), w')) :
    Evolves ctx w.fam w'.fam := by
  obtain ⟨_, p, x, hp, _, _, hv, rfl⟩ := advance_ok.1 h
  have hs : SameCustody p (advanced p id) := by
    refine ⟨rfl, rfl, ?_, rfl, rfl, rfl⟩
    simp only [advanced, List.map_map]
    refine List.map_congr_left (fun u _ => ?_)
    simp only [Function.comp]
    split <;> simp [stepUnit]
  have := evolves_store (ctx := ctx) (ws := []) (rows := w.fam.rows) hp (hl _ _ hp).1
    (q := advanced p id) rfl (.same hs) (writeGuards_valid hv) (by simp) (fun h => h)
  simpa [storePart] using this

end Iroha.Isi.Game.Partition
