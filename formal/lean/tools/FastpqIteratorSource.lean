import FastpqIteratorFrames

/-! Evaluate the library bodies embedded by fastpq_iterator_source.py.
A checked call either updates the object and returns, exits on None,
or panics with the state at the failed operation. The ABI converts the
option niche and the panic site only at the end.

This is a projection to addresses and lengths for live immutable borrows
in the captured 64-bit build. Pointer checks establish the arithmetic
part of the safety contracts. TODO: derive lifetime and provenance from
the allocator, and verify the rustdoc extractor and macro elaboration. -/
namespace Fastpq.Security.IteratorSource
open IteratorMachine (Triple Result execute)
set_option maxRecDepth 8192
set_option maxHeartbeats 450000

inductive Outcome (α : Type) where
  | ok (state : Triple) (value : α)
  | earlyNone (state : Triple)
  | overflow (state : Triple)
  | invalid
  deriving Repr, DecidableEq

abbrev Eval (α : Type) := Triple → Outcome α

def pureValue (a : α) : Eval α := fun d => .ok d a

def seq (m : Eval α) (k : α → Eval β) : Eval β := fun d =>
  match m d with
  | .ok s a => k a s
  | .earlyNone s => .earlyNone s
  | .overflow s => .overflow s
  | .invalid => .invalid

def read (f : Triple → α) : Eval α := fun s => .ok s (f s)
def write (f : Triple → Triple) : Eval Unit := fun s => .ok (f s) ()
def stop : Eval α := fun s => .earlyNone s

/-- Rust's question mark unwraps a successful option without rolling back
side effects. Returning None leaves the entire body, including unsafe. -/
def question (m : Eval (Option α)) : Eval α :=
  seq m fun v => match v with
    | none => stop
    | some a => pureValue a

def call (m : Eval (Option α)) : Eval (Option α) := fun s =>
  match m s with
  | .earlyNone t => .ok t none
  | out => out

def requirePtr (p : Nat) : Eval Nat := fun d =>
  if 0 < p ∧ p < 2^64 then .ok d p else .invalid

def offset (stride p n : Nat) : Eval Nat := fun d =>
  let delta := stride*n
  if delta < 2^63 ∧ p+delta ≤ d.middle ∧ p+delta < 2^64 then
    .ok d (p+delta)
  else .invalid

def reference (stride p : Nat) : Eval Nat := fun d =>
  if 0 < p ∧ p % 8 = 0 ∧ p+stride ≤ d.middle then .ok d p else .invalid

def checkedCount (n : Nat) : Eval Unit := fun d =>
  if d.last + n < 2^64 then .ok {d with last := d.last+n} ()
  else .overflow d

def uncheckedSub (a n : Nat) : Eval Nat := fun d =>
  if n ≤ a then .ok d (a-n) else .invalid

structure Parameters where
  stride : Nat
  inner : Eval (Option Nat)

section
declare_syntax_cat rsIterE
declare_syntax_cat rsIterB
local syntax ident : rsIterE
local syntax num : rsIterE
local syntax "self" ".ptr" : rsIterE
local syntax "self" ".end_or_len" : rsIterE
local syntax "self" ".count" : rsIterE
local syntax "self" ".iter" ".next" "(" ")" : rsIterE
local syntax "T::IS_ZST" : rsIterE
local syntax "crate::intrinsics::transmute" "::" "<" "*" "const" "T" "," "NonNull" "<" "T" ">>" "(" rsIterE ")" : rsIterE
local syntax "without_provenance_mut" "(" rsIterE ")" : rsIterE
local syntax "Some" "(" rsIterE ")" : rsIterE
local syntax "(" rsIterE "," rsIterE ")" : rsIterE
local syntax "{" rsIterE "}" : rsIterE
local syntax:90 rsIterE:90 ".addr" "(" ")" : rsIterE
local syntax:90 rsIterE:90 ".add" "(" rsIterE ")" : rsIterE
local syntax:90 rsIterE:90 ".as_ref" "(" ")" : rsIterE
local syntax:90 rsIterE:90 ".unchecked_sub" "(" rsIterE ")" : rsIterE
local syntax:80 rsIterE:80 "?" : rsIterE
local syntax:50 rsIterE:51 " == " rsIterE:51 : rsIterE
local syntax "rValue!" "{" ident ";" rsIterE "}" : term

local macro_rules
  | `(rValue!{ $_:ident; $i:ident }) => `(pureValue $i)
  | `(rValue!{ $_:ident; $n:num }) => `(pureValue ($n : Nat))
  | `(rValue!{ $_:ident; self .ptr }) => `(read Triple.first)
  | `(rValue!{ $_:ident; self .end_or_len }) => `(read Triple.middle)
  | `(rValue!{ $_:ident; self .count }) => `(read Triple.last)
  | `(rValue!{ $e:ident; self .iter .next() }) => `(Parameters.inner $e)
  | `(rValue!{ $e:ident; T::IS_ZST }) => `(pureValue (Parameters.stride $e == 0))
  | `(rValue!{ $e:ident; crate::intrinsics::transmute::< *const T, NonNull<T>>($x:rsIterE) }) =>
    `(seq (rValue!{ $e; $x }) requirePtr)
  | `(rValue!{ $e:ident; without_provenance_mut($x:rsIterE) }) => `(rValue!{ $e; $x })
  | `(rValue!{ $e:ident; Some($x:rsIterE) }) =>
    `(seq (rValue!{ $e; $x }) (fun a => pureValue (some a)))
  | `(rValue!{ $e:ident; ($x:rsIterE, $y:rsIterE) }) =>
    `(seq (rValue!{ $e; $x }) fun a => seq (rValue!{ $e; $y }) fun b => pureValue (a,b))
  | `(rValue!{ $e:ident; { $x:rsIterE } }) => `(rValue!{ $e; $x })
  | `(rValue!{ $e:ident; $x:rsIterE .addr() }) => `(rValue!{ $e; $x })
  | `(rValue!{ $e:ident; $x:rsIterE .add($n:rsIterE) }) =>
    `(seq (rValue!{ $e; $x }) fun p => seq (rValue!{ $e; $n }) (offset (Parameters.stride $e) p))
  | `(rValue!{ $e:ident; $x:rsIterE .as_ref() }) =>
    `(seq (rValue!{ $e; $x }) (reference (Parameters.stride $e)))
  | `(rValue!{ $e:ident; $x:rsIterE .unchecked_sub($n:rsIterE) }) =>
    `(seq (rValue!{ $e; $x }) fun a => seq (rValue!{ $e; $n }) (uncheckedSub a))
  | `(rValue!{ $e:ident; $x:rsIterE ? }) => `(question (rValue!{ $e; $x }))
  | `(rValue!{ $e:ident; $x:rsIterE == $y:rsIterE }) =>
    `(seq (rValue!{ $e; $x }) fun a => seq (rValue!{ $e; $y }) fun b => pureValue (a == b))

local syntax rsIterE : rsIterB
local syntax "unsafe" "{" rsIterB "}" : rsIterB
local syntax "return" "None" ";" : rsIterB
local syntax "let" ident "=" rsIterE ";" rsIterB : rsIterB
local syntax "self" ".count" "+=" rsIterE ";" rsIterB : rsIterB
local syntax "self" ".ptr" "=" rsIterE ";" : rsIterB
local syntax "self" ".end_or_len" "=" rsIterE ";" : rsIterB
local syntax "if" rsIterE "{" rsIterB "}" rsIterB : rsIterB
local syntax "if" rsIterE "{" rsIterB "}" "else" "{" rsIterB "}" rsIterB : rsIterB
local syntax "rBody!" "{" ident ";" rsIterB "}" : term

local macro_rules
  | `(rBody!{ $e:ident; $x:rsIterE }) => `(rValue!{ $e; $x })
  | `(rBody!{ $e:ident; unsafe { $b:rsIterB } }) => `(rBody!{ $e; $b })
  | `(rBody!{ $_:ident; return None; }) => `(stop)
  | `(rBody!{ $e:ident; let $i:ident = $x:rsIterE; $k:rsIterB }) =>
    `(seq (rValue!{ $e; $x }) fun $i => rBody!{ $e; $k })
  | `(rBody!{ $e:ident; self .count += $x:rsIterE; $k:rsIterB }) =>
    `(seq (seq (rValue!{ $e; $x }) checkedCount) fun _ => rBody!{ $e; $k })
  | `(rBody!{ $e:ident; self .ptr = $x:rsIterE; }) =>
    `(seq (rValue!{ $e; $x }) fun p => write (fun d => {d with first := p}))
  | `(rBody!{ $e:ident; self .end_or_len = $x:rsIterE; }) =>
    `(seq (rValue!{ $e; $x }) fun p => write (fun d => {d with middle := p}))
  | `(rBody!{ $e:ident; if $x:rsIterE { $b:rsIterB } $k:rsIterB }) =>
    `(seq (seq (rValue!{ $e; $x }) fun c =>
        if c then rBody!{ $e; $b } else pureValue ()) fun _ => rBody!{ $e; $k })
  | `(rBody!{ $e:ident; if $x:rsIterE { $b:rsIterB } else { $f:rsIterB } $k:rsIterB }) =>
    `(seq (seq (rValue!{ $e; $x }) fun c =>
        if c then rBody!{ $e; $b } else rBody!{ $e; $f }) fun _ => rBody!{ $e; $k })

-- BEGIN iterator-source next
def sliceBody (env : Parameters) : Eval (Option Nat) := call (rBody!{ env;
    let ptr = self .ptr;
    let end_or_len = self .end_or_len;
    unsafe {
        if T::IS_ZST {
            let len = end_or_len .addr();
            if len == 0 {
                return None;
            }
            self .end_or_len = without_provenance_mut(len .unchecked_sub(1));
        } else {
            if ptr == crate::intrinsics::transmute::< *const T, NonNull<T>>(end_or_len) {
                return None;
            }
            self .ptr = ptr .add(1);
        }
        Some({ptr} .as_ref())
    }
  })

def enumBody (env : Parameters) : Eval (Option (Nat × Nat)) := call (rBody!{ env;
    let a = self .iter .next()?;
    let i = self .count;
    self .count += 1;
    Some((i, a))
  })
-- END iterator-source next
end

def sliceNext := sliceBody ⟨24,pureValue none⟩
def enumerate := enumBody ⟨24,sliceNext⟩

structure Window (d : Triple) : Prop where
  nonnull : 0 < d.first
  align : d.first % 8 = 0
  extent : d.first ≤ d.middle
  bound : d.middle < 2^64
  fits : d.first ≠ d.middle → d.first + 24 ≤ d.middle
  count : d.last < 2^64

theorem window {h : DecodedHeap.Header} (v : IteratorFrames.Valid h) {i : Nat}
    (pos : i ≤ h.length) : Window (IteratorFrames.cursor h i) := by
  obtain ⟨nz,align,len,lim,bound⟩ := v
  constructor <;> simp only [IteratorFrames.cursor] <;> omega

def bumped (d : Triple) : Triple := {d with first := d.first + 24}

theorem slice_eval (d : Triple) (w : Window d) :
    sliceNext d = if d.first = d.middle then .ok d none
      else .ok (bumped d) (some d.first) := by
  have nn : 0 < d.middle := Nat.lt_of_lt_of_le w.nonnull w.extent
  simp only [sliceNext,sliceBody,call,seq,read,pureValue,show (24 == 0) = false by decide,
    Bool.false_eq_true,↓reduceIte,requirePtr,nn,w.bound,true_and,beq_iff_eq]
  by_cases ne : d.first = d.middle
  · simp only [ne,↓reduceIte,stop]
  · have bound := w.fits ne
    have room := Nat.lt_of_le_of_lt bound w.bound
    simp [ne,pureValue,offset,bound,room,write,reference,w.nonnull,w.align,bumped]

theorem enum_none (e : Parameters) {d t} (h : e.inner d = .ok t none) :
    enumBody e d = .ok t none := by
  simp only [enumBody,call,seq,question,h,stop]

theorem enum_some (e : Parameters) {d t p} (h : e.inner d = .ok t (some p)) :
    enumBody e d = if t.last+1 < 2^64 then
      .ok {t with last := t.last+1} (some (t.last,p)) else .overflow t := by
  simp only [enumBody,call,seq,question,h,pureValue,read,checkedCount]
  by_cases room : t.last+1 < 2^64 <;> simp only [room,↓reduceIte]

theorem exhausted (d : Triple) (w : Window d) (endPos : d.first = d.middle) :
    enumerate d = .ok d none := by
  apply enum_none
  change sliceNext d = _
  simp only [slice_eval d w,endPos,↓reduceIte]

theorem yielded (d : Triple) (w : Window d) (more : d.first ≠ d.middle)
    (room : d.last+1 < 2^64) :
    enumerate d = .ok {bumped d with last := d.last+1} (some (d.last,d.first)) := by
  let e : Parameters := ⟨24,sliceNext⟩
  have got : sliceNext d = .ok (bumped d) (some d.first) := by
    simp only [slice_eval d w,more,↓reduceIte]
  have step := enum_some e got
  simp only [bumped,room,↓reduceIte] at step
  exact step

theorem panic (d : Triple) (w : Window d) (more : d.first ≠ d.middle)
    (full : d.last = 2^64-1) : enumerate d = .overflow (bumped d) := by
  let e : Parameters := ⟨24,sliceNext⟩
  have got : sliceNext d = .ok (bumped d) (some d.first) := by
    simp only [slice_eval d w,more,↓reduceIte]
  have step := enum_some e got
  have noRoom : ¬d.last+1 < 2^64 := by omega
  simp only [bumped,noRoom,↓reduceIte] at step
  exact step

/-- The inner Option<&T> returns the nullable address in x0. The outer
Option<(usize, &T)> uses x1 for the niche and leaves x0 unspecified on
None. The linked panic edge receives its location in x0. -/
def sliceABI : Outcome (Option Nat) → Result
  | .ok t none => .returned t (.word 0) .unknown
  | .ok t (some p) => .returned t (.word p) .unknown
  | _ => .invalid

def enumABI : Outcome (Option (Nat × Nat)) → Result
  | .ok t none => .returned t .unknown (.word 0)
  | .ok t (some (n,p)) => .returned t (.word n) (.word p)
  | .overflow t => .panic t (.word 16384)
  | _ => .invalid

theorem slice (d : Triple) (w : Window d) :
    execute 0 d = sliceABI (sliceNext d) := by
  rw [execute,IteratorMachine.slice,IteratorMachine.eval,slice_eval d w]
  simp only [beq_iff_eq]
  split
  · rfl
  · rename_i ne
    have room := Nat.lt_of_le_of_lt (w.fits ne) w.bound
    simp only [IteratorMachine.bump,Nat.mod_eq_of_lt room]
    rfl

theorem rust (d : Triple) (w : Window d) :
    IteratorFrames.rust d = enumABI (enumerate d) := by
  rw [IteratorFrames.rust]
  split
  · rename_i eq
    rw [exhausted d w eq]; rfl
  · rename_i ne
    by_cases room : d.last + 1 < 2^64
    · rw [yielded d w ne room]
      simp only [room,↓reduceIte]; rfl
    · have limit := w.count
      rw [panic d w ne (by omega)]
      simp only [room,↓reduceIte]; rfl

theorem next (d : Triple) (w : Window d) : execute 26 d = enumABI (enumerate d) :=
  (IteratorFrames.next d w.nonnull w.count (fun ne =>
    Nat.lt_of_le_of_lt (w.fits ne) w.bound)).trans (rust d w)


/- The transparent pointer wrappers in the Vec path carry a single
address. Casting the element type leaves this address unchanged. -/
structure Pointer where
  addr : Nat

structure OwnedPtr where
  pointer : Pointer

structure Inner where
  ptr : OwnedPtr
  cap : Nat

structure Raw where
  inner : Inner

structure Buffer where
  buf : Raw
  len : Nat

structure Wide where
  data : Pointer
  size : Nat

structure Slice where
  start : Nat
  length : Nat
  deriving DecidableEq, Repr

def vec (d : Triple) : Buffer := ⟨⟨⟨⟨⟨d.middle⟩⟩,d.first⟩⟩,d.last⟩
def borrow (raw : Wide) : Slice := ⟨raw.data.addr,raw.size⟩

section
declare_syntax_cat rsVecE
local syntax ident : rsVecE
local syntax "unsafe" "{" rsVecE "}" : rsVecE
local syntax "mem::transmute" "::" "<" "Self" "," "*" "mut" "T" ">" "(" rsVecE ")" : rsVecE
local syntax "transmute" "(" rsVecE ")" : rsVecE
local syntax "Unique" "{" "pointer" ":" rsVecE "," "_marker" ":" "PhantomData" "}" : rsVecE
local syntax "core::intrinsics::aggregate_raw_ptr" "::" "<" "*" "const" "[" "T" "]" "," "_" "," "_" ">" "(" rsVecE "," rsVecE ")" : rsVecE
local syntax:90 rsVecE:90 ".ptr" : rsVecE
local syntax:90 rsVecE:90 ".pointer" : rsVecE
local syntax:90 rsVecE:90 ".inner" : rsVecE
local syntax:90 rsVecE:90 ".buf" : rsVecE
local syntax:90 rsVecE:90 ".len" : rsVecE
local syntax:90 rsVecE:90 ".cast" "(" ")" : rsVecE
local syntax:90 rsVecE:90 ".as_ptr" "(" ")" : rsVecE
local syntax:90 rsVecE:90 ".ptr" "(" ")" : rsVecE
local syntax:90 rsVecE:90 ".as_non_null_ptr" "(" ")" : rsVecE
local syntax:90 rsVecE:90 ".non_null" "::" "<" "T" ">" "(" ")" : rsVecE
local syntax:90 rsVecE:90 ".as_slice" "(" ")" : rsVecE
local syntax:80 "&*" rsVecE:80 : rsVecE
local syntax:70 rsVecE:70 "as" "*" "mut" "U" : rsVecE
local syntax "vExpr!" "{" rsVecE "}" : term
local macro_rules
  | `(vExpr!{ $i:ident }) => `($i)
  | `(vExpr!{ unsafe { $x:rsVecE } }) => `(vExpr!{ $x })
  | `(vExpr!{ mem::transmute::<Self, *mut T>($x:rsVecE) }) => `(vExpr!{ $x })
  | `(vExpr!{ transmute($x:rsVecE) }) => `(vExpr!{ $x })
  | `(vExpr!{ Unique { pointer: $x:rsVecE, _marker: PhantomData } }) =>
    `(OwnedPtr.mk (vExpr!{ $x }))
  | `(vExpr!{ core::intrinsics::aggregate_raw_ptr::< *const [T], _, _>($p:rsVecE,$n:rsVecE) }) =>
    `(Wide.mk (vExpr!{ $p }) (vExpr!{ $n }))
  | `(vExpr!{ $x:rsVecE .ptr }) => `(Inner.ptr (vExpr!{ $x }))
  | `(vExpr!{ $x:rsVecE .pointer }) => `(OwnedPtr.pointer (vExpr!{ $x }))
  | `(vExpr!{ $x:rsVecE .inner }) => `(Raw.inner (vExpr!{ $x }))
  | `(vExpr!{ $x:rsVecE .buf }) => `(Buffer.buf (vExpr!{ $x }))
  | `(vExpr!{ $x:rsVecE .len }) => `(Buffer.len (vExpr!{ $x }))
  | `(vExpr!{ $x:rsVecE .cast() }) => `((vExpr!{ $x }).retype)
  | `(vExpr!{ $x:rsVecE .as_ptr() }) => `((vExpr!{ $x }).asPtr)
  | `(vExpr!{ $x:rsVecE .ptr() }) => `((vExpr!{ $x }).toPtr)
  | `(vExpr!{ $x:rsVecE .as_non_null_ptr() }) => `((vExpr!{ $x }).asNonNull)
  | `(vExpr!{ $x:rsVecE .non_null::<T>() }) => `((vExpr!{ $x }).nonNull)
  | `(vExpr!{ $x:rsVecE .as_slice() }) => `((vExpr!{ $x }).asSlice)
  | `(vExpr!{ &*$x:rsVecE }) => `(borrow (vExpr!{ $x }))
  | `(vExpr!{ $x:rsVecE as *mut U }) => `(vExpr!{ $x })

-- BEGIN iterator-source vec
def Pointer.asPtr (self : Pointer) : Pointer := vExpr!{
    unsafe { mem::transmute::<Self, *mut T>(self) }
  }

def Pointer.retype (self : Pointer) : Pointer := vExpr!{
    unsafe { transmute(self .as_ptr() as *mut U) }
  }

def OwnedPtr.asNonNull (self : OwnedPtr) : Pointer := vExpr!{
    self .pointer
  }

def OwnedPtr.retype (self : OwnedPtr) : OwnedPtr := vExpr!{
    Unique { pointer: self .pointer .cast(), _marker: PhantomData }
  }

def Inner.nonNull (self : Inner) : Pointer := vExpr!{
    self .ptr .cast() .as_non_null_ptr()
  }

def Inner.toPtr (self : Inner) : Pointer := vExpr!{
    self .non_null::<T>() .as_ptr()
  }

def Raw.toPtr (self : Raw) : Pointer := vExpr!{
    self .inner .ptr()
  }

def Buffer.asPtr (self : Buffer) : Pointer := vExpr!{
    self .buf .ptr()
  }

def Buffer.asSlice (self : Buffer) : Slice := vExpr!{
    unsafe {
        &*core::intrinsics::aggregate_raw_ptr::< *const [T], _, _>(self .as_ptr(), self .len)
    }
  }

def Buffer.deref (self : Buffer) : Slice := vExpr!{
    self .as_slice()
  }
-- END iterator-source vec
end

theorem raw_pointer (d : Triple) : (vec d).asPtr.addr = d.middle := rfl

theorem as_slice (d : Triple) : (vec d).asSlice = ⟨d.middle,d.last⟩ := rfl

def sliceReturn (d : Triple) (s : Slice) : Result :=
  .returned d (.word s.start) (.word s.length)

theorem deref (d : Triple) : execute 68 d = sliceReturn d ((vec d).deref) := by
  rw [IteratorMachine.deref]
  rfl

/- Transfer the local equalities to every frame of an input bundle.
This fold only traverses descriptors. Verification of earlier payloads
remains the responsibility of the enclosing bundle loop. -/
open DecodedHeap (Header header)
open ReturnBytes (Memory)
open BundleCall (Input)

def resume (d : Triple) : Option Triple :=
  match enumerate d with
  | .ok t (some _) => some t
  | _ => none

def scan (h : Header) : Nat → Option Triple
  | 0 => some (IteratorFrames.cursor h 0)
  | n+1 => (scan h n).bind resume

theorem advances (d : Triple) (w : Window d) : IteratorFrames.resume d = resume d := by
  rw [IteratorFrames.resume,next d w,resume]
  cases enumerate d with
  | ok t v => cases v <;> rfl
  | _ => rfl

theorem scan_eq {h : Header} (v : IteratorFrames.Valid h) (i : Nat) :
    IteratorFrames.advance h i = scan h i := by
  induction i with
  | zero => rfl
  | succ i ih =>
    rw [IteratorFrames.advance,scan,← ih,IteratorFrames.advance_eq v]
    split
    · rename_i inside
      exact advances _ (window v inside)
    · rfl

def view (m : Memory) (n p : Nat) : Option (Input UInt64) := do
  let h ← header m p
  let s := (vec (IteratorFrames.descriptor h)).deref
  let budget ← ReportDrop.word m 0x12000
  return ⟨n.toUInt64,p.toUInt64,s.start.toUInt64,s.length.toUInt64,budget.toUInt64⟩

def issue (m : Memory) (d : Triple) : Option (Input UInt64) :=
  match enumerate d with
  | .ok _ (some (n,p)) => view m n p
  | _ => none

def registers (m : Memory) (outer i : Nat) : Option (Input UInt64) := do
  let h ← header m outer
  let d ← scan h i
  issue m d

theorem view_eq (m : Memory) (n p : Nat) : IteratorFrames.borrow m n p = view m n p := by
  simp only [IteratorFrames.borrow,IteratorMachine.deref]
  rfl

theorem issue_eq (m : Memory) (d : Triple) (w : Window d) :
    (match execute 26 d with
      | .returned _ (.word n) (.word p) => IteratorFrames.borrow m n p
      | _ => none) = issue m d := by
  rw [next d w,issue]
  cases enumerate d with
  | ok t v =>
    cases v with
    | none => rfl
    | some pair => exact view_eq m pair.1 pair.2
  | _ => rfl

theorem registers_eq {m : Memory} {outer h} (readOuter : header m outer = some h)
    (v : IteratorFrames.Valid h) (i : Nat) :
    IteratorFrames.registers m outer i = registers m outer i := by
  simp only [IteratorFrames.registers,registers,readOuter,bind,Option.bind_some,
    ← scan_eq v,IteratorFrames.advance_eq v]
  split
  · rename_i inside
    exact issue_eq m _ (window v inside)
  · rfl

theorem position {m : Memory} {outer h frames l}
    (ok : IteratorFrames.Stored m outer h frames l) {i x}
    (issued : registers m outer i = some x) :
    i < frames.length ∧ x.ordinal.toNat = i ∧ x.frame.toNat = h.pointer+24*i ∧
      ∃ bs, frames[i]? = some bs ∧ BundleVerify.Supplied x m bs l := by
  rw [← registers_eq ok.array ok.valid] at issued
  exact IteratorFrames.position ok issued

end Fastpq.Security.IteratorSource
