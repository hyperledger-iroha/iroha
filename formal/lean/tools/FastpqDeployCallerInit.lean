import FastpqDeployCallerFetch

/-! Decode the initial MOVI, four zeroing STP Q pairs, four ADRP/LDR Q
pairs, two IV stores and the final STP XZR,XZR in verifier words 54–69.
The relative frame is arbitrary before the first instruction. -/
namespace Fastpq.Security.DeployCaller
open IteratorMapping (Process)
open WideStack (Stack get put sp)
open PlatformProcess (bytes allow)
open DeployMach (image fileSize)
open DeployReloc (entry body)
open DeployService (Resident)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
set_option maxRecDepth 30000
set_option maxHeartbeats 1100000

private structure InitPlan where
  z0 : Nat
  z1 : Nat
  z2 : Nat
  z3 : Nat
  q0 : Nat
  q1 : Nat
  first : Nat
  q2 : Nat
  q3 : Nat
  second : Nat
  count : Nat
  deriving DecidableEq

-- Offset-mode STP with an SP base and fixed register operands.
private def storeOffset (w fixed width : Nat) : Option Nat := do
  let imm := w/2^15%128
  guard (w < 2^32 ∧ w &&& 0xffc07fff = fixed ∧ imm < 64)
  let p := imm*width
  guard (96 ≤ p ∧ p+2*width ≤ 304)
  return p

-- Positive ADRP X8 and a 16-byte scaled LDR Qd,[X8,#imm].
private def displacement (adr ldr dest : Nat) : Option Nat := do
  guard (adr < 2^32 ∧ adr &&& 0x9f00001f = 0x90000008 ∧ adr/2^23%2 = 0)
  guard (ldr < 2^32 ∧ ldr &&& 0xffc003ff = 0x3dc00100+dest)
  return (adr/2^29%4 + 4*(adr/32%2^19))*4096 + (ldr/1024%4096)*16

private def decodeInit (ws : List Nat) : Option InitPlan := do
  let [0x6f00e400,a,b,c,d,p,q,r,u,e,v,w,x,y,f,g] := ws | none
  return ⟨← storeOffset a 0xad0003e0 16,← storeOffset b 0xad0003e0 16,
    ← storeOffset c 0xad0003e0 16,← storeOffset d 0xad0003e0 16,
    ← displacement p q 0,← displacement r u 1,← storeOffset e 0xad0007e0 16,
    ← displacement v w 0,← displacement x y 1,← storeOffset f 0xad0007e0 16,
    ← storeOffset g 0xa9007fff 8⟩

private def vector (s : Nat) (m : Process) (i off : Nat) : Option Bytes := do
  let p := (s+entry+4*i)/4096*4096+off
  guard (allow m false p 16)
  return get (bytes m) p 16

private def perform (s : Nat) (m : Process) (localStack : Stack) (plan : InitPlan) :
    Option Stack := do
  let z := List.replicate 16 (0 : UInt8)
  let t := put (put localStack plan.z0 (z ++ z)) plan.z1 (z ++ z)
  let t := put (put t plan.z2 (z ++ z)) plan.z3 (z ++ z)
  let a ← vector s m 59 plan.q0
  let b ← vector s m 61 plan.q1
  let t := put t plan.first (a ++ b)
  let c ← vector s m 64 plan.q2
  let d ← vector s m 66 plan.q3
  let t := put t plan.second (c ++ d)
  return put t plan.count (DecoderRefinement.writeLE 8 0 ++ DecoderRefinement.writeLE 8 0)

def «initialize» (s : Nat) (m : Process) (localStack : Stack) : Option Stack := do
  let ws ← ContextLink.words m (s+entry+4*54) 16
  let plan ← decodeInit ws
  perform s m localStack plan

/-- All paired stores are confined to this SP-relative context. -/
def initializeAt (s : Nat) (a : Caller) (m : Process) (localStack : Stack) : Option Stack := do
  guard (allow m true (sp a+96) 208)
  «initialize» s m localStack

variable {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}

private theorem initWords {pc : Nat} {xs : List Nat}
    (eq : ∀ i, (hi : i < xs.length) → IteratorMapping.fetch m (pc+4*i) = some xs[i])
    (n : Nat) (hn : n ≤ xs.length) :
    ContextLink.words m pc n = some (xs.take n) := by
  unfold ContextLink.words
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [List.range_succ,List.mapM_append,ih (by omega),List.take_succ_eq_append_getElem hn]
    simp only [List.mapM_cons,List.mapM_nil,eq n hn]
    rfl

private theorem initFetched (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d) :
    ContextLink.words m (s+entry+4*54) 16 = some ((body.drop 54).take 16) := by
  have good := (DeployHash.recovered img (DeployBind.accepted ok).1).1
  simp only [DeployVerify.check,Bool.and_eq_true] at good
  have code := (img.text.afterReturn h.same).region (.inl rfl) (p:=entry) (b:=DeployFile.encode body)
    (by rw [DeployFile.width,DeployReloc.sizes.1];decide) (eq_of_beq good.1.1.2)
  have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have page := img.layout.page
  apply initWords _ 16 (by rw [List.length_drop,DeployReloc.sizes.1];omega)
  intro i hi
  have cap : 54+i < body.length := by rw [List.length_drop] at hi;omega
  rw [List.getElem_drop,show s+entry+4*54+4*i = s+entry+4*(54+i) by omega]
  apply DeployService.fetched h
  have auth : image.text.initProt = 5 ∧ (s+entry+4*(54+i))%4 = 0 ∧
      s+image.text.vm ≤ s+entry+4*(54+i) ∧
      s+entry+4*(54+i)+4 ≤ s+image.text.vm+image.text.size ∧ s+entry+4*(54+i)+4 ≤ 2^64 := by
    rw [DeployReloc.sizes.1] at cap
    change 5 = 5 ∧ _ ∧ s+0x100000000 ≤ _ ∧ _ ≤ s+0x100000000+0x17980000 ∧ _
    unfold entry
    omega
  rw [DeployFile.fetch,DeployStrictExit.selected auth,
    DeployFile.slice code _ _ (by rw [DeployFile.width];omega),
    DeployFile.extraction body _ cap,DeployFile.decode _ (DeployReloc.widths.1 _ (List.getElem_mem cap))]

private def actual : InitPlan :=
  ⟨256,224,192,160,0x13442be0,0x133daea0,96,0x133daeb0,0x133daec0,128,288⟩

private theorem initDecoded : decodeInit ((body.drop 54).take 16) = some actual := by decide +kernel

private theorem vector_eq (img : DeployConsumer.Image disk b height s)
    (h : Resident a s cache b m d) (i off p : Nat) (addr : (entry+4*i)/4096*4096+off = p)
    (lo : 0x100000000 ≤ p) (hi : p+16 ≤ 0x117980000) :
    vector s m i off = some (get (bytes m) (s+p) 16) := by
  have page := img.layout.page
  have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have same : (s+entry+4*i)/4096*4096+off = s+p := by omega
  have read : allow m false (s+p) 16 = true := by
    apply PlatformProcess.allowed (by omega)
    intro j hj
    have loc : DeployService.Inside s (s+p+j) := by
      change s+0x100000000 ≤ _ ∧ _ < s+0x118d08000
      omega
    have below : s+p+j < s+image.dataConst.vm := by change _ < s+0x117980000;omega
    refine ⟨_,h.image _ loc,?_⟩
    rw [DeployService.perm,DeployStrictExit.selected below]
    exact show IteratorMapping.readable 5 = true by decide
  simp only [vector,same,read,guard,↓reduceIte,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

private theorem chainInit {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

theorem init_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d)
    (localStack : Stack) : «initialize» s m localStack = some (ContextFrame.initial localStack) := by
  have now : DeployConsumer.Image disk (bytes m) height s :=
    ⟨img.accepted,img.layout,img.text.afterReturn h.same⟩
  have base := (DeployHash.recovered now (DeployBind.accepted ok).1).1
  have lit := (DeployVerify.readData now base).1
  unfold DeployVerify.present DeployVerify.literals at lit
  simp only [List.all_cons,List.all_nil,Bool.and_eq_true,beq_iff_eq] at lit
  have first : get (bytes m) (s+0x113695be0) 16 = DeployVerify.iv.take 16 := lit.2.1
  have rest : get (bytes m) (s+0x11362dea0) (DeployVerify.iv.drop 16).length =
      DeployVerify.iv.drop 16 := lit.1
  have v := vector_eq img h
  have l₀ := (v 59 actual.q0 0x113695be0 (by decide) (by decide) (by decide)).trans
    (congrArg some first)
  have l₁ := (v 61 actual.q1 0x11362dea0 (by decide) (by decide) (by decide)).trans
    (congrArg some (DeployFile.slice rest 0 16 (by decide)))
  have l₂ := v 64 actual.q2 0x11362deb0 (by decide) (by decide) (by decide)
  have l₃ := v 66 actual.q3 0x11362dec0 (by decide) (by decide) (by decide)
  rw [← show s+0x11362dea0+16 = s+0x11362deb0 by omega,DeployFile.slice rest 16 16 (by decide)] at l₂
  rw [← show s+0x11362dea0+32 = s+0x11362dec0 by omega,DeployFile.slice rest 32 16 (by decide)] at l₃
  unfold «initialize»
  refine chainInit (initFetched img ok h) ?_
  refine chainInit initDecoded ?_
  unfold perform
  refine chainInit l₀ ?_
  refine chainInit l₁ ?_
  refine chainInit l₂ ?_
  exact chainInit l₃ rfl

theorem init_at (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d)
    (room : PlatformBorrow.Regions a) (localStack : Stack) :
    initializeAt s a m localStack = some (ContextFrame.initial localStack) := by
  have fit := room.frame
  have grant : allow m true (sp a+96) 208 = true :=
    PlatformAccess.grant h.stored true (by omega) (fun _ _ => .inl (by omega))
  simp only [initializeAt,grant,guard,↓reduceIte,Option.bind_eq_bind,Option.bind_some,
    Option.pure_def,init_eq img ok h]

#print axioms init_eq
#print axioms init_at
end Fastpq.Security.DeployCaller
