import Iroha.Core.Prog

/-! The retail maintenance writer materializes the projected wallet and treasury balances.
Compare its two absolute write ports (retail_fee.rs::settle_balance_until and set_balance)
with the balanced moves available to a Prog. Table values are stated after minor-unit
conversion. No claim is made that an inconsistent wallet can be produced on a running chain. -/
namespace Iroha.Isi.Custody.MaintenanceAlignment

/-- Exact visible writes of a positive single-receipt collection after all assignments succeed.
Both stored balances use the zero-removal convention. This pure relation describes the port,
not an executable ledger mutation bypassing Core. -/
structure Port (before after : Ledger) (source treasury : AssetKey)
    (cached fee : Nat) : Prop where
  covered : fee ≤ cached
  sourceAfter : after.amount source = cached - fee
  treasuryAfter : after.amount treasury = before.amount treasury + fee
  rest : ∀ k, k ≠ source → k ≠ treasury → after.amount k = before.amount k
  supply : after.supply = before.supply

/-- Summed change on the two distinct ports is precisely the pre-existing alignment error. -/
theorem port_sum {l t s d cache q} (p : Port l t s d cache q) :
    t.amount s + t.amount d = cache + l.amount d := by rw [p.sourceAfter,p.treasuryAfter]; have := p.covered; omega

/-- No conserving Core program acting on a backed, covered ledger can produce the given
disagreeing absolute writes. It is necessary to prove wallet alignment on reachable inputs or
to change the assumed arithmetic semantics, before claiming equality of these transitions. -/
theorem core_requires_alignment {σ : Type} {p : Prog σ Unit} {w v : World σ}
    {src dst : AssetKey} {cache q : Nat} {keys : List AssetKey}
    (hp : p.Within Effects.transfers) (ok : p.run w = .ok ((),v))
    (absolute : Port w.ledger v.ledger src dst cache q)
    (hne : src ≠ dst) (same : src.definition = dst.definition) (nodup : keys.Nodup)
    (sourceIn : src ∈ keys) (treasuryIn : dst ∈ keys)
    (covered : ∀ k ∈ touchedKeys (p.trace w), k ∈ keys) (backed : w.ledger.Backed keys) :
    cache = w.ledger.amount src := by
  let mid := w.ledger.setBal src (some (cache - q))
  have a := Ledger.total_update (l := w.ledger) (l' := mid) (d := src.definition) rfl nodup sourceIn
    (fun k _ h _ => by simp [mid,h])
  have b := Ledger.total_update (l := mid) (l' := v.ledger) same.symm nodup treasuryIn (fun k _ hd _ => by
    by_cases hs : k = src
    · subst k; simp [mid,absolute.sourceAfter]
    · simp [mid,hs,absolute.rest k hs hd])
  have total := hp.total_eq rfl rfl rfl ok nodup covered backed src.definition
  have hsrc : mid.amount src = cache - q := by simp [mid]
  have hdst : mid.amount dst = w.ledger.amount dst := by simp [mid,Ne.symm hne]
  have := absolute.covered
  rw [absolute.treasuryAfter] at b
  omega

end Iroha.Isi.Custody.MaintenanceAlignment
