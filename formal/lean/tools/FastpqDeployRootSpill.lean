import FastpqDeployRootSites

/-! Saving the first root across the second call in the deployed strict
routine. Word 164 swaps the first two limbs. The next pair keeps its
order and the last load puts limb five in X26. Recovery depends only
on these four saved words and the live X26, even if the original
result buffer has since been overwritten. -/
namespace Fastpq.Security.DeployRootSpill
open GuardSave (CPU Bank set)
open WideStack (Stack get)
open ReturnSave (store load)
open ChallengeStack (word)
open DeployWords (strict strictEntry)
open DecoderRefinement (writeLE)
open StrictField (Fp)
set_option maxRecDepth 16384
set_option maxHeartbeats 450000

def code : List Nat := (strict.drop 163).take 4
def ops : List GuardSave.Op :=
  [.ldp 9 8 344,.stp 8 9 56,.ldp 9 8 360,.stp 9 8 72]

/-- LDR Xt, [SP,#imm12*8], excluding the zero register. -/
def ldr (w : Nat) : Option (Nat × Nat) :=
  if w/2^22 = 0xf9400000/2^22 ∧ w/32%32 = 31 ∧ w%32 < 31 then
    some (w%32,8*(w/1024%4096))
  else none

theorem sites : code.mapM GuardSave.decode = some ops ∧ strict[167]?.bind ldr = some (26,376) :=
  ⟨rfl,rfl⟩

def scalar (s : CPU) : Option CPU :=
  (strict[167]?.bind ldr).map fun arg =>
    let p := (s.sp+arg.2).toUInt64.toNat
    {s with pc := s.pc+4,reg := set s.reg arg.1 (word s.mem p)}

def run (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+strictEntry+4*163 then (GuardSave.run s code).bind scalar else none

def image (m : Stack) (sp : Nat) : Stack :=
  store (store m (sp+56) (load m (sp+344)).swap) (sp+72) (load m (sp+360))

def regs (s : CPU) : Bank :=
  let a := load s.mem (s.sp+344)
  let b := load s.mem (s.sp+360)
  let r := set (set s.reg 9 a.1) 8 a.2
  set (set r 9 b.1) 8 b.2

def effect (s : CPU) : CPU :=
  ⟨s.sp,s.pc+20,set (regs s) 26 (word s.mem (s.sp+376)),image s.mem s.sp⟩

private theorem reversePair (r : Bank) (a : ReturnSave.Row) :
    (set (set r 9 a.1) 8 a.2 8,set (set r 9 a.1) 8 a.2 9) = a.swap := rfl

private theorem forwardPair (r : Bank) (a : ReturnSave.Row) :
    (set (set r 9 a.1) 8 a.2 9,set (set r 9 a.1) 8 a.2 8) = a := rfl

theorem paired (s : CPU) :
    GuardSave.run s code = some ⟨s.sp,s.pc+16,regs s,image s.mem s.sp⟩ := by
  rw [GuardSave.run,sites.1]
  simp (disch := omega) only [Option.map_some,ops,List.foldl_cons,List.foldl_nil,
    GuardSave.step,reversePair,forwardPair,ReturnSave.disjoint]
  rfl

theorem fifth (m : Stack) (sp : Nat) :
    word (image m sp) (sp+376) = word m (sp+376) := by
  simp (disch := omega) only [image,ChallengeStack.word,ReturnSave.elsewhere]

theorem executed (slide : Nat) (s : CPU)
    (pos : s.pc = slide+strictEntry+4*163) (room : s.sp+816 < 2^64) :
    run slide s = some (effect s) := by
  have fits : (s.sp+376).toUInt64.toNat = s.sp+376 := GuardPowerBytes.repr (by omega)
  simp only [run,pos,↓reduceIte,paired,Option.bind_some,scalar,sites.2,Option.map_some,fits,fifth,effect]

theorem outside (s : CPU) (i : Nat) (h : i < s.sp+56 ∨ s.sp+88 ≤ i) :
    (effect s).mem i = s.mem i := by
  simp (disch := simp only [CompactFields.width]; omega) only
    [effect,image,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem kept (s : CPU) (i : Nat) (ge : 19 ≤ i) (ne : i ≠ 26) :
    (effect s).reg i = s.reg i := by
  simp only [effect,regs,GuardSave.set,ne,show i ≠ 8 by omega,show i ≠ 9 by omega,↓reduceIte]

def limbs (a b : ReturnSave.Row) (e : UInt64) : NoritoProof.Bytes :=
  writeLE 8 a.1.toNat ++ writeLE 8 a.2.toNat ++ writeLE 8 b.1.toNat ++
    writeLE 8 b.2.toNat ++ writeLE 8 e.toNat

def payload (s : CPU) : NoritoProof.Bytes :=
  limbs (load s.mem (s.sp+56)).swap (load s.mem (s.sp+72)) (s.reg 26)

def recover (s : CPU) : Option Fp := GuardPre.parse (payload s)

private theorem wordBytes (s : Stack) (p : Nat) :
    writeLE 8 (word s p).toNat = get s p 8 := by
  have h := CompactFields.write_little (get s p 8)
  rw [KeyStoreOps.width] at h
  rw [ChallengeStack.word,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h.2,h.1]

private theorem join (s : Stack) (p n : Nat) :
    get s p n ++ get s (p+n) 8 = get s p (n+8) := by
  unfold WideStack.get
  rw [List.range_add,List.map_append,List.map_map]
  simp only [Function.comp_def,Nat.add_assoc]

theorem original (s : Stack) (p : Nat) :
    limbs (load s p) (load s (p+16)) (word s (p+32)) = get s p 40 := by
  simp only [limbs,ReturnSave.load,wordBytes]
  rw [join s p 8,join s p 16,join s p 24,join s p 32]

theorem bytes (s : CPU) : payload (effect s) = get s.mem (s.sp+344) 40 := by
  change limbs (load (image s.mem s.sp) (s.sp+56)).swap
    (load (image s.mem s.sp) (s.sp+72)) (word s.mem (s.sp+376)) = _
  simp (disch := omega) only [image,ReturnSave.disjoint,ReturnSave.stored,Prod.swap_swap]
  exact original s.mem (s.sp+344)

theorem spilled (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*163) (room : s.sp+816 < 2^64)
    (arg : GuardPre.read s.mem (s.sp+344) = some x) :
    ∃ t, run slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*168 ∧
      (∀ i, 19 ≤ i → i ≤ 29 → i ≠ 26 → t.reg i = s.reg i) ∧
      (∀ i, i < s.sp+56 ∨ s.sp+88 ≤ i → t.mem i = s.mem i) ∧ recover t = some x := by
  refine ⟨_,executed slide s pos room,rfl,?_,fun i h _ => kept s i h,outside s,?_⟩
  · change s.pc+20 = _
    rw [pos]
  · rw [recover,bytes]
    exact arg

theorem recovered (s t : CPU) (stk : t.sp = s.sp) (reg : t.reg 26 = s.reg 26)
    (mem : ∀ i, s.sp+56 ≤ i → i < s.sp+88 → t.mem i = s.mem i) :
    recover t = recover s := by
  have eq (p : Nat) (lo : s.sp+56 ≤ p) (hi : p+8 ≤ s.sp+88) :
      get t.mem p 8 = get s.mem p 8 := by
    apply List.map_congr_left
    intro i hi'
    have b := List.mem_range.mp hi'
    exact mem _ (by omega) (by omega)
  simp (disch := omega) only [recover,payload,stk,reg,ReturnSave.load,ChallengeStack.word,eq]

#print axioms sites
#print axioms reversePair
#print axioms forwardPair
#print axioms paired
#print axioms fifth
#print axioms executed
#print axioms outside
#print axioms kept
#print axioms wordBytes
#print axioms join
#print axioms original
#print axioms bytes
#print axioms spilled
#print axioms recovered
end Fastpq.Security.DeployRootSpill
