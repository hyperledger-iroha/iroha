import FastpqContextUpdate
import FastpqContextPad

/-! Byte semantics for the memcpy and bzero effects observed by the
SHA-512 context. Source and destination share one address space. The
loop reads each byte from the current memory before issuing its store.
The results concern the imported functions' specified memory effects. -/
namespace Fastpq.Security.ImportMemory
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 750000

abbrev Memory := Nat → UInt8
def read (m : Memory) (p n : Nat) : Bytes := (List.range n).map fun i => m (p+i)

def loop (s : Memory) (d : Nat) (fetch : Memory → Nat → UInt8) : Nat → Memory
  | 0 => s
  | n+1 =>
    let t := loop s d fetch n
    let b := fetch t n
    fun i => if i = d+n then b else t i

def copy (s : Memory) (d p n : Nat) := loop s d (fun t i => t (p+i)) n
def zero (s : Memory) (d n : Nat) := loop s d (fun _ _ => 0) n

def Outside (s t : Memory) (d n : Nat) :=
  ∀ i, i < d ∨ d+n ≤ i → t i = s i

theorem outside (s : Memory) (d : Nat) (fetch : Memory → Nat → UInt8) (n : Nat) :
    Outside s (loop s d fetch n) d n := by
  induction n with
  | zero => intro _ _; rfl
  | succ k ih =>
    intro i h
    simp only [loop,show i ≠ d+k by omega,↓reduceIte]
    exact ih i (by omega)

private theorem written (s : Memory) (d : Nat) (fetch : Memory → Nat → UInt8)
    (n i : Nat) (hi : i < n) :
    loop s d fetch n (d+i) = fetch (loop s d fetch i) i := by
  induction n with
  | zero => omega
  | succ k ih =>
    by_cases eq : i = k
    · subst i; simp only [loop,↓reduceIte]
    · simp only [loop,show d+i ≠ d+k by omega,↓reduceIte]
      exact ih (by omega)

theorem copied (s : Memory) (d p n : Nat) (sep : p+n ≤ d ∨ d+n ≤ p) :
    read (copy s d p n) d n = read s p n := by
  apply List.map_congr_left
  intro i h
  have hi := List.mem_range.mp h
  rw [copy,written _ _ _ _ i hi]
  exact outside _ _ _ _ _ (by omega)

theorem zeroed (s : Memory) (d n : Nat) :
    read (zero s d n) d n = List.replicate n 0 := by
  apply List.ext_getElem
  · simp [read]
  · intro i _ hi
    simp only [List.length_replicate] at hi
    simp only [read,List.getElem_map,List.getElem_range,zero,written _ _ _ _ i hi,
      List.getElem_replicate]

private theorem join (s : Memory) (p n m : Nat) :
    read s p (n+m) = read s p n ++ read s (p+n) m := by
  simp only [read,List.range_add,List.map_append,List.map_map,Function.comp_def,Nat.add_assoc]

private theorem width (s : Memory) (p n : Nat) : (read s p n).length = n := by simp [read]

private theorem slice (s : Memory) (p n i k : Nat) (h : i+k ≤ n) :
    read s (p+i) k = ((read s p n).drop i).take k := by
  have split : read s p n = read s p i ++
      (read s (p+i) k ++ read s (p+i+k) (n-(i+k))) := by
    rw [← join,← join,show i+(k+(n-(i+k))) = n by omega]
  rw [split,List.drop_left' (width ..),List.take_left' (width ..)]

private theorem same {s t : Memory} {d n : Nat} (h : Outside s t d n)
    (p k : Nat) (sep : p+k ≤ d ∨ d+n ≤ p) : read t p k = read s p k := by
  apply List.map_congr_left
  intro i hi
  have bound := List.mem_range.mp hi
  exact h _ (by omega)

theorem patch (s t : Memory) (p i n : Nat) (buf part : Bytes)
    (fit : i+n ≤ 128) (old : read s p 128 = buf) (inside : read t (p+i) n = part)
    (kept : Outside s t (p+i) n) :
    read t p 128 = ContextPad.put buf i n part := by
  have split (m : Memory) : read m p 128 =
      read m p i ++ (read m (p+i) n ++ read m (p+i+n) (128-(i+n))) := by
    rw [← join,← join,show i+(n+(128-(i+n))) = 128 by omega]
  have len : (read s p i ++ read s (p+i) n).length = i+n := by
    rw [List.length_append,width,width]
  rw [split t,same kept _ _ (by omega),inside,same kept _ _ (by omega),
    ContextPad.put,← old,split s,List.take_left' (width ..),← List.append_assoc (read s p i)
      (read s (p+i) n),List.drop_left' len,List.append_assoc]

/-- X0 is an offset in the context and X1 is an offset in the source
slice. Bounds permit X1 to be one past the source for an empty copy. -/
def Update : Prop :=
  ∀ (s : Memory) (ctx base : Nat) (src : Bytes) (lost : Nat → ContextUpdate.Scratch)
    (r : ContextUpdate.CPU),
    (r.pc = 27 ∨ r.pc = 64) → r.sp = 0 →
    ctx+208 ≤ 2^64 → base+src.length < 2^64 →
    (base+src.length ≤ ctx ∨ ctx+208 ≤ base) →
    read s (ctx+64) 128 = r.mem.buf → read s base src.length = src →
    64 ≤ r.x0 → r.x0 + r.v.x2 ≤ 192 → r.v.x1 + r.v.x2 ≤ src.length →
    let t := copy s (ctx+r.x0) (base+r.v.x1) r.v.x2
    let word := ContextUpdate.text[r.pc]!
    let d := word%2^26
    ContextUpdate.step src src.length lost r word = ContextUpdate.bl src src.length lost r d ∧
    ContextUpdate.bl src src.length lost r d =
      some {r with
        pc := r.pc+1, v := lost r.pc,
        s := {r.s with x30 := ContextUpdate.entry+4*(r.pc+1)},
        mem := {r.mem with buf := read t (ctx+64) 128},
        transfers := r.transfers ++ [(r.x0,r.v.x1,r.v.x2)]} ∧
    Outside s t (ctx+r.x0) r.v.x2 ∧ read t base src.length = src

theorem update : Update := by
  intro s ctx base src lost r site sp _ _ sep old source lo bound fits t word d
  have linked : ContextUpdate.entry + 4*r.pc + 4*d = ContextUpdate.copyEntry := by
    unfold d word
    rcases site with h|h <;> rw [h] <;> rfl
  have kept : Outside s t (ctx+r.x0) r.v.x2 := outside _ _ _ _
  have eq : ctx+64+(r.x0-64) = ctx+r.x0 := by omega
  have bytes : read t (ctx+r.x0) r.v.x2 = (src.drop r.v.x1).take r.v.x2 := by
    rw [show t = copy s (ctx+r.x0) (base+r.v.x1) r.v.x2 from rfl,
      copied _ _ _ _ (by omega),slice _ _ _ _ _ fits,source]
  have result := patch s t (ctx+64) (r.x0-64) r.v.x2 _ _ (by omega) old
    (eq.symm ▸ bytes) (eq.symm ▸ kept)
  refine ⟨?_,?_,kept,(same kept _ _ (by omega)).trans source⟩
  · unfold d word
    rcases site with h|h <;> rw [h] <;> rfl
  · have valid : 64 ≤ r.x0 ∧ r.x0-64+r.v.x2 ≤ 128 ∧ r.v.x1+r.v.x2 ≤ src.length := by omega
    rw [result]
    simp only [ContextUpdate.bl,linked,sp,valid,guard,↓reduceIte,Option.bind_eq_bind,
      Option.bind_some,Option.pure_def,ContextPad.put]
    by_cases empty : r.v.x2 = 0
    · simp [empty]
    · simp [empty]

open ContextPad (buffer trailer)

def returned (r : ContextPad.CPU) (buf : Bytes) : ContextPad.CPU :=
  let v := r.clobber r.pc
  {r with
    pc := r.pc+1, buf, saved := {r.saved with x30 := ContextPad.entry + 4*(r.pc+1)}
    x0 := if r.pc = 27 then r.x0 else v.x0
    x1 := v.x1, x2 := v.x2, x8 := v.x8, c := v.c, z := v.z, q0 := v.q0, q1 := v.q1}

def PadZero : Prop :=
  ∀ (s : Memory) (base : Nat) (suffix : Bytes) (r : ContextPad.CPU),
    r.pc = 23 → r.sp = 0 → base+buffer+128 ≤ 2^64 →
    read s (base+buffer) 128 = r.buf → buffer ≤ r.x0 → r.x0+r.x1 ≤ buffer+128 →
    let t := zero s (base+r.x0) r.x1
    ContextPad.step suffix suffix.length r ContextPad.text[r.pc]! =
      some (returned r (read t (base+buffer) 128)) ∧
    Outside s t (base+r.x0) r.x1

theorem padZero : PadZero := by
  intro s base suffix r pc sp _ old lo hi t
  have eq : base+buffer+(r.x0-buffer) = base+r.x0 := by omega
  have kept : Outside s t (base+r.x0) r.x1 := outside _ _ _ _
  have bytes : read t (base+r.x0) r.x1 = List.replicate r.x1 0 := zeroed s (base+r.x0) r.x1
  have result := patch s t (base+buffer) (r.x0-buffer) r.x1 _ _ (by omega) old
    (eq.symm ▸ bytes) (eq.symm ▸ kept)
  refine ⟨?_,kept⟩
  have word : ContextPad.text[r.pc]! = 0x940ab36c := by rw [pc];rfl
  rw [word,result,ContextPad.step,returned]
  simp only [ContextPad.call,ContextPad.write,pc,sp,lo,hi,and_self,guard,↓reduceIte,
    Option.bind_eq_bind,Option.bind_some,Option.pure_def]

def PadCopy : Prop :=
  ∀ (s : Memory) (base : Nat) (suffix : Bytes) (r : ContextPad.CPU),
    r.pc = 27 → r.sp = 0 → base+buffer+128 ≤ 2^64 →
    read s (base+buffer) 128 = r.buf → read s (base+trailer) suffix.length = suffix →
    suffix.length ≤ 128 → r.x1 = trailer → r.x2 ≤ suffix.length →
    buffer ≤ r.x0 → r.x0+r.x2 ≤ buffer+128 →
    let t := copy s (base+r.x0) (base+r.x1) r.x2
    ContextPad.step suffix suffix.length r ContextPad.text[r.pc]! =
      some (returned r (read t (base+buffer) 128)) ∧
    Outside s t (base+r.x0) r.x2 ∧ read t (base+trailer) suffix.length = suffix

theorem padCopy : PadCopy := by
  intro s base suffix r pc sp _ old src len addr bound lo hi t
  have below : trailer+128 ≤ buffer := by decide
  have eq : base+buffer+(r.x0-buffer) = base+r.x0 := by omega
  have kept : Outside s t (base+r.x0) r.x2 := outside _ _ _ _
  have bytes : read t (base+r.x0) r.x2 = suffix.take r.x2 := by
    unfold t
    rw [copied _ _ _ _ (by omega),addr]
    have x := slice s (base+trailer) suffix.length 0 r.x2 (by omega)
    rw [Nat.add_zero,List.drop_zero,src] at x
    exact x
  have result := patch s t (base+buffer) (r.x0-buffer) r.x2 _ _ (by omega) old
    (eq.symm ▸ bytes) (eq.symm ▸ kept)
  refine ⟨?_,kept,(same kept _ _ (by omega)).trans src⟩
  have word : ContextPad.text[r.pc]! = 0x940ab3ef := by rw [pc];rfl
  rw [word,result,ContextPad.step,returned]
  have live : trailer+r.x2 ≤ r.x0 := by omega
  simp only [ContextPad.call,ContextPad.write,pc,sp,lo,hi,addr,bound,live,and_self,guard,↓reduceIte,
    Option.bind_eq_bind,Option.bind_some,Option.pure_def]
  rfl

structure Checked : Prop where
  block : Update
  clear : PadZero
  trailerCopy : PadCopy
  disjoint : ∀ s d p n, p+n ≤ d ∨ d+n ≤ p → read (copy s d p n) d n = read s p n
  zeros : ∀ s d n, read (zero s d n) d n = List.replicate n 0
  empty : ∀ s d p, copy s d p 0 = s ∧ zero s d 0 = s

theorem checked : Checked :=
  ⟨update,padZero,padCopy,copied,zeroed,fun _ _ _ => ⟨rfl,rfl⟩⟩

end Fastpq.Security.ImportMemory
