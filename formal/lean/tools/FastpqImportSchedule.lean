import FastpqImportCalls

/-! Record every BL encountered during three short hash updates and final padding.
The log includes the routine, instruction index and fetched word, even for
a zero-length copy. Erasing it preserves each original interpreter. -/

namespace Fastpq.Security.ImportSchedule
open ImportCalls (Site)
open NoritoProof (Bytes)
set_option maxRecDepth 32768
set_option maxHeartbeats 4000000

abbrev Log := List (Nat × Nat × Nat)

def record (entry pc op : Nat) (log : Log) : Log :=
  if op / 2^26 = 37 then log ++ [(entry,pc,op)] else log

def body (site : Site) := match site with
  | .first | .next => ContextUpdate.text
  | .clear | .trailer => ContextPad.text

def event (site : Site) : Nat × Nat × Nat :=
  let code := body site
  let i := ImportCalls.index site
  (ImportCalls.routine site,i,code[i]!)

def sites : List Site := [.next,.first,.next,.first,.next,.clear,.trailer]

section
open ContextUpdate

def update (code : List Nat) (src : Bytes) (span : Nat) (lost : Nat → Scratch)
    (r : CPU) (log : Log) : Nat → Option (Receipt × Log)
  | 0 => none
  | n+1 => do
    let w ← code[r.pc]?
    if w = 0xd65f03c0 then return (⟨r.sp,r.s,r.mem,r.transfers⟩,log)
    let t ← step src span lost r w
    update code src span lost t (record entry r.pc w log) n

theorem eraseUpdate (code : List Nat) (src : Bytes) (span : Nat) (lost : Nat → Scratch)
    (r : CPU) (log : Log) (fuel : Nat) :
    (update code src span lost r log fuel).map Prod.fst = run code src span lost r fuel := by
  induction fuel generalizing r log with
  | zero => rfl
  | succ n ih =>
    rw [update,run]
    cases code[r.pc]? with
    | none => rfl
    | some w =>
      simp only [Option.bind_eq_bind,Option.bind_some]
      by_cases e : w = 0xd65f03c0
      · simp only [e,↓reduceIte]; rfl
      simp only [e,↓reduceIte]
      cases step src span lost r w with
      | none => rfl
      | some t => exact ih _ _

def sitesAt (used : Nat) : List Site :=
  if used = 0 then [.next] else [.first,.next]

def Short : Prop :=
  ∀ (iv buf : Bytes) (used : Nat) (count : UInt64) (src : Bytes) (s : Saved)
    (lost : Nat → Scratch) (log : Log), used = 0 ∨ used = 32 ∨ used = 64 →
    update text src 32 lost (start ⟨iv,buf,used,count⟩ s 32) log 50 =
      some (⟨192,s,applied ⟨iv,buf,used,count⟩ src,trace used⟩,log ++ (sitesAt used).map event)

private theorem tick (op : Nat) (src : Bytes) (lost : Nat → Scratch) (r : CPU) (log : Log)
    (n : Nat) (atPC : text[r.pc]? = some op) (next : op ≠ 0xd65f03c0) :
    update text src 32 lost r log (n+1) =
      (step src 32 lost r op).bind fun u =>
        update text src 32 lost u (record entry r.pc op log) n := by
  rw [update,atPC]
  simp only [Option.bind_eq_bind,Option.bind_some,next,↓reduceIte] <;> rfl

local macro "advance " : tactic => `(tactic| (
  rw [tick _ _ _ _ _ _ (by rfl) (by decide)]
  simp +decide only [step,start,bl,Option.bind_some,Option.bind_eq_bind,guard,pure,Pure.pure,↓reduceIte,
    Nat.reduceAdd,Nat.reduceSub,Nat.reducePow,Nat.reduceMod,Nat.reduceAnd,Nat.reduceOr,Nat.reduceMul,
    record,Nat.reduceDiv]))

theorem short : Short := by
  intro iv buf used count src s lost log pos
  rcases pos with rfl|rfl|rfl
  · iterate 32 advance
    rfl
  · iterate 49 advance
    rw [List.append_assoc log]
    rfl
  · iterate 49 advance
    rw [List.append_assoc log]
    rfl
end

section
open ContextPad

def pad (code : List Nat) (suffix : Bytes) (len : Nat) (r : CPU) (log : Log) :
    Nat → Option (CPU × Log)
  | 0 => some (r,log)
  | n+1 => do
    guard r.returned.isNone
    let w ← code[r.pc]?
    let t ← step suffix len r w
    pad code suffix len t (record entry r.pc w log) n

theorem erasePad (code : List Nat) (suffix : Bytes) (len : Nat) (r : CPU)
    (log : Log) (fuel : Nat) :
    (pad code suffix len r log fuel).map Prod.fst = run code suffix len r fuel := by
  induction fuel generalizing r log with
  | zero => rfl
  | succ n ih =>
    rw [pad,run]
    cases r.returned.isNone with
    | false => simp only [guard,↓reduceIte,Bool.false_eq_true];rfl
    | true =>
      simp only [guard,↓reduceIte,Option.bind_eq_bind,Option.pure_def,Option.bind_some]
      cases code[r.pc]? with
      | none => rfl
      | some w =>
        simp only [Option.bind_some]
        cases step suffix len r w with
        | none => rfl
        | some t => exact ih _ _

def finish (buf : Bytes) (used : Nat) (suffix : Bytes) (len : Nat)
    (saved : Saved) (clobber : Nat → Scratch) (log : Log) : Option (Effect × Log) := do
  let (r,out) ← pad text suffix len {buf,used,x2 := len,saved,clobber} log 50
  let ret ← r.returned
  let data ← output r
  return (⟨r.buf,r.used,data,r.saved,r.sp,ret⟩,out)

def Padding : Prop :=
  ∀ (buf suffix : Bytes) (saved : Saved) (clobber : Nat → Scratch) (log : Log),
    finish buf 96 suffix 16 saved clobber log =
      some (⟨writes buf suffix,0,0 :: collect (writes buf suffix),saved,caller,saved.x30⟩,
        log ++ [event .clear,event .trailer])

theorem padding : Padding := by
  intro buf suffix saved clobber log
  rw [show log ++ [event .clear,event .trailer] = (log ++ [event .clear]) ++ [event .trailer]
    from (List.append_assoc log [event .clear] [event .trailer]).symm]
  rfl
end

/-- Incoming register values and independent scratch contents for each invocation. -/
structure Registers where
  saved : Nat → ContextUpdate.Saved
  scratch : Nat → Nat → ContextUpdate.Scratch
  finalSaved : ContextPad.Saved
  finalScratch : Nat → ContextPad.Scratch

def feed (m : ContextUpdate.Memory) (src : Bytes) (regs : Registers) (i : Nat) (log : Log) :=
  update ContextUpdate.text src src.length (regs.scratch i)
    (ContextUpdate.start m (regs.saved i) src.length) log 50

/-- Each call consumes the memory and log returned by its predecessor. -/
def run (iv buf : Bytes) (count : UInt64) (a b c suffix : Bytes) (regs : Registers) :
    Option (ContextPad.Effect × Log) := do
  let (r₁,l₁) ← feed ⟨iv,buf,0,count⟩ a regs 0 []
  let (r₂,l₂) ← feed r₁.mem b regs 1 l₁
  let (r₃,l₃) ← feed r₂.mem c regs 2 l₂
  finish r₃.mem.buf r₃.mem.used suffix suffix.length regs.finalSaved regs.finalScratch l₃

def Schedule : Prop :=
  ∀ (iv buf : Bytes) (count : UInt64) (a b c suffix : Bytes) (regs : Registers),
    a.length = 32 → b.length = 32 → c.length = 32 → suffix.length = 16 →
    let m₁ := ContextUpdate.applied ⟨iv,buf,0,count⟩ a
    let m₂ := ContextUpdate.applied m₁ b
    let m₃ := ContextUpdate.applied m₂ c
    let padded := ContextPad.writes m₃.buf suffix
    run iv buf count a b c suffix regs =
      some (⟨padded,0,0 :: ContextPad.collect padded,regs.finalSaved,ContextPad.caller,
        regs.finalSaved.x30⟩,sites.map event)

private theorem call (m : ContextUpdate.Memory) (src : Bytes) (regs : Registers)
    (i : Nat) (log : Log) (width : src.length = 32)
    (pos : m.used = 0 ∨ m.used = 32 ∨ m.used = 64) :
    feed m src regs i log =
      some (⟨192,regs.saved i,ContextUpdate.applied m src,ContextUpdate.trace m.used⟩,
        log ++ (sitesAt m.used).map event) := by
  rw [feed,width]
  exact short _ _ _ _ _ _ _ _ pos

theorem schedule : Schedule := by
  intro iv buf count a b c suffix regs ha hb hc hs
  simp only [run,Option.bind_eq_bind,hs]
  rw [call _ _ _ _ _ ha (.inl rfl),Option.bind_some]
  rw [call _ _ _ _ _ hb (.inr (.inl rfl)),Option.bind_some]
  rw [call _ _ _ _ _ hc (.inr (.inr rfl)),Option.bind_some]
  exact padding _ _ _ _ _

theorem linked (site : Site) (slide : Nat) :
    ImportCalls.decode slide site (body site) =
      some (slide + ImportResolve.pc (ImportCalls.symbol site)) := by
  cases site <;> rfl

/-- Unrecognized branch events cannot disappear during classification. -/
def identify (raw : Nat × Nat × Nat) : Option Site :=
  [.first,.next,.clear,.trailer].find? fun site => event site == raw

theorem identifyAll (xs : List Site) : (xs.map event).mapM identify = some xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    have h : identify (event x) = some x := by cases x <;> rfl
    rw [List.map_cons,List.mapM_cons,h,ih]
    rfl

def Reached : Prop :=
  ∀ (iv buf : Bytes) (count : UInt64) (a b c suffix : Bytes) (regs : Registers),
    a.length = 32 → b.length = 32 → c.length = 32 → suffix.length = 16 →
    ((run iv buf count a b c suffix regs).bind fun r => r.2.mapM identify) = some sites

theorem reached : Reached := by
  intro iv buf count a b c suffix regs ha hb hc hs
  rw [schedule _ _ _ _ _ _ _ _ ha hb hc hs,Option.bind_some]
  exact identifyAll sites

structure Checked : Prop where
  updates : ∀ code src span lost r log fuel,
    (update code src span lost r log fuel).map Prod.fst = ContextUpdate.run code src span lost r fuel
  pads : ∀ code suffix len r log fuel,
    (pad code suffix len r log fuel).map Prod.fst = ContextPad.run code suffix len r fuel
  short : Short
  padding : Padding
  schedule : Schedule
  reached : Reached
  linked : ∀ site slide, ImportCalls.decode slide site (body site) =
    some (slide + ImportResolve.pc (ImportCalls.symbol site))

theorem checked : Checked := ⟨eraseUpdate,erasePad,short,padding,schedule,reached,linked⟩

end Fastpq.Security.ImportSchedule
