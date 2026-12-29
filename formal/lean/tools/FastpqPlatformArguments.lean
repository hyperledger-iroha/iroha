import FastpqImportSchedule

/-! The update interpreter already records X0, X1 and X2 in its transfer
receipt. Record the same registers before each BL in the padding callee.
Keep its branch log and prove that deleting the argument log recovers
exactly the original interpreter, even on failed or truncated runs. -/
namespace Fastpq.Security.PlatformArguments
open NoritoProof (Bytes)
open ImportSchedule (Registers Log event sites)
set_option maxRecDepth 32768
set_option maxHeartbeats 1200000

abbrev Triple := Nat × Nat × Nat

section
open ContextPad

def record (r : CPU) (op : Nat) (args : Log) : Log :=
  if op / 2^26 = 37 then args ++ [(r.x0,r.x1,r.x2)] else args

def pad (code : List Nat) (suffix : Bytes) (len : Nat) (r : CPU) (log args : Log) :
    Nat → Option ((CPU × Log) × Log)
  | 0 => some ((r,log),args)
  | n+1 => do
    guard r.returned.isNone
    let w ← code[r.pc]?
    let t ← step suffix len r w
    pad code suffix len t (ImportSchedule.record entry r.pc w log) (record r w args) n

theorem erasePad (code : List Nat) (suffix : Bytes) (len : Nat) (r : CPU)
    (log args : Log) (fuel : Nat) :
    (pad code suffix len r log args fuel).map Prod.fst =
      ImportSchedule.pad code suffix len r log fuel := by
  induction fuel generalizing r log args with
  | zero => rfl
  | succ n ih =>
    rw [pad,ImportSchedule.pad]
    cases r.returned.isNone with
    | false => simp only [guard,↓reduceIte,Bool.false_eq_true]; rfl
    | true =>
      simp only [guard,↓reduceIte,Option.bind_eq_bind,Option.pure_def,Option.bind_some]
      cases code[r.pc]? with
      | none => rfl
      | some w =>
        simp only [Option.bind_some]
        cases step suffix len r w with
        | none => rfl
        | some t => exact ih _ _ _

theorem original (code : List Nat) (suffix : Bytes) (len : Nat) (r : CPU)
    (log args : Log) (fuel : Nat) :
    ((pad code suffix len r log args fuel).map Prod.fst).map Prod.fst =
      ContextPad.run code suffix len r fuel := by
  rw [erasePad,ImportSchedule.erasePad]

def finish (buf : Bytes) (used : Nat) (suffix : Bytes) (len : Nat)
    (saved : Saved) (clobber : Nat → Scratch) (log : Log) :
    Option ((Effect × Log) × Log) := do
  let ((r,out),args) ← pad text suffix len {buf,used,x2 := len,saved,clobber} log [] 50
  let ret ← r.returned
  let data ← output r
  return ((⟨r.buf,r.used,data,r.saved,r.sp,ret⟩,out),args)

theorem eraseFinish (buf : Bytes) (used : Nat) (suffix : Bytes) (len : Nat)
    (saved : Saved) (clobber : Nat → Scratch) (log : Log) :
    (finish buf used suffix len saved clobber log).map Prod.fst =
      ImportSchedule.finish buf used suffix len saved clobber log := by
  rw [finish,ImportSchedule.finish,← erasePad _ _ _ _ _ []]
  cases pad text suffix len {buf,used,x2 := len,saved,clobber} log [] 50 with
  | none => rfl
  | some q =>
    obtain ⟨⟨r,out⟩,args⟩ := q
    simp only [Option.bind_eq_bind,Option.bind_some,Option.map_some]
    cases r.returned <;> cases output r <;> rfl

def padArgs : Log := [(buffer+97,15,16),(buffer+112,trailer,16)]

def Padding : Prop :=
  ∀ (buf suffix : Bytes) (saved : Saved) (clobber : Nat → Scratch) (log : Log),
    finish buf 96 suffix 16 saved clobber log =
      some ((⟨writes buf suffix,0,0 :: collect (writes buf suffix),saved,caller,saved.x30⟩,
        log ++ [event .clear,event .trailer]),padArgs)

theorem padding : Padding := by
  intro buf suffix saved clobber log
  rw [show log ++ [event .clear,event .trailer] = (log ++ [event .clear]) ++ [event .trailer]
    from (List.append_assoc log [event .clear] [event .trailer]).symm]
  rfl

end

def traced (iv buf : Bytes) (count : UInt64) (a b c suffix : Bytes) (regs : Registers) :
    Option ((ContextPad.Effect × Log) × Log) := do
  let (r₁,l₁) ← ImportSchedule.feed ⟨iv,buf,0,count⟩ a regs 0 []
  let (r₂,l₂) ← ImportSchedule.feed r₁.mem b regs 1 l₁
  let (r₃,l₃) ← ImportSchedule.feed r₂.mem c regs 2 l₂
  let (out,params) ← finish r₃.mem.buf r₃.mem.used suffix suffix.length regs.finalSaved regs.finalScratch l₃
  return (out,r₁.transfers ++ r₂.transfers ++ r₃.transfers ++ params)

theorem erase (iv buf : Bytes) (count : UInt64) (a b c suffix : Bytes) (regs : Registers) :
    (traced iv buf count a b c suffix regs).map Prod.fst =
      ImportSchedule.run iv buf count a b c suffix regs := by
  rw [traced,ImportSchedule.run]
  simp only [Option.bind_eq_bind]
  cases ImportSchedule.feed ⟨iv,buf,0,count⟩ a regs 0 [] with
  | none => rfl
  | some x =>
    obtain ⟨x,l⟩ := x
    simp only [Option.bind_some]
    cases ImportSchedule.feed x.mem b regs 1 l with
    | none => rfl
    | some y =>
      obtain ⟨y,m⟩ := y
      simp only [Option.bind_some]
      cases ImportSchedule.feed y.mem c regs 2 m with
      | none => rfl
      | some z =>
        obtain ⟨z,n⟩ := z
        simp only [Option.bind_some]
        rw [← eraseFinish]
        cases finish z.mem.buf z.mem.used suffix suffix.length regs.finalSaved regs.finalScratch n <;> rfl

def rawArgs : List Triple :=
  [(64,0,32),(96,0,32),(64,32,0),(128,0,32),(64,32,0),
    (ContextPad.buffer+97,15,16),(ContextPad.buffer+112,ContextPad.trailer,16)]

def args : List Triple :=
  [(64,0,32),(96,0,32),(64,32,0),(128,0,32),(64,32,0),
    (ContextPad.buffer+97,15,0),(ContextPad.buffer+112,ContextPad.trailer,16)]

/-- X2 still holds 16 at the two-argument bzero entry. Mask only that
unused position, identifying the site from the recorded BL. -/
def normalize (site : Triple) (x : Triple) : Triple :=
  if site == event .clear then (x.1,x.2.1,0) else x

def run (iv buf : Bytes) (count : UInt64) (a b c suffix : Bytes) (regs : Registers) :
    Option (List Triple) := do
  let ((_,calls),xs) ← traced iv buf count a b c suffix regs
  guard (calls.length = xs.length)
  return List.zipWith normalize calls xs

private theorem call (m : ContextUpdate.Memory) (src : Bytes) (regs : Registers)
    (i : Nat) (log : Log) (width : src.length = 32)
    (pos : m.used = 0 ∨ m.used = 32 ∨ m.used = 64) :
    ImportSchedule.feed m src regs i log =
      some (⟨192,regs.saved i,ContextUpdate.applied m src,ContextUpdate.trace m.used⟩,
        log ++ (ImportSchedule.sitesAt m.used).map event) := by
  rw [ImportSchedule.feed,width]
  exact ImportSchedule.short _ _ _ _ _ _ _ _ pos

def Raw : Prop :=
  ∀ (iv buf : Bytes) (count : UInt64) (a b c suffix : Bytes) (regs : Registers),
    a.length = 32 → b.length = 32 → c.length = 32 → suffix.length = 16 →
    ∃ effect, traced iv buf count a b c suffix regs = some ((effect,sites.map event),rawArgs)

theorem raw : Raw := by
  intro iv buf count a b c suffix regs ha hb hc hs
  simp only [traced,Option.bind_eq_bind,hs]
  rw [call _ _ _ _ _ ha (.inl rfl),Option.bind_some]
  rw [call _ _ _ _ _ hb (.inr (.inl rfl)),Option.bind_some]
  rw [call _ _ _ _ _ hc (.inr (.inr rfl)),Option.bind_some]
  simp only [ContextUpdate.applied,Nat.reduceAdd]
  rw [padding,Option.bind_some]
  exact ⟨_,rfl⟩

def Reached : Prop :=
  ∀ (iv buf : Bytes) (count : UInt64) (a b c suffix : Bytes) (regs : Registers),
    a.length = 32 → b.length = 32 → c.length = 32 → suffix.length = 16 →
    run iv buf count a b c suffix regs = some args

theorem reached : Reached := by
  intro iv buf count a b c suffix regs ha hb hc hs
  obtain ⟨e,eq⟩ := raw iv buf count a b c suffix regs ha hb hc hs
  rw [run,eq]
  rfl

structure Checked : Prop where
  original : ∀ code suffix len r log params fuel,
    ((pad code suffix len r log params fuel).map Prod.fst).map Prod.fst =
      ContextPad.run code suffix len r fuel
  schedule : ∀ iv buf count a b c suffix regs,
    (traced iv buf count a b c suffix regs).map Prod.fst =
      ImportSchedule.run iv buf count a b c suffix regs
  raw : Raw
  reached : Reached

theorem checked : Checked := ⟨original,erase,raw,reached⟩

end Fastpq.Security.PlatformArguments
