import Iroha.Isi.Game.PartOneRoot

/-! Over every reachable network state a unit is live on at most one root, and a live unit leaves no
receipt to import. The remaining theorems record the permanent retention of transfer identities. -/

namespace Iroha.Isi.Game.Partition
variable {U : Nat → Nat → Nat → Nat} {N N' : Net} {g : Nat}

theorem netStep_coherent (hinj : ∀ r n r' n', U g r n = U g r' n' → r = r')
    (hC : Coherent U N g) (h : NetStep U N N') : Coherent U N' g := by
  obtain ⟨ctx, v, hu, hcert, hs⟩ := h
  have hl : Local ctx (N ctx.inst).fam := fun w p hp => by
    obtain ⟨h1, h2, h3⟩ := hC.stored _ _ _ hp; exact ⟨h1, h2, h3⟩
  have ev := rootStep_evolves hl (fun r hr => hC.rows _ r hr) hs
  refine ⟨fun i w p hp => ?_, fun i r hr hd => ?_, fun i r hr e he => ?_, fun j x hx => ?_,
    fun u => ?_⟩
  · by_cases hi : i = ctx.inst
    · subst hi
      rw [put_at] at hp
      rcases ev.parts w with h | ⟨p₀, q, h0, h1, hch, hv⟩ | ⟨_, q, h1, _, _, _, _, h2, h3, h4⟩
      · rw [h] at hp; exact hC.stored _ _ _ hp
      · rw [h1] at hp; cases hp
        obtain ⟨a, b, _⟩ := hC.stored _ _ _ h0
        obtain ⟨c, d, _⟩ := change_frame hch
        exact ⟨c.trans a, d.trans b, hv⟩
      · rw [h1] at hp; cases hp; exact ⟨h3, h2, h4⟩
    · rw [other i hi] at hp; exact hC.stored _ _ _ hp
  · by_cases hi : i = ctx.inst
    · subst hi
      rw [put_at] at hr
      exact ev.rows (fun r hr => hC.rows _ r hr) r hr hd
    · rw [other i hi] at hr; exact hC.rows _ r hr hd
  · by_cases hi : i = ctx.inst
    · subst hi
      rw [put_at] at hr ⊢
      rcases ev.written r hr with h | h
      · obtain ⟨p, hp, hm⟩ := hC.written _ r h e he
        rcases ev.parts e.world with h | ⟨p₀, q, h0, h1, hch, _⟩ | ⟨h0, _⟩
        · exact ⟨p, by rw [h]; exact hp, hm⟩
        · rw [hp] at h0; cases h0
          exact ⟨q, h1, (change_frame hch).2.2.1 e hm⟩
        · rw [hp] at h0; cases h0
      · exact h e he
    · rw [other i hi] at hr ⊢; exact hC.written _ r hr e he
  · -- Imports are receipts of stored exports.
    have mono : ∀ k e, e ∈ exportsAt N g k → e ∈ exportsAt (put N ctx.inst v) g k := by
      intro k e he
      by_cases hk : k = ctx.inst
      · subst hk
        simp only [exportsAt, put_at] at he ⊢
        rcases ev.parts g with h | ⟨p₀, q, h0, h1, hch, _⟩ | ⟨h0, _⟩
        · rw [h]; exact he
        · rw [h0] at he; rw [h1]; exact (change_frame hch).2.2.1 e he
        · rw [h0] at he; cases he
      · simp only [exportsAt, other k hk] at he ⊢; exact he
    have old : x ∈ importsAt N g j → ∃ e ∈ exportsAt (put N ctx.inst v) g x.source, e.receipt = x :=
      fun hx => by
        obtain ⟨e, he, hr⟩ := hC.imports j x hx
        exact ⟨e, mono _ _ he, hr⟩
    by_cases hj : j = ctx.inst
    · subst hj
      simp only [importsAt, put_at] at hx
      rcases ev.parts g with h | ⟨p₀, q, h0, h1, hch, _⟩ | ⟨h0, q, h1, _, _, _, hi, _⟩
      · rw [h] at hx; exact old hx
      · rw [h1] at hx
        simp only [Option.elim_some] at hx
        have keep : q.imported = p₀.imported → ∃ e ∈ exportsAt (put N ctx.inst v) g x.source,
            e.receipt = x := fun he => old (by simp only [importsAt, h0, Option.elim_some]; rw [← he]; exact hx)
        cases hch with
        | same h => exact keep h.imported
        | seed a _ _ h => exact keep (seeded_frame h).2.2.2
        | exported _ _ _ _ h =>
          obtain ⟨_, _, _, _, _, _, _, hi, _⟩ := exportCandidate_frame h
          exact keep hi
        | imported e r ev' hc hr hd hw _ _ h =>
          obtain ⟨_, _, _, _, _, hi, _⟩ := insertImport_frame h
          rw [hi] at hx
          rcases List.mem_append.1 hx with hx | hx
          · exact old (by simp only [importsAt, h0, Option.elim_some]; exact hx)
          · simp only [List.mem_singleton] at hx
            subst hx
            obtain ⟨p', hp', hm⟩ := hC.written _ _ (hcert _ _ _ hc) e hr
            rw [hw, (hC.stored _ _ _ h0).1] at hp'
            exact ⟨e, mono _ _ (by simp [exportsAt, Export.receipt, hp', hm]), rfl⟩
      · rw [h1] at hx; simp [hi] at hx
    · simp only [importsAt, other j hj] at hx; exact old hx
  · rcases ev.parts g with h | ⟨p, q, hp, hq, hch, _⟩ | ⟨hp, q, hq, h1, h2, h3, h4, _⟩
    · exact place_unchanged rfl h rfl rfl (fun _ h _ => h) (fun _ h => h) (fun _ _ => Iff.rfl)
        (hC.place u)
    · cases hch with
      | same h =>
        exact place_unchanged hp hq (by simp [sameCustody_live h]) (by simp [sameCustody_known h])
          (fun e he _ => by simpa [h.exports] using he) (fun e he => by simpa [h.exports] using he)
          (fun r _ => by simp [h.imported]) (hC.place u)
      | seed a hw hn h =>
        by_cases he : (seedUnit ctx p a).id = u
        · exact place_seed hC hu hinj hp hq hw hn h he
        · have hs := (seeded_live (u := u) h).1 he
          have hf := seeded_frame h
          exact place_unchanged hp hq (by simp [hs.1]) (by simp [hs.2])
            (fun e hm _ => by simpa [hf.2.2.1] using hm) (fun e hm => by simpa [hf.2.2.1] using hm)
            (fun r _ => by simp [hf.2.2.2]) (hC.place u)
      | exported id dst who e h =>
        by_cases he : id = u
        · exact place_export hC hp hq h he
        · obtain ⟨l1, _, _, hid, l4⟩ := exported_live (u := u) h
          obtain ⟨_, _, _, _, _, _, hx, hi, _⟩ := exportCandidate_frame h
          refine place_unchanged hp hq (by simp [l1 he]) (by simp [l4 he])
            (fun y hm hy => ?_) (fun y hm => ?_) (fun r _ => by simp [hi]) (hC.place u)
          · simp only [Option.elim_some, hx, List.mem_append, List.mem_singleton] at hm
            rcases hm with hm | rfl
            · exact hm
            · exact absurd (hid.symm.trans hy) he
          · simp only [Option.elim_some, hx] at hm ⊢
            exact List.mem_append_left _ hm
      | imported e r ev' hc hr hd hw hs hf h =>
        by_cases he : e.unit.id = u
        · exact place_import hC hcert hp hq hc hr hd hw hf h he
        · obtain ⟨l1, _, _, l4⟩ := imported_live (u := u) h
          obtain ⟨_, _, _, _, hx, hi, _⟩ := insertImport_frame h
          refine place_unchanged hp hq (by simp [l1 he]) (by simp [l4 he])
            (fun y hm _ => by simpa [hx] using hm) (fun y hm => by simpa [hx] using hm)
            (fun x hxu => ?_) (hC.place u)
          simp only [Option.elim_some, hi, List.mem_append, List.mem_singleton]
          refine ⟨fun hm => hm.resolve_right (fun hm => ?_), .inl⟩
          subst hm
          exact he hxu
    · exact place_unchanged hp hq (by simp [Part.liveSeq, Part.unit?, h1]) (by simp [Part.seq?, h2])
        (fun e hm _ => by simp [h3] at hm) (fun e hm => by simp at hm)
        (fun r _ => by simp [h4]) (hC.place u)

inductive NetReachable (U : Nat → Nat → Nat → Nat) (N : Net) : Net → Prop
  | refl : NetReachable U N N
  | next {M K} : NetReachable U N M → NetStep U M K → NetReachable U N K

/-- Empty roots are coherent. -/
theorem empty_coherent (h : ∀ i w, (N i).fam.parts w = none) (hr : ∀ i, (N i).fam.rows = [])
    (hw : ∀ i, (N i).fam.written = []) : Coherent U N g :=
  ⟨fun i w p hp => (by rw [h] at hp; cases hp), fun i r hx => (by rw [hr] at hx; cases hx),
    fun i r hx => (by rw [hw] at hx; cases hx),
    fun j x hx => (by simp [importsAt, h] at hx),
    fun u => .unborn (by simp [knownAt, h]) (by simp [liveAt, h]) (by simp [exportsAt, h])⟩

theorem reachable_coherent (hinj : ∀ r n r' n', U g r n = U g r' n' → r = r')
    (hC : Coherent U N g) (h : NetReachable U N N') : Coherent U N' g := by
  induction h with
  | refl => exact hC
  | next _ st ih => exact netStep_coherent hinj ih st

/-- A game unit is never live on two roots, in any history of any number of roots. -/
theorem unit_never_live_twice (hinj : ∀ r n r' n', U g r n = U g r' n' → r = r')
    (hC : Coherent U N g) (h : NetReachable U N N') {u i j s t : Nat}
    (hi : liveAt N' g u i = some s) (hj : liveAt N' g u j = some t) : i = j :=
  (reachable_coherent hinj hC h).one_root hi hj

/-! ## Retention findings -/

theorem putRow_length {rs : List Row} {r : Row} {w : Nat}
    (h : ∀ x ∈ rs, x.intent.id = r.intent.id → x.intent.world = r.intent.world) :
    (rs.filter fun x => x.intent.world == w).length ≤
      ((putRow rs r).filter fun x => x.intent.world == w).length := by
  unfold putRow
  split
  · have : ∀ xs : List Row, (∀ x ∈ xs, x.intent.id = r.intent.id → x.intent.world = r.intent.world) →
        ((xs.map fun x => if x.intent.id = r.intent.id then r else x).filter
          fun x => x.intent.world == w).length = (xs.filter fun x => x.intent.world == w).length := by
      intro xs
      induction xs with
      | nil => intro _; rfl
      | cons x xs ih =>
        intro hx
        have ih := ih (fun y hy => hx y (by simp [hy]))
        have hw := hx x (by simp)
        by_cases he : x.intent.id = r.intent.id
        · have e := hw he
          simp only [List.map_cons, he, if_true, List.filter_cons, e]
          split <;> simp [ih]
        · simp only [List.map_cons, he, if_false, List.filter_cons]
          split <;> simp [ih]
    rw [this rs h]; exact Nat.le_refl _
  · rw [List.filter_append, List.length_append]; exact Nat.le_add_right _ _

/-- Transfer rows of a world never become fewer: a cancelled or completed row stays for ever. -/
theorem rows_permanent (f : State) (r : Row) (ws : List Record) (w : Nat) :
    rowsOf f w ≤ rowsOf (storeRow f r ws) w :=
  putRow_length (fun x _ h => by have := congrArg Transfer.world h; exact this)

/-- With 256 retained rows every further request is refused, whoever owns whichever unit. -/
theorem request_refused_when_full {ctx : Ctx} {who : AccountId} {a : RequestArgs} {w w' : World State}
    (h : maxReceipts ≤ rowsOf w.fam a.world) : (request ctx who a).run w ≠ .ok ((), w') := by
  intro hr
  obtain ⟨_, c, p, u, _, _, _, _, hg, _⟩ := request_ok.1 hr
  simp only [requestGuards, passed_cons, room, decide_eq_true_eq] at hg
  have := hg.2.2.2.2.2.2.1
  omega

/-- A closed request: its owner asked for an export and cancelled it. -/
def closedRequest (n : Nat) : Row :=
  let u : GameUnit := ⟨1, 1, ⟨1⟩, 1, 0, 1, 1⟩
  let i : Intent := ⟨0, 1, 2, 3, u, n, 2⟩
  ⟨.source, i, none, none, none, some ⟨i, 2⟩, none⟩

/-- Counterexample. One owner fills the world's identity retention with cancelled requests; nothing
is in transfer, and yet no unit of the world can ever be requested again. -/
theorem retention_exhaustion_counterexample :
    ∃ f : State, (∀ r ∈ f.rows, r.valid = true ∧ r.capture = none) ∧
      ∀ ctx who a (w w' : World State), w.fam = f → a.world = 0 →
        (request ctx who a).run w ≠ .ok ((), w') := by
  refine ⟨⟨fun _ => none, [], (List.range 256).map closedRequest, true, fun _ => some 0,
    fun _ _ => true, []⟩, fun r hr => ?_, fun ctx who a w w' hf ha => ?_⟩
  · obtain ⟨n, _, rfl⟩ := List.mem_map.1 hr
    exact ⟨by simp [closedRequest, Row.valid, Intent.valid, maxWork], rfl⟩
  · refine request_refused_when_full ?_
    rw [hf, ha]
    have : ((List.range 256).map closedRequest).filter (fun r => r.intent.world == 0) =
        (List.range 256).map closedRequest := by
      rw [List.filter_eq_self]
      intro r hr
      obtain ⟨n, _, rfl⟩ := List.mem_map.1 hr
      rfl
    simp [rowsOf, this, maxReceipts]

/-- Counterexample. A root that selected the reserved service refuses every plain receipt, so a unit
exported to it by a root that still uses the plain protocol is in no root. -/
theorem plain_receipt_stranded_counterexample (ctx : Ctx) (x : ImportProof) (w : World State)
    (h : w.fam.captured = true) : (importUnit ctx x).run w = .error .policy := by
  simp [importUnit, h]

end Iroha.Isi.Game.Partition
