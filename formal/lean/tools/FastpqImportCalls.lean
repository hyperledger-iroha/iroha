import FastpqImportResolve
import FastpqImportBinder
import FastpqImportMemory

/-! Follow the four forward BLs used by short SHA-512 updates and
one-block finalization through the loaded symbol slots. -/
namespace Fastpq.Security.ImportCalls
open IteratorMapping (Process Completion)
open ContextLink (words read64)
open ImportLink (Mapped Slots Targets overlay branch)
open ImportResolve (Symbol pc target applyEvent after Event)
open ImportBinder (Bank Ready transfer result)
open ScalarLink (Valid)
set_option maxRecDepth 16384
set_option maxHeartbeats 180000
noncomputable section

inductive Site where
  | first | next | clear | trailer

def routine : Site → Nat
  | .first | .next => ChallengeLink.update
  | .clear | .trailer => ChallengeLink.pad

def count : Site → Nat
  | .first | .next => 93
  | .clear | .trailer => 139

def index : Site → Nat
  | .first | .trailer => 27
  | .next => 64
  | .clear => 23

def symbol : Site → Symbol
  | .clear => .zero
  | _ => .copy

def recordAt : Site → Nat
  | .clear => 0x2a1
  | _ => 0x5af

def nextPC (slide : Nat) (site : Site) := slide+routine site+4*(index site+1)

def link (r : Bank) (slide : Nat) (site : Site) : Bank := fun i =>
  if i = 30 then nextPC slide site else r i

def decode (slide : Nat) (site : Site) (code : List Nat) : Option Nat := do
  let w ← code[index site]?
  guard (w / 2^26 = 37 ∧ w % 2^26 < 2^25)
  return slide+(routine site+4*index site+4*(w%2^26))

def call (m : Process) (slide : Nat) (site : Site) :=
  (words m (slide+routine site) (count site)).bind (decode slide site)

variable {m : Process} {slide : Nat} {t : Targets}

theorem called (h : Slots m slide t) (v : Valid slide) (site : Site) :
    call m slide site = some (slide+pc (symbol site)) ∧ nextPC slide site < 2^64 := by
  have code := ContextLink.loaded h.mapped.1 v
  constructor
  · cases site <;> simp only [call,routine,count,code.update,code.pad,Option.bind_some] <;> rfl
  · have bound := v.2
    unfold ScalarLink.base ScalarLink.span at bound
    cases site <;> simp only [nextPC,routine,ChallengeLink.update,ChallengeLink.pad,index] <;> omega

def cold (m : Process) (slide sp : Nat) (r : Bank) (site : Site) :=
  (call m slide site).bind fun p => transfer m p sp (link r slide site)

theorem unbound (h : Slots m slide ⟨none,none⟩) (v : Valid slide) (sp : Nat)
    (a : Ready m slide sp) (r : Bank) (site : Site) :
    cold m slide sp r site = (read64 m (slide+0x1018a34d8)).map
      (result m slide sp (recordAt site) (link r slide site)) := by
  rw [cold,(called h v site).1,Option.bind_some]
  cases site
  · exact ImportBinder.memcpy h rfl a _
  · exact ImportBinder.memcpy h rfl a _
  · exact ImportBinder.bzero h rfl a _
  · exact ImportBinder.memcpy h rfl a _

theorem history (rest : Completion) (h : Mapped m slide) (v : Valid slide)
    (room : slide+ContextStubs.dataBase+0x80000 ≤ 2^64) (t : Targets) (es : List Event)
    (site : Site) :
    let s := es.foldl (applyEvent slide) (overlay rest m slide t)
    (call s slide site).bind (branch s) = some (target slide (after t es) (symbol site)) ∧
    nextPC slide site < 2^64 := by
  obtain ⟨slots,jumps⟩ := ImportResolve.repeated rest h v room t es
  have ok := called slots v site
  exact ⟨by rw [ok.1,Option.bind_some];exact (jumps _).1,ok.2⟩

structure Checked (m : Process) (slide : Nat) : Prop where
  effects : ImportMemory.Checked
  binder : ImportBinder.Checked
  resolver : ImportResolve.Checked m slide
  first : ∀ rest sp r site,
    let s := overlay rest m slide ⟨none,none⟩
    Ready s slide sp → cold s slide sp r site = (read64 s (slide+0x1018a34d8)).map
      (result s slide sp (recordAt site) (link r slide site))
  later : ∀ rest t es site,
    let s := es.foldl (applyEvent slide) (overlay rest m slide t)
    (call s slide site).bind (branch s) = some (target slide (after t es) (symbol site)) ∧
    nextPC slide site < 2^64

theorem checked (h : Mapped m slide) (v : Valid slide)
    (room : slide+ContextStubs.dataBase+0x80000 ≤ 2^64) : Checked m slide :=
  ⟨ImportMemory.checked,ImportBinder.checked,ImportResolve.checked h v room,
    fun rest sp r site a => unbound (ImportLink.slots rest h v room _) v sp a r site,
    fun rest => history rest h v room⟩

end
end Fastpq.Security.ImportCalls
