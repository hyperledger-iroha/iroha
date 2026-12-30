import FastpqDeployBindDemand
import FastpqDeployBindSites
import FastpqDeployBindSchedule

/-! The observed BL determines the byte address of the pointer read
and its continuation. In the first-use store model, requests at indices
0 and 5 initially take the helper path. Later requests use the value
written at the first use, even if the resolver repeats a helper address. -/
namespace Fastpq.Security.DeployBind
open DeployMach (image endVM fileSize)
open DeployMachFix (Resolver Plan plan trace)
open DeployFile (place fetch)
open WideStack (Stack)
open NoritoProof (Bytes)
set_option maxRecDepth 32000
set_option maxHeartbeats 1700000
variable {disk m stack : Stack} {s : Nat} {p : Plan} {r k msg : Bytes}

def Dispatch.address (q : Dispatch) :=
  if q.target = DeployHash.copy then 0x117e8c4f0 else 0x117e8c288

def Dispatch.pc (q : Dispatch) (z c : Nat) := if q.target = DeployHash.copy then c else z

def Ordered (n : Nat) := ((imports.take n).map Dispatch.address).eraseDups

theorem order (n : Nat) : Ordered n = onDemand n := by
  by_cases short : n < 7
  · have all : ∀ i ∈ List.range 7, Ordered i = onDemand i := by decide +kernel
    exact all n (List.mem_range.mpr short)
  · have cap : imports.length ≤ n := Nat.le_of_not_lt short
    have late : ¬n ≤ 5 := by omega
    simp only [Ordered,List.take_of_length_le cap,onDemand,show n ≠ 0 by omega,late,↓reduceIte]
    rfl

def AtSite (m : Stack) (s z c : Nat) (q : Dispatch) : Prop :=
  ∃ w, fetch m s (s+q.base+4*q.site) = some w ∧ w / 2^26 = 37 ∧
    q.link s = s+q.base+4*q.site+4 ∧
    via m s (GuardControl.target (s+q.base+4*q.site) w) = some (s+q.address) ∧
    tail m s (GuardControl.target (s+q.base+4*q.site) w) = some (q.pc z c)

theorem dispatch (ok : check fileSize disk = true) (page : s%16384 = 0)
    (fits : s+endVM ≤ 2^64) {v : UInt64} {z c : Nat}
    (state : State disk m s v z c) (sched : Schedule stack r k msg s) :
    ∀ q ∈ imports, AtSite m s z c q := by
  intro q h
  have known : ∀ t ∈ imports, t.base = DeployReloc.updateEntry ∨ t.base = DeployHash.padEntry :=
    by decide +kernel
  obtain ⟨w,op,bl,path,link⟩ := sched.branches q h
  have raw := callWord ok state.text page fits (site:=q.site) (known q h) op
  refine ⟨w,raw,bl,link,?_⟩
  rw [path,Dispatch.address,Dispatch.pc]
  rcases sched.sites q h with a|a
  · rw [a]
    exact ⟨state.cSlot,state.cTarget⟩
  · rw [a]
    exact ⟨state.zSlot,state.zTarget⟩

def FirstUse (p : Plan) (disk : Stack) (s : Nat) (initial : Stack) (f : Resolver) : Prop :=
  let raw := place disk s image initial
  let m := before p s raw f
  ∀ n, let t := trace s m f (Ordered n)
    State disk t s (binderAt p s raw f) (zeroPC s m f n) (copyPC s m f n) ∧
    ∀ q, imports[n]? = some q → AtSite t s (zeroPC s m f n) (copyPC s m f n) q

theorem firstUse (scan : plan = some p) (ok : check fileSize disk = true)
    (page : s%16384 = 0) (fits : s+endVM ≤ 2^64)
    (sched : Schedule stack r k msg s) (initial : Stack) (f : Resolver) :
    FirstUse p disk s initial f := by
  intro n
  rw [order]
  have h := demand scan ok page fits initial f n
  exact ⟨h,fun q hq => dispatch ok page fits h sched q (List.mem_of_getElem? hq)⟩

#print axioms order
#print axioms dispatch
#print axioms firstUse
end Fastpq.Security.DeployBind
