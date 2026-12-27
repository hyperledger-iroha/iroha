import Fastpq.Security.ReportPayment

/-! Normal cleanup after the Ok store in verify_bound. The three returns
reload the saved registers from stack bytes. Each drop receives its own
stack argument. Only the result, saved registers and wrapper inputs must
survive these calls. The observer has a separate frame condition. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(

namespace Fastpq.Security.ReportExit
open Native.Abi (Relation)
open BodyDecoder (Code)
open BodyArguments (boundSP decodedSP closureSP wrapperSP entrySP resultSlot)
open ReturnBytes
open ReportExecution (expected snapshot)
open ReportMachine (Args)
open DecoderRefinement (bytesOf)
set_option maxRecDepth 16384
set_option maxHeartbeats 5000000

abbrev Calls := List (Nat × Nat × Nat)
abbrev Drop := Nat → Nat → Memory → Memory

def boundCalls : Calls :=
  [(1106,0x7ac6c,0x1bc8),(1110,0x7a8c0,0x1a10),(1114,0x3b9af0,0x16d0),
   (1117,0x73408,0x7e0),(1120,0x7a67c,0x360)]
def decodedCalls : Calls := [(60,0x7a83c,0x50)]
def closureCalls : Calls := [(118,0x7a1d8,0x228)]

/-- The SP and X0 offsets are relative to the current frame. Each BL
invalidates X0. The last LDP post-increments SP by 32. -/
def scan (r : Relation) (c : Code) : Nat → Nat → Nat → Option Nat → Calls →
    Option (Calls × Nat × Nat)
  | 0,_,_,_,_ => none
  | n+1,i,sp,arg,calls => do
    let word (j : Nat) := ((BodyLink.records c)[j]?).map (BodyLink.linked r)
    let w ← word i
    if w = 0xa9417bfd then
      guard (word (i+1) == some 0xa8c26ffc && word (i+2) == some 0xd65f03c0)
      return (calls.reverse,sp,sp+32)
    match ReportCode.decode (BodyLink.base r c+4*i) i w with
    | .plus 0 31 k => scan r c n (i+1) sp (some (sp+k)) calls
    | .plus 0 0 k => scan r c n (i+1) sp (some ((← arg)+k)) calls
    | .plus 31 31 k => scan r c n (i+1) (sp+k) arg calls
    | .call dst => scan r c n (i+1) sp none ((i,dst,← arg)::calls)
    | .jump j => scan r c n j sp arg calls
    | _ => none

def plan (r : Relation) (c : Code) :=
  scan r c 24 (match c with | .bound => 1104 | .decoded => 51 | .closure => 109) 0 none []

theorem cleanup (r : Relation) :
    plan r .bound = some (boundCalls,0x2940,0x2960) ∧
    plan r .decoded = some (decodedCalls,0x270,0x290) ∧
    plan r .closure = some (closureCalls,0x1490,0x14b0) := by
  cases r <;> exact ⟨rfl,rfl,rfl⟩

def protectedByte (p : Nat) : Prop :=
  (resultSlot ≤ p ∧ p < resultSlot+112) ∨
  (wrapperSP+8 ≤ p ∧ p < wrapperSP+32) ∨
  (decodedSP-32 ≤ p ∧ p < decodedSP) ∨ (closureSP-32 ≤ p ∧ p < closureSP) ∨
  (wrapperSP-32 ≤ p ∧ p < wrapperSP) ∨ (entrySP-32 ≤ p ∧ p < entrySP)

def Preserves (sp : Nat) (calls : Calls) (drop : Drop) :=
  ∀ i target off, (i,target,off) ∈ calls → ∀ m addr, protectedByte addr →
    drop target (sp+off) m addr = m addr

structure Clean (drop : Drop) : Prop where
  bound : Preserves boundSP boundCalls drop
  decoded : Preserves decodedSP decodedCalls drop
  closure : Preserves closureSP closureCalls drop

def cleanUp (sp : Nat) (calls : Calls) (drop : Drop) (m : Memory) :=
  calls.foldl (fun m e => drop e.2.1 (sp+e.2.2) m) m

theorem preserved {sp calls drop} (h : Preserves sp calls drop) (m : Memory)
    (p : Nat) (hp : protectedByte p) : cleanUp sp calls drop m p = m p := by
  induction calls generalizing m with
  | nil => rfl
  | cons e es ih =>
    obtain ⟨i,d,a⟩ := e
    exact (ih (fun j t k hj => h j t k (.tail _ hj)) (drop d (sp+a) m)).trans
      (h i d a (.head _) m p hp)

structure Registers where
  x28 : UInt64
  x27 : UInt64
  fp : UInt64
  lr : UInt64
  deriving DecidableEq

def registers (g : Registers) :=
  [g.x28.toNat,g.x27.toNat,g.fp.toNat,g.lr.toNat]

def pushed (g : Registers) (top : Nat) (ret : UInt64) :=
  {g with fp := (top-16).toUInt64,lr := ret}

structure Context where
  r : Relation
  slide : UInt64
  g : Registers
  out : UInt64
  relation : UInt64

def atBound (k : Context) := pushed k.g closureSP (BodyLink.pc k.slide k.r .decoded 51)
def atDecoded (k : Context) := pushed k.g wrapperSP (BodyLink.pc k.slide k.r .closure 109)
def atClosure (k : Context) :=
  pushed k.g entrySP (Link.LoadedImage.pc k.slide (Link.slot k.r .committed) 15)
def arguments (k : Context) := [k.out.toNat,k.relation.toNat,resultSlot]

def prepare (k : Context) (m : Memory) :=
  let save (m : Memory) (top : Nat) (g : Registers) :=
    ReportMemory.overlay m (top-32) (bytesOf (registers g))
  let a := save m entrySP k.g
  let b := ReportMemory.overlay a (wrapperSP+8) (bytesOf (arguments k))
  save (save (save b wrapperSP (atClosure k)) closureSP (atDecoded k)) decodedSP (atBound k)

structure Ready (k : Context) (m : Memory) : Prop where
  bound : Has m (decodedSP-32) (bytesOf (registers (atBound k)))
  decoded : Has m (closureSP-32) (bytesOf (registers (atDecoded k)))
  closure : Has m (wrapperSP-32) (bytesOf (registers (atClosure k)))
  inputs : Has m (wrapperSP+8) (bytesOf (arguments k))
  wrapper : Has m (entrySP-32) (bytesOf (registers k.g))

theorem prepared (k : Context) (m : Memory) : Ready k (prepare k m) := by
  unfold prepare
  constructor
  all_goals
    repeat' first | apply ReportMemory.placed | apply ReportMemory.retained
    all_goals simp only [width,registers,arguments,List.length_cons,List.length_nil]; decide

theorem protected_range {p : Nat} (h : protectedByte p) : decodedSP-32 ≤ p ∧ p < entrySP := by
  rcases h with h|h|h|h|h|h <;> exact ⟨Nat.le_trans (by decide) h.1,Nat.lt_of_lt_of_le h.2 (by decide)⟩

private theorem retain {m n : Memory} {p : Nat} {bs : List UInt8}
    (h : Has m p bs) (keep : ∀ i, i < bs.length → n (p+i) = m (p+i)) :
    Has n p bs := by
  intro i b hi
  rw [keep i (List.getElem?_eq_some_iff.mp hi).choose]
  exact h i b hi

theorem ready_keep {k : Context} {m n : Memory} (h : Ready k m)
    (keep : ∀ p, protectedByte p → (p < resultSlot ∨ resultSlot+112 ≤ p) → n p = m p) :
    Ready k n := by
  have reg {p : Nat} {bs : List UInt8} (stop : Nat)
      (live : ∀ j, (p ≤ j ∧ j < stop) → protectedByte j)
      (off : stop ≤ resultSlot ∨ resultSlot+112 ≤ p)
      (old : Has m p bs) (fits : p + bs.length ≤ stop) : Has n p bs := by
    apply retain old
    intro i hi
    have left := Nat.le_add_right p i
    have right := Nat.lt_of_lt_of_le (Nat.add_lt_add_left hi p) fits
    apply keep _ (live _ ⟨left,right⟩)
    exact off.imp (Nat.lt_of_lt_of_le right) (fun q => Nat.le_trans q left)
  refine ⟨reg decodedSP (fun _ e => .inr (.inr (.inl e))) (by decide) h.bound ?_,
    reg closureSP (fun _ e => .inr (.inr (.inr (.inl e)))) (by decide) h.decoded ?_,
    reg wrapperSP (fun _ e => .inr (.inr (.inr (.inr (.inl e))))) (by decide) h.closure ?_,
    reg (wrapperSP+32) (fun _ e => .inr (.inl e)) (by decide) h.inputs ?_,
    reg entrySP (fun _ e => .inr (.inr (.inr (.inr (.inr e))))) (by decide) h.wrapper ?_⟩
  all_goals rw [width]; exact Nat.le_refl _

def restore (m : Memory) (p : Nat) : Option Registers := do
  let [a,b,c,d] := DecoderRefinement.words (← load m p 32) | none
  return ⟨a.toUInt64,b.toUInt64,c.toUInt64,d.toUInt64⟩

theorem restored {m : Memory} {p : Nat} {g : Registers}
    (h : Has m p (bytesOf (registers g))) : restore m p = some g := by
  have l := (load_has _ _ _).mpr h
  rw [width] at l
  have ok : ∀ i ∈ registers g, i < 2^64 := by
    intro i hi
    simp [registers] at hi
    rcases hi with rfl|rfl|rfl|rfl <;> exact UInt64.toNat_lt _
  change load m p 32 = _ at l
  simp only [restore,l,bind,Option.bind_some,words_exact _ ok]
  simp only [registers,pure,Nat.toUInt64,UInt64.ofNat_toNat]

structure State where
  mem : Memory
  sp : Nat
  regs : Registers

def pop (r : Relation) (c : Code) (drop : Drop) (m : Memory) (sp : Nat) : Option State := do
  let (calls,save,top) ← plan r c
  let n := cleanUp sp calls drop m
  return ⟨n,sp+top,← restore n (sp+save)⟩

def leave (k : Context) (drop : Drop) (m : Memory) : Option State := do
  let a ← pop k.r .bound drop m boundSP
  guard (a.regs.lr == BodyLink.pc k.slide k.r .decoded 51)
  let b ← pop k.r .decoded drop a.mem a.sp
  guard (b.regs.lr == BodyLink.pc k.slide k.r .closure 109)
  let c ← pop k.r .closure drop b.mem b.sp
  guard (c.regs.lr == Link.LoadedImage.pc k.slide (Link.slot k.r .committed) 15)
  return c

def Stable (m n : Memory) := ∀ p, protectedByte p → n p = m p

theorem exit_ok {k : Context} {m : Memory} {drop : Drop}
    (safe : Clean drop) (h : Ready k m) :
    ∃ n, leave k drop m = some ⟨n,wrapperSP,atClosure k⟩ ∧ Stable m n := by
  let a := cleanUp boundSP boundCalls drop m
  let b := cleanUp decodedSP decodedCalls drop a
  let c := cleanUp closureSP closureCalls drop b
  have sa : Stable m a := preserved safe.bound m
  have sb : Stable m b := fun p hp => (preserved safe.decoded a p hp).trans (sa p hp)
  have sc : Stable m c := fun p hp => (preserved safe.closure b p hp).trans (sb p hp)
  have ra := restored (ready_keep (n := a) h (fun p hp _ => sa p hp)).bound
  have rb := restored (ready_keep (n := b) h (fun p hp _ => sb p hp)).decoded
  have rc := restored (ready_keep (n := c) h (fun p hp _ => sc p hp)).closure
  have pa : pop k.r .bound drop m boundSP = some ⟨a,decodedSP,atBound k⟩ := by
    rw [pop,(cleanup k.r).1]
    change (restore a (decodedSP-32)).bind _ = _
    rw [ra]; rfl
  have pb : pop k.r .decoded drop a decodedSP = some ⟨b,closureSP,atDecoded k⟩ := by
    rw [pop,(cleanup k.r).2.1]
    change (restore b (closureSP-32)).bind _ = _
    rw [rb]; rfl
  have pc : pop k.r .closure drop b closureSP = some ⟨c,wrapperSP,atClosure k⟩ := by
    rw [pop,(cleanup k.r).2.2]
    change (restore c (wrapperSP-32)).bind _ = _
    rw [rc]; rfl
  refine ⟨c,?_,sc⟩
  simp [leave,pa,pb,pc,atBound,atDecoded,atClosure,pushed,guard]

/-- Execute the linked wrapper with symbolic ABI arguments. The
fourteen words at memcpy are the body words in the original order. -/
def wrapper (r : Relation) :=
  Native.Abi.run (Link.program r .committed) 53 0 {}

theorem wrapper_path (r : Relation) :
    (wrapper r).map (fun s => (s.r 31,s.r 30,s.r 29,s.r 28,s.r 27,
      s.log.head?,Native.Abi.words s (.arg 8) 14)) =
      some (.sp 4096,.arg 30,.arg 29,.arg 28,.arg 27,
        some (.copy,[.arg 8,.sp (4096-0x190+0x30),.num 112]),Native.Abi.outputs .body 14) := by
  cases r <;> rfl

def wrapperArgs (r : Relation) : Option (List Native.Abi.Event) :=
  (wrapper r).map fun s => s.log.reverse

open Native.Abi (outputs)
def events : List Native.Abi.Event :=
  [(.body,[.arg 0,.arg 1,.arg 2,.arg 3]),
    (.borrow,outputs .body 14),(.work,outputs .borrow 2),(.erase,outputs .work 10),
    (.observe,.arg 0 :: outputs .erase 10),
    (.copy,[.arg 8,.sp (4096-0x190+0x30),.num 112])]

theorem wrapper_events (r : Relation) : wrapperArgs r = some events := by cases r <;> rfl

def loadArgs (m : Memory) :=
  (load m (wrapperSP+8) 24).map DecoderRefinement.words

theorem loaded_args {k : Context} {m : Memory} (h : Ready k m) :
    loadArgs m = some (arguments k) := by
  have l := (load_has _ _ _).mpr h.inputs
  rw [width] at l
  change load m (wrapperSP+8) 24 = _ at l
  rw [loadArgs,l,Option.map_some,words_exact]
  intro n hn
  simp [arguments] at hn
  rcases hn with rfl|rfl|rfl
  · exact UInt64.toNat_lt _
  · exact UInt64.toNat_lt _
  · decide

/-- A normally returning observer sequence consumes the relation and
the erased work value at SP+0xc0. It can alter unrelated storage. -/
abbrev Observer := Nat → Nat → Memory → Memory
def Quiet (obs : Observer) := ∀ rel m, Stable m (obs rel (wrapperSP+0xc0) m)

def outside (out : Nat) := 0 < out ∧ out+112 ≤ 2^64 ∧
  ReturnBytes.Apart boundSP (entrySP-boundSP) out 112

instance (out : Nat) : Decidable (outside out) := by unfold outside; infer_instance

def finish (k : Context) (drop : Drop) (obs : Observer) (m : Memory) : Option State := do
  let s ← leave k drop m
  guard (s.sp = wrapperSP)
  guard (wrapperArgs k.r == some events)
  let [_,rel,buffer] ← loadArgs s.mem | none
  guard (buffer = s.sp+0x30)
  let after := obs rel (s.sp+0xc0) s.mem
  let [dst,_,_] ← loadArgs after | none
  guard (outside dst)
  let sent := copy after (s.sp+0x30) dst 112
  return ⟨sent,s.sp+0x190,← restore sent (s.sp+0x170)⟩

private theorem load_eq {m n : Memory} {p q len : Nat}
    (h : ∀ i, i < len → m (p+i) = n (q+i)) :
    load m p len = load n q len := by
  induction len generalizing p q with
  | zero => rfl
  | succ k ih =>
    rw [load,load,show m p = n q from h 0 (Nat.zero_lt_succ _),ih (p := p+1) (q := q+1)]
    intro i hi
    rw [Nat.add_assoc,Nat.add_assoc]
    exact h _ (by omega)

theorem returned {k : Context} {m : Memory} {drop : Drop} {obs : Observer}
    (safe : Clean drop) (quiet : Quiet obs) (h : Ready k m) (out : outside k.out.toNat) :
    ∃ n, finish k drop obs m = some ⟨n,entrySP,k.g⟩ ∧
      load n k.out.toNat 112 = load m resultSlot 112 := by
  obtain ⟨t,run,st⟩ := exit_ok safe h
  let u := obs k.relation.toNat (wrapperSP+0xc0) t
  let sent := copy u resultSlot k.out.toNat 112
  have kept : Stable m u := fun p hp => (quiet _ t p hp).trans (st p hp)
  have tReady : Ready k t := ready_keep h (fun p hp _ => st p hp)
  have uReady : Ready k u := ready_keep h (fun p hp _ => kept p hp)
  have ready : Ready k sent := by
    apply ready_keep uReady
    intro p hp _
    have range := protected_range hp
    have above : boundSP ≤ decodedSP-32 := by decide
    have top : boundSP + (entrySP-boundSP) = entrySP := rfl
    obtain ⟨_,_,sep⟩ := out
    unfold ReturnBytes.Apart at sep
    unfold sent copy
    split
    · omega
    · rfl
  refine ⟨sent,?_,?_⟩
  · have ok : restore sent (wrapperSP+0x170) = some k.g := restored ready.wrapper
    simp only [finish,run,bind,Option.bind_some,wrapper_events,loaded_args tReady,arguments]
    simp only [guard,beq_self_eq_true,↓reduceIte,pure,Option.bind_some,
      show resultSlot = wrapperSP+0x30 from rfl]
    change (loadArgs u).bind _ = _
    rw [loaded_args uReady]
    simp only [arguments,Option.bind_some,out,↓reduceIte]
    change (restore sent (wrapperSP+0x170)).bind _ = _
    rw [ok]; rfl
  · apply load_eq
    intro i hi
    unfold sent copy
    have inside : k.out.toNat ≤ k.out.toNat+i ∧ k.out.toNat+i < k.out.toNat+112 := by omega
    simp only [inside,Nat.add_sub_cancel_left]
    exact kept _ (.inl ⟨Nat.le_add_right _ _,Nat.add_lt_add_left hi _⟩)

/-- Replay the report into the wrapper slot, unwind, then read from
the actual destination of the final 112-byte copy. -/
def replay (k : Context) (drop : Drop) (obs : Observer) (rights : Rights)
    (m : Memory) (z : ReportExecution.Snapshot) : Option (Nat × VerifierReport.Work) :=
  (ReportMemory.replay rights m boundSP resultSlot z).bind fun after =>
    (finish k drop obs after).bind fun final => readResult final.mem k.out.toNat

theorem after_return {k : Context} {drop : Drop} {obs : Observer} {m : Memory}
    (h : Ready k m) (safe : Clean drop) (quiet : Quiet obs) (out : outside k.out.toNat) :
    ((finish k drop obs m).bind fun s => readResult s.mem k.out.toNat) = readResult m resultSlot := by
  obtain ⟨sent,done,bytes⟩ := returned safe quiet h out
  rw [done,Option.bind_some]
  change readResult sent k.out.toNat = readResult m resultSlot
  unfold readResult
  rw [bytes]

theorem internal {k : Context} {m : Memory} (h : Ready k m)
    (rights : Rights) (root : Nat) (w : VerifierReport.Work)
    (access : Access rights (boundSP+8600) (boundSP+8672) resultSlot)
    (fits : root < 256^32) (small : ∀ n ∈ Codegen.counters w, n < 2^64) :
    ∃ z, ReportMemory.replay rights m boundSP resultSlot (snapshot root w) = some z ∧
      Ready k z ∧ readResult z resultSlot = some (root,w) := by
  have apart : ReturnBytes.Apart boundSP 8776 resultSlot 112 := by decide
  have start := ReportMemory.replay_run rights m boundSP resultSlot root w apart access
  refine ⟨_,start,ready_keep h ?_,?_⟩
  · intro p hp off
    have tail : boundSP+8776 ≤ decodedSP-32 := by decide
    have same := ReportMemory.unchanged rights m boundSP resultSlot root w apart access p
      (.inr (Nat.le_trans tail (protected_range hp).1)) off
    rw [start,Option.map_some] at same
    exact Option.some.inj same
  · obtain ⟨roots,work⟩ := ReportMemory.sources m boundSP root w
    exact ReturnBytes.recover (ReportMemory.image m boundSP root w)
      (boundSP+8600) (boundSP+8672) resultSlot root w
      (stack_separated boundSP resultSlot apart) roots work fits small

theorem replay_exit (k : Context) (drop : Drop) (obs : Observer) (rights : Rights)
    (m : Memory) (root : Nat) (w : VerifierReport.Work)
    (h : Ready k m) (safe : Clean drop) (quiet : Quiet obs) (out : outside k.out.toNat)
    (access : Access rights (boundSP+8600) (boundSP+8672) resultSlot)
    (fits : root < 256^32) (small : ∀ n ∈ Codegen.counters w, n < 2^64) :
    replay k drop obs rights m (snapshot root w) = some (root,w) := by
  obtain ⟨z,done,ready,ok⟩ := internal h rights root w access fits small
  unfold replay
  apply Option.bind_eq_some_iff.mpr
  exact ⟨z,done,(after_return ready safe quiet out).trans ok⟩

/-- AArch64 prologues placed precisely the four words consumed by
the epilogues. Each child receives its caller's FP and the BL link. -/
def header (x : BodyArguments.Inputs UInt64) (ws : List Nat) (top : Nat) (g : Registers) :=
  let start : BodyArguments.State UInt64 :=
    ⟨fun i => match i with
      | 28 => .val g.x28
      | 27 => .val g.x27
      | 29 => .val g.fp
      | 30 => .val g.lr
      | 31 => .sp top
      | _ => .dead, fun _ => .dead⟩
  (ws.foldlM (BodyArguments.step x) start).map fun s =>
    (s.reg 31,s.reg 29,BodyArguments.cells s (top-32) 4)

def saved (g : Registers) (top sp : Nat) :
    BodyArguments.Cell UInt64 × BodyArguments.Cell UInt64 × List (BodyArguments.Cell UInt64) :=
  (BodyArguments.Cell.sp sp,BodyArguments.Cell.sp (top-16),
    [BodyArguments.Cell.val g.x28,.val g.x27,.val g.fp,.val g.lr])

def prefixOf (r : Relation) (c : Code) (count : Nat) :=
  ((BodyLink.records c).take count).map (BodyLink.linked r)

theorem stack_saves (k : Context) (x : BodyArguments.Inputs UInt64) :
    header x ((Link.words (Link.slot k.r .committed)).take 4) entrySP k.g =
      some (saved k.g entrySP wrapperSP) ∧
    header x (prefixOf k.r .closure 7) wrapperSP (atClosure k) =
      some (saved (atClosure k) wrapperSP closureSP) ∧
    header x (prefixOf k.r .decoded 4) closureSP (atDecoded k) =
      some (saved (atDecoded k) closureSP decodedSP) ∧
    header x (prefixOf k.r .bound 9) decodedSP (atBound k) =
      some (saved (atBound k) decodedSP boundSP) := by
  have a (r : Relation) (g : Registers) :
      header x ((Link.words (Link.slot r .committed)).take 4) entrySP g =
        some (saved g entrySP wrapperSP) := by cases r <;> rfl
  have b (r : Relation) (g : Registers) :
      header x (prefixOf r .closure 7) wrapperSP g =
        some (saved g wrapperSP closureSP) := by cases r <;> rfl
  have c (r : Relation) (g : Registers) :
      header x (prefixOf r .decoded 4) closureSP g =
        some (saved g closureSP decodedSP) := by cases r <;> rfl
  have d (r : Relation) (g : Registers) :
      header x (prefixOf r .bound 9) decodedSP g =
        some (saved g decodedSP boundSP) := by cases r <;> rfl
  exact ⟨a k.r k.g,b k.r (atClosure k),c k.r (atDecoded k),d k.r (atBound k)⟩

theorem wrapper_slots (r : Relation) (x : BodyArguments.Inputs UInt64) :
    (BodyArguments.prelude r x).map (fun s => BodyArguments.cells s (wrapperSP+8) 3) =
      some [.val x.returned,.val x.relation,.sp resultSlot] := by
  cases r <;> rfl

def context (r : Relation) : Context := ⟨r,0,⟨0,0,0,0⟩,0x8100,0⟩

def withDrops (r : Relation) (x : Args) (drop : Drop) :=
  let k := context r
  (ReportExecution.execute r x).bind
    (replay k drop (fun _ _ m => m) ReportMemory.permissions (prepare k (fun _ => none)))

theorem with_drops_eq (r : Relation) (x : Args) (drop : Drop) (safe : Clean drop)
    (root : x.root < 256^32) (small : ∀ n ∈ Codegen.counters (expected x), n < 2^64) :
    withDrops r x drop = some (x.root,expected x) := by
  have hash : (expected x).hashCalls < 2^64 := small _ (by simp [Codegen.counters])
  unfold withDrops
  dsimp only
  rw [ReportExecution.returned r x hash,Option.bind_some]
  exact replay_exit (context r) drop (fun _ _ m => m) ReportMemory.permissions
    (prepare (context r) (fun _ => none)) x.root (expected x) (prepared _ _) safe (fun _ _ _ _ => rfl)
    (by change outside 0x8100; decide) ReportMemory.granted root small

def canonical (r : Relation) (x : Args) := withDrops r x (fun _ _ m => m)

theorem canonical_eq (r : Relation) (x : Args)
    (root : x.root < 256^32) (small : ∀ n ∈ Codegen.counters (expected x), n < 2^64) :
    canonical r x = some (x.root,expected x) := by
  have clean : Clean (fun _ _ m => m) := by
    constructor <;> intro i target off inside m p hp <;> rfl
  exact with_drops_eq r x _ clean root small

end Fastpq.Security.ReportExit
