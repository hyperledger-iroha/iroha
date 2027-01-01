import FastpqCarriedEntryRun

/-! From a single-key transaction at binding entry, follow the seven
fetched basic blocks to the first parser call. The transaction bytes
are input data. This theorem stops before any parser response. -/
namespace Fastpq.Security.CarriedNative.Entry
open GuardSave (CPU)
open WideStack (Stack)
open DeployConsumer (Image)
open DeployFlow.Digest (load)
set_option maxHeartbeats 1100000
set_option maxRecDepth 18000

structure Called (s p : Nat) (a b : CPU) : Prop where
  sp : b.sp = p
  pc : b.pc = s+0x109e31230
  x0 : b.reg 0 = 0
  x1 : b.reg 1 = load a.mem ((a.reg 0).toNat+432)
  x2 : b.reg 2 = load a.mem ((a.reg 0).toNat+440)
  x8 : b.reg 8 = p.toUInt64
  x19 : b.reg 19 = 0
  x21 : b.reg 21 = b.reg 1
  x22 : b.reg 22 = b.reg 2
  x24 : b.reg 24 = a.reg 8
  x25 : b.reg 25 = 2
  x27 : b.reg 27 = a.reg 0
  lr : b.reg 30 = (s+0x109e23f60).toUInt64
  saved28 : load b.mem (p+208) = a.reg 28
  saved27 : load b.mem (p+216) = a.reg 27
  saved26 : load b.mem (p+224) = a.reg 26
  saved25 : load b.mem (p+232) = a.reg 25
  saved24 : load b.mem (p+240) = a.reg 24
  saved23 : load b.mem (p+248) = a.reg 23
  saved22 : load b.mem (p+256) = a.reg 22
  saved21 : load b.mem (p+264) = a.reg 21
  saved20 : load b.mem (p+272) = a.reg 20
  saved19 : load b.mem (p+280) = a.reg 19
  saved29 : load b.mem (p+288) = a.reg 29
  saved30 : load b.mem (p+296) = a.reg 30
  outside : ∀ i, i < p+208 ∨ p+304 ≤ i → b.mem i = a.mem i

private theorem path {a : CPU} {b c d e g h i : State} {s : Nat}
    (u : block s 0x109e23e50 prologue ⟨a,false⟩ = some b)
    (v : block s 0x109e23e8c classify b = some c)
    (w : block s 0x109e23ec4 matchTag c = some d)
    (x : block s 0x109e23ecc inputs d = some e)
    (y : block s 0x109e23ef0 bundle e = some g)
    (z : block s 0x109e23efc selectKey g = some h)
    (r : block s 0x109e23f4c call h = some i) : run s a = some i.cpu := by
  simp only [run,u,v,w,x,y,z,r,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

private def before (a : CPU) (p : Nat) :=
  selected (accepted (loaded (agreed (classified (pushed a p)))))

private theorem effect {s p : Nat} {a : CPU}
    (pc : (before a p).cpu.pc = s+0x109e23f4c) (fits : p+800 < 2^64)
    (sep : (a.reg 0).toNat+472 ≤ p ∨ p+800 ≤ (a.reg 0).toNat) :
    Called s p a (sent (before a p)).cpu := by
  have target : (before a p).cpu.pc+16+0xd2d4 = s+0x109e31230 := by omega
  have link : (before a p).cpu.pc+20 = s+0x109e23f60 := by omega
  have slot : ((sent (before a p)).cpu.reg 8).toNat = p :=
    GuardPowerBytes.repr (show p < 2^64 by omega)
  have row := saved a.mem p a.reg
  exact ⟨rfl,target,rfl,readWord sep 432 (by decide),readWord sep 440 (by decide),
    UInt64.toNat_inj.mp (slot.trans (GuardPowerBytes.repr (by omega)).symm),rfl,rfl,rfl,rfl,
    rfl,rfl,congrArg Nat.toUInt64 link,row.saved28,row.saved27,row.saved26,row.saved25,
    row.saved24,row.saved23,row.saved22,row.saved21,row.saved20,row.saved19,row.saved29,
    row.saved30,outside a.mem p a.reg⟩

theorem invoked {disk : Stack} {s h p : Nat} {a : CPU}
    (ok : check disk = true) (img : Image disk a.mem h s) (pc : a.pc = s+0x109e23e50)
    (stack : a.sp = p+304) (fits : p+800 < 2^64)
    (away : p+800 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ p)
    (txFits : (a.reg 0).toNat+472 ≤ 2^64)
    (txApart : (a.reg 0).toNat+472 ≤ p ∨ p+800 ≤ (a.reg 0).toNat)
    (single : Single a) : ∃ b, run s a = some b ∧ Called s p a b := by
  obtain ⟨d0,d1,d2,d3,d4,d5,d6⟩ := decoded
  let b := pushed a p
  let c := classified b
  let d := agreed c
  let e := loaded d
  let g := accepted e
  let j := selected g
  have bpc : b.cpu.pc = s+0x109e23e8c := by change a.pc+60 = _;omega
  have cpc : c.cpu.pc = s+0x109e23ec4 := by change b.cpu.pc+56 = _;omega
  have dpc : d.cpu.pc = s+0x109e23ecc := by change c.cpu.pc+8 = _;omega
  have epc : e.cpu.pc = s+0x109e23ef0 := by change d.cpu.pc+36 = _;omega
  have gpc : g.cpu.pc = s+0x109e23efc := by change e.cpu.pc+12 = _;omega
  have jpc : j.cpu.pc = s+0x109e23f4c := by change g.cpu.pc+80 = _;omega
  have retained : Image disk b.cpu.mem h s :=
    PayloadNative.image img (fun i lo hi => outside a.mem p a.reg i (by omega))
  have code := fetched ok retained
  have kind : Single b.cpu := single_after txApart single
  refine ⟨(sent j).cpu,?_,effect jpc fits txApart⟩
  apply path (b:=b) (c:=c) (d:=d) (e:=e) (g:=g) (h:=j) (i:=sent j)
  · rw [issued (v:=⟨a,false⟩) (ws:=prologue) pc (fetched ok img).start d0,opened stack txFits kind]
  · rw [issued (ws:=classify) bpc code.kind d1,classify_eq (v:=b) txFits kind]
  · rw [issued (ws:=matchTag) cpc code.tag d2,agree_eq (v:=c) rfl rfl]
  · rw [issued (ws:=inputs) dpc code.args d3,load_eq (v:=d) txFits kind.bundle rfl]
  · rw [issued (ws:=bundle) epc code.absent d4,missing_eq (v:=e) rfl]
  · rw [issued (ws:=selectKey) gpc code.key d5,mode_eq (v:=g) rfl]
  · rw [issued (ws:=call) jpc code.invoke d6,send_eq]

#print axioms invoked
end Fastpq.Security.CarriedNative.Entry
