import Iroha.Isi.Game.PartEvolve

/-! The transfer handlers evolve partitions only through export and certified import. -/

namespace Iroha.Isi.Game.Partition

theorem exportUnit_evolves {ctx : Ctx} {who : AccountId} {a : ExportArgs} {w w' : World State}
    (hl : Local ctx w.fam) (h : (exportUnit ctx who a).run w = .ok ((), w')) :
    Evolves ctx w.fam w'.fam := by
  obtain ⟨_, p, q, e, hp, hx, rfl⟩ := exportUnit_ok.1 h
  obtain ⟨u, _, he, hw, _, _, hex, _, hv, _⟩ := exportCandidate_frame hx
  have hworld := (hl _ _ hp).1
  exact evolves_store (rows := w.fam.rows) hp hworld hw (.exported _ _ _ e hx) hv (by
    intro r hr e' he'
    simp only [List.mem_singleton] at hr
    subst hr
    rcases he' with he' | ⟨x, he', _⟩
    · cases he'
      exact ⟨by rw [he]; exact hworld, by rw [hex]; simp⟩
    · cases he') id

theorem importUnit_evolves {ctx : Ctx} {x : ImportProof} {w w' : World State}
    (hl : Local ctx w.fam) (h : (importUnit ctx x).run w = .ok ((), w')) :
    Evolves ctx w.fam w'.fam := by
  obtain ⟨_, p, o, hp, hg, ho, rfl⟩ := importUnit_ok.1 h
  cases o with
  | none => exact .refl ctx w.fam
  | some q =>
    obtain ⟨_, _, hf, hi, hv⟩ := imported_fresh ho
    simp only [importGuards, passed_cons, Bool.and_eq_true, beq_iff_eq, bne_iff_ne] at hg
    have hworld := (hl _ _ hp).1
    have := evolves_store (ctx := ctx) (ws := []) (rows := w.fam.rows) hp hworld
      (insertImport_frame hi).2.1 (.imported x.record _ x.evidence hg.2.2.2.1.1 (.inl rfl)
        hg.1.1.1.1.1.2 hg.1.1.1.1.1.1 hg.1.1.1.1.2 hf hi) hv (by simp) id
    simpa [storePart] using this

theorem request_evolves {ctx : Ctx} {who : AccountId} {a : RequestArgs} {w w' : World State}
    (h : (request ctx who a).run w = .ok ((), w')) : Evolves ctx w.fam w'.fam := by
  obtain ⟨_, c, p, u, _, _, _, _, _, _, rfl⟩ := request_ok.1 h
  refine evolves_row ctx _ _ _ (fun x hx e he => ?_) (fun _ hd => by cases hd)
  simp only [List.mem_singleton] at hx
  subst hx
  rcases he with he | ⟨_, he, _⟩ <;> cases he

theorem reserve_evolves {ctx : Ctx} {x : IntentProof} {w w' : World State}
    (hl : Local ctx w.fam) (h : (reserve ctx x).run w = .ok ((), w')) :
    Evolves ctx w.fam w'.fam := by
  obtain ⟨_, c, p, f, _, _, hp, hd, _, hr, rfl⟩ := reserve_ok.1 h
  unfold reserved at hr
  split at hr
  · split at hr <;> cases hr; exact .refl ctx _
  · split at hr
    · cases hr
      refine evolves_row ctx _ _ _ (fun x hx e he => ?_)
        (fun _ _ => hd.1.trans (hl _ _ hp).2.1)
      simp only [List.mem_singleton] at hx
      subst hx
      rcases he with he | ⟨_, he, _⟩ <;> cases he
    · cases hr

theorem exportReserved_evolves {ctx : Ctx} {x : ReservationProof} {w w' : World State}
    (hl : Local ctx w.fam) (h : (exportReserved ctx x).run w = .ok ((), w')) :
    Evolves ctx w.fam w'.fam := by
  obtain ⟨_, r, p, f, hr0, _, hp, _, hx, rfl⟩ := exportReserved_ok.1 h
  cases hn : r.exported with
  | some y =>
    unfold exportedReserved at hx
    rw [if_pos (by simp [hn])] at hx
    split at hx <;> cases hx
    exact .refl ctx _
  | none =>
    obtain ⟨q, e, hc, _, _, rfl⟩ := exportedReserved_first hx hn
    obtain ⟨u, _, he, hw, _, _, hex, _, hv, _⟩ := exportCandidate_frame hc
    have hworld := (hl _ _ hp).1
    exact evolves_store (rows := putRow w.fam.rows (exportedRow r x.record e)) hp hworld hw
      (.exported _ _ _ e hc) hv (by
        intro y hy e' he'
        simp only [List.mem_singleton] at hy
        subst hy
        rcases he' with he' | ⟨z, he', hz⟩
        · cases he'
        · cases he'; subst hz
          exact ⟨by rw [he]; exact hworld, by rw [hex]; simp⟩)
      (fun hrl => rowsLocal_put hrl (fun hd => hrl r (row_mem hr0) hd))

theorem importReserved_evolves {ctx : Ctx} {x : ExportedProof} {w w' : World State}
    (hl : Local ctx w.fam) (hrl : RowsLocal ctx w.fam)
    (h : (importReserved ctx x).run w = .ok ((), w')) : Evolves ctx w.fam w'.fam := by
  obtain ⟨hvx, r, p, f, hr0, hg, hp, hv, hx, rfl⟩ := importReserved_ok.1 h
  cases hn : r.ack with
  | some y =>
    unfold importedReserved at hx
    rw [if_pos (by simp [hn])] at hx
    split at hx <;> cases hx
    exact .refl ctx _
  | none =>
    obtain ⟨q, hi, hlive, hf, rfl⟩ := importedReserved_first hx hn
    have hworld := (hl _ _ hp).1
    have hfr := insertImport_frame hi
    have hgs := verifyGuards_sound hv
    simp only [importReservedGuards, passed_cons, Bool.and_eq_true, beq_iff_eq] at hg
    have hrow : r.reservation = some x.record.reservation := hg.2.1.1
    have hrv : r.valid = true := hg.1.1
    have hri : x.record.reservation.intent = r.intent := by
      simp only [Row.valid, Bool.and_eq_true, hrow, Option.all_some, beq_iff_eq] at hrv
      exact hrv.1.1.2.2
    simp only [Exported.valid, Bool.and_eq_true, beq_iff_eq] at hvx
    obtain ⟨⟨⟨⟨⟨⟨_, e1⟩, e2⟩, e3⟩, _⟩, _⟩, _⟩ := hvx
    rw [hri] at e1 e2 e3
    -- The reservation was admitted only for this root, so its destination is this partition.
    have hdst : r.intent.destination = p.inst :=
      (hrl r (row_mem hr0) hg.1.2).trans (hl _ _ hp).2.1.symm
    refine evolves_store (rows := putRow w.fam.rows (importedRow r x.record ctx.height)) hp
      hworld hfr.2.1 (.imported x.record.exported (.exported x.record) x.evidence ?_
        (.inr ⟨_, rfl, rfl⟩) (e3.trans hdst) (e1.trans hworld.symm) ?_ hf hi) hfr.2.2.2.2.2.2 ?_
        (fun h => rowsLocal_put h (fun hd => h r (row_mem hr0) hd))
    · rw [e2]; exact hgs.2.2.2.1
    · rw [e2]; exact hgs.2.1
    · intro y hy e' he'
      simp only [List.mem_singleton] at hy
      subst hy
      rcases he' with he' | ⟨z, he', _⟩ <;> cases he'

theorem acknowledge_evolves {ctx : Ctx} {x : AckProof} {w w' : World State}
    (h : (acknowledge ctx x).run w = .ok ((), w')) : Evolves ctx w.fam w'.fam := by
  obtain ⟨r, p, f, hr, _, _, _, ha, rfl⟩ := acknowledge_ok.1 h
  unfold acknowledged at ha
  split at ha
  · split at ha <;> cases ha; exact .refl ctx _
  · split at ha <;> cases ha
    exact evolves_row ctx _ _ _ (by simp) (fun hl hd => hl r (row_mem hr) hd)

theorem cancelRequest_evolves {ctx : Ctx} {who : AccountId} {t : Transfer} {w w' : World State}
    (h : (cancelRequest ctx who t).run w = .ok ((), w')) : Evolves ctx w.fam w'.fam := by
  obtain ⟨r, f, hr, _, hc, rfl⟩ := cancelRequest_ok.1 h
  unfold cancelled at hc
  split at hc
  · cases hc; exact .refl ctx _
  · split at hc
    · simp only [Option.bind_eq_some_iff] at hc
      obtain ⟨p, _, u, _, hc⟩ := hc
      split at hc <;> cases hc
      refine evolves_row ctx _ _ _ (fun x hx e he => ?_) (fun hl hd => hl r (row_mem hr) hd)
      simp only [List.mem_singleton] at hx
      subst hx
      rcases he with he | ⟨_, he, _⟩ <;> cases he
    · cases hc

theorem cancelReservation_evolves {ctx : Ctx} {x : CancelProof} {w w' : World State}
    (h : (cancelReservation ctx x).run w = .ok ((), w')) : Evolves ctx w.fam w'.fam := by
  obtain ⟨_, r, p, f, hr, _, _, _, hc, rfl⟩ := cancelReservation_ok.1 h
  unfold releasedReservation at hc
  split at hc
  · split at hc <;> cases hc; exact .refl ctx _
  · split at hc <;> cases hc
    exact evolves_row ctx _ _ _ (by simp) (fun hl hd => hl r (row_mem hr) hd)

end Iroha.Isi.Game.Partition
