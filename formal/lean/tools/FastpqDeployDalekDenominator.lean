import FastpqDeployDalekProduct
import FastpqDeployGuardWords
import FastpqGuardControl
import FastpqGuardSave
import FastpqGuardConstants
import FastpqKeyStoreOps

/-! Dalek step_1 from the stored square through the calls at 131 and
142, followed by the stores and return after sqrt_ratio_i completes.
Word and vector operations use little-endian lanes. Address equalities
are on natural byte offsets. The caller supplies address space, stack
separation, mapped literals and the returned ratio object. -/
namespace Fastpq.Security.DeployDalekDenominator
open DeployWords (step1 step1Entry dalekCurve dalekCurveEntry dalekIdentity dalekIdentityEntry oneEntry)
open DeployDalekWords (timesEntry sqrtRatioEntry)
open StrictField (Limbs B Loose)
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open InvCode (imm)
open KeyStoreOps (vec pair)
set_option maxRecDepth 22000
set_option maxHeartbeats 500000

def curve := GuardConstants.read dalekCurve

theorem literals : StrictField.value curve = SignatureInput.d ∧ StrictField.Tight curve ∧
    DeployWords.one = writeLE 16 1 ∧ dalekIdentity = writeLE 32 1 := by
  refine ⟨rfl,?_,rfl,rfl⟩
  unfold StrictField.Tight StrictField.Bound curve
  decide +kernel

def inc (p : Limbs) : Limbs := ⟨p.a+1,p.b,p.c,p.d,p.e⟩
def denominator (sq : Limbs) := inc (DeployDalekProduct.mul sq curve)

/-- ADD.2D affects the low two lanes independently. Q2 and X8
supply the high three limbs unchanged in the stores at 137–138. -/
def add2d (p : Limbs) (q : Bytes) : Limbs :=
  ⟨(p.a + little (q.take 8))%2^64,(p.b + little ((q.drop 8).take 8))%2^64,p.c,p.d,p.e⟩

theorem lanes (sq : Limbs) :
    add2d (DeployDalekProduct.mul sq curve) DeployWords.one = denominator sq := by
  let p := DeployDalekProduct.mul sq curve
  have h : DeployDalekProduct.Bounded p := DeployDalekProduct.bounded _ _
  have a : p.a+1 < 2^64 := by unfold DeployDalekProduct.Bounded B at h;omega
  have b : p.b < 2^64 := by unfold DeployDalekProduct.Bounded B at h;omega
  change Limbs.mk ((p.a+1)%2^64) ((p.b+0)%2^64) p.c p.d p.e = inc p
  rw [Nat.mod_eq_of_lt a,Nat.add_zero p.b,Nat.mod_eq_of_lt b]
  rfl

def add := imm 0x91000000
def sub := imm 0xd1000000
def pc (slide index : Nat) := slide+step1Entry+4*index

def callWords : List Nat :=
  [0xd009aae1,add 1 1 3832,add 8 31 128,add 0 31 0,0x97ffda2a,
   InvCode.ldr 8 160,0xf009aa49,imm 0x3dc00000 0 9 91,
   pair 0xad400000 1 2 31 8,InvCode.reg 0x4ee08400 0 1 0,
   pair 0xad000000 0 2 31 5,InvCode.str 8 112,sub 8 29 112,add 0 31 40,add 1 31 80,0x97ffcd08]

def storeWords : List Nat :=
  [vec 0x3cc00000 0 25 8,vec 0x3cc00000 1 25 24,pair 0xad000000 0 1 19 0,
   0xd009aae8,add 8 8 3792,pair 0xad400000 0 1 8 0,vec 0x3c800000 0 19 88,
   vec 0x38400000 8 29 (512-112),imm 0x39000000 8 19 80,vec 0xf8400000 8 29 (512-72),
   InvCode.stp 8 20 19 32,InvCode.stp 21 22 19 48,InvCode.stp 23 24 19 64,
   imm 0xf9000000 31 19 15,vec 0x3c800000 1 19 104]

theorem sites : (step1.drop 127).take 16 = callWords ∧ (step1.drop 143).take 15 = storeWords ∧
    GuardControl.validLiteral step1Entry step1 127 1 dalekCurveEntry = true ∧
    GuardControl.validLiteral step1Entry step1 133 16 oneEntry = true ∧
    GuardControl.validLiteral step1Entry step1 146 1 dalekIdentityEntry = true :=
  ⟨rfl,rfl,rfl,rfl,rfl⟩

def literal (slide i k : Nat) := GuardControl.address slide step1Entry step1 i k
def target (slide i : Nat) := GuardControl.target (pc slide i) step1[i]!

theorem pages (slide : Nat) (h : slide%4096 = 0) :
    literal slide 127 1 = slide+dalekCurveEntry ∧
    literal slide 133 16 = slide+oneEntry ∧
    literal slide 146 1 = slide+dalekIdentityEntry := by
  have shift (i k : Nat) : literal slide i k = slide+literal 0 i k := by
    simp only [literal,GuardControl.address]
    omega
  rw [shift,shift 133,shift 146]
  exact ⟨rfl,rfl,rfl⟩

theorem branches (slide : Nat) :
    target slide 131 = slide+timesEntry ∧ target slide 142 = slide+sqrtRatioEntry := by
  have shift (i : Nat) : target slide i = slide+target 0 i := by
    rw [target,pc,Nat.add_assoc,GuardControl.shifted _ _ _ (by unfold step1Entry;omega)]
    simp only [target,pc,Nat.zero_add]
  rw [shift,shift 142]
  exact ⟨rfl,rfl⟩

structure Call where
  x0 : Nat
  x1 : Nat
  x8 : Nat
  lr : Nat
  entry : Nat
  deriving DecidableEq, Repr

def off (i : Nat) := step1[i]!/1024%4096
def timesCall (sp slide : Nat) : Call :=
  ⟨sp+off 130,literal slide 127 1,sp+off 129,pc slide 132,target slide 131⟩
def ratioCall (sp slide : Nat) : Call :=
  ⟨sp+off 140,sp+off 141,sp+288-off 139,pc slide 143,target slide 142⟩

theorem issued (sp slide : Nat) (h : slide%4096 = 0) :
    timesCall sp slide = ⟨sp,slide+dalekCurveEntry,sp+128,pc slide 132,slide+timesEntry⟩ ∧
    ratioCall sp slide = ⟨sp+40,sp+80,sp+176,pc slide 143,slide+sqrtRatioEntry⟩ := by
  rw [timesCall,ratioCall,(pages _ h).1,(branches slide).1,(branches slide).2]
  have sub112 : sp+288-off 139 = sp+176 := by change sp+288-112 = _;omega
  rw [sub112]
  exact ⟨rfl,rfl⟩

/-- Slots relative to step_1's SP. A distinct product buffer at
128..167 is read before forming the ratio input at 80..119. -/
def buffers (ws : List Nat) (slide : Nat) (sq : Limbs) (coeff low : Bytes) :
    Option (Limbs × Limbs) :=
  if (ws.drop 127).take 16 = callWords ∧
      timesCall 0 slide = ⟨0,slide+dalekCurveEntry,128,pc slide 132,slide+timesEntry⟩ ∧
      ratioCall 0 slide = ⟨40,80,176,pc slide 143,slide+sqrtRatioEntry⟩ ∧
      literal slide 133 16 = slide+oneEntry ∧ coeff.length = 40 ∧ low.length = 16 then
    (DeployDalekProduct.run sq (GuardConstants.read coeff)).map fun p => (p,add2d p low)
  else none

def execute (slide : Nat) (sq : Limbs) := (buffers step1 slide sq dalekCurve DeployWords.one).map Prod.snd
def run := execute 0

private theorem selected {c : Prop} [Decidable c] (hc : c) {α : Type} {x y : α} :
    (if c then x else y) = x := by simp [hc]

theorem prepared (slide : Nat) (h : slide%4096 = 0) (sq : Limbs) :
    buffers step1 slide sq dalekCurve DeployWords.one =
      some (DeployDalekProduct.mul sq curve,denominator sq) := by
  rw [buffers,selected ⟨sites.1,(issued 0 slide h).1,(issued 0 slide h).2,(pages slide h).2.1,rfl,rfl⟩,
    DeployDalekProduct.executed,Option.map_some]
  exact congrArg (fun u => some (DeployDalekProduct.mul sq curve,u)) (lanes sq)

theorem executed (sq : Limbs) : run sq = some (denominator sq) := by
  rw [run,execute,prepared 0 rfl]
  rfl

theorem bound (sq : Limbs) : StrictField.Bound (2*B-1) (denominator sq) := by
  have h := DeployDalekProduct.bounded sq curve
  simp only [DeployDalekProduct.Bounded,denominator,inc,StrictField.Bound,B] at *
  omega

theorem loose (sq : Limbs) : Loose (denominator sq) := by
  have h := bound sq
  simp only [Loose,StrictField.Bound,B] at *
  omega

theorem projected {sq : Limbs} (h : Loose sq) :
    StrictField.value (denominator sq) =
      (SignatureInput.mul (StrictField.value sq) SignatureInput.d + 1)%SignatureInput.prime := by
  have d := (DeployDalekProduct.projected h (StrictField.relax literals.2.1)).2
  rw [literals.1] at d
  have eq (x : Limbs) : StrictField.eval (inc x) = StrictField.eval x + 1 := by
    simp only [inc,StrictField.eval]
    omega
  rw [denominator,← d,StrictField.value,eq,StrictField.value,Nat.mod_add_mod]

/- At 143 the sqrt helper has returned. X25 is the indirect result
address SP+176. The leading byte belongs to the Choice and the field
starts eight bytes later. X19 is the caller's output buffer and
X20..X24 still contain the five Y limbs. Model each STP as two
consecutive writes. X8's low byte and last limb are read after the
earlier stores, on the same stack. -/
def bytes (y : Limbs) :=
  writeLE 8 y.a ++ writeLE 8 y.b ++ writeLE 8 y.c ++ writeLE 8 y.d ++ writeLE 8 y.e

def stores (m : Stack) (sp dst : Nat) (y : Limbs) : Stack :=
  let a := get m (sp+184) 16
  let b := get m (sp+200) 16
  let m := put (put m dst a) (dst+16) b
  let m := put m (dst+88) (dalekIdentity.take 16)
  let m := put m (dst+80) [m (sp+176)]
  let m := put (put m (dst+32) (get m (sp+216) 8)) (dst+40) (writeLE 8 y.a)
  let m := put (put m (dst+48) (writeLE 8 y.b)) (dst+56) (writeLE 8 y.c)
  let m := put (put m (dst+64) (writeLE 8 y.d)) (dst+72) (writeLE 8 y.e)
  let m := put m (dst+120) (writeLE 8 0)
  put m (dst+104) (dalekIdentity.drop 16)

def writeResult (slide : Nat) (m : Stack) (sp dst : Nat) (y : Limbs) : Option Stack :=
  if (step1.drop 143).take 15 = storeWords ∧ literal slide 146 1 = slide+dalekIdentityEntry
  then some (stores m sp dst y) else none

theorem emitted (slide : Nat) (pagesAt : slide%4096 = 0) (m : Stack) (sp dst : Nat) (y : Limbs) :
    writeResult slide m sp dst y = some (stores m sp dst y) := by
  rw [writeResult,selected ⟨sites.2.1,(pages slide pagesAt).2.2⟩]

private theorem splitRead (m : Stack) (p n k : Nat) :
    get m p (n+k) = get m p n ++ get m (p+n) k := by
  unfold WideStack.get
  rw [List.range_add,List.map_append,List.map_map]
  simp only [Function.comp_def,Nat.add_assoc]

private theorem readParts (m : Stack) (p : Nat) :
    get m p 40 = get m p 16 ++ get m (p+16) 16 ++ get m (p+32) 8 ∧
    get m p 40 = get m p 8 ++ get m (p+8) 8 ++ get m (p+16) 8 ++
      get m (p+24) 8 ++ get m (p+32) 8 := by
  constructor
  · rw [show 40 = 32+8 by decide,splitRead,show 32 = 16+16 by decide,splitRead]
  · rw [show 40 = 32+8 by decide,splitRead,show 32 = 24+8 by decide,splitRead,
      show 24 = 16+8 by decide,splitRead,show 16 = 8+8 by decide,splitRead]

theorem untouched (m : Stack) (sp dst : Nat) (y : Limbs) (i : Nat)
    (outside : i < dst ∨ (dst+81 ≤ i ∧ i < dst+88) ∨ dst+128 ≤ i) :
    stores m sp dst y i = m i := by
  have a : (dalekIdentity.take 16).length = 16 := rfl
  have b : (dalekIdentity.drop 16).length = 16 := rfl
  simp (disch := simp only [a,b,KeyStoreOps.width,CompactFields.width,List.length_cons,
    List.length_nil];omega) only [stores,WideStack.outside]

theorem fields (m : Stack) (sp dst : Nat) (y : Limbs)
    (sep : dst+128 ≤ sp ∨ sp+304 ≤ dst) :
    let t := stores m sp dst y
    get t dst 40 = get m (sp+184) 40 ∧ get t (dst+40) 40 = bytes y ∧
    t (dst+80) = m (sp+176) ∧ get t (dst+88) 40 = writeLE 40 1 := by
  have a : (dalekIdentity.take 16).length = 16 := rfl
  have b : (dalekIdentity.drop 16).length = 16 := rfl
  have hit (s : Stack) (p : Nat) (v : UInt8) : put s p [v] p = v := by
    simp only [WideStack.put,Nat.le_refl,↓reduceIte,Nat.sub_self]
    rfl
  dsimp only
  rw [(readParts _ dst).1,(readParts _ (sp+184)).1,(readParts _ (dst+40)).2,
    (readParts _ (dst+88)).1]
  simp (disch := simp only [a,b,KeyStoreOps.width,CompactFields.width,List.length_cons,
    List.length_nil];omega) only [stores,Nat.add_assoc,Nat.reduceAdd,AffineFrame.apart,
      WideStack.outside,hit]
  simp (disch := simp only [a,b,KeyStoreOps.width,CompactFields.width]) only [AffineFrame.read]
  repeat' first | constructor | rfl

def save (m : Stack) (sp : Nat) (r : Bank) : Stack :=
  let m := ReturnSave.store m (sp+224) (r 26,r 25)
  let m := ReturnSave.store m (sp+240) (r 24,r 23)
  let m := ReturnSave.store m (sp+256) (r 22,r 21)
  let m := ReturnSave.store m (sp+272) (r 20,r 19)
  ReturnSave.store m (sp+288) (r 29,r 30)

def reload (last r : Bank) : Bank :=
  let reg := set (set last 29 (r 29)) 30 (r 30)
  let reg := set (set reg 20 (r 20)) 19 (r 19)
  let reg := set (set reg 22 (r 22)) 21 (r 21)
  let reg := set (set reg 24 (r 24)) 23 (r 23)
  set (set reg 26 (r 26)) 25 (r 25)

def closing : List GuardSave.Op :=
  [.ldp 29 30 288,.ldp 20 19 272,.ldp 22 21 256,.ldp 24 23 240,.ldp 26 25 224,
   .addSP 31 304,.ret 30]

theorem frameSites :
    (step1.take 8).mapM GuardSave.decode = some [.subSP 304,.stp 26 25 224,
     .stp 24 23 240,.stp 22 21 256,.stp 20 19 272,.stp 29 30 288,.addSP 29 288,.mov 19 8] ∧
    step1[8]? = some (sub 25 29 112) ∧
    (step1.drop 158).mapM GuardSave.decode = some closing := ⟨rfl,rfl,rfl⟩

theorem saved (m : Stack) (sp slide : Nat) (r : Bank) :
    GuardSave.run ⟨sp+304,pc slide 0,r,m⟩ (step1.take 8) =
      some ⟨sp,pc slide 8,set (set r 29 (sp+288).toUInt64) 19 (r 8),save m sp r⟩ := by
  rw [GuardSave.run,frameSites.1]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,GuardSave.step,
    Nat.add_sub_cancel,show (29 : Nat) ≠ 31 by decide,↓reduceIte]
  rfl

def Intact (m : Stack) (sp : Nat) (r : Bank) (s : Stack) :=
  ∀ i, sp+224 ≤ i → i < sp+304 → s i = save m sp r i

private theorem retained (m s : Stack) (sp p : Nat)
    (h : ∀ i, sp+224 ≤ i → i < sp+304 → s i = m i)
    (lo : sp+224 ≤ p) (hi : p+16 ≤ sp+304) :
    ReturnSave.load s p = ReturnSave.load m p := by
  have word (a : Nat) (a0 : p ≤ a) (a1 : a+8 ≤ p+16) : get s a 8 = get m a 8 := by
    apply List.map_congr_left
    intro j hj
    have b := List.mem_range.mp hj
    exact h _ (by omega) (by omega)
  simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,word]

theorem resumed (m : Stack) (sp slide : Nat) (r last : Bank) (s : Stack)
    (h : Intact m sp r s) :
    GuardSave.run ⟨sp,pc slide 158,last,s⟩ (step1.drop 158) =
      some ⟨sp+304,(r 30).toNat,reload last r,s⟩ := by
  rw [GuardSave.run,frameSites.2.2]
  unfold Intact at h
  simp (disch := omega) only [Option.map_some,closing,List.foldl_cons,List.foldl_nil,
    GuardSave.step,↓reduceIte,retained _ _ _ _ h,save,ReturnSave.stored,ReturnSave.disjoint]
  rfl

theorem restored (last r : Bank) (i : Nat) (low : 19 ≤ i) (high : i ≤ 30) :
    reload last r i = if i = 27 ∨ i = 28 then last i else r i := by
  have h : i = 19 ∨ i = 20 ∨ i = 21 ∨ i = 22 ∨ i = 23 ∨ i = 24 ∨ i = 25 ∨ i = 26 ∨
      i = 27 ∨ i = 28 ∨ i = 29 ∨ i = 30 := by omega
  rcases h with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl <;> rfl

theorem retainedAfterStore (m : Stack) (sp : Nat) (r : Bank) (s : Stack)
    (h : Intact m sp r s) (dst : Nat) (y : Limbs) (sep : dst+128 ≤ sp ∨ sp+304 ≤ dst) :
    Intact m sp r (stores s sp dst y) :=
  fun i lo hi => (untouched _ _ _ _ _ (by omega)).trans (h i lo hi)

def coordinate (r : Bank) : Limbs :=
  ⟨(r 20).toNat,(r 21).toNat,(r 22).toNat,(r 23).toNat,(r 24).toNat⟩

/-- Resume with the CPU returned by sqrt_ratio_i. The last value in
X8 is the word read at FP−72 and stored at result+32. Under the
separation bound this word is unchanged by the preceding stores. -/
def afterRatio (slide : Nat) (t : CPU) : Option CPU :=
  if t.pc = pc slide 143 ∧ (t.reg 25).toNat = t.sp+176 ∧
      (t.reg 29).toNat = t.sp+288 ∧ ((t.reg 19).toNat+128 ≤ t.sp ∨ t.sp+304 ≤ (t.reg 19).toNat)
  then (writeResult slide t.mem t.sp (t.reg 19).toNat (coordinate t.reg)).bind fun s =>
    GuardSave.run ⟨t.sp,pc slide 158,set t.reg 8 (ChallengeStack.word t.mem (t.sp+216)),s⟩
      (step1.drop 158)
  else none

theorem returned (m : Stack) (r : Bank) (slide : Nat) (t : CPU) (page : slide%4096 = 0)
    (pos : t.pc = pc slide 143) (arg : (t.reg 25).toNat = t.sp+176)
    (fp : (t.reg 29).toNat = t.sp+288) (h : Intact m t.sp r t.mem)
    (sep : (t.reg 19).toNat+128 ≤ t.sp ∨ t.sp+304 ≤ (t.reg 19).toNat) :
    afterRatio slide t = some ⟨t.sp+304,(r 30).toNat,
      reload (set t.reg 8 (ChallengeStack.word t.mem (t.sp+216))) r,
      stores t.mem t.sp (t.reg 19).toNat (coordinate t.reg)⟩ := by
  rw [afterRatio,selected ⟨pos,arg,fp,sep⟩,emitted slide page,Option.bind_some]
  exact resumed _ _ _ _ _ _ (retainedAfterStore m _ r _ h _ _ sep)

#print axioms selected
#print axioms returned
#print axioms literals
#print axioms lanes
#print axioms sites
#print axioms pages
#print axioms branches
#print axioms issued
#print axioms prepared
#print axioms executed
#print axioms bound
#print axioms loose
#print axioms projected
#print axioms emitted
#print axioms splitRead
#print axioms readParts
#print axioms untouched
#print axioms fields
#print axioms frameSites
#print axioms saved
#print axioms retained
#print axioms resumed
#print axioms restored
#print axioms retainedAfterStore
end Fastpq.Security.DeployDalekDenominator
