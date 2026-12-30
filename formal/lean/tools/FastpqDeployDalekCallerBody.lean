import FastpqDeployDalekCallerPost

/-! Compute the validator's refusal code from the live decompression
and inspection states. The zero key skips both calls, and an absent
point skips both the canonical check and the small-order test. -/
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
open DeployDiagnosticBody (pc imm Exit done)
open DeployDalekTotal (answer)
variable {a b : CPU}

def follow (slide : Nat) (a : CPU) (t : State) (v : Volatile) : Option CPU :=
  if afterTag t = some (site 61) then some (emit slide a (tagged t) (imm 61))
  else if afterTag t = some (site 34) then
    (DeployCanonical.run slide (context slide a (copied t))).bind fun b => post slide a b v
  else none

def traced (slide : Nat) (a : CPU) (v w : Volatile) :=
  follow slide a (unpack (beginCall a v.vectors v.c v.z)) w

def body (slide : Nat) (a : CPU) (v w : Volatile) :=
  if a.pc = pc slide 59 then some (done slide a (imm 59))
  else if a.pc = pc slide 27 then traced slide a v w else none

def reason (k : Bytes) :=
  if tag (decompressed k) = 0 then imm 61 else verdict k (payload (decompressed k))

theorem Saved.tagged (h : Saved a t) (d : Decoded k s t) :
    Saved a (DeployDalekCopy.tagged t) := by
  rw [DeployDalekCopy.tagLoaded _ d.done.ended.sp d.done.complete.option]
  intro i lo hi
  have eq : (t.base 8 (tag t)).x i = t.x i := by
    simp only [State.x,show i ≠ 31 by omega,↓reduceIte,other t 8 i _ (by omega)]
  rw [eq,h i lo hi]

theorem followed (input : DeployDiagnosticBody.Input slide a k) (len : k.length = 32)
    (x : s.x 19 = (a.reg 19).toNat) (run : Decoded k s t) (h : Saved a t)
    (q : t.q.size = 32) (v : Volatile) :
    ∃ b, follow slide a t v = some b ∧ Exit slide a b (reason k) := by
  rw [follow,run.route,run.result.same]
  unfold reason
  by_cases z : tag (decompressed k) = 0
  · simp only [z,↓reduceIte]
    exact ⟨_,rfl,emitted (h.tagged run) _ _⟩
  have nz : tag t ≠ 0 := by rw [run.result.same];exact z
  have args := run.present nz
  rw [x] at args
  obtain ⟨b,hb,canonical⟩ := invoke input len args
  have regs := installedRegs (h.copied run.done q nz) hb
  obtain ⟨u,hu,out⟩ := finished canonical input.low regs v
  refine ⟨u,?_,by simp only [z,↓reduceIte];exact out⟩
  simp only [z,↓reduceIte,show some (site 34) ≠ some (site 61) by decide,hb,Option.bind_some,hu]

theorem trace (input : DeployDiagnosticBody.Input slide a k) (len : k.length = 32)
    (v w : Volatile) : ∃ b, traced slide a v w = some b ∧ Exit slide a b (reason k) := by
  obtain ⟨entry,x⟩ := started input v.vectors v.width v.c v.z
  have run := decoded entry len
  exact followed input len x run ((original a v).next run.done.complete.preserved)
    ((DeployDalekAbi.decompressQ _).trans entry.q) w

def status (k : Bytes) (pass : Bool) :=
  let ab := answer (decompressed k)
  GuardDecision.status pass (k.all (· == 0)) ab.1 (GuardCanonical.run k) ab.2

theorem refusal (k : Bytes) :
    status k false = if k.all (· == 0) then imm 59 else reason k := by
  unfold status answer GuardDecision.status reason verdict smallCode
  by_cases z : tag (decompressed k) = 0
  · simp only [z,↓reduceIte,Bool.false_eq_true];rfl
  · simp only [z,↓reduceIte,Bool.false_eq_true,show (1 : UInt64) ≠ 0 by decide];rfl

theorem executed (input : DeployDiagnosticBody.Input slide a k) (len : k.length = 32)
    (pos : a.pc = pc slide (if k.all (· == 0) then 59 else 27)) (v w : Volatile) :
    ∃ b, body slide a v w = some b ∧ Exit slide a b (status k false) := by
  rw [refusal]
  cases z : k.all (· == 0) with
  | true =>
    rw [z] at pos
    refine ⟨_,?_,DeployDiagnosticBody.ended slide a (imm 59)⟩
    simp only [body,pos,↓reduceIte]
  | false =>
    rw [z] at pos
    have diff : pc slide 27 ≠ pc slide 59 := by unfold pc;omega
    simp only [body,pos,Bool.false_eq_true,↓reduceIte,diff]
    exact trace input len v w

#print axioms followed
#print axioms trace
#print axioms refusal
#print axioms executed
end Fastpq.Security.DeployDalekCaller
