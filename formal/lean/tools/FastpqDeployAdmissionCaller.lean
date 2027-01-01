import FastpqDeployAdmissionCode

/-! The six instructions ending at the direct call to the dispatcher.
The three descriptors or buffers have already been prepared by the
caller. The four ADDs, MOVZ and BL only set registers and PC. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU set)
open WideStack (Stack get)
open DeployFile (encode fetch instructions pos)
open DeployMach (image fileSize)
open DeployConsumer (Image)
open DeployStrictExit (selected)
set_option maxRecDepth 16000
set_option maxHeartbeats 130000

def callerEntry : Nat := 0x1019963c4
def callerWords : List Nat :=
  [0x910283e8,0x91072280,0x910143e1,0x9101c3e2,0x52800403,0x9591af4a]

def callerCheck (disk : Stack) :=
  check fileSize disk &&
    get disk (pos image.code callerEntry) (encode callerWords).length == encode callerWords

variable {disk m : Stack} {s sp : Nat} {a : CPU}

theorem callerBase (ok : callerCheck disk = true) : check fileSize disk = true :=
  (Bool.and_eq_true_iff.mp ok).1

theorem callerWord (h : Image disk m sp s) (ok : callerCheck disk = true)
    (i : Nat) (hi : i < callerWords.length) :
    fetch m s (s+callerEntry+4*i) = some callerWords[i] := by
  have bytes : get m (s+callerEntry) (encode callerWords).length = encode callerWords :=
    h.text.region (.inl rfl) (by rw [DeployFile.width]; decide) (eq_of_beq (Bool.and_eq_true_iff.mp ok).2)
  have bound : ∀ w ∈ callerWords, w < 2^32 := by decide
  have cap : i < 6 := hi
  have auth : image.text.initProt = 5 ∧ (s+callerEntry+4*i)%4 = 0 ∧
      s+image.text.vm ≤ s+callerEntry+4*i ∧
      s+callerEntry+4*i+4 ≤ s+image.text.vm+image.text.size ∧
      s+callerEntry+4*i+4 ≤ 2^64 := by
    have fit : s+0x118d08000 ≤ 2^64 := h.layout.fits
    have := h.layout.page
    change 5 = 5 ∧ _ ∧ s+0x100000000 ≤ _ ∧ _ ≤ s+0x100000000+0x17980000 ∧ _
    unfold callerEntry
    omega
  rw [fetch,selected auth,DeployFile.slice bytes _ _ (by rw [DeployFile.width];omega),
      DeployFile.extraction callerWords i hi,DeployFile.decode _ (bound _ (List.getElem_mem hi))]

/-- Decode unshifted ADD Xd,Xn|SP,#imm and MOVZ Wd,#imm. -/
def callerStep (a : CPU) (w : Nat) : Option CPU :=
  match DeployCaller.decode w with
  | some (.add d n imm) =>
    let base := if n = 31 then a.sp else (a.reg n).toNat
    some {a with pc := a.pc+4,reg := set a.reg d (base+imm).toUInt64}
  | _ => (DeployStrictExit.movz w).map fun (d,v) =>
    {a with pc := a.pc+4,reg := set a.reg d v.toUInt64}

def call (s : Nat) (a : CPU) : Option CPU :=
  (instructions a.mem s a.pc 5).bind fun ws =>
    (ws.foldlM callerStep a).bind (DeployConsumer.link s)

structure Called (s : Nat) (a b : CPU) : Prop where
  position : b.pc = pc s 0
  stack : b.sp = a.sp
  memory : b.mem = a.mem
  lr : b.reg 30 = (s+0x1019963dc).toUInt64
  x0 : b.reg 0 = ((a.reg 20).toNat+456).toUInt64
  x1 : b.reg 1 = (a.sp+80).toUInt64
  x2 : b.reg 2 = (a.sp+112).toUInt64
  x3 : b.reg 3 = 32
  x8 : b.reg 8 = (a.sp+160).toUInt64
  regs : ∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i

theorem called (h : Image disk a.mem sp s) (ok : callerCheck disk = true)
    (pos : a.pc = s+callerEntry) : ∃ b, call s a = some b ∧ Called s a b := by
  let r := set (set (set (set (set a.reg 8 (a.sp+160).toUInt64)
    0 ((a.reg 20).toNat+456).toUInt64) 1 (a.sp+80).toUInt64) 2 (a.sp+112).toUInt64) 3 32
  let b : CPU := ⟨a.sp,pc s 0,set r 30 (s+0x1019963dc).toUInt64,a.mem⟩
  let c : CPU := ⟨a.sp,s+callerEntry+20,r,a.mem⟩
  have setup : (callerWords.take 5).foldlM callerStep a = some c := by
    change some (CPU.mk a.sp (a.pc+20) r a.mem) = _
    rw [pos]
  have dest : GuardControl.target (s+callerEntry+20) 0x9591af4a = pc s 0 := by
    rw [Nat.add_assoc,GuardControl.shifted s _ _ (by decide)]
    rfl
  have bl : fetch c.mem s c.pc = some 0x9591af4a :=
    callerWord h ok 5 (by decide)
  refine ⟨b,?_,?_⟩
  · rw [call,pos,DeployFile.sequence (callerWord h ok) 5 (by decide),Option.bind_some,
      setup,Option.bind_some,DeployConsumer.link,bl,Option.bind_some,
      selected (show (0x9591af4a : Nat)/2^26 = 37 by decide),
      show c.pc = s+callerEntry+20 from rfl,dest]
    rfl
  refine ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,?_⟩
  intro i lo hi
  simp only [b,r,GuardSave.set,show i ≠ 0 by omega,show i ≠ 1 by omega,
    show i ≠ 2 by omega,show i ≠ 3 by omega,show i ≠ 8 by omega,
    show i ≠ 30 by omega,↓reduceIte]

#print axioms callerBase
#print axioms callerWord
#print axioms called
end Fastpq.Security.DeployAdmission
