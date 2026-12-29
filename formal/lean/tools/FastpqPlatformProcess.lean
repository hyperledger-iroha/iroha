import FastpqPlatformBus
import FastpqIteratorMapping

/-! Use one process map for the short platform paths. Every instruction
is fetched from the current map. Data accesses check every addressed byte
before the instruction runs. A store changes only its destination bytes,
preserving all mappings, permissions, file offsets and executable bytes.
The correspondence includes denied accesses and exhausted fuel. -/
namespace Fastpq.Security.PlatformProcess
open IteratorMapping (Process Cell readable writable executable readX fetch)
open PlatformCPU (State Result step)
open ImportMemory (Memory)
set_option maxRecDepth 16384
set_option maxHeartbeats 500000

/-- A total projection for the register interpreter. Each load is guarded
before use, so the value at an unmapped address cannot supply a load. -/
def bytes (m : Process) : Memory := fun p => ((m p).map Cell.value).getD 0

def replace (m : Process) (v : Memory) : Process := fun p =>
  (m p).map fun c => {c with value := v p}

theorem bytes_at {m : Process} {p : Nat} {c : Cell} (h : m p = some c) :
    bytes m p = c.value := by rw [bytes,h]; rfl

theorem replace_at (m : Process) (v : Memory) (p : Nat) :
    replace m v p = (m p).map fun c => {c with value := v p} := rfl

theorem replace_bytes (m : Process) : replace m (bytes m) = m := by
  funext p
  rw [replace_at]
  cases h : m p with
  | none => rfl
  | some c => rw [bytes_at h]; rfl

theorem replace_replace (m : Process) (a b : Memory) :
    replace (replace m a) b = replace m b := by
  funext p
  rw [replace_at,replace_at,replace_at]
  cases m p <;> rfl

def permit (write : Bool) (c : Cell) : Bool :=
  if write then writable c.perm && !executable c.perm else readable c.perm

def allow (m : Process) (write : Bool) (addr n : Nat) : Bool :=
  decide (addr+n ≤ 2^64) && (List.range n).all fun i =>
    ((m (addr+i)).map (permit write)).getD false

theorem allow_iff {m : Process} {write : Bool} {addr n : Nat} :
    allow m write addr n = true ↔ addr+n ≤ 2^64 ∧
      ∀ i, i < n → ∃ c, m (addr+i) = some c ∧ permit write c = true := by
  simp only [allow,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true,List.mem_range]
  apply and_congr_right
  intro _
  apply forall_congr'
  intro i
  apply imp_congr_right
  intro _
  cases m (addr+i) <;> simp

theorem allowed {m : Process} {write : Bool} {addr n : Nat} (fit : addr+n ≤ 2^64)
    (ok : ∀ i, i < n → ∃ c, m (addr+i) = some c ∧ permit write c = true) :
    allow m write addr n = true := allow_iff.mpr ⟨fit,ok⟩

theorem allow_replace (m : Process) (v : Memory) :
    allow (replace m v) = allow m := by
  funext write addr n
  unfold allow
  congr 1
  have same (i : Nat) :
      ((replace m v (addr+i)).map (permit write)).getD false =
      ((m (addr+i)).map (permit write)).getD false := by
    rw [replace_at]
    cases m (addr+i) <;> rfl
  simp only [same]

/-- Commit a store only in the half-open interval decoded from its word.
The destination of a store is checked before reaching this operation. -/
def commit (m : Process) (s : State) (w : Nat) (v : Memory) : Process := fun q =>
  match PlatformBus.access s w with
  | some (true,p,n) =>
    if p ≤ q ∧ q < p+n then (m q).map fun c => {c with value := v q} else m q
  | _ => m q

/-- At each step the data view is taken from the same process as fetch.
The memory field in the input register record is never consulted. -/
def run (m : Process) (base : Nat) (regs : State) : Nat → Option (Nat × Nat × Nat × Process)
  | 0 => none
  | n+1 => do
    let s := {regs with mem := bytes m}
    let w ← fetch m (base+s.pc)
    if w = 0xd65f03c0 then return (s.lr,s.sp,s.x0,m)
    if PlatformBus.allowed (allow m) s w then
      let t ← step s w
      run (commit m s w t.mem) base t n
    else none

variable {m : Process} {s t : State} {w : Nat}

/-- The access decoder covers every store in the instruction semantics. -/
private theorem changed (h : step s w = some t) {p : Nat} (diff : t.mem p ≠ s.mem p) :
    ∃ a n, PlatformBus.access s w = some (true,a,n) ∧ a ≤ p ∧ p < a+n := by
  unfold step at h
  split at h <;> cases h <;> try exact False.elim (diff rfl)
  all_goals
    refine ⟨_,_,rfl,?_⟩
    apply Classical.byContradiction
    intro out
    apply diff
    exact PlatformMemory.store_outside _ _ _ _ _ (by omega)

private theorem authorized (valid : PlatformBus.allowed (allow m) s w = true)
    (h : step s w = some t) {p : Nat} (diff : t.mem p ≠ s.mem p) :
    ∃ c, m p = some c ∧ executable c.perm = false := by
  obtain ⟨a,n,acc,lo,hi⟩ := changed h diff
  rw [PlatformBus.allowed,acc] at valid
  obtain ⟨c,hit,ok⟩ := (allow_iff.mp valid).2 (p-a) (by omega)
  rw [Nat.add_sub_of_le lo] at hit
  exact ⟨c,hit,by simpa only [Bool.not_eq_true'] using (Bool.and_eq_true _ _ |>.mp ok).2⟩

private theorem committed (init : s.mem = bytes m) (h : step s w = some t) :
    commit m s w t.mem = replace m t.mem := by
  funext p
  by_cases eq : t.mem p = s.mem p
  · have same : replace m t.mem p = m p := by
      rw [replace_at,eq,init,← replace_at,replace_bytes]
    unfold commit
    split
    · split
      · rfl
      · exact same.symm
    · exact same.symm
  · obtain ⟨a,n,acc,lo,hi⟩ := changed h eq
    simp only [commit,acc,lo,hi,and_self,↓reduceIte,replace_at]

private theorem updated (init : s.mem = bytes m)
    (valid : PlatformBus.allowed (allow m) s w = true) (h : step s w = some t) :
    t.mem = bytes (replace m t.mem) ∧ fetch (replace m t.mem) = fetch m := by
  have each (p : Nat) : t.mem p = bytes (replace m t.mem) p ∧
      readX (replace m t.mem) p = readX m p := by
    by_cases eq : t.mem p = s.mem p
    · have same : replace m t.mem p = m p := by
        rw [replace_at,eq,init,← replace_at,replace_bytes]
      rw [eq,init,bytes,bytes,same,readX,readX,same]
      exact ⟨rfl,rfl⟩
    · obtain ⟨c,hit,nx⟩ := authorized valid h eq
      simp only [bytes,readX,replace_at,hit,Option.map_some,Option.getD_some,
        Option.bind_eq_bind,Option.bind_some,nx,Bool.false_eq_true,↓reduceIte,and_self]
  have reads : readX (replace m t.mem) = readX m := funext fun p => (each p).2
  exact ⟨funext fun p => (each p).1,by unfold fetch; rw [reads]⟩

theorem run_eq {base fuel : Nat} (init : s.mem = bytes m) :
    run m base s fuel =
      (PlatformBus.run (allow m) (fun p => fetch m (base+p)) s fuel).map fun r =>
        (r.pc,r.sp,r.x0,replace m r.mem) := by
  induction fuel generalizing m s with
  | zero => rfl
  | succ n ih =>
    have regs : {s with mem := bytes m} = s := by rw [← init]
    rw [run,PlatformBus.run]
    simp only [regs,Option.bind_eq_bind]
    cases hit : fetch m (base+s.pc) with
    | none => rfl
    | some word =>
      simp only [Option.bind_some]
      by_cases ret : word = 0xd65f03c0
      · simp only [ret,↓reduceIte,Option.pure_def,Option.map_some,PlatformCPU.finish,
          init,replace_bytes]
      simp only [ret,↓reduceIte]
      cases ok : PlatformBus.allowed (allow m) s word with
      | false => rfl
      | true =>
        simp only [↓reduceIte]
        cases next : step s word with
        | none => rfl
        | some u =>
          obtain ⟨mem,code⟩ := updated init ok next
          change run (commit m s word u.mem) base u n =
            (PlatformBus.run (allow m) (fun p => fetch m (base+p)) u n).map _
          simp only [committed init next,ih mem,allow_replace,code,replace_replace]

theorem executed {base fuel : Nat} {r : Result} (init : s.mem = bytes m)
    (ok : PlatformBus.run (allow m) (fun p => fetch m (base+p)) s fuel = some r) :
    run m base s fuel = some (r.pc,r.sp,r.x0,replace m r.mem) := by
  rw [run_eq init,ok]
  rfl

/-- The second execution may have arbitrary values at unreadable locations.
Only the actual store span overwrites the second memory. -/
def overlay (s : State) (w : Nat) (out other : Memory) : Memory :=
  match PlatformBus.access s w with
  | some (true,p,n) => fun q => if p ≤ q ∧ q < p+n then out q else other q
  | _ => other

private theorem loadEq {m : Process} {v : Memory} {p n : Nat}
    (same : ∀ q c, m q = some c → readable c.perm = true → v q = c.value)
    (ok : allow m false p n = true) :
    PlatformMemory.load v p n = PlatformMemory.load (bytes m) p n := by
  unfold PlatformMemory.load
  congr 1
  apply List.map_congr_left
  intro i hi
  obtain ⟨c,hit,can⟩ := (PlatformProcess.allow_iff.mp ok).2 i (List.mem_range.mp hi)
  exact (same _ c hit can).trans (PlatformProcess.bytes_at hit).symm

private theorem storeEq (v before : Memory) (p n value : Nat) :
    PlatformMemory.store v p n value =
      fun q => if p ≤ q ∧ q < p+n then PlatformMemory.store before p n value q else v q := by
  funext q
  by_cases hit : p ≤ q ∧ q < p+n <;> simp [PlatformMemory.store,hit]

set_option maxHeartbeats 900000 in
/-- No inaccessible byte can affect a register or the value of a store,
even when the substitute memory differs at every unreadable address. -/
theorem covered (v : Memory)
    (same : ∀ p c, m p = some c → readable c.perm = true → v p = c.value)
    (init : s.mem = bytes m) (ok : PlatformBus.allowed (allow m) s w = true)
    (h : step s w = some t) :
    step {s with mem := v} w = some {t with mem := overlay s w t.mem v} := by
  unfold step at h
  split at h <;> cases h <;> try rfl
  all_goals
    simp only [step,PlatformCPU.postStore,PlatformCPU.postLoad,overlay,PlatformBus.access]
    first
    | rw [storeEq v s.mem]
    | rw [init,loadEq same (p := s.x1) (n := 8) ok]
    | rw [init,loadEq same (p := s.x1) (n := 1) ok]

end Fastpq.Security.PlatformProcess
