import FastpqGuardDalekLink
import FastpqGuardDalekStore
import FastpqGuardStack

/-! The two diagnostic paths in the linked Dalek code, the byte
round-trip routine they share, and decompression's first stage.
The stack bound ends at the entries of Mul, sqrt_ratio_i, double
and ct_eq. The two comparison outputs in is_small_order can be
arbitrary register values. -/
namespace Fastpq.Security.GuardDalek
open GuardDalekText
open GuardDalekLink (Mapped literal)
open GuardControl (invokes address validLiteral)
open IteratorMapping (Process)
open ContextLink (words)
open ScalarLink (Valid)
open WideStack (Stack put)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

variable {m : Process} {slide : Nat}

def check (m : Process) (slide : Nat) : Bool :=
  (words m (slide+decompressEntry) 83 == some decompress) &&
  (words m (slide+smallOrderEntry) 159 == some smallOrder) &&
  (words m (slide+blackBoxEntry) 5 == some blackBox) &&
  (words m (slide+step1Entry) 165 == some step1) &&
  (literal m (slide+biasEntry) 16 == some (bias.map UInt8.toNat)) &&
  (literal m (slide+unitEntry) 32 == some (unit.map UInt8.toNat)) &&
  (literal m (slide+identityEntry) 32 == some (identity.map UInt8.toNat)) &&
  (literal m (slide+curveEntry) 40 == some (curve.map UInt8.toNat)) &&
  (GuardLink.literal m (slide+GuardText.oneEntry) 16 == some (GuardText.one.map UInt8.toNat))

theorem check_iff : check m slide = true ↔
    GuardDalekLink.Code m slide ∧ GuardDalekLink.Literals m slide ∧
    GuardLink.literal m (slide+GuardText.oneEntry) 16 = some (GuardText.one.map UInt8.toNat) := by
  simp only [check,Bool.and_eq_true,beq_iff_eq]
  constructor
  · rintro ⟨⟨⟨⟨⟨⟨⟨⟨a,b⟩,c⟩,d⟩,e⟩,f⟩,g⟩,h⟩,i⟩
    exact ⟨⟨a,b,c,d⟩,⟨e,f,g,h⟩,i⟩
  · rintro ⟨⟨a,b,c,d⟩,⟨e,f,g,h⟩,i⟩
    exact ⟨⟨⟨⟨⟨⟨⟨⟨a,b⟩,c⟩,d⟩,e⟩,f⟩,g⟩,h⟩,i⟩

theorem ready (h : Mapped m slide) (v : Valid slide) : check m slide = true :=
  check_iff.mpr ⟨GuardDalekLink.code h v,GuardDalekLink.literals h,(GuardLink.literals h.1).oneRead⟩

def times := 0x100f2b688
def sqrtRatio := 0x100f28bc0
def twice := 0x100f332d4
def ctEq := 0x100f2b198

def table : List (Nat × List Nat × List (Nat × Nat)) := [
  (decompressEntry,decompress,[(9,step1Entry),(14,blackBoxEntry),(62,times)]),
  (smallOrderEntry,smallOrder,[
    (23,twice),(38,times),(42,times),(46,times),
    (59,twice),(73,times),(77,times),(81,times),
    (94,twice),(99,times),(103,times),(107,times),(111,times),
    (130,times),(134,times),(137,ctEq),(142,times),(146,times),(149,ctEq),(151,blackBoxEntry)]),
  (blackBoxEntry,blackBox,[]),
  (step1Entry,step1,[(131,times),(142,sqrtRatio)])]

def references : List (Nat × List Nat × Nat × Nat × Nat) := [
  (decompressEntry,decompress,22,16,biasEntry),
  (smallOrderEntry,smallOrder,116,1,unitEntry),
  (step1Entry,step1,127,1,curveEntry),
  (step1Entry,step1,133,16,GuardText.oneEntry),
  (step1Entry,step1,146,1,identityEntry)]

def Linked : Prop :=
  GuardControl.decompress = decompressEntry ∧ GuardControl.smallOrder = smallOrderEntry ∧
  table.all (fun row => row.1 ≥ 2^28 && invokes row.1 row.2.1 == row.2.2) = true ∧
  table.map (fun row =>
    row.2.1.zipIdx.filterMap fun (w,i) => GuardControl.localJump i w) =
      [[(11,0x34000008,76),(75,0x14000000,77)],[],[],[]] ∧
  references.all (fun (pc,ws,i,k,a) => validLiteral pc ws i k a) = true ∧
  table.map (fun row => row.2.1.getLast?) = List.replicate 4 (some 0xd65f03c0)

theorem linked : Linked := by unfold Linked; decide +kernel

theorem entries (slide : Nat) :
    GuardControl.target (slide+GuardText.validateEntry+4*31) GuardText.validate[31]! =
      slide+decompressEntry ∧
    GuardControl.target (slide+GuardText.validateEntry+4*54) GuardText.validate[54]! =
      slide+smallOrderEntry := by
  simp only [Nat.add_assoc,GuardControl.shifted _ _ _ (by decide : GuardText.validateEntry+4*31 ≥ 2^28),
    GuardControl.shifted _ _ _ (by decide : GuardText.validateEntry+4*54 ≥ 2^28)]
  exact ⟨rfl,rfl⟩

theorem destinations (slide pc : Nat) (ws : List Nat) (sites : List (Nat × Nat))
    (found : (pc,ws,sites) ∈ table) :
    invokes (slide+pc) ws = sites.map (fun t => (t.1,slide+t.2)) := by
  have ok := List.all_eq_true.mp linked.2.2.1 _ found
  simp only [Bool.and_eq_true,decide_eq_true_eq,beq_iff_eq] at ok
  rw [← ok.2,invokes,invokes,List.map_map]
  apply List.map_congr_left
  intro i _
  simp only [Function.comp_apply,Nat.add_assoc]
  rw [GuardControl.shifted _ _ _ (by have := ok.1; omega)]

theorem relocated (v : Valid slide) (pc : Nat) (ws : List Nat) (i k a : Nat)
    (site : (pc,ws,i,k,a) ∈ references) : address slide pc ws i k = slide+a := by
  have h : validLiteral pc ws i k a = true :=
    List.all_eq_true.mp linked.2.2.2.2.1 (pc,ws,i,k,a) site
  have addr := beq_iff_eq.mp (Bool.and_eq_true _ _ |>.mp h).2
  rw [← addr]
  have aligned := v.1
  simp only [address]
  omega

/-- The only additional SP changes besides the immediate SUB and ADD
are the paired registers with pre-index −48 and post-index +48. -/
def change (w : Nat) : Int :=
  if w = 0xa9bd57f6 then 48 else if w = 0xa8c357f6 then -48 else GuardStack.change w

def allocations (ws : List Nat) :=
  ws.zipIdx.filterMap fun (w,i) => if change w = 0 then none else some (i,change w)

def localSize (pc : Nat) :=
  if pc = decompressEntry then 176 else if pc = smallOrderEntry then 736
  else if pc = step1Entry then 304 else if pc = blackBoxEntry then 16
  else GuardStack.localSize pc

def budget (pc : Nat) :=
  if pc = decompressEntry then 480 else if pc = smallOrderEntry then 752
  else if pc = step1Entry then 304 else if pc = blackBoxEntry then 16
  else GuardStack.budget pc

def graph := GuardControl.table ++ table
def safe (pc : Nat) (sites : List (Nat × Nat)) :=
  localSize pc % 16 == 0 && localSize pc ≤ budget pc &&
  sites.all fun site => localSize pc + budget site.2 ≤ budget pc

def Frames : Prop :=
  table.map (fun row => allocations row.2.1) =
    [[(0,176),(81,-176)],[(0,48),(4,688),(154,-688),(157,-48)],
     [(0,16),(3,-16)],[(0,304),(163,-304)]] ∧
  graph.all (fun row => safe row.1 row.2.2) = true ∧
  [times,sqrtRatio,twice,ctEq].all (fun pc => budget pc == 0) = true
  deriving Decidable

theorem frames : Frames := by decide +kernel

inductive Usage : Nat → Nat → Prop where
  | stop (pc : Nat) : Usage pc (localSize pc)
  | call {pc ws sites i dst n} (body : (pc,ws,sites) ∈ graph)
      (branch : (i,dst) ∈ invokes pc ws) (sub : Usage dst n) :
      Usage pc (localSize pc+n)

theorem bound {pc n : Nat} (trace : Usage pc n) :
    n % 16 = 0 ∧ n ≤ budget pc := by
  induction trace with
  | stop addr =>
    have other := GuardStack.bound (.stop addr)
    simp only [budget,localSize]
    repeat' first | exact other | split | decide
  | @call pc ws sites i dst n body branch _ ih =>
    have h := List.all_eq_true.mp frames.2.1 _ body
    simp only [safe,Bool.and_eq_true,beq_iff_eq,decide_eq_true_eq] at h
    have direct : graph.all (fun row => row.1 ≥ 2^28 && invokes row.1 row.2.1 == row.2.2) = true := by
      rw [graph,List.all_append,GuardControl.direct,linked.2.2.1];rfl
    have calls := List.all_eq_true.mp direct _ body
    have same : invokes pc ws = sites := beq_iff_eq.mp (Bool.and_eq_true _ _ |>.mp calls).2
    rw [same] at branch
    have cost : localSize pc + budget dst ≤ budget pc :=
      of_decide_eq_true (List.all_eq_true.mp h.2 (i,dst) branch)
    omega

theorem adapter {n sp : Nat} (depth : 2848 ≤ sp) (trace : Usage GuardText.validateEntry n) :
    272+n ≤ 2080 ∧ 768 ≤ sp-(272+n) ∧ (sp-(272+n))%16 = sp%16 := by
  obtain ⟨aligned,hi⟩ := bound trace
  change n ≤ 1808 at hi
  omega

/-- The first comparison's low word survives in W19 across two
products and the second comparison. AND feeds a black_box::<u8>
call. STRB then LDRB narrows W0 before TST and CSET. -/
def ReturnSites : Prop :=
  blackBox = [InvCode.imm 0xd1000000 31 31 16,InvCode.imm 0x39000000 0 31 15,
    InvCode.imm 0x39400000 0 31 15,InvCode.imm 0x91000000 31 31 16,0xd65f03c0] ∧
  smallOrder[138]? = some (InvCode.mov 19 0) ∧
  (smallOrder.drop 150).take 4 = [InvCode.reg 0x0a000000 0 0 19,0x940007ff,
    InvCode.mask 0x72000000 31 0 0 8,InvCode.cond 0x1a800400 0 31 31 0] ∧
  (decompress.drop 12).take 4 = [InvCode.imm 0x39400000 8 20 31,
    InvCode.reg 0x53007c00 0 8 7,0x940009ec,InvCode.mask 0x92400000 8 0 0 8]

theorem returnSites : ReturnSites := ⟨rfl,rfl,rfl,rfl⟩

def barrier (s : Stack) (sp : Nat) (w0 : UInt32) : UInt32 :=
  let frame := sp-16
  let mem := put s (frame+15) [w0.toUInt8]
  (mem (frame+15)).toUInt32

theorem barrier_eq (s : Stack) (sp : Nat) (w0 : UInt32) :
    barrier s sp w0 = w0.toUInt8.toUInt32 := by
  simp only [barrier,put,Nat.le_refl,↓reduceIte,Nat.sub_self]
  rfl

theorem sign (s : Stack) (sp : Nat) (last : UInt8) :
    barrier s sp (last.toUInt32 >>> 7) &&& (255 : UInt32) = (last.toUInt32 >>> 7) := by
  rw [barrier_eq,← UInt32.toNat_inj,UInt32.toNat_and,UInt8.toNat_toUInt32,UInt32.toNat_toUInt8,
    show (255:UInt32).toNat = 2^8 - 1 from rfl,Nat.and_two_pow_sub_one_eq_mod,
    UInt32.toNat_shiftRight,UInt8.toNat_toUInt32,Nat.shiftRight_eq_div_pow]
  have h := last.toNat_lt
  change last.toNat / 128 % 256 % 256 = last.toNat / 128
  omega

def small (s : Stack) (sp : Nat) (x y : UInt32) : UInt32 :=
  let w0 := barrier s sp (y &&& x)
  if w0 &&& 255 = 0 then 0 else 1

theorem small_eq (s : Stack) (sp : Nat) (x y : UInt32) :
    small s sp x y = if (x &&& y).toUInt8 = 0 then 0 else 1 := by
  rw [small,barrier_eq]
  have eq : ∀ b : UInt8, (b.toUInt32 &&& (255 : UInt32) = 0) ↔ b = 0 := by
    intro b
    rw [← UInt32.toNat_inj,← UInt8.toNat_inj,UInt32.toNat_and,UInt8.toNat_toUInt32,
      show (255:UInt32).toNat = 2^8 - 1 from rfl,Nat.and_two_pow_sub_one_eq_mod,Nat.mod_eq_of_lt b.toNat_lt]
    rfl
  simp only [UInt32.and_comm y x,eq]

/-- Track known addresses relative to SP from the end of is_small_order's
prologue to the final BL. Calls invalidate X0–X18. An unknown offset
represents data or a pointer to a different region. The two copies of
120 and 160 bytes keep X19, X20 and X21 live. -/
abbrev Inputs := Nat × Option Nat × Option Nat × Option Nat

structure Tracker where
  addr : Nat → Option Nat
  args : List Inputs

def putAddr (s : Tracker) (r : Nat) (value : Option Nat) : Tracker :=
  { s with addr := fun i => if i = r then value else s.addr i }

def track (s : Tracker) (inst : Nat × Nat) : Option Tracker := do
  let (w,index) := inst
  let opcode := w / 2^22
  let dst := w % 32
  if w / 2^26 = 37 then
    return ⟨fun i => if i < 19 then none else s.addr i,
      (index,s.addr 8,s.addr 0,s.addr 1) :: s.args⟩
  if opcode = 0x244 ∨ opcode = 0x344 then
    let delta := w / 1024 % 4096
    let base := s.addr (w/32%32)
    let addr := base.bind fun p =>
      if opcode = 0x244 then some (p+delta) else if delta ≤ p then some (p-delta) else none
    return putAddr s dst addr
  if opcode = 0x3e5 ∨ w = 0x900033a8 ∨ w = 0xaa0003f3 ∨ w = 0x0a130000 then
    return putAddr s dst none
  guard ((opcode = 0xf3 ∨ opcode = 0xf2) ∧ w/1024%4 = 0 ∨
    opcode = 0x3e4 ∨ opcode = 0x2b4 ∨ opcode = 0x2b5 ∨ opcode = 0xf6 ∨ opcode = 0xf7 ∨
    w = 0x6f00e400)
  return s

def arguments : Option (List Inputs) := do
  let initial : Tracker := ⟨fun i => if i = 31 then some 0 else if i = 29 then some 720 else none,[]⟩
  let out ← ((smallOrder.zipIdx.drop 5).take 147).foldlM track initial
  return out.args.reverse

def doubleCall (i : Nat) : Inputs := (i,some 448,some 320,none)
def product (i dst x y : Nat) : Inputs := (i,some dst,some x,some y)
def compareCall (i x y : Nat) : Inputs := (i,none,some x,some y)

def sites : List Inputs := [
  doubleCall 23,product 38 448 160 280,product 42 488 200 240,product 46 528 240 280,
  doubleCall 59,product 73 448 160 280,product 77 488 200 240,product 81 528 240 280,
  doubleCall 94,product 99 0 448 568,product 103 40 488 528,product 107 80 528 568,
  product 111 120 448 488,
  product 130 608 0 528,product 134 648 448 80,compareCall 137 608 648,
  product 142 320 40 528,product 146 160 488 80,compareCall 149 320 160,
  (151,none,none,none)]

theorem callInputs :
    smallOrder.take 5 = [0xa9bd57f6,InvCode.stp 20 19 31 16,InvCode.stp 29 30 31 32,
      InvCode.imm 0x91000000 29 31 32,InvCode.imm 0xd1000000 31 31 688] ∧
    688+32 = 720 ∧ arguments = some sites := by
  exact ⟨rfl,rfl,by decide +kernel⟩

open NoritoProof (Bytes)
open DecoderRefinement (little)

def load64 (off : Nat) :=
  if off%8 = 0 then InvCode.imm 0xf9400000 8 0 (off/8)
  else KeyStoreOps.vec 0xf8400000 8 0 off

def extract (reg skip : Nat) := InvCode.mask 0xd3400000 reg 8 skip (skip+51)

def InputsLinked : Prop :=
  (step1.drop 9).take 10 =
    [load64 0,InvCode.mask 0x92400000 20 8 0 51,load64 6,extract 21 3,load64 12,
     extract 22 6,load64 19,extract 23 1,load64 24,extract 24 12] ∧
  decompress[5]? = some (InvCode.mov 20 0) ∧
  (step1.drop 153).take 3 =
    [InvCode.stp 8 20 19 32,InvCode.stp 21 22 19 48,InvCode.stp 23 24 19 64] ∧
  identity = unit ∧ unit ++ DecoderRefinement.writeLE 8 0 = GuardText.unit ∧
  curve = GuardText.curve

theorem inputSites : InputsLinked := ⟨rfl,rfl,rfl,rfl,rfl,rfl⟩

/-- The unaligned LDRs and LDURs overlap. Each bit slice starts
at a multiple of 51, and the last stops one bit before byte 32. -/
def limb (key : Bytes) (off skip : Nat) :=
  little ((key.drop off).take 8) / 2^skip % 2^51

private theorem parts (key : Bytes) (off : Nat) (h : off ≤ key.length) :
    little (key.drop off) = little key / 256^off ∧
    little (key.take off) = little key % 256^off := by
  have w := List.length_take_of_le h
  have b := (CompactFields.write_little (key.take off)).2
  rw [w] at b
  have e := SignatureInput.little_append (key.take off) (key.drop off)
  rw [List.take_append_drop,w] at e
  have both := (Nat.div_mod_unique (Nat.pow_pos (by decide) : 0 < 256^off)).mpr ⟨e.symm,b⟩
  exact ⟨both.1.symm,both.2.symm⟩

theorem digit (key : Bytes) (len : key.length = 32) (off skip : Nat)
    (fits : off ≤ 24) (bits : skip ≤ 13) :
    limb key off skip = little key / 2^(8*off+skip) % 2^51 := by
  have bytes : 8 ≤ (key.drop off).length := by rw [List.length_drop,len];omega
  have width : 256^8 = 2^skip * 2^(64-skip) := by
    rw [← Nat.pow_add,Nat.add_sub_of_le (by omega)]
  rw [limb,(parts _ _ bytes).2,(parts key off (by omega)).1,width,
    Nat.mod_mul_right_div_self,Nat.mod_mod_of_dvd _ (Nat.pow_dvd_pow 2 (by omega)),
    Nat.div_div_eq_div_mul,Nat.pow_add,Nat.pow_mul]

def coordinate (key : Bytes) :=
  let b := 2^51
  limb key 0 0 + b*(limb key 6 3 + b*(limb key 12 6 + b*(limb key 19 1 + b*limb key 24 12)))

theorem unpacked (key : Bytes) (h : key.length = 32) :
    coordinate key = SignatureInput.yPart key := by
  rw [coordinate,digit key h 0 0 (by decide) (by decide),digit key h 6 3 (by decide) (by decide),
    digit key h 12 6 (by decide) (by decide),digit key h 19 1 (by decide) (by decide),
    digit key h 24 12 (by decide) (by decide),SignatureInput.yPart]
  omega

theorem signBit (s : Stack) (sp : Nat) (key : Bytes) (h : key.length = 32) :
    ∃ last, key.drop 31 = [last] ∧
      (barrier s sp (last.toUInt32 >>> 7) &&& (255 : UInt32)).toNat = SignatureInput.signBit key := by
  obtain ⟨last,tail,_⟩ := SignatureInput.last_byte key 31 h
  have v := (parts key 31 (by omega)).1
  rw [tail] at v
  simp only [little,Nat.mul_zero,Nat.add_zero] at v
  refine ⟨last,tail,?_⟩
  rw [sign,UInt32.toNat_shiftRight,UInt8.toNat_toUInt32,Nat.shiftRight_eq_div_pow,v,
    Nat.div_div_eq_div_mul]
  rfl

structure Checked (m : Process) (slide : Nat) : Prop where
  image : check m slide = true
  preserved : ∀ m' : Process, (∀ p c, m p = some c → IteratorMapping.writable c.perm = false →
    m' p = m p) → check m' slide = true
  imported : ∀ rest t, check (ImportLink.overlay rest m slide t) slide = true
  control : Linked
  entry : GuardControl.target (slide+GuardText.validateEntry+4*31) GuardText.validate[31]! =
      slide+decompressEntry ∧
    GuardControl.target (slide+GuardText.validateEntry+4*54) GuardText.validate[54]! =
      slide+smallOrderEntry
  calls : ∀ pc ws targets, (pc,ws,targets) ∈ table →
    invokes (slide+pc) ws = targets.map (fun t => (t.1,slide+t.2))
  literals : ∀ pc ws i k a, (pc,ws,i,k,a) ∈ references →
    address slide pc ws i k = slide+a
  stack : Frames
  active : ∀ pc n, Usage pc n → n % 16 = 0 ∧ n ≤ budget pc
  fits : ∀ n sp, 2848 ≤ sp → Usage GuardText.validateEntry n →
    272+n ≤ 2080 ∧ 768 ≤ sp-(272+n) ∧ (sp-(272+n))%16 = sp%16
  option : GuardDalekStore.Checked
  code : ReturnSites
  high : ∀ s sp (last : UInt8), barrier s sp (last.toUInt32 >>> 7) &&& (255 : UInt32) = (last.toUInt32 >>> 7)
  input : InputsLinked
  loaded : ∀ key, key.length = 32 → coordinate key = SignatureInput.yPart key
  top : ∀ s sp (key : Bytes), key.length = 32 → ∃ last, key.drop 31 = [last] ∧
    (barrier s sp (last.toUInt32 >>> 7) &&& (255 : UInt32)).toNat = SignatureInput.signBit key
  offsets : arguments = some sites
  tested : ∀ s sp x y, small s sp x y = if (x &&& y).toUInt8 = 0 then 0 else 1

theorem checked (h : Mapped m slide) (v : Valid slide) : Checked m slide :=
  ⟨ready h v,fun _ writes => ready (GuardDalekLink.preserved h writes) v,
    fun rest t => ready (GuardDalekLink.boundImports rest h t) v,linked,entries slide,
    destinations slide,relocated v,frames,fun _ _ => bound,fun _ _ => adapter,
    GuardDalekStore.checked,returnSites,sign,inputSites,unpacked,signBit,callInputs.2.2,small_eq⟩

end Fastpq.Security.GuardDalek
