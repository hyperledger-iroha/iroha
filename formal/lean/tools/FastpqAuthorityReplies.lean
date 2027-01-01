import FastpqAuthorityInitial
import FastpqAuthorityGate

/-! Contracts at ordinary admission's three upstream calls. The witness
reply describes a single Ed25519 slice. The parser may return arbitrary
status, output pointer, length and bytes. No correspondence between its
output and the witness is assumed. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open Prefix (Borrow)
set_option maxHeartbeats 1000000
set_option maxRecDepth 20000

structure Checked (disk : Stack) : Prop where
  prior : PayloadNative.Checked disk
  entry : Entry.check disk = true
  auth : Auth.check disk = true
  decode : Decode.check disk = true
  gate : Gate.check disk = true
  bind : Binding.check disk = true

structure Return (s f : Nat) (sigp tx : UInt64) (a b : CPU) : Prop where
  pc : b.pc = (a.reg 30).toNat
  sp : b.sp = a.sp
  regs : ∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i
  keep : Borrow s f sigp tx a.mem b.mem

structure Witness (s f : Nat) (sigp tx : UInt64) (a b : CPU) (wp : UInt64)
    (k : Bytes) : Prop extends Return s f sigp tx a b where
  tag : load b.mem (a.reg 8).toNat = 2
  ptr : load b.mem ((a.reg 8).toNat+8) = wp
  len : load b.mem ((a.reg 8).toNat+16) = 32
  alg : b.mem ((a.reg 8).toNat+24) = 0
  fit : wp.toNat+32 ≤ 2^64
  outside : wp.toNat+32 ≤ f ∨ f+1056 ≤ wp.toNat
  bytes : get b.mem wp.toNat 32 = k

structure Parser (s f : Nat) (sigp tx : UInt64) (a b : CPU)
    : Prop extends Return s f sigp tx a b where
  saved : ∀ i, f+496 ≤ i → i < f+560 → b.mem i = a.mem i
  witness : ∀ i, (a.reg 1).toNat ≤ i → i < (a.reg 1).toNat+32 → b.mem i = a.mem i

structure Parsed (s f : Nat) (sigp tx : UInt64) (a b : CPU) (k : Bytes) : Prop where
  keep : Borrow s f sigp tx a.mem b.mem
  pc : b.pc = s+0x109e31108
  sp : b.sp = f+464
  x19 : b.reg 19 = (f+720).toUInt64
  x20 : b.reg 20 = 0
  x22 : b.reg 22 = 32
  saved24 : load b.mem (f+496) = (f+920).toUInt64
  saved22 : load b.mem (f+512) = (f+688).toUInt64
  saved21 : load b.mem (f+520) = tx
  saved29 : load b.mem (f+544) = (f+1040).toUInt64
  saved30 : load b.mem (f+552) = (s+0x105bc3d20).toUInt64
  witness : get b.mem (b.reg 23).toNat 32 = k
  fit : (b.reg 23).toNat+32 ≤ 2^64

variable {disk : Stack} {s cache f : Nat} {sigp tx wp : UInt64} {a b c d e : CPU}
  {sig k : Bytes}

theorem Witness.input (x : Initial disk s cache f a sigp tx sig)
    (arg : Prefix.Called s f sigp tx a b) (r : Witness s f sigp tx b c wp k) :
    Bridge.Input s f c wp tx := by
  have lim := x.image.layout.fits
  have fit := x.fits
  have atSlot : (b.reg 8).toNat = f+816 := by rw [arg.x8,GuardPowerBytes.repr (by omega)]
  refine ⟨r.sp.trans arg.sp,?_,(r.regs 21 (by decide) (by decide)).trans arg.x21,
    (r.regs 22 (by decide) (by decide)).trans arg.x22,(r.regs 29 (by decide) (by decide)).trans arg.fp,
    ?_,?_,?_,?_⟩
  · rw [r.pc,arg.lr,GuardPowerBytes.repr (by omega)]
  · have v := r.tag
    rw [atSlot] at v
    exact v
  · have v := r.ptr
    rw [atSlot,show f+816+8 = f+824 by omega] at v
    exact v
  · have v := r.len
    rw [atSlot,show f+816+16 = f+832 by omega] at v
    exact v
  · have v := r.alg
    rw [atSlot,show f+816+24 = f+840 by omega] at v
    exact v

theorem Parser.parsed (x : Initial disk s cache f a sigp tx sig)
    (first : Prefix.Called s f sigp tx a b) (w : Witness s f sigp tx b c wp k)
    (arg : Bridge.Called s f c d wp tx) (r : Parser s f sigp tx d e) :
    Parsed s f sigp tx a e k := by
  have lim := x.image.layout.fits
  have code := ((first.keep.trans w.keep).trans (x.borrow arg.outside)).trans r.keep
  have saved (off : Nat) (lo : 496 ≤ off) (hi : off ≤ 552) :
      load e.mem (f+off) = load d.mem (f+off) := by
    unfold DeployFlow.Digest.load
    rw [PayloadNative.read (m:=d.mem) (t:=e.mem) (p:=f+off) (n:=8)
      (fun i l h => r.saved i (by omega) (by omega))]
  have atKey := (r.regs 23 (by decide) (by decide)).trans arg.x23
  refine ⟨code,?_,r.sp.trans arg.sp,(r.regs 19 (by decide) (by decide)).trans arg.x19,
    (r.regs 20 (by decide) (by decide)).trans arg.x20,(r.regs 22 (by decide) (by decide)).trans arg.x22,
    (saved 496 (by decide) (by decide)).trans arg.saved24,
    (saved 512 (by decide) (by decide)).trans arg.saved22,
    (saved 520 (by decide) (by decide)).trans arg.saved21,
    (saved 544 (by decide) (by decide)).trans arg.saved29,
    (saved 552 (by decide) (by decide)).trans arg.saved30,?_,by rw [atKey];exact w.fit⟩
  · rw [r.pc,arg.lr,GuardPowerBytes.repr (by omega)]
  · rw [atKey]
    have kept := PayloadNative.read r.witness
    rw [arg.x1] at kept
    have out := w.outside
    exact kept.trans ((PayloadNative.read fun i lo hi => arg.outside i (by omega)).trans w.bytes)

#print axioms Witness.input
#print axioms Parser.parsed
end Fastpq.Security.AuthorityNative
