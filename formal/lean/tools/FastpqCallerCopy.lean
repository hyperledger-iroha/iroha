import FastpqBorrowedKey
import FastpqPlatformProcess

/-! Execute the success path from the constructor's return in verify_borrowed
through the branch to the public wrapper. Each instruction is fetched from
the process left by the preceding store. The paired Q registers travel as
32 consecutive bytes since every STP uses the same pair in the same order. -/
namespace Fastpq.Security.CallerCopy
open IteratorMapping (Process fetch)
open ScalarMachine (Caller)
open ScalarLink (Valid)
open WideStack (Stack get put)
open BorrowedLink (entry borrowed Mapped)
open BorrowedKey (base prepared transferred)
open PlatformProcess (bytes allow replace)
set_option maxRecDepth 16384
set_option maxHeartbeats 500000

def op (m : Process) (slide i : Nat) := fetch m (slide+entry+4*i)

/-- LDRB W8 and CBZ W8 select the successful constructor path. ADD X8
then sets the base for the first and last STP. -/
def enter (m : Process) (slide b : Nat) : Option (Nat × Nat) := do
  let ld ← op m slide 37
  guard (ld = 0x394023e8)
  let addr := b + ld/1024%4096
  guard (allow m false addr 1)
  let tag := bytes m addr
  let br ← op m slide 38
  guard (br = 0x34000148 ∧ tag = 0)
  let j := 38 + br/32%2^19
  let add ← op m slide j
  guard (add = 0x9101c3e8)
  return (j+1,b + add/1024%4096)

/-- Decode offset-mode LDP Q0,Q1,[SP] and STP Q0,Q1,[SP or X8].
Only nonnegative signed immediates occur in this block. -/
def source (w : Nat) : Option Nat :=
  if w/2^22 = 693 ∧ w%32768 = 0x7e0 ∧ w/32768%128 < 64 then
    some (16*(w/32768%128))
  else none

def destination (w b x8 : Nat) : Option Nat :=
  if w/2^22 = 692 ∧ (w%32768 = 0x7e0 ∨ w%32768 = 0x500) ∧ w/32768%128 < 64 then
    some ((if w/32%32 = 8 then x8 else b) + 16*(w/32768%128))
  else none

def pair (m : Process) (slide i b x8 : Nat) : Option Process := do
  let ld ← op m slide i
  let src ← source ld
  guard (allow m false (b+src) 32)
  let q := get (bytes m) (b+src) 32
  let st ← op m slide (i+1)
  let dst ← destination st b x8
  guard (allow m true dst 32)
  return replace m (put (bytes m) dst q)

abbrev Args := UInt64 × UInt64 × UInt64 × UInt64 × UInt64

/-- ADD, MOV, MOVZ, MOV, MOV and the linked BL. X19 to X21 are
the message length, message address and signature address saved on entry. -/
def finish (m : Process) (slide i b : Nat) (held : BorrowedKey.Held) :
    Option (Nat × Args × Process) := do
  let x0 ← op m slide i
  let x1 ← op m slide (i+1)
  let x2 ← op m slide (i+2)
  let x3 ← op m slide (i+3)
  let x4 ← op m slide (i+4)
  let bl ← op m slide (i+5)
  guard (x0 = 0x9101c3e0 ∧ x1 = 0xaa1503e1 ∧ x2 = 0x52800802 ∧
    x3 = 0xaa1403e3 ∧ x4 = 0xaa1303e4 ∧ bl/2^26 = 37)
  let args := ((b+x0/1024%4096).toUInt64,held.x21,(x2/32%65536).toUInt64,held.x20,held.x19)
  return (BorrowedLink.call (slide+entry+4*(i+5)) bl,args,m)

def run (m : Process) (slide : Nat) (a : Caller) : Option (Nat × Args × Process) := do
  let (i,x8) ← enter m slide (base a)
  let m ← pair m slide i (base a) x8
  let m ← pair m slide (i+2) (base a) x8
  let m ← pair m slide (i+4) (base a) x8
  finish m slide (i+6) (base a) (BorrowedKey.hold a)

variable {m : Process} {slide : Nat} {a : Caller} {s t : Stack}

private theorem word (h : Mapped m slide) (v : Valid slide) (i : Nat) (hi : i < 66) :
    op m slide i = some (BorrowedLink.instruction entry i) := by
  have aligned : (slide+entry+4*i)%4 = 0 ∧ slide+entry+4*i+4 ≤ 2^64 := by
    unfold ScalarLink.Valid ScalarLink.base ScalarLink.span at v
    unfold entry
    omega
  simp only [op,fetch,aligned,and_self,↓reduceIte]
  simp only [Nat.add_assoc]
  have rd (j : Nat) (k : j < 4) :=
    (BorrowedLink.byte h (entry+(4*i+j)) (.inl ⟨by omega,by omega⟩)).1
  rw [rd 1 (by decide),rd 2 (by decide),rd 3 (by decide),
    (BorrowedLink.byte h (entry+4*i) (.inl ⟨by omega,by omega⟩)).1]
  rfl

private structure Frame (m : Process) (slide : Nat) (a : Caller) (s : Stack) : Prop where
  code : Mapped m slide
  data : bytes m = s
  stack : ∀ p, base a ≤ p → p < base a+208 → ∃ z, m p = some ⟨z,3,none⟩

private theorem grant (h : Frame m slide a s) (w : Bool) (off n : Nat)
    (hi : off+n ≤ 208) : allow m w (base a+off) n = true := by
  apply PlatformProcess.allowed
  · have upper := a.high
    have lower := a.low
    unfold base
    omega
  intro i lt
  obtain ⟨z,hit⟩ := h.stack (base a+off+i) (by omega) (by omega)
  refine ⟨_,hit,?_⟩
  cases w <;> simp [PlatformProcess.permit,IteratorMapping.writable,
    IteratorMapping.executable,IteratorMapping.readable]

private theorem moved (h : Frame m slide a s) (src dst : Nat)
    (hi : dst+32 ≤ 208) :
    let t := ContextFrame.move s (base a+src) (base a+dst) 32
    Frame (replace m t) slide a t := by
  intro t
  have unchanged (p : Nat) (out : p < base a+dst ∨ base a+dst+32 ≤ p) :
      replace m t p = m p ∧ t p = s p := by
    have eq : t p = s p := by
      unfold t ContextFrame.move
      split <;> first | omega | rfl
    refine ⟨?_,eq⟩
    rw [PlatformProcess.replace_at,eq,← h.data,← PlatformProcess.replace_at,
      PlatformProcess.replace_bytes]
  have inside (p : Nat) (lo : base a ≤ p) (upper : p < base a+208) :
      replace m t p = some ⟨t p,3,none⟩ := by
    obtain ⟨z,hit⟩ := h.stack p lo upper
    rw [PlatformProcess.replace_at,hit]
    rfl
  refine ⟨BorrowedLink.preserved h.code ?_,?_,fun p l u => ⟨_,inside p l u⟩⟩
  · intro p c hc ro
    by_cases hit : base a ≤ p ∧ p < base a+208
    · obtain ⟨z,hz⟩ := h.stack p hit.1 hit.2
      rw [hz] at hc
      cases hc
      simp [IteratorMapping.writable] at ro
    exact (unchanged _ (by omega)).1
  · funext p
    by_cases hit : base a ≤ p ∧ p < base a+208
    · exact PlatformProcess.bytes_at (inside p hit.1 hit.2)
    obtain ⟨same,eq⟩ := unchanged p (by omega)
    rw [eq,← h.data,PlatformProcess.bytes,same]
    rfl

private theorem entered (h : Frame m slide a (prepared a s t)) (v : Valid slide)
    (tag : t (base a+8) = 0) : enter m slide (base a) = some (49,base a+112) := by
  have ht : bytes m (base a+8) = 0 := by
    rw [h.data,prepared,ReturnSave.scratch]
    split <;> first | exact tag | omega
  have x : op m slide 37 = some 0x394023e8 := word h.code v _ (by decide)
  have y : op m slide 38 = some 0x34000148 := word h.code v _ (by decide)
  have z : op m slide 48 = some 0x9101c3e8 := word h.code v _ (by decide)
  simp only [enter,x,y,z,show 0x394023e8/1024%4096 = 8 from rfl,
    show 38+0x34000148/32%2^19 = 48 from rfl,grant h false 8 1 (by decide),
    ht,guard,Option.bind_eq_bind,Option.bind_some,↓reduceIte,and_self]
  rfl

private theorem paired (h : Frame m slide a s) (v : Valid slide)
    (i src dst : Nat) (hi : i+1 < 66) (hr : src+32 ≤ 208) (hw : dst+32 ≤ 208)
    (ld : source (BorrowedLink.instruction entry i) = some src)
    (st : ∀ b, destination (BorrowedLink.instruction entry (i+1)) b (b+112) = some (b+dst)) :
    let t := ContextFrame.move s (base a+src) (base a+dst) 32
    pair m slide i (base a) (base a+112) = some (replace m t) ∧
      Frame (replace m t) slide a t := by
  refine ⟨?_,moved h src dst hw⟩
  simp only [pair,word h.code v i (by omega),word h.code v (i+1) hi,
    ld,st,grant h false src 32 hr,grant h true dst 32 hw,
    guard,Option.bind_eq_bind,Option.bind_some,↓reduceIte,h.data,ContextFrame.vector_store]
  rfl

private theorem finished (h : Mapped m slide) (v : Valid slide) (a : Caller) :
    finish m slide 55 (base a) (BorrowedKey.hold a) =
      some (slide+BorrowedLink.wrapper,BorrowedKey.wrapperArgs a,m) := by
  have u0 : op m slide 55 = some 0x9101c3e0 := word h v _ (by decide)
  have u1 : op m slide (55+1) = some 0xaa1503e1 := word h v _ (by decide)
  have u2 : op m slide (55+2) = some 0x52800802 := word h v _ (by decide)
  have u3 : op m slide (55+3) = some 0xaa1403e3 := word h v _ (by decide)
  have u4 : op m slide (55+4) = some 0xaa1303e4 := word h v _ (by decide)
  have u5 : op m slide (55+5) = some 0x9408c681 := word h v _ (by decide)
  have target : BorrowedLink.call (slide+entry+4*(55+5)) 0x9408c681 = slide+BorrowedLink.wrapper :=
    (BorrowedLink.targets slide).2.2.1
  simp only [finish,u0,u1,u2,u3,u4,u5,Option.bind_eq_bind,Option.bind_some,guard,
    show 0x9408c681/2^26 = 37 from rfl,and_self,↓reduceIte,target]
  rfl

private theorem encoded :
    source (BorrowedLink.instruction entry 49) = some 80 ∧
    (∀ b, destination (BorrowedLink.instruction entry (49+1)) b (b+112) = some (b+176)) ∧
    source (BorrowedLink.instruction entry (49+2)) = some 16 ∧
    (∀ b, destination (BorrowedLink.instruction entry (49+2+1)) b (b+112) = some (b+112)) ∧
    source (BorrowedLink.instruction entry (49+4)) = some 48 ∧
    (∀ b, destination (BorrowedLink.instruction entry (49+4+1)) b (b+112) = some (b+144)) :=
    ⟨rfl,fun _ => rfl,rfl,fun _ => rfl,rfl,fun _ => rfl⟩

private theorem compose {α β : Type} (start : Option (Nat × Nat)) (f : Nat → Nat → Option α)
    (g h : Nat → Nat → α → Option α) (endAt : Nat → α → Option β)
    {x8 : Nat} {k l n : α} {r : β} (hin : start = some (49,x8))
    (he : f 49 x8 = some k) (hx : g (49+2) x8 k = some l) (hy : h (49+4) x8 l = some n)
    (hout : endAt 55 n = some r) :
    (do let (i,b) ← start
        let t ← f i b
        let t ← g (i+2) b t
        let t ← h (i+4) b t
        endAt (i+6) t) = some r := by
  simp only [hin,Option.bind_eq_bind,Option.bind_some,he,hx,hy,show 49+6 = 55 from rfl,hout]

private theorem chained {k l n : Process} {result : Nat × Args × Process}
    (start : enter m slide (base a) = some (49,base a+112))
    (enc : pair m slide 49 (base a) (base a+112) = some k)
    (x : pair k slide (49+2) (base a) (base a+112) = some l)
    (y : pair l slide (49+4) (base a) (base a+112) = some n)
    (last : finish n slide 55 (base a) (BorrowedKey.hold a) = some result) :
    run m slide a = some result := by
  exact compose (enter m slide (base a)) (fun i x8 => pair m slide i (base a) x8)
    (fun i x8 q => pair q slide i (base a) x8) (fun i x8 q => pair q slide i (base a) x8)
    (fun i q => finish q slide i (base a) (BorrowedKey.hold a)) start enc x y last

private theorem reduced (slide : Nat) (a : Caller) (m : Process) (s t : Stack) :
    let u := prepared a s t
    let z := ContextFrame.move u (base a+80) (base a+176) 32
    let x := ContextFrame.move z (base a+16) (base a+112) 32
    let y := ContextFrame.move x (base a+48) (base a+144) 32
    some (slide+BorrowedLink.wrapper,BorrowedKey.wrapperArgs a,replace (replace (replace m z) x) y) =
      some (slide+BorrowedLink.wrapper,BorrowedKey.wrapperArgs a,replace m (transferred a s t)) := by
  intro u z x y
  rw [PlatformProcess.replace_replace,PlatformProcess.replace_replace]
  rfl

theorem executed (h : Mapped m slide) (v : Valid slide)
    (init : bytes m = prepared a s t) (tag : t (base a+8) = 0)
    (rw : ∀ p, base a ≤ p → p < base a+208 → ∃ z, m p = some ⟨z,3,none⟩) :
    run m slide a =
      some (slide+BorrowedLink.wrapper,BorrowedKey.wrapperArgs a,replace m (transferred a s t)) := by
  have f : Frame m slide a (prepared a s t) := ⟨h,init,rw⟩
  obtain ⟨r0,w0,r1,w1,r2,w2⟩ := encoded
  have beginCopy := entered f v tag
  obtain ⟨enc,fe⟩ := paired f v 49 80 176 (by decide) (by decide) (by decide) r0 w0
  obtain ⟨x,fx⟩ := paired fe v (49+2) 16 112 (by decide) (by decide) (by decide) r1 w1
  obtain ⟨y,fy⟩ := paired fx v (49+4) 48 144 (by decide) (by decide) (by decide) r2 w2
  have last := finished fy.code v a
  have all := chained beginCopy enc x y last
  exact all.trans (reduced slide a m s t)

end Fastpq.Security.CallerCopy
