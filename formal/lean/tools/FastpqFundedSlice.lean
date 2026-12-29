import FastpqFundedTape

/-! Select a transfer by its original ordinal. Moving its two keys to
the front preserves every occurrence. The full preparation computes the
very same entry as the single-transfer producer, including self-transfers. -/
namespace Fastpq.Security.FundedSlice
open FundedTape
open FundedKey (encode)
open FundedDictionary (locate)
open EffectExecution (Entry)
open NoritoProof (Bytes)
set_option maxHeartbeats 2100000
set_option maxRecDepth 8192

theorem splice {t : Tape} {i e} (hit : t[i]? = some e) :
    keys t = keys (t.take i) ++ (e.keys ++ keys (t.drop (i+1))) := by
  obtain ⟨lt,eq⟩ := List.getElem?_eq_some_iff.mp hit
  have part := List.take_append_drop i t
  rw [List.drop_eq_getElem_cons lt,eq] at part
  conv => lhs;rw [← part]
  simp only [keys,List.flatMap_append,List.flatMap_cons]

theorem pair {t : Tape} {i e} (hit : t[i]? = some e) :
    (keys t)[2*i]? = some (encode e.op.ports.1) ∧
    (keys t)[2*i+1]? = some (encode e.op.ports.2) := by
  have lt := (List.getElem?_eq_some_iff.mp hit).choose
  have size : (keys (t.take i)).length = 2*i := by
    rw [count,List.length_take,Nat.min_eq_left (Nat.le_of_lt lt)]
  rw [splice hit]
  constructor
  · rw [List.getElem?_append_right (by omega),size,Nat.sub_self];rfl
  · rw [List.getElem?_append_right (by omega),size,show 2*i+1-2*i = 1 by omega];rfl

theorem axes {t : Tape} {i e} (hit : t[i]? = some e) (leg : Nat) (small : leg < 2) :
    rank t (2*i+leg) = e.op.rank := by
  rw [rank,show (2*i+leg)/2 = i by omega,hit]
  rfl

theorem addresses {t tab e u} (d : derive t tab e = some u) :
    e.asset = e.op.ports.2.asset ∧ u.kind = e.op.kind ∧
    locate tab (encode e.op.ports.1) = some u.first.path ∧
    locate tab (encode e.op.ports.2) = some u.second.path := by
  unfold derive at d
  split at d
  · contradiction
  rename_i same
  obtain ⟨_,_,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨_,_,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨_,_,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨_,_,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨_,_,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨_,a,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨_,b,d⟩ := Option.bind_eq_some_iff.mp d
  cases d
  exact ⟨Classical.byContradiction same,rfl,a,b⟩

theorem moved {t : Tape} {i e tok l r v} (hit : t[i]? = some e)
    (op : e.op = .transfer tok l tok r v) (lim : Limits) :
    (FundedStatement.keys (census t i e lim) (input l r v)).Perm (keys t) := by
  rw [splice hit,← List.append_assoc]
  have swap := List.Perm.append_right (keys (t.drop (i+1)))
    (List.perm_append_comm (l₁ := e.keys) (l₂ := keys (t.take i)))
  rw [List.append_assoc] at swap
  simp only [Effect.keys,op,Op.ports,encode] at swap
  simp only [FundedStatement.keys,census,Effect.asset,op,Op.ports,FundedKey.Port.asset,input]
  simpa only [Effect.keys,op,Op.ports,encode,List.cons_append,List.nil_append] using swap

theorem transfer {t lim o i e tok l tok' r v u} (ok : prepare t lim = some o)
    (hit : t[i]? = some e) (op : e.op = .transfer tok l tok' r v)
    (row : o.rows[i]? = some u) :
    tok = tok' ∧ l.definition = r.definition ∧
    FundedStatement.prepare (census t i e lim) (input l r v) = some ⟨o.table,u⟩ := by
  obtain ⟨_,w,idx,d,_⟩ := selected ok hit
  rw [row] at idx
  cases idx
  have same := (addresses d).1
  simp only [Effect.asset,op,Op.ports,FundedKey.Port.asset,FundedKey.Asset.mk.injEq] at same
  obtain ⟨defs,rfl⟩ := same
  refine ⟨rfl,defs,?_⟩
  have alloc := (FundedOrder.permuted lim.maxKeys lim.maxSteps (moved hit op lim)).trans
    (prepared ok).1
  unfold derive at d
  split at d
  · contradiction
  obtain ⟨q,hq,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨a,ha,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨b,hb,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨y,hy,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨z,hz,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨p,hp,d⟩ := Option.bind_eq_some_iff.mp d
  obtain ⟨f,hf,d⟩ := Option.bind_eq_some_iff.mp d
  cases d
  unfold FundedStatement.prepare
  apply Option.bind_eq_some_iff.mpr
  simp only [op,Op.ports,Op.kind,Op.values,encode] at hq ha hb hy hz hp hf ⊢
  exact ⟨q,hq,Option.bind_eq_some_iff.mpr ⟨a,ha,Option.bind_eq_some_iff.mpr
    ⟨b,hb,Option.bind_eq_some_iff.mpr ⟨y,hy,Option.bind_eq_some_iff.mpr
    ⟨z,hz,Option.bind_eq_some_iff.mpr ⟨o.table,alloc,Option.bind_eq_some_iff.mpr
    ⟨p,by simpa only [census,Effect.asset,op,Op.ports,FundedKey.Port.asset,input] using hp,
    Option.bind_eq_some_iff.mpr ⟨f,by simpa only [census,Effect.asset,op,Op.ports,
      FundedKey.Port.asset,input] using hf,rfl⟩⟩⟩⟩⟩⟩⟩⟩

end Fastpq.Security.FundedSlice
