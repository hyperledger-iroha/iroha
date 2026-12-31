import FastpqDeployArgsFetch

/-! Fetch all 93 deployed update words in the resident process. Check
both memcpy calls at their own PCs before restoring the operands used
by the update interpreter. -/
namespace Fastpq.Security.DeployUpdate
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open DeployMach (fileSize)
open DeployService (Resident)
open DeployReloc (updateEntry update updateFixes normalize)
open GuardControl (target)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

def fetch (m : Process) (pc : Nat) : Option (List Nat) := do
  let ws ← ContextLink.words m pc 93
  guard (ws == update)
  let first ← ws[27]?
  let last ← ws[64]?
  let dst := pc+(DeployHash.copy-updateEntry)
  guard (dst < 2^64 ∧ first/2^26 = 37 ∧ last/2^26 = 37 ∧
    target (pc+4*27) first = dst ∧ target (pc+4*64) last = dst)
  return normalize ws updateFixes

variable {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}

private theorem loaded (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d) :
    ContextLink.words m (s+updateEntry) 93 = some update := by
  have read (n : Nat) (hn : n ≤ update.length) :
      ContextLink.words m (s+updateEntry) n = some (update.take n) := by
    unfold ContextLink.words
    induction n with
    | zero => rfl
    | succ n ih =>
      have word : IteratorMapping.fetch m (s+updateEntry+4*n) = some (update[n]'hn) := by
        apply DeployService.fetched h
        apply DeployBind.callWord ok (img.text.afterReturn h.same) img.layout.page
          img.layout.fits (.inl rfl)
        exact List.getElem?_eq_getElem hn
      rw [List.range_succ,List.mapM_append,ih (by omega),List.take_succ_eq_append_getElem hn]
      simp only [List.mapM_cons,List.mapM_nil,word]
      rfl
  have all := read update.length (Nat.le_refl _)
  rw [List.take_length,DeployReloc.sizes.2] at all
  exact all

private theorem sites : update[27]? = some 0x95e70dbb ∧ update[64]? = some 0x95e70d96 := by
  decide +kernel

private theorem branches (s : Nat) (fit : s+DeployMach.endVM ≤ 2^64) :
    let pc := s+updateEntry
    let dst := pc+(DeployHash.copy-updateEntry)
    dst < 2^64 ∧ 0x95e70dbb/2^26 = 37 ∧ 0x95e70d96/2^26 = 37 ∧
      target (pc+4*27) 0x95e70dbb = dst ∧ target (pc+4*64) 0x95e70d96 = dst := by
  have dst : s+updateEntry+(DeployHash.copy-updateEntry) = s+DeployHash.copy := by
    unfold DeployHash.copy updateEntry
    omega
  dsimp only
  rw [dst,Nat.add_assoc s updateEntry,Nat.add_assoc s updateEntry,
    GuardControl.shifted _ _ 0x95e70dbb (by decide),GuardControl.shifted _ _ 0x95e70d96 (by decide)]
  refine ⟨?_,by decide,by decide,rfl,rfl⟩
  change s+0x118d08000 ≤ 2^64 at fit
  unfold DeployHash.copy
  omega

private theorem chain {α β : Type} {x : Option α} {v : α} {f : α → Option β} {out : Option β}
    (left : x = some v) (right : f v = out) : (x >>= f) = out := by rw [left]; exact right

private theorem pass {p : Prop} [Decidable p] (h : p) : (guard p : Option Unit) = some () := by
  simp only [guard,h,↓reduceIte,Option.pure_def]

theorem fetched (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d) :
    fetch m (s+updateEntry) = some ContextUpdate.text := by
  unfold fetch
  refine chain (loaded img ok h) ?_
  refine chain (pass (beq_self_eq_true update)) ?_
  refine chain sites.1 ?_
  refine chain sites.2 ?_
  refine chain (pass (branches s img.layout.fits)) ?_
  exact congrArg some DeployReloc.restored.2

#print axioms fetched
end Fastpq.Security.DeployUpdate
