import FastpqImportLoader

/-! Project the selected SHA-512 imports to the addresses that the
caller reaches. A first call reads its request from the binder stack
and publishes the export. A later call reads that slot directly.
The transition stops at library entry. Host resolution implements the
lookup and publication contract in this model. -/
namespace Fastpq.Security.ImportDispatch
open IteratorMapping (Process Completion)
open ImportCalls (Site symbol recordAt link)
open ImportStack (Stack image)
open ImportBinder (Bank Effect CPU)
open ImportResolve (Symbol name target update helper)
open ImportRequest (observe atEntry publish pending)
open ImportLoader (Valid slots binder lookup address entry dyld platform)
open GuardDalekLink (Mapped)
set_option maxRecDepth 16384
set_option maxHeartbeats 160000
noncomputable section

abbrev Bound := Symbol → Bool

def mark (b : Bound) (k : Symbol) : Bound := fun i => if i = k then true else b i

def table (cache : Nat) (b : Bound) : ImportLink.Targets :=
  ⟨if b .zero then some (address cache .zero) else none,
   if b .copy then some (address cache .copy) else none⟩

def view (m : Process) (slide cache : Nat) (rest : Completion) (b : Bound) :=
  image m slide rest (binder cache) (table cache b)

def scratch (m : Process) (slide sp : Nat) (site : Site) :=
  ImportBinder.push m (sp-16) (recordAt site) (slide+0x1018b5c08)

def after (m : Process) (slide sp : Nat) (b : Bound) (site : Site) :=
  if b (symbol site) then m else scratch m slide sp site

/-- A cache and main image occupy disjoint address ranges. -/
def Separate (slide cache : Nat) : Prop :=
  slide+0x101de4000 ≤ dyld cache ∨ platform cache+0x9554 ≤ slide+ScalarLink.base

variable {m : Process} {slide cache sp : Nat} {b : Bound} {site : Site}

theorem distinct (v : Valid slide cache) (sep : Separate slide cache) (k : Symbol) :
    entry cache k ≠ slide+helper k := by
  have ordered := (ImportProvider.shared cache v.pages v.room).1
  have ord : dyld cache ≤ platform cache := Nat.le_trans (Nat.le_add_right _ _) ordered
  unfold Separate ScalarLink.base at sep
  cases k <;> simp only [entry,helper,ImportLink.zeroEntry,ImportLink.copyEntry] <;> omega

theorem marked (cache : Nat) (b : Bound) (k : Symbol) :
    update (table cache b) k (address cache k) = table cache (mark b k) := by
  cases k <;> rfl

theorem missing (cache : Nat) {k : Symbol} (openSlot : b k = false) :
    pending (table cache b) k := by
  cases k <;> simp only [pending,table,openSlot,Bool.false_eq_true,↓reduceIte]

theorem destination (v : Valid slide cache) (b : Bound) (k : Symbol) :
    target slide (table cache b) k =
      if b k then entry cache k else slide+helper k := by
  have ok := ImportLoader.fits v k
  cases k <;> simp only [target,table,(ImportLink.targets slide _).1,
    (ImportLink.targets slide _).2,helper] <;>
    split <;> simp only [Option.map_some,Option.map_none,Option.getD_none,Option.getD_some,ok]

theorem observed (h : Mapped m slide) (v : Valid slide cache)
    (rest : Completion) (b : Bound) (site : Site) :
    observe (view m slide cache rest b) slide site =
    some (if b (symbol site) then entry cache (symbol site) else slide+helper (symbol site)) :=
  (ImportRequest.branch (slots h v rest (table cache b)) v.exec site).trans
    (congrArg some (destination v b (symbol site)))

/-- The new contents of the slot are observed by refetching the stub.
The caller tests its actual branch destination, without a bound flag. -/
def step (slide cache sp : Nat) (r : Bank) (site : Site) (s : Process) :
    Option (Process × Nat) := do
  let dest ← observe s slide site
  if dest = slide+helper (symbol site) then
    let cpu ← atEntry slide sp r site s
    let t ← publish slide (dyld cache+0x3a10) (lookup cache) cpu
    return (t,← observe t slide site)
  else return (s,dest)

structure First (s t : Process) (slide cache sp : Nat) (r : Bank) (site : Site) : Prop where
  call : ∃ cpu, atEntry slide sp r site s = some cpu ∧
    Effect s slide sp (recordAt site) (dyld cache+0x3a10) (link r slide site) cpu ∧
    publish slide (dyld cache+0x3a10) (lookup cache) cpu = some t
  next : observe t slide site = some (entry cache (symbol site))

theorem resolved (h : Mapped m slide) (v : Valid slide cache) (a : Stack m slide sp)
    (rest : Completion) (r : Bank) (openSlot : b (symbol site) = false) :
    First (view m slide cache rest b)
      (view (scratch m slide sp site) slide cache rest (mark b (symbol site))) slide cache sp r site := by
  let s := view m slide cache rest b
  let k := symbol site
  have mapped := slots h v rest (table cache b)
  have ready := ImportStack.ready a rest (binder cache) (table cache b)
  have arrival := ImportRequest.arrived mapped v.exec ready r site (missing cache openSlot)
  have ptr := ImportLoader.read m v rest (table cache b)
  unfold ImportBind.got at ptr
  rw [ptr,Option.map_some] at arrival
  have eff := ImportBinder.effect mapped ready (recordAt site) (dyld cache+0x3a10)
    (link r slide site) (by cases site <;> decide)
  refine ⟨⟨_,arrival,eff,?_⟩,?_⟩
  · rw [ImportRequest.projected eff v.data,ImportLoader.names,Option.map_some]
    change some (IteratorProcess.store
      (ImportBinder.push s (sp-16) (recordAt site) (slide+0x1018b5c08))
      (slide+ContextStubs.dataBase+ImportResolve.offset k) (address cache k).toNat) = _
    unfold s view
    rw [ImportStack.pushed a]
    unfold image
    rw [ImportResolve.patched,marked]
    rfl
  · rw [scratch,observed (ImportStack.preserved h a _ _) v]
    simp only [mark,↓reduceIte]

theorem executed (h : Mapped m slide) (v : Valid slide cache) (sep : Separate slide cache)
    (a : Stack m slide sp) (rest : Completion) (r : Bank) (b : Bound) (site : Site) :
    step slide cache sp r site (view m slide cache rest b) =
      some (view (after m slide sp b site) slide cache rest (mark b (symbol site)),
        entry cache (symbol site)) := by
  rw [step,observed h v]
  cases state : b (symbol site) with
  | false =>
    have result := resolved h v a rest r state
    obtain ⟨cpu,arrive,_,write⟩ := result.call
    simp only [Bool.false_eq_true,↓reduceIte,Option.bind_eq_bind,Option.bind_some,arrive,
      write,result.next,Option.pure_def,after,state]
  | true =>
    have same : mark b (symbol site) = b := by
      funext i
      unfold mark
      split
      · subst i; exact state.symm
      · rfl
    simp only [↓reduceIte,Option.bind_eq_bind,Option.bind_some,distinct v sep,
      Option.pure_def,after,state,same]

end
end Fastpq.Security.ImportDispatch
