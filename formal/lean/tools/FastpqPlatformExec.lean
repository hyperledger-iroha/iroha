import FastpqPlatformKeep
import FastpqPlatformCopy
import FastpqPlatformClear
import FastpqPlatformBorrow

/-! Dispatch a call, fetch at the resulting PC, execute the platform
body and check the return link, SP and destination register. The process
tracks loader writes and instruction fetches. The byte array tracks the
caller's live data. TODO: refine both projections to a single process
with all Rust and library access checks. -/
namespace Fastpq.Security.PlatformExec
open IteratorMapping (Process Completion)
open ImportMemory (Memory copy zero)
open ImportBinder (Bank)
open ImportCalls (Site symbol nextPC)
open ImportResolve (Symbol)
open ImportLoader (Valid entry)
open ImportDispatch (Separate Bound view mark after)
open ImportHistory (Call Stacks targets seen fresh)
open PlatformCPU (State Result limit)
set_option maxRecDepth 16384
set_option maxHeartbeats 320000
noncomputable section

structure Job where
  site : Site
  sp : Nat
  dst : Nat
  src : Nat
  len : Nat
  regs : Bank

def bank (j : Job) : Bank := fun i =>
  match i with
  | 0 => j.dst
  | 1 => match symbol j.site with | .zero => j.len | .copy => j.src
  | 2 => match symbol j.site with | .zero => 16 | .copy => j.len
  | _ => j.regs i

def call (j : Job) : Call := ⟨j.site,j.sp,bank j⟩

def state (s : Memory) (slide : Nat) (j : Job) : State :=
  ⟨0,bank j 0,bank j 1,bank j 2,bank j 3,bank j 6,j.regs 32,j.sp,
    nextPC slide j.site,false,false,s⟩

def Safe (j : Job) : Prop :=
  j.len < 64 ∧ j.dst+j.len < limit ∧
  (symbol j.site = .copy → j.src < limit ∧ j.src+j.len ≤ limit ∧
    (j.src+j.len ≤ j.dst ∨ j.dst+j.len ≤ j.src))

def effect (s : Memory) (j : Job) :=
  match symbol j.site with
  | .zero => zero s j.dst j.len
  | .copy => copy s j.dst j.src j.len

def invoke (m : Process) (slide pc : Nat) (s : Memory) (j : Job) : Option Memory := do
  let t ← PlatformCPU.run (fun off => IteratorMapping.fetch m (pc+off)) (state s slide j) 67
  guard (t.pc = nextPC slide j.site ∧ t.sp = j.sp ∧ t.x0 = j.dst)
  return t.mem

variable {m : Process} {slide cache : Nat}

theorem executed (h : PlatformLink.Mapped m cache) (slide : Nat)
    (s : Memory) (j : Job) (safe : Safe j) :
    PlatformCPU.run (PlatformLink.fetch m cache (symbol j.site)) (state s slide j) 67 =
      some ⟨nextPC slide j.site,j.sp,j.dst,effect s j⟩ := by
  obtain ⟨len,dst,src⟩ := safe
  cases sym : symbol j.site with
  | zero =>
    have n : (state s slide j).x1 = j.len := by simp only [state,bank,sym]
    have q := PlatformClear.short h (state s slide j) rfl (by rw [n]; exact len)
      (by rw [n]; exact dst) (by decide : 64 ≤ 67)
    rw [n] at q
    rw [effect,sym]
    exact q
  | copy =>
    obtain ⟨ptr,fit,sep⟩ := src sym
    have p : (state s slide j).x1 = j.src := by simp only [state,bank,sym]
    have n : (state s slide j).x2 = j.len := by simp only [state,bank,sym]
    have q := PlatformCopy.copied h (state s slide j) rfl (by rw [n];exact len)
      (by rw [p]; exact ptr) (by rw [p,n]; exact fit) (by rw [n];exact dst)
      (by rw [p,n]; exact sep) (Nat.le_refl 67)
    rw [p,n] at q
    rw [effect,sym]
    exact q

theorem returned (h : PlatformLink.Mapped m cache) (slide : Nat)
    (s : Memory) (j : Job) (safe : Safe j) :
    invoke m slide (entry cache (symbol j.site)) s j = some (effect s j) := by
  unfold invoke
  change (PlatformCPU.run (PlatformLink.fetch m cache (symbol j.site)) (state s slide j) 67).bind _ = _
  rw [executed h slide s j safe]
  simp only [Option.bind_some,guard,and_self,↓reduceIte,Option.bind_eq_bind,
    Option.pure_def]

/-- The caller moves the context, writes the length and stores the tag
before the first call in padding. -/
def prepare (base : Nat) (s : Memory) (site : Site) :=
  match site with
  | .clear => PlatformSequence.tag (PlatformSequence.relocate s base) (base+368+96)
  | _ => s

def applyJob (base : Nat) (s : Memory) (j : Job) :=
  effect (prepare base s j.site) j

def run (slide cache base : Nat) : Process → Memory → List Job → Option (Process × Memory)
  | m,s,[] => some (m,s)
  | m,s,j::js => do
    let (t,pc) ← ImportDispatch.step slide cache j.sp (bank j) j.site m
    let u ← invoke t slide pc (prepare base s j.site) j
    run slide cache base t u js

def start (rest : Completion) (m : Process) (slide cache base : Nat) (s : Memory) (js : List Job) :=
  (ImportLoader.load rest m slide cache).bind fun t => run slide cache base t s js

theorem followed (h : GuardDalekLink.Mapped m slide) (code : PlatformLink.Mapped m cache)
    (v : Valid slide cache) (sep : Separate slide cache) (rest : Completion)
    (base : Nat) (s : Memory) (js : List Job) (b : Bound)
    (a : Stacks m slide (js.map call)) (safe : ∀ j ∈ js, Safe j) :
    ∃ t, PlatformLink.Mapped t cache ∧ GuardDalekLink.Mapped t slide ∧
      ImportHistory.run slide cache (view m slide cache rest b) (js.map call) =
        some (t,targets cache (js.map call)) ∧
      run slide cache base (view m slide cache rest b) s js =
        some (t,js.foldl (applyJob base) s) := by
  induction js generalizing m s b with
  | nil =>
    exact ⟨_,PlatformKeep.view code sep rest b,ImportStack.mapped h _ _ _,rfl,rfl⟩
  | cons j js ih =>
    have top : ImportStack.Stack m slide j.sp := a (call j) (.head _)
    have preserved := PlatformKeep.after code top b j.site
    have stacks : Stacks (after m slide j.sp b j.site) slide (js.map call) :=
      fun i hi => ImportHistory.keep (a i (.tail _ hi)) b (call j)
    obtain ⟨t,kept,good,trace,go⟩ := ih (ImportHistory.code h b ⟨j.site,j.sp,bank j⟩ top) preserved
      (applyJob base s j) (mark b (symbol j.site)) stacks (fun i hi => safe i (.tail j hi))
    have taken := ImportDispatch.executed h v sep top rest (bank j) b j.site
    have done := returned (PlatformKeep.view preserved sep rest (mark b (symbol j.site)))
      slide (prepare base s j.site) j (safe j (.head _))
    refine ⟨t,kept,good,?_,?_⟩
    · rw [List.map_cons,ImportHistory.run]
      change (ImportDispatch.step slide cache j.sp (bank j) j.site _).bind _ = _
      rw [taken,Option.bind_some]
      simp only [Option.bind_eq_bind,trace,Option.bind_some,Option.pure_def]
      rfl
    · rw [run,taken]
      simp only [Option.bind_eq_bind,done,Option.bind_some]
      exact go

end
end Fastpq.Security.PlatformExec
