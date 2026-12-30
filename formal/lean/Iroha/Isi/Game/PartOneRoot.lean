import Iroha.Isi.Game.PartCoherent

/-! The three custody changes of the unit they concern, and the theorem over all network states. -/

namespace Iroha.Isi.Game.Partition
variable {U : Nat → Nat → Nat → Nat} {N : Net} {g u : Nat} {ctx : Ctx} {v : World State} {p q : Part}

/-- Seeding creates a unit only where it never existed. -/
theorem place_seed (hC : Coherent U N g) (hu : ctx.unitId = U)
    (hinj : ∀ r n r' n', U g r n = U g r' n' → r = r') {a : SeedArgs}
    (hp : (N ctx.inst).fam.parts g = some p) (hq : v.fam.parts g = some q)
    (hw : a.world = p.world) (hn : p.seq? (ctx.unitId p.world p.inst a.nonce) = none)
    (h : seeded ctx p a = some q) (he : (seedUnit ctx p a).id = u) :
    Place U (put N ctx.inst v) g u := by
  obtain ⟨hpw, hpi, _⟩ := hC.stored _ _ _ hp
  have hid : u = U g ctx.inst a.nonce := by
    rw [← he, ← hpw, ← hpi, ← hu, ← hw]; rfl
  have self := proj_self (N := N) (ctx := ctx) (v := v) (g := g) (u := u) (some q) hq
  have hfr := seeded_frame h
  -- A born unit would already be known here.
  have fresh : knownAt N g u ctx.inst = false := by
    simp only [knownAt, hp, Option.any_some]
    rw [hid, ← hu, ← hpw, ← hpi, hn]; rfl
  have nb : ¬ Born U N g u := by
    rintro ⟨r, n, h1, h2⟩
    have := hinj _ _ _ _ (h1.symm.trans hid)
    rw [this, fresh] at h2; cases h2
  cases hC.place u with
  | live _ _ hb _ _ _ => exact absurd hb nb
  | transit _ _ hb _ _ _ _ _ => exact absurd hb nb
  | unborn hk hl hx =>
    have hl0 : p.liveSeq u = none := by
      have := hl ctx.inst
      simpa [liveAt, hp] using this
    have hs := (seeded_live (u := u) h).2 he hl0
    refine .live ctx.inst 0 ⟨ctx.inst, a.nonce, hid, ?_⟩ ?_ (fun j hj => ?_) (fun k e hm he' => ?_)
    · rw [self.2.1]; simp [hs.2]
    · rw [self.1]; simp [hs.1]
    · rw [(proj_other j hj).1, hl]
    · refine absurd he' ?_
      by_cases hk' : k = ctx.inst
      · subst hk'
        rw [self.2.2.1] at hm
        simp only [Option.elim_some, hfr.2.2.1] at hm
        exact hx ctx.inst e (by simpa [exportsAt, hp] using hm)
      · rw [(proj_other (u := u) k hk').2.2.1] at hm
        exact hx k e hm

/-- Export removes the only live copy and leaves exactly one unconsumed receipt. -/
theorem place_export (hC : Coherent U N g) {id dst : Nat} {who : AccountId} {e : Export}
    (hp : (N ctx.inst).fam.parts g = some p) (hq : v.fam.parts g = some q)
    (h : exportCandidate p id dst who ctx.height = some (q, e)) (he : id = u) :
    Place U (put N ctx.inst v) g u := by
  obtain ⟨hpw, hpi, _⟩ := hC.stored _ _ _ hp
  have self := proj_self (N := N) (ctx := ctx) (v := v) (g := g) (u := u) (some q) hq
  obtain ⟨_, hlive, hkn, hid, _⟩ := exported_live (u := u) h
  obtain ⟨hq0, s, hs, hseq, hun⟩ := hlive he
  obtain ⟨x, hx, hex, _, _, _, hexp, himp, _⟩ := exportCandidate_frame h
  have hlv : liveAt N g u ctx.inst = some s := by simp [liveAt, hp, hs]
  have hsrc : e.source = ctx.inst := by rw [hex, ← hpi]; rfl
  cases hC.place u with
  | unborn _ hl _ => rw [hl] at hlv; cases hlv
  | transit _ _ _ hl _ _ _ _ => rw [hl] at hlv; cases hlv
  | live i t hb hi ho hc =>
    have hii : ctx.inst = i := by
      by_cases hne : ctx.inst = i
      · exact hne
      · rw [ho _ hne] at hlv; cases hlv
    rw [← hii, hlv] at hi
    cases hi
    -- The new receipt has a strictly newer sequence than every earlier one.
    have hnew : e.receipt ∉ importsAt N g e.destination := by
      intro hm
      obtain ⟨y, hy, hyr⟩ := hC.imports _ _ hm
      have h1 : y.unit.id = u := by
        have := congrArg Receipt.unit hyr
        exact this.trans hun
      have h2 : y.unit.seq = e.unit.seq := congrArg Receipt.seq hyr
      have := (hc _ y hy h1).1
      omega
    have himps : ∀ j, importsAt (put N ctx.inst v) g j = importsAt N g j := by
      intro j
      by_cases hj : j = ctx.inst
      · subst hj; rw [self.2.2.2]; simp [importsAt, hp, himp]
      · exact (proj_other (u := u) j hj).2.2.2
    refine .transit ctx.inst e ?_ (fun j => ?_) ?_ hun ?_ (fun j y hy hyu => ?_)
    · obtain ⟨r, n, h1, h2⟩ := hb
      refine ⟨r, n, h1, ?_⟩
      by_cases hr : r = ctx.inst
      · subst hr
        rw [self.2.1]
        simp only [knownAt, hp, Option.any_some] at h2
        simpa using hkn h2
      · rw [(proj_other (u := u) r hr).2.1]; exact h2
    · by_cases hj : j = ctx.inst
      · subst hj; rw [self.1]; simp [hq0]
      · rw [(proj_other j hj).1]; exact ho j (by rw [← hii]; exact hj)
    · rw [self.2.2.1]; simp [hexp]
    · simp only [Consumed, himps]; exact hnew
    · have hold : y = e ∨ y ∈ exportsAt N g j := by
        by_cases hj : j = ctx.inst
        · subst hj
          rw [self.2.2.1] at hy
          simp only [Option.elim_some, hexp, List.mem_append, List.mem_singleton] at hy
          rcases hy with hy | hy
          · exact .inr (by simpa [exportsAt, hp] using hy)
          · exact .inl hy
        · rw [(proj_other (u := u) j hj).2.2.1] at hy; exact .inr hy
      rcases hold with rfl | hold
      · exact .inl rfl
      · have := hc j y hold hyu
        refine .inr ⟨by omega, ?_⟩
        simp only [Consumed, himps]; exact this.2

/-- Import consumes the only unconsumed receipt. -/
theorem place_import (hC : Coherent U N g) {e : Export} {r : Record} {ev : Evidence}
    (hcert : ∀ j e r, ctx.certifies j e r = true → r ∈ (N j).fam.written)
    (hp : (N ctx.inst).fam.parts g = some p) (hq : v.fam.parts g = some q)
    (hc : ctx.certifies e.source ev r = true) (hr : Certifies r e) (hd : e.destination = p.inst)
    (hw : e.world = p.world) (hf : e.receipt ∉ p.imported) (h : insertImport p e = some q)
    (he : e.unit.id = u) : Place U (put N ctx.inst v) g u := by
  obtain ⟨hpw, hpi, _⟩ := hC.stored _ _ _ hp
  have self := proj_self (N := N) (ctx := ctx) (v := v) (g := g) (u := u) (some q) hq
  obtain ⟨_, hl', hkn, _⟩ := imported_live (u := u) h
  obtain ⟨hp0, hq0⟩ := hl' he
  obtain ⟨_, _, _, _, hexp, himp, _⟩ := insertImport_frame h
  -- The certified record is a stored export of its source root.
  have hstored : e ∈ exportsAt N g e.source := by
    obtain ⟨p', hp', hm⟩ := hC.written _ _ (hcert _ _ _ hc) e hr
    rw [hw, hpw] at hp'
    simp [exportsAt, hp', hm]
  have hdst : e.destination = ctx.inst := hd.trans hpi
  have hnc : ¬ Consumed N g e := by
    simp only [Consumed, hdst, importsAt, hp, Option.elim_some]; exact hf
  have himps : ∀ j x, x ∈ importsAt N g j → x ∈ importsAt (put N ctx.inst v) g j := by
    intro j x hx
    by_cases hj : j = ctx.inst
    · subst hj
      rw [self.2.2.2]
      simp only [importsAt, hp, Option.elim_some] at hx
      simp [himp, hx]
    · rw [(proj_other (u := u) j hj).2.2.2]; exact hx
  cases hC.place u with
  | unborn _ _ hx => exact absurd he (hx _ e hstored)
  | live _ _ _ _ _ hx => exact absurd (hx _ e hstored he).2 hnc
  | transit k x hb hl hx hxu hxn hx' =>
    have hex : e = x := by
      rcases hx' _ e hstored he with h | ⟨_, h⟩
      · exact h
      · exact absurd h hnc
    subst hex
    refine .live ctx.inst e.unit.seq ?_ ?_ (fun j hj => ?_) (fun j y hy hyu => ?_)
    · obtain ⟨r, n, h1, h2⟩ := hb
      refine ⟨r, n, h1, ?_⟩
      by_cases hr' : r = ctx.inst
      · subst hr'
        rw [self.2.1]
        simp only [knownAt, hp, Option.any_some] at h2
        simpa using hkn h2
      · rw [(proj_other (u := u) r hr').2.1]; exact h2
    · rw [self.1]; simp [hq0]
    · rw [(proj_other j hj).1, hl]
    · have hold : y ∈ exportsAt N g j := by
        by_cases hj : j = ctx.inst
        · subst hj
          rw [self.2.2.1] at hy
          simpa [exportsAt, hp, hexp] using hy
        · rw [(proj_other (u := u) j hj).2.2.1] at hy; exact hy
      rcases hx' j y hold hyu with rfl | ⟨h1, h2⟩
      · refine ⟨Nat.le_refl _, ?_⟩
        simp only [Consumed, hdst]
        rw [self.2.2.2]; simp [himp]
      · exact ⟨Nat.le_of_lt h1, himps _ _ h2⟩

end Iroha.Isi.Game.Partition
