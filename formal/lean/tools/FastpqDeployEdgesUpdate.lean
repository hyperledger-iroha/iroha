import FastpqDeployEdgesImage

/-! Dynamic narrowing of the static table for the three short updates.
Reachability follows the normalized instruction steps until RET. A visit
to an unimplemented call would make the full interpreter fail. Its
proved execution through RET therefore rules out even a visit to those
sites. The imported copy retains the semantics of ContextUpdate. -/
namespace Fastpq.Security.DeployEdges
open NoritoProof (Bytes)
open ContextUpdate (CPU Receipt Saved Scratch step run start text trace applied)
set_option maxRecDepth 36000
set_option maxHeartbeats 1800000

/-- Include the state before the current fetch, even if stepping this
state would fail. There is no fuel limit on the length of a prefix. -/
inductive Reaches (src : Bytes) (lost : Nat → Scratch) (first : CPU) : CPU → Prop
  | start : Reaches src lost first first
  | advance {r t : CPU} {w : Nat} (h : Reaches src lost first r)
      (word : text[r.pc]? = some w) (go : w ≠ 0xd65f03c0)
      (ok : step src 32 lost r w = some t) : Reaches src lost first t

private theorem suffix {src : Bytes} {lost : Nat → Scratch} {first r : CPU} {out : Receipt}
    (success : run text src 32 lost first 50 = some out) (h : Reaches src lost first r) :
    ∃ n, run text src 32 lost r n = some out := by
  induction h with
  | start => exact ⟨50,success⟩
  | advance h word go ok ih =>
    obtain ⟨n,fin⟩ := ih
    cases n with
    | zero => contradiction
    | succ n =>
      rw [run,word] at fin
      simp only [Option.bind_eq_bind,Option.bind_some,go,↓reduceIte,ok] at fin
      exact ⟨n,fin⟩

def Other (i : Nat) : Prop := i = 45 ∨ i = 56 ∨ i = 72 ∨ i = 92
  deriving Decidable

private theorem stops {src : Bytes} {lost : Nat → Scratch} {r : CPU}
    (bad : Other r.pc) (n : Nat) : run text src 32 lost r n = none := by
  cases n with
  | zero => rfl
  | succ n =>
    rcases bad with bad | bad | bad | bad <;> rw [run,bad] <;> rfl

private def linked (e : Edge) : Prop :=
  e.act = .call DeployHash.copy ∧ (e.site = 27 ∨ e.site = 64)
  deriving Decidable

private def checked (e : Edge) : Bool :=
  match e.act with
  | .call _ => decide (Other e.site ∨ linked e)
  | _ => true

private theorem calls : ∀ e ∈ table .update, checked e = true := by decide +kernel

private theorem copy_only {s i dst : Nat} (mem : (⟨i,.call dst⟩ : Edge) ∈
    (table .update).map (Edge.shift s)) (good : ¬ Other i) :
    (i = 27 ∨ i = 64) ∧ dst = s + DeployHash.copy := by
  obtain ⟨⟨j,a⟩,m,h⟩ := List.mem_map.mp mem
  have which := calls _ m
  cases a <;> simp [Edge.shift,Action.shift] at h
  obtain ⟨rfl,e⟩ := h
  simp only [checked,decide_eq_true_eq,linked,Action.call.injEq] at which
  obtain ⟨rfl,site⟩ := which.resolve_left good
  exact ⟨site,e.symm⟩

/-- The four non-copy BL sites stay in the static census. For every
prefix of the replay with the supplied cursor and 32-byte span, each
reached deployed BL must be a copy, including the zero-length call. -/
theorem short {s : Nat} (page : s%16384 = 0) (fit : s+DeployMach.endVM ≤ 2^64)
    (iv buf : Bytes) (used : Nat) (count : UInt64) (src : Bytes)
    (saved : Saved) (lost : Nat → Scratch) (pos : used = 0 ∨ used = 32 ∨ used = 64) :
    let m : ContextUpdate.Memory := ⟨iv,buf,used,count⟩
    let first := start m saved 32
    run text src 32 lost first 50 = some ⟨192,saved,applied m src,trace used⟩ ∧
    ∀ r, Reaches src lost first r → ¬ Other r.pc ∧
      ∀ w dst, DeployReloc.update[r.pc]? = some w →
        decode (Region.update.pc s r.pc) w = some (.call dst) →
        (r.pc = 27 ∨ r.pc = 64) ∧ dst = s + DeployHash.copy := by
  have done := ContextUpdate.replay iv buf used count src saved lost pos
  refine ⟨done,?_⟩
  intro r reach
  obtain ⟨n,h⟩ := suffix done reach
  have good : ¬ Other r.pc := by
    intro bad
    rw [stops bad n] at h
    contradiction
  refine ⟨good,?_⟩
  intro w dst hw hd
  obtain ⟨a,dec,_,mem,_⟩ := (closed .update page fit).complete _ _ hw
  rw [hd] at dec
  cases dec
  exact copy_only (mem.resolve_left (by simp)) good

#print axioms short
end Fastpq.Security.DeployEdges
