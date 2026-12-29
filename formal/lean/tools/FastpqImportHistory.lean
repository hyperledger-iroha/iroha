import FastpqImportDispatch

/-! Compose import dispatches. The memory passed to the next stub
includes the preceding publication and the binder stack writes. This
is a projection to dispatch effects, excluding execution inside libc. -/
namespace Fastpq.Security.ImportHistory
open GuardDalekLink (Mapped)
open IteratorMapping (Process Completion)
open ImportCalls (Site symbol)
open ImportBinder (Bank)
open ImportStack (Stack)
open ImportLoader (Valid entry load)
open ImportDispatch (Bound Separate First after view mark step)
set_option maxRecDepth 16384
set_option maxHeartbeats 175000
noncomputable section

structure Call where
  site : Site
  sp : Nat
  reg : Bank

def run (slide cache : Nat) : Process → List Call → Option (Process × List Nat)
  | s, [] => some (s,[])
  | s, c::cs => do
    let (t,dst) ← step slide cache c.sp c.reg c.site s
    let (u,ds) ← run slide cache t cs
    return (u,dst::ds)

def targets (cache : Nat) (cs : List Call) := cs.map fun c => entry cache (symbol c.site)

def seen : Bound → List Call → Bound
  | b, [] => b
  | b, c::cs => seen (mark b (symbol c.site)) cs

def fresh : Bound := fun _ => false

def start (rest : Completion) (m : Process) (slide cache : Nat) (cs : List Call) :=
  (load rest m slide cache).bind fun s => run slide cache s cs

variable {m : Process} {slide cache : Nat}

private theorem writable {p : Nat} (can : IteratorProcess.CanStore m p) (q n : Nat) :
    IteratorProcess.CanStore (IteratorProcess.store m q n) p := by
  intro i hi
  obtain ⟨c,hit,wr,rd⟩ := can i hi
  rw [IteratorProcess.store,hit]
  split <;> exact ⟨_,rfl,wr,rd⟩

theorem keep {sp : Nat} (a : Stack m slide sp) (b : Bound) (c : Call) :
    Stack (after m slide c.sp b c.site) slide sp := by
  unfold after
  split
  · exact a
  exact ⟨a.room,a.aligned,a.fits,writable (writable a.low _ _) _ _,
    writable (writable a.high _ _) _ _,a.sep⟩

theorem code (h : Mapped m slide) (b : Bound) (c : Call) (a : Stack m slide c.sp) :
    Mapped (after m slide c.sp b c.site) slide := by
  unfold after
  split
  · exact h
  exact ImportStack.preserved h a _ _

def Stacks (m : Process) (slide : Nat) (cs : List Call) :=
  ∀ c ∈ cs, Stack m slide c.sp

theorem followed (h : Mapped m slide) (v : Valid slide cache) (sep : Separate slide cache)
    (rest : Completion) (cs : List Call) (a : Stacks m slide cs) (b : Bound) :
    ∃ u, Mapped u slide ∧
      run slide cache (view m slide cache rest b) cs =
        some (view u slide cache rest (seen b cs),targets cache cs) ∧
      ∀ sp, Stack m slide sp → Stack u slide sp := by
  induction cs generalizing m b with
  | nil => exact ⟨m,h,rfl,fun _ ok => ok⟩
  | cons c cs ih =>
    have head := a c (.head _)
    have next := code h b c head
    have stacks : Stacks (after m slide c.sp b c.site) slide cs :=
      fun j hj => keep (a j (.tail c hj)) b c
    obtain ⟨u,good,later,ok⟩ := ih next stacks (mark b (symbol c.site))
    refine ⟨u,good,?_,fun sp ready => ok sp (keep ready b c)⟩
    rw [run,ImportDispatch.executed h v sep head]
    simp only [Option.bind_eq_bind,Option.bind_some,later,Option.pure_def,seen,targets,List.map_cons]

theorem marked (cs : List Call) (b : Bound) (k : ImportResolve.Symbol) :
    seen b cs k = true ↔ b k = true ∨ ∃ c ∈ cs, symbol c.site = k := by
  induction cs generalizing b with
  | nil => simp [seen]
  | cons c cs ih =>
    rw [seen,ih]
    by_cases hit : symbol c.site = k
    · simp [mark,hit]
    · simp [mark,Ne.symm hit,hit]

structure Receipt (rest : Completion) (m : Process) (slide cache : Nat) (cs : List Call)
    (s : Process) : Prop where
  completed : start rest m slide cache cs = some (s,targets cache cs)
  code : Mapped s slide
  slots : ImportLink.Slots s slide (ImportDispatch.table cache (seen fresh cs))
  history : ∀ k, seen fresh cs k = true ↔ ∃ c ∈ cs, symbol c.site = k
  binder : ContextLink.read64 s (slide+ImportBind.got) = some (ImportLoader.dyld cache+0x3a10)

theorem completed (h : Mapped m slide) (v : Valid slide cache) (sep : Separate slide cache)
    (rest : Completion) (cs : List Call) (a : Stacks m slide cs) :
    ∃ s, Receipt rest m slide cache cs s := by
  obtain ⟨u,good,eq,_⟩ := followed h v sep rest cs a fresh
  refine ⟨view u slide cache rest (seen fresh cs),?_,ImportStack.mapped good _ _ _,
    ImportLoader.slots good v _ _,?_,ImportLoader.read u v _ _⟩
  · rw [start,ImportLoader.loaded rest m v,Option.bind_some]
    exact eq
  · intro k
    simp only [marked,fresh,Bool.false_eq_true,false_or]

structure Checked : Prop where
  loader : ImportLoader.Checked
  first : ∀ {m slide cache sp}, Mapped m slide → Valid slide cache → Stack m slide sp →
    ∀ rest r b site, b (symbol site) = false →
    First (view m slide cache rest b)
      (view (ImportDispatch.scratch m slide sp site) slide cache rest (mark b (symbol site)))
        slide cache sp r site
  trace : ∀ {m slide cache}, Mapped m slide → Valid slide cache → Separate slide cache →
    ∀ rest cs, Stacks m slide cs → ∃ s, Receipt rest m slide cache cs s

theorem checked : Checked :=
  ⟨ImportLoader.checked,fun h v a rest r _ _ p => ImportDispatch.resolved h v a rest r p,completed⟩

end
end Fastpq.Security.ImportHistory
