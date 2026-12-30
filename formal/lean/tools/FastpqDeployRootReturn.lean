import FastpqDeployRootChoice
import FastpqDeployRootExit

/-! Byte-level result of the deployed root. A failed probe overwrites
only the tag in the caller. The other 40 bytes retain their old contents. -/
namespace Fastpq.Security.DeployRootReturn
open StrictField (Fp)
open WideStack (Stack get put)
open GuardSave (Bank CPU)
open GuardPre (read write)
open GuardPowerCopy (rootRegs)
open GuardRootFrame (candidate square)
open DeployRootCorrect (Mapped pc)
open DeployRootChoice (Input Live Frame)
open DecoderRefinement (writeLE)
set_option maxRecDepth 16384
set_option maxHeartbeats 230000

def tag (v : Option Fp) := writeLE 8 (if v.isSome then 1 else 0)

def output (m : Stack) (d : Nat) (v : Option Fp) :=
  put (match v with | none => m | some z => write m (d+8) z) d (tag v)

structure Done (m : Stack) (sp : Nat) (r : Bank) (v : Option Fp) (t : CPU) : Prop where
  stack : t.sp = sp+224
  link : t.pc = (r 30).toNat
  regs : ∀ i, 19 ≤ i → i ≤ 30 → t.reg i = r i
  bytes : ∀ i, i < sp-512 ∨ sp+224 ≤ i → t.mem i = output m (r 0).toNat v i

structure Ready (m : Stack) (sp slide : Nat) (r : Bank) (x : Fp) : Prop extends Input m sp slide r x where
  image : Mapped slide m
  lo : sp+224 ≤ (r 0).toNat
  hi : (r 0).toNat+48 ≤ 2^64

variable {m : Stack} {sp slide : Nat} {r : Bank} {x : Fp} {t : CPU}

theorem tagAt (s : Stack) (d : Nat) (v : Option Fp) : get (output s d v) d 8 = tag v := by
  have a : (tag v).length = 8 := CompactFields.width ..
  exact (show get (output s d v) d (tag v).length = tag v from WideStack.readBack ..) ▸
    (by rw [a])

theorem payload (s : Stack) (d : Nat) (y : Fp) : read (output s d (some y)) (d+8) = some y := by
  have same : get (output s d (some y)) (d+8) 40 = get (write s (d+8) y) (d+8) 40 := by
    apply List.map_congr_left
    intro i _
    exact WideStack.outside _ d (tag (some y)) _ (.inr (by unfold tag;rw [CompactFields.width];omega))
  rw [GuardPre.read,same]
  exact GuardPre.stored ..

theorem effect (s n : Stack) (d i : Nat) (v : Option Fp) (eq : s i = n i) :
    output s d v i = output n d v i := by
  cases v <;> simp only [output,GuardPre.write,WideStack.put,eq]

theorem saved (a : Frame m sp r t) : DeployRootExit.Intact m t.sp r t.mem := by
  rw [a.stack]
  exact fun i h _ => a.bytes i (.inr h)

theorem restored {u : CPU} (k : GuardPowerSteps.Kept (rootRegs r sp) t.reg)
    (h19 : u.reg 19 = r 19) (h20 : u.reg 20 = r 20)
    (h29 : u.reg 29 = r 29) (h30 : u.reg 30 = r 30)
    (h : ∀ i, 21 ≤ i → i ≤ 28 → u.reg i = t.reg i) :
    ∀ i, 19 ≤ i → i ≤ 30 → u.reg i = r i := by
  intro i lo hi
  by_cases a : i = 19
  · exact a.symm ▸ h19
  by_cases b : i = 20
  · exact b.symm ▸ h20
  by_cases c : i = 29
  · exact c.symm ▸ h29
  by_cases d : i = 30
  · exact d.symm ▸ h30
  rw [h i (by omega) (by omega),k i lo d]
  simp only [rootRegs,GuardPowerCaller.started,GuardSave.set,a,b,c,↓reduceIte]

theorem refuse (l : Ready m sp slide r x) (f : Frame m sp r t) (p : t.pc = pc slide 89) :
    ∃ u, DeployRootExit.refuse slide t = some u ∧ Done m sp r none u := by
  have d : t.reg 19 = r 0 := f.regs 19 (by decide) (by decide)
  obtain ⟨u,call,a,b,c,i,j,k,w,h⟩ := DeployRootExit.refused m r slide t p (saved f)
    (by rw [f.stack,d];exact l.lo) (by rw [d];exact l.hi)
  rw [f.stack] at a
  rw [d] at c
  refine ⟨u,call,a,b,restored f.regs i j k w h,?_⟩
  intro z hz
  rw [c]
  exact effect t.mem m _ z none (f.outside z hz)

theorem accept (l : Ready m sp slide r x) (y : Fp) (base : Stack)
    (f : Frame m sp r {t with mem := base})
    (mem : t.mem = write base ((r 0).toNat+8) y) (p : t.pc = pc slide 102) :
    ∃ u, DeployRootExit.leave slide t = some u ∧ Done m sp r (some y) u := by
  have d : t.reg 19 = r 0 := f.regs 19 (by decide) (by decide)
  have stk : t.sp = sp := f.stack
  have intact : DeployRootExit.Intact m t.sp r t.mem := by
    rw [mem]
    exact (saved f).above (by change t.sp+224 ≤ _;rw [stk];have := l.lo;omega) _
  obtain ⟨u,call,a,b,c,i,j,k,w,h⟩ := DeployRootExit.accepted m r slide t p intact
    (by rw [stk,d];exact l.lo) (by rw [d];exact l.hi)
  rw [stk] at a
  rw [d,mem] at c
  refine ⟨u,call,a,b,restored (t := t) f.regs i j k w h,?_⟩
  intro z hz
  rw [c]
  exact effect base m _ z (some y) (f.outside z hz)

def copy (slide : Nat) (t : CPU) := (DeployRootExit.copy slide t).bind (DeployRootExit.leave slide)
def correct (slide : Nat) (t : CPU) := (DeployRootCorrect.run slide t).bind (DeployRootExit.leave slide)

theorem direct (l : Ready m sp slide r x) (f : Live m sp r x t) (p : t.pc = pc slide 91) :
    ∃ u, copy slide t = some u ∧ Done m sp r (some (candidate x)) u := by
  have d : t.reg 19 = r 0 := f.regs 19 (by decide) (by decide)
  obtain ⟨v,c,a,b,w,k⟩ := DeployRootExit.copied slide t (candidate x) p
    (by rw [f.stack];exact f.candidateAt) (by rw [f.stack,d];exact l.lo) (by rw [d];exact l.hi)
  rw [d] at w
  rw [copy,c,Option.bind_some]
  exact accept l _ t.mem ⟨a.trans f.stack,DeployCalls.kept f.regs k,f.bytes⟩ w b

theorem adjusted (l : Ready m sp slide r x) (f : Live m sp r x t) (p : t.pc = pc slide 97) :
    ∃ u, correct slide t = some u ∧
      Done m sp r (some (GuardProduct.run (candidate x) GuardConstants.correction)) u := by
  have d : t.reg 19 = r 0 := f.regs 19 (by decide) (by decide)
  have img := l.image.preserved l.layout f.outside
  obtain ⟨v,c,a,b,k,w⟩ := DeployRootCorrect.corrected slide t (candidate x) p
    (by rw [f.stack];exact l.layout) img (by rw [f.stack,d];exact l.lo) (by rw [d];exact l.hi)
    (by rw [f.stack];exact f.candidateAt)
  rw [d] at w
  rw [correct,c,Option.bind_some]
  refine accept l _ (GuardLeafFrame.save t.mem t.sp (DeployRootCorrect.args t slide))
    ⟨a.trans f.stack,DeployCalls.kept f.regs k,?_⟩ w b
  intro i hi
  have lo := l.layout.low
  have st := f.stack
  exact (GuardLeafFrame.outside_byte _ t.sp (DeployRootCorrect.args t slide) i (by omega) (by omega)).trans (f.bytes i hi)

#print axioms tagAt
#print axioms payload
#print axioms refuse
#print axioms accept
#print axioms direct
#print axioms adjusted
end Fastpq.Security.DeployRootReturn
