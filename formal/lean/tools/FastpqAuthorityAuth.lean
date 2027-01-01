import FastpqAuthorityAuthRun

/-! Follow the ordinary single-key path, including the internal
authorizing-keys BL and RET. Stop at entry to the witness helper. -/
namespace Fastpq.Security.AuthorityNative.Auth
open GuardSave (CPU)
open WideStack (Stack)
open DeployConsumer (Image)
open DeployFlow.Digest (load)
set_option maxHeartbeats 1100000
set_option maxRecDepth 18000

structure Called (s : Nat) (a b : CPU) : Prop where
  sp : b.sp = a.sp
  pc : b.pc = s+0x109e310d8
  x0 : b.reg 0 = (a.mem (a.sp+280)).toUInt64
  x1 : b.reg 1 = load a.mem (a.sp+264)
  x2 : b.reg 2 = load a.mem (a.sp+272)
  x8 : b.reg 8 = (a.sp+160).toUInt64
  x23 : b.reg 23 = 2
  x24 : b.reg 24 = (a.sp+360).toUInt64
  lr : b.reg 30 = (s+0x105bc3d20).toUInt64
  regs : ∀ i, 19 ≤ i → i ≤ 29 → i ≠ 23 → i ≠ 24 → b.reg i = a.reg i
  outside : ∀ i, i < a.sp ∨ a.sp+416 ≤ i → b.mem i = a.mem i

private def before (a : CPU) := agreed (chosen (tested (returned (inspected (prepared (gated a))))))

private theorem unchanged (m : Stack) (p : Nat) :
    Quiet m (produced (packed (scratch m p) p) p) p :=
  fun i h => (producedOut _ _ i (by omega)).trans (packedOut m p i h)

private theorem effect (a : CPU) (s : Nat) (pos : (before a).pc = s+0x105bc3d10) :
    Called s a (sent (before a)) := by
  have inputs := (packedInputs a.mem a.sp).after
  have target : (before a).pc+12+0x426d3bc = s+0x109e310d8 := by omega
  have link : (before a).pc+16 = s+0x105bc3d20 := by omega
  refine ⟨rfl,target,congrArg UInt8.toUInt64 inputs.x0,inputs.x1,inputs.x2,rfl,rfl,rfl,
    congrArg Nat.toUInt64 link,?_,unchanged a.mem a.sp⟩
  intro i lo hi a23 a24
  simp only [sent,before,agreed,chosen,tested,returned,inspected,prepared,gated,GuardSave.set,
    show i ≠ 30 by omega,show i ≠ 12 by omega,show i ≠ 11 by omega,show i ≠ 10 by omega,
    show i ≠ 9 by omega,show i ≠ 8 by omega,show i ≠ 2 by omega,show i ≠ 1 by omega,
    show i ≠ 0 by omega,a23,a24,↓reduceIte]

private theorem path {a b c d e g h i j : CPU} {s : Nat}
    (g0 : block s 0x105bc3c24 gate a = some b) (g1 : block s 0x105bc3c3c pack b = some c)
    (g2 : block s 0x109adf648 tag c = some d) (g3 : block s 0x109adf654 single d = some e)
    (g4 : block s 0x105bc3c60 status e = some g) (g5 : block s 0x105bc3c6c choose g = some h)
    (g6 : block s 0x105bc3d08 confirm h = some i) (g7 : block s 0x105bc3d10 send i = some j) :
    run s a = some j := by
  simp only [run,g0,g1,g2,g3,g4,g5,g6,g7,Option.bind_eq_bind,Option.bind_some]

theorem invoked {disk : Stack} {s h : Nat} {a : CPU} (ok : check disk = true)
    (img : Image disk a.mem h s) (pc : a.pc = s+0x105bc3c24)
    (fits : a.sp+496 < 2^64)
    (away : a.sp+496 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp)
    (fp : a.reg 29 = (a.sp+480).toUInt64) (x22 : a.reg 22 = (a.sp+128).toUInt64)
    (tag : load a.mem (a.sp+256) = 2) : ∃ b, run s a = some b ∧ Called s a b := by
  obtain ⟨d0,d1,d2,d3,d4,d5,d6,d7⟩ := decoded
  have code {m : Stack} (keep : Quiet a.mem m a.sp) : Code m s :=
    fetched ok (PayloadNative.image img (fun i lo hi => keep i (by omega)))
  have frame : (a.reg 29).toNat = a.sp+480 := by rw [fp,GuardPowerBytes.repr (by omega)]
  have base : (a.reg 22).toNat = a.sp+128 := by rw [x22,GuardPowerBytes.repr (by omega)]
  let b := gated a
  let c := prepared b
  let d := inspected c
  let e := returned d
  let g := tested e
  let j := chosen g
  let i := agreed j
  have bpc : b.pc = s+0x105bc3c3c := by change a.pc+24 = _;omega
  have cpc : c.pc = s+0x109adf648 := by change b.pc+32+0x3f1b9ec = _;omega
  have dpc : d.pc = s+0x109adf654 := by change c.pc+12 = _;omega
  have epc : e.pc = s+0x105bc3c60 := by
    change (b.pc+36).toUInt64.toNat = _
    have := img.layout.fits
    rw [GuardPowerBytes.repr (by omega)]
    omega
  have gpc : g.pc = s+0x105bc3c6c := by change e.pc+12 = _;omega
  have jpc : j.pc = s+0x105bc3d08 := by change g.pc+156 = _;omega
  have ipc : i.pc = s+0x105bc3d10 := by change j.pc+8 = _;omega
  have first : Code b.mem s := code (scratchOut _ _)
  have inner : Code c.mem s := code (packedOut _ _)
  have last : Code e.mem s := code (unchanged _ _)
  have ptr : (c.reg 0).toNat = c.sp := GuardPowerBytes.repr (show a.sp < 2^64 by omega)
  have dest : (d.reg 8).toNat = d.sp+360 := GuardPowerBytes.repr (show a.sp+360 < 2^64 by omega)
  refine ⟨sent i,?_,effect a s ipc⟩
  apply path (b:=b) (c:=c) (d:=d) (e:=e) (g:=g) (h:=j) (i:=i)
  · rw [issued (ws:=gate) pc (fetched ok img).initial d0,gate_eq frame base tag]
  · rw [issued (ws:=pack) bpc first.setup d1,pack_eq (a:=b) frame rfl]
  · rw [issued (ws:=Auth.tag) cpc inner.inspect d2,tag_eq ptr (packedTag _ _)]
  · rw [issued (ws:=single) dpc inner.produce d3,single_eq (a:=d) ptr dest]
  · rw [issued (ws:=status) epc last.result d4,status_eq (a:=e) frame (producedTag _ _)]
  · rw [issued (ws:=choose) gpc last.select d5,choose_eq (a:=g) frame rfl]
  · rw [issued (ws:=confirm) jpc last.kind d6,confirm_eq (a:=j) rfl]
  · rw [issued (ws:=send) ipc last.call d7,send_eq]

#print axioms invoked
end Fastpq.Security.AuthorityNative.Auth
