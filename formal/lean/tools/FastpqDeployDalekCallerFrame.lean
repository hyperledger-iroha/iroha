import FastpqDeployDalekFlowResult
import FastpqDeployDalekCopyStage

/-! The validator calls the decompressor with a live register file and
a staged key. A nonzero tag permits the point copy. X19 still addresses
the original key when the caller invokes the canonical encoding check. -/
namespace Fastpq.Security.DeployDalekCaller
open DeployDalekMachine (State Mem size bytes write load read)
open DeployDalekMemory (Ready written writeSize bytesWrite)
open DeployDalekCalls (top tag payload decompressed start finish compareXY conclude)
open DeployDalekCopy (site keyEntry pointEntry tagged afterTag afterCanonical entered Bounded)
open DeployDalekFlow (Match)
open DeployDalekReturn (other sized changed)
open DeployDiagnosticFrame (Layout Loaded)
open GuardSave (CPU Bank)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 500000
variable {s t u : State} {k p : Bytes} {sp slide : Nat} {m : Stack} {r : Bank}

theorem installed (a : Mem) (pos n : Nat) (w : p.length = n) (h : pos+n ≤ a.size) :
    Ready (write a pos p) pos n ∧ bytes (write a pos p) pos n = p := by
  subst n
  have eq := bytesWrite a pos p 0 p.length h (by omega)
  rw [Nat.add_zero,List.drop_zero,List.take_of_length_le (by omega)] at eq
  exact ⟨written _ _ _ h,eq⟩

structure Input (k : Bytes) (s : State) : Prop where
  key : DeployDalekAbi.Key s
  q : s.q.size = 32
  image : bytes s.mem (top+336) 32 = k
  lr : s.x 30 = site 32

theorem staged (src : DeployDalekCopy.KeySource s) (b : Bounded s) (ok : s.ok = true) :
    Input (bytes s.mem (s.raw 19) 32) (keyEntry s) ∧ (keyEntry s).x 19 = s.raw 19 := by
  have a := DeployDalekCopy.staged s src
  have eq : (bytes s.mem (s.raw 19) 32).length = 32 := by simp only [bytes,List.length_map,List.length_range]
  obtain ⟨ready,image⟩ := installed s.mem (top+336) 32 eq (by rw [src.m];decide)
  rw [← a.mem] at ready image
  have cap : (keyEntry s).mem.size = 2560 := by rw [a.mem,writeSize,src.m]
  exact ⟨⟨⟨⟨a.g,a.bounded b,a.ok.trans ok,cap,a.sp⟩,a.x0,a.x8,ready⟩,a.q,image,a.lr⟩,
    a.same 19 (by decide) (by decide) (by decide)⟩

theorem retained (h : DeployDalekCalls.preserved s t = true) (i : Nat)
    (l : 18 ≤ i) (r : i ≤ 30) : t.x i = s.x i := by
  have a := List.all_eq_true.mp (Bool.and_eq_true_iff.mp h).2 (i-18) (List.mem_range.mpr (by omega))
  rw [Nat.add_sub_of_le l] at a
  exact (beq_iff_eq.mp a).symm

def unpack (s : State) := finish (start s)
def copied (t : State) := entered (tagged t)

structure Arguments (ptr : Nat) (p : Bytes) (u : State) : Prop where
  entry : DeployDalekAbi.Entry u
  q : u.q.size = 32
  arg : u.x 0 = ptr
  x19 : u.x 19 = ptr
  lr : u.x 30 = site 52
  ready : Ready u.mem top 160
  image : bytes u.mem top 160 = p

structure Decoded (k : Bytes) (s t : State) : Prop where
  result : Match t (decompressed k)
  done : DeployDalekAbi.Decompressed s (start s) t
  lr : t.x 30 = site 32
  route : afterTag t = some (if tag t = 0 then site 61 else site 34)
  present : tag t ≠ 0 → Arguments (s.x 19) (payload (decompressed k)) (copied t)

theorem transfer (h : DeployDalekAbi.Decompressed s (start s) t)
    (q : t.q.size = 32) (nz : tag t ≠ 0) : Arguments (s.x 19) (payload t) (copied t) := by
  have e := h.ended
  have src := h.complete.status.resolve_left nz
  have tagEq := DeployDalekCopy.tagLoaded _ e.sp h.complete.option
  have sp' : (tagged t).sp = top := by
    rw [tagEq];exact (other _ 8 31 _ (by decide)).trans e.sp
  have x : (tagged t).x 19 = s.x 19 := by
    rw [tagEq];exact (other _ 8 19 _ (by decide)).trans (retained h.complete.preserved 19 (by decide) (by decide))
  have bound : Bounded (tagged t) := by rw [tagEq];exact Bounded.base e.regs _ _
  have mem : (tagged t).mem = t.mem := by rw [tagEq];rfl
  have a := DeployDalekCopy.called (tagged t) (by rw [tagEq];exact e.ok)
    (by rw [tagEq,sized,e.width]) (by rw [tagEq];exact q) sp'
    (by rw [mem,e.capacity]) (by rw [mem];exact src.2)
  have image : (copied t).mem = write t.mem top (payload t) := by
    rw [copied,a.mem,mem,payload,mem];rfl
  have len : (payload t).length = 160 := by simp only [payload,bytes,List.length_map,List.length_range]
  obtain ⟨ready,p⟩ := installed t.mem top 160 len (by rw [e.capacity];decide)
  rw [← image] at ready p
  have cap : (copied t).mem.size = 2560 := by rw [image,writeSize,e.capacity]
  have arg : (copied t).x 0 = s.x 19 := by
    rw [copied,a.x0,Nat.mod_eq_of_lt (show (tagged t).x 19 < size from bound 19 (by decide)),x]
  exact ⟨⟨a.g,a.bounded bound,a.ok,cap,a.sp⟩,a.q,arg,
    (a.same 19 (by decide) (by decide) (by decide)).trans x,a.lr,ready,p⟩

theorem decoded (h : Input k s) (w : k.length = 32) : Decoded k s (unpack s) := by
  have a := DeployDalekAbi.decompress h.key
  have eq := DeployDalekFlow.keyResult h.key h.q k w h.image
  refine ⟨eq,a,(retained a.complete.preserved 30 (by decide) (by decide)).trans h.lr,
    DeployDalekCopy.tagRoute _ a.ended.sp a.ended.width a.complete.option,?_⟩
  intro nz
  rw [← eq.point nz]
  exact transfer a ((DeployDalekAbi.decompressQ s).trans h.q) nz

#print axioms staged
#print axioms retained
#print axioms transfer
#print axioms decoded
end Fastpq.Security.DeployDalekCaller
