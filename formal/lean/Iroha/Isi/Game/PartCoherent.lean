import Iroha.Isi.Game.PartNetwork

/-! Coherence is preserved by every instruction on every root. -/

namespace Iroha.Isi.Game.Partition
variable {U : Nat → Nat → Nat → Nat} {N N' : Net} {g u : Nat}

theorem change_frame {ctx : Ctx} {p q : Part} (h : Change ctx p q) :
    q.world = p.world ∧ q.inst = p.inst ∧ (∀ e ∈ p.exports, e ∈ q.exports) ∧
    (∀ x ∈ p.imported, x ∈ q.imported) ∧
    (∀ u, (p.seq? u).isSome = true → (q.seq? u).isSome = true) := by
  cases h with
  | same h => exact ⟨h.world, h.inst, by rw [h.exports]; exact fun _ h => h,
      by rw [h.imported]; exact fun _ h => h, fun u hu => by rw [sameCustody_known h]; exact hu⟩
  | seed a hw hn h =>
    obtain ⟨h1, h2, h3, h4⟩ := seeded_frame h
    refine ⟨h1, h2, by rw [h3]; exact fun _ h => h, by rw [h4]; exact fun _ h => h, fun u hu => ?_⟩
    have := seeded_live (u := u) h
    by_cases he : (seedUnit ctx p a).id = u
    · unfold seeded at h
      simp only [Option.map_eq_some_iff] at h
      obtain ⟨r, hr, rfl⟩ := h
      have := (setWatermark_known (u := u) hr).1 hu
      exact this
    · rw [(this.1 he).2]; exact hu
  | exported id dst who e h =>
    obtain ⟨_, _, _, h1, h2, _, h3, h4, _⟩ := exportCandidate_frame h
    exact ⟨h1, h2, fun x hx => by rw [h3]; exact List.mem_append_left _ hx,
      fun x hx => by rw [h4]; exact hx, fun u => (exported_live (u := u) h).2.2.1⟩
  | imported e r v _ _ _ _ _ _ h =>
    obtain ⟨_, h1, h2, _, h3, h4, _⟩ := insertImport_frame h
    exact ⟨h1, h2, fun x hx => by rw [h3]; exact hx,
      fun x hx => by rw [h4]; exact List.mem_append_left _ hx,
      fun u => (imported_live (u := u) h).2.2.1⟩

/-- A place survives changes that concern other units. -/
theorem place_frame (hl : ∀ j, liveAt N' g u j = liveAt N g u j)
    (hk : ∀ j, knownAt N' g u j = knownAt N g u j)
    (he : ∀ j, ∀ e ∈ exportsAt N' g j, e.unit.id = u → e ∈ exportsAt N g j)
    (he' : ∀ j, ∀ e ∈ exportsAt N g j, e ∈ exportsAt N' g j)
    (hi : ∀ j r, r.unit = u → (r ∈ importsAt N' g j ↔ r ∈ importsAt N g j))
    (h : Place U N g u) : Place U N' g u := by
  have hcons : ∀ e : Export, e.unit.id = u → (Consumed N' g e ↔ Consumed N g e) :=
    fun e hu => hi _ _ hu
  have hborn : Born U N g u → Born U N' g u := by
    rintro ⟨r, n, h1, h2⟩
    exact ⟨r, n, h1, by rw [hk]; exact h2⟩
  cases h with
  | unborn a b c =>
    exact .unborn (fun i => by rw [hk, a]) (fun i => by rw [hl, b])
      (fun i e hm hu => c i e (he i e hm hu) hu)
  | live i s hb a b c =>
    exact .live i s (hborn hb) (by rw [hl, a]) (fun j hj => by rw [hl, b j hj])
      (fun k e hm hu => ⟨(c k e (he k e hm hu) hu).1, (hcons e hu).2 (c k e (he k e hm hu) hu).2⟩)
  | transit k x hb a hx hu hn c =>
    refine .transit k x (hborn hb) (fun j => by rw [hl, a]) (he' k x hx) hu
      (fun hc => hn ((hcons x hu).1 hc)) (fun j e hm hu' => ?_)
    rcases c j e (he j e hm hu') hu' with h1 | ⟨h1, h2⟩
    · exact .inl h1
    · exact .inr ⟨h1, (hcons e hu').2 h2⟩

section Step
variable {ctx : Ctx} {v : World State}

theorem other (j : Nat) (h : j ≠ ctx.inst) : put N ctx.inst v j = N j := put_other _ _ h

/-- Projections of the moved root and of every other root. -/
theorem proj_other (j : Nat) (h : j ≠ ctx.inst) :
    liveAt (put N ctx.inst v) g u j = liveAt N g u j ∧
    knownAt (put N ctx.inst v) g u j = knownAt N g u j ∧
    exportsAt (put N ctx.inst v) g j = exportsAt N g j ∧
    importsAt (put N ctx.inst v) g j = importsAt N g j := by
  simp only [liveAt, knownAt, exportsAt, importsAt, other j h]
  exact ⟨trivial, trivial, trivial, trivial⟩

theorem proj_self (p : Option Part) (h : v.fam.parts g = p) :
    liveAt (put N ctx.inst v) g u ctx.inst = p.bind (·.liveSeq u) ∧
    knownAt (put N ctx.inst v) g u ctx.inst = p.any (fun p => (p.seq? u).isSome) ∧
    exportsAt (put N ctx.inst v) g ctx.inst = p.elim [] (·.exports) ∧
    importsAt (put N ctx.inst v) g ctx.inst = p.elim [] (·.imported) := by
  simp only [liveAt, knownAt, exportsAt, importsAt, put_at, h]
  exact ⟨trivial, trivial, trivial, trivial⟩

/-- Nothing about unit `u` changed at the moved root. -/
theorem place_unchanged {p q : Option Part} (hp : (N ctx.inst).fam.parts g = p)
    (hq : v.fam.parts g = q) (h1 : q.bind (·.liveSeq u) = p.bind (·.liveSeq u))
    (h2 : q.any (fun x => (x.seq? u).isSome) = p.any (fun x => (x.seq? u).isSome))
    (h3 : ∀ e ∈ q.elim [] Part.exports, e.unit.id = u → e ∈ p.elim [] Part.exports)
    (h3' : ∀ e ∈ p.elim [] Part.exports, e ∈ q.elim [] Part.exports)
    (h4 : ∀ r : Receipt, r.unit = u → (r ∈ q.elim [] Part.imported ↔ r ∈ p.elim [] Part.imported))
    (h : Place U N g u) : Place U (put N ctx.inst v) g u := by
  have self := proj_self (N := N) (ctx := ctx) (v := v) (u := u) q hq
  have old : liveAt N g u ctx.inst = p.bind (·.liveSeq u) ∧
      knownAt N g u ctx.inst = p.any (fun p => (p.seq? u).isSome) ∧
      exportsAt N g ctx.inst = p.elim [] (·.exports) ∧
      importsAt N g ctx.inst = p.elim [] (·.imported) := by
    simp only [liveAt, knownAt, exportsAt, importsAt, hp]
    exact ⟨trivial, trivial, trivial, trivial⟩
  refine place_frame (fun j => ?_) (fun j => ?_) (fun j e he hu => ?_) (fun j e he => ?_)
    (fun j r hr => ?_) h <;>
  · by_cases hj : j = ctx.inst
    · subst hj
      first
        | rw [self.1, old.1, h1]
        | rw [self.2.1, old.2.1, h2]
        | (rw [self.2.2.1] at he; rw [old.2.2.1]; exact h3 e he hu)
        | (rw [old.2.2.1] at he; rw [self.2.2.1]; exact h3' e he)
        | (rw [self.2.2.2, old.2.2.2]; exact h4 r hr)
    · have ot := proj_other (N := N) (ctx := ctx) (v := v) (g := g) (u := u) j hj
      first
        | exact ot.1
        | exact ot.2.1
        | (rw [ot.2.2.1] at he; exact he)
        | (rw [ot.2.2.1]; exact he)
        | (rw [ot.2.2.2])

end Step

end Iroha.Isi.Game.Partition
