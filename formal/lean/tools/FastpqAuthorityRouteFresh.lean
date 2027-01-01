import FastpqAuthorityRoute
import FastpqAuthoritySlot

/-! A synthetic, satisfiable dispatcher entry. Place a signature, a
transaction descriptor, the checked-view fields and the dispatch tag
outside both images. The prepared option is absent even though the
single-key test succeeds. This does not model their Rust producers. -/
namespace Fastpq.Security.AuthorityNative.Route
open GuardSave (CPU set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployFlow.Normal
open DeployFlow.Digest (load)
open DeployMachFix (Resolver)
open DeployService (Locations Space)
open DeployNative (Frame OffImages OffLibrary)
open ImportLoader (platform dyld)
open DecoderRefinement (writeLE little)
set_option maxRecDepth 22000
set_option maxHeartbeats 1500000

variable {disk m : Stack} {s cache p : Nat} {sig : Bytes}

private theorem space (s cache : Nat) :
    ∃ p, Space p s cache ∧ p+8384 < 2^64 := by
  have pick : ∃ p, p%16 = 0 ∧ p+8384 < 2^64 ∧
      (s+0x118d08000 ≤ p ∨ p+8384 ≤ s) ∧
      (cache+0x1855e7000+0x9554 ≤ p ∨ p+8384 ≤ cache+0x18045f000) := by
    by_cases high : s+0x118d08000 ≤ 0x800000000
    · by_cases top : cache+0x1855e7000+0x9554 ≤ 0xc00000000
      · exact ⟨0xc00000000,by decide,by decide,.inl (by omega),.inl top⟩
      · exact ⟨0x800000000,by decide,by decide,.inl high,.inr (by omega)⟩
    · by_cases low : cache+0x1855e7000+0x9554 ≤ 0x400000000
      · exact ⟨0x400000000,by decide,by decide,.inr (by omega),.inl low⟩
      · exact ⟨0x200000000,by decide,by decide,.inr (by omega),.inr (by omega)⟩
  obtain ⟨p,al,room,e,l⟩ := pick
  exact ⟨p,⟨al,by omega,by change s+0x118d08000 ≤ p ∨ _;omega,
    by change cache+0x1855e7000+0x9554 ≤ p ∨ p+5792 ≤ cache+0x18045f000;omega⟩,room⟩

private theorem frame (gap : Space p s cache) (r : GuardSave.Bank) :
    Frame (p+5152-64-528) s cache
      (set (set r 1 (p+544).toUInt64) 2 (p+5512).toUInt64) := by
  have room := gap.room
  have align := gap.align
  have region (x n : Nat) (lo : p ≤ x) (hi : x+n ≤ p+5792) : OffImages s cache x n := by
    have exe := gap.exe
    have lib := gap.lib
    have le : dyld cache ≤ platform cache := by
      change cache+0x18045f000 ≤ cache+0x1855e7000
      omega
    unfold OffImages OffLibrary
    omega
  let v := set (set r 1 (p+544).toUInt64) 2 (p+5512).toUInt64
  have first : (v 1).toNat = p+544 := GuardPowerBytes.repr (by omega)
  have second : (v 2).toNat = p+5512 := GuardPowerBytes.repr (by omega)
  change Frame _ s cache v
  exact ⟨by omega,by omega,by omega,region _ _ (by omega) (by omega),by omega,
    by omega,by omega,region _ _ (by omega) (by omega),region _ _ (by omega) (by omega),
    by omega,by omega,by omega⟩

def fields (p : Nat) (m : Stack) (sig : Bytes) : Stack :=
  let t := put m (p+472) (writeLE 8 (p+544) ++ writeLE 8 64)
  let t := put t (p+544) sig
  let t := put t (p+640) (writeLE 8 2)
  let t := put t (p+664) [0]
  let t := put t (p+696) (writeLE 8 (p+16))
  let t := put t (p+704) (writeLE 8 0)
  put t (p+856) (writeLE 4 1000000000)

def arrange (p s : Nat) (m : Stack) (sig : Bytes) : CPU :=
  ⟨p+8384,s+Step.entry,(fun i => if i = 1 then (p+640).toUInt64 else
    if i = 2 then (p+720).toUInt64 else 0),fields p m sig⟩

private theorem outside (size : sig.length = 64) (i : Nat) (out : i < p ∨ p+860 ≤ i) :
    fields p m sig i = m i := by
  simp (disch := simp only [size,List.length_append,List.length_cons,List.length_nil,
    CompactFields.width] <;> omega) only [fields,WideStack.outside]

private structure Values (p : Nat) (a : CPU) (sig : Bytes) : Prop where
  check : (a.reg 1).toNat = p+640
  choice : (a.reg 2).toNat = p+720
  tx : (Step.tx a.mem (a.reg 1).toNat).toNat = p+16
  desc : get a.mem (p+472) 16 = writeLE 8 (p+544) ++ writeLE 8 64
  bytes : get a.mem (p+544) 64 = sig
  kind : Step.verify a
  null : load a.mem ((a.reg 1).toNat+64) = 0
  one : Step.single a.mem (a.reg 1).toNat = true

private theorem values (s : Nat) (m : Stack) (size : sig.length = 64)
    (room : p+8384 < 2^64) : Values p (arrange p s m sig) sig := by
  let a := arrange p s m sig
  have check : (a.reg 1).toNat = p+640 := GuardPowerBytes.repr (by omega)
  have choice : (a.reg 2).toNat = p+720 := GuardPowerBytes.repr (by omega)
  have parts :
      get a.mem (p+472) 16 = writeLE 8 (p+544) ++ writeLE 8 64 ∧
      get a.mem (p+544) 64 = sig ∧ get a.mem (p+640) 8 = writeLE 8 2 ∧
      get a.mem (p+696) 8 = writeLE 8 (p+16) ∧ get a.mem (p+704) 8 = writeLE 8 0 ∧
      get a.mem (p+856) 4 = writeLE 4 1000000000 := by
    simp only [a,arrange,fields]
    refine ⟨?_,?_,?_,?_,?_,?_⟩
    all_goals
      repeat' first
        | exact AffineFrame.read _ _ _ _ (by simp only [size,List.length_append,CompactFields.width])
        | rw [AffineFrame.apart _ _ _ _ _ (Or.inl (by omega))]
  obtain ⟨desc,bytes,id,raw,opt,tag⟩ := parts
  have zero : a.mem (p+664) = 0 := by
    simp only [a,arrange,fields]
    rw [WideStack.outside _ _ _ _ (.inl (by omega)),WideStack.outside _ _ _ _ (.inl (by omega)),
      WideStack.outside _ _ _ _ (.inl (by omega))]
    simp [WideStack.put]
  have tx : (Step.tx a.mem (a.reg 1).toNat).toNat = p+16 := by
    rw [check,Step.tx,load,show p+640+56 = p+696 by omega,raw,
      CompactFields.little_write _ _ (by omega),GuardPowerBytes.repr (by omega)]
  refine ⟨check,choice,tx,desc,bytes,?_,?_,?_⟩
  · change Step.verify a
    rw [Step.verify,Step.kind,Step.word,choice,show p+720+136 = p+856 by omega,tag]
    rfl
  · change load a.mem ((a.reg 1).toNat+64) = 0
    rw [check,load,show p+640+64 = p+704 by omega,opt]
    rfl
  · have len : get a.mem (p+472+8) 8 = writeLE 8 64 := by
      have D : get a.mem (p+472) (writeLE 8 (p+544) ++ writeLE 8 64).length =
          writeLE 8 (p+544) ++ writeLE 8 64 := by
        rw [List.length_append,CompactFields.width,CompactFields.width]
        exact desc
      rw [DeployFile.slice D _ _ (by rw [List.length_append,CompactFields.width,CompactFields.width]; decide)]
      rw [List.drop_append_of_le_length (by rw [CompactFields.width]; decide),
        show (writeLE 8 (p+544)).drop 8 = [] by rw [List.drop_eq_nil_of_le (by rw [CompactFields.width]; decide)]]
      rfl
    change Step.single a.mem (a.reg 1).toNat = true
    rw [Step.single,tx,Step.eligible,check,load,id,show p+640+24 = p+664 by omega,zero,load,
      show p+16+464 = p+472+8 by omega,len]
    rfl

private theorem prepared (ok : Binding.check disk = true) (loc : Locations s cache)
    (gap : Space p s cache) (room : p+8384 < 2^64)
    (ready : DeployAdmission.Ready disk m s cache)
    (slot : get m (s+0x117e8c4e8) 8 = writeLE 8 (DispatchMemcmpLink.entry cache))
    (size : sig.length = 64) :
    Input disk s cache (p+4592) (arrange p s m sig) (p+544).toUInt64 sig := by
  let a := arrange p s m sig
  have data : Values p a sig := values s m size room
  have stack : a.sp = p+8384 := rfl
  have exe : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := gap.exe
  have al := gap.align
  have code (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) :
      a.mem i = m i := outside (p:=p) size i (by omega)
  have check := DeployAdmission.base (DeployFlow.Normal.base
    (DeployFlow.Normal.Copy.base (DeployFlow.Normal.HashReturn.base (Binding.base ok)).2))
  have live := DeployBind.moved check loc.page loc.fit ready code
  have layout : DeployConsumer.Layout (p+5152-64-528-1216) s := by
    refine ⟨⟨loc.page,loc.fit,by omega,by omega,by omega,by omega⟩,by omega,?_⟩
    change s+0x118d08000 ≤ _ ∨ _ ≤ s+0x100000000
    omega
  have sg : (p+544).toUInt64.toNat = p+544 := GuardPowerBytes.repr (by omega)
  have c := data.check
  have tag := data.choice
  have tx := data.tx
  have stage : Step.Room s a := by
    constructor <;> try unfold Step.Clear
    all_goals omega
  change Input disk s cache (p+4592) a (p+544).toUInt64 sig
  refine ⟨⟨(DeployBind.accepted check).2.1,layout,live.1.text⟩,live,rfl,stack,stage,
    frame gap a.reg,by omega,by omega,by omega,by omega,by omega,
    by unfold Step.Clear;omega,by unfold Step.Clear;omega,?_,?_,?_⟩
  · rw [tx,sg]
    exact data.desc
  · rw [sg]
    exact data.bytes
  · exact (PayloadNative.read fun i lo hi => code i (by omega) (by omega)).trans slot

theorem fresh (ok : Binding.check disk = true) (loc : Locations s cache)
    (initial : Stack) (other : Resolver) (size : sig.length = 64) :
    ∃ (m : Stack) (f : Nat) (a : CPU) (sigp : UInt64),
      DeployVerify.load DeployMach.fileSize disk s initial
        (DeployService.resolver s cache (Slot.fallback disk s cache other)) = some m ∧
      (∀ i, f ≤ i → i < f+1056 → a.mem i = m i) ∧ Input disk s cache f a sigp sig ∧
      Step.verify a ∧ Step.direct a ∧ load a.mem ((a.reg 1).toNat+64) = 0 ∧
      Step.single a.mem (a.reg 1).toNat = true := by
  obtain ⟨p,gap,room⟩ := space s cache
  obtain ⟨m,loaded,slot⟩ := Slot.placed ok loc initial other
  have check := DeployAdmission.base (DeployFlow.Normal.base
    (DeployFlow.Normal.Copy.base (DeployFlow.Normal.HashReturn.base (Binding.base ok)).2))
  obtain ⟨t,go,ready⟩ := DeployService.loaded check loc initial (Slot.fallback disk s cache other)
  have same : t = m := Option.some.inj (go.symm.trans loaded)
  subst t
  have data := values s m size room
  exact ⟨m,p+4592,arrange p s m sig,(p+544).toUInt64,loaded,
    fun i lo _ => outside (p:=p) size i (by omega),prepared ok loc gap room ready slot size,
    data.kind,.inl data.null,data.null,data.one⟩

#print axioms fresh
end Fastpq.Security.AuthorityNative.Route
