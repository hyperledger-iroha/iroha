import FastpqFundedTape

/-! Ordered execution-effect commitments in
`crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs`.
The caller supplies the canonical frame of each immutable effect and
the canonical context frame. Append checks ordinal and count before
encoding. The saved length describes only an unmetered scratch root.
All domains and all intermediate hashes use the Iroha marker. -/
namespace Fastpq.Security.EffectJournal
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open FundedTape (Effect Tape)
open DecoderRefinement (writeLE)
open PaymentDigest (payment)
open FundedLeaf (tag)
set_option maxHeartbeats 1300000
set_option maxRecDepth 8192

def emptyTag := tag "fastpq:execution-effects:v1:empty|"
def effectTag := tag "fastpq:execution-effects:v1:effect|"
def stepTag := tag "fastpq:execution-effects:v1:step|"
def contextTag := tag "fastpq:execution-effects:v1:context|"
def sourceTag := tag "fastpq:execution-effects:v1:source|"

structure Journal where
  context : Bytes
  count : UInt32
  chain : Hash

def new (ctx : Bytes) : Journal := ⟨ctx,0,HashWriter.new payment emptyTag⟩

def hash (domain payload : Bytes) := HashWriter.new payment (domain ++ payload)

def combine (domain : Bytes) (left : Hash) (n : UInt32) (right : Hash) :=
  HashWriter.newFromChunks payment [domain,left.toList,writeLE 4 n.toNat,right.toList]

def link (domain : Bytes) (left : Hash) (n : Nat) (right : Hash) :=
  HashWriter.new payment (domain ++ left.toList ++ writeLE 4 n ++ right.toList)

theorem chunks (domain : Bytes) (left : Hash) (n : UInt32) (right : Hash) :
    combine domain left n right = link domain left n.toNat right := by
  simp only [combine,HashWriter.marked,link,List.flatten_cons,List.flatten_nil,
    List.append_nil,List.append_assoc]

def advance (j : Journal) (d : Hash) : Journal :=
  ⟨j.context,j.count + 1,combine stepTag j.chain j.count d⟩

def append (frame : Effect → Bytes) (j : Journal) (e : Effect) : Option Journal :=
  if e.ordinal.toNat = j.count.toNat ∧ j.count.toNat + 1 < 2^32 then
    some (advance j (hash effectTag (frame e)))
  else none

def scan (frame : Effect → Bytes) : Journal → Tape → Option Journal
  | j, [] => some j
  | j, e :: es => (append frame j e).bind fun next => scan frame next es

def build (frame : Effect → Bytes) (ctx : Bytes) (t : Tape) :=
  scan frame (new ctx) t

def digest (j : Journal) :=
  combine sourceTag (HashWriter.newFromChunks payment [contextTag,j.context]) j.count j.chain

def commit (frame : Effect → Bytes) (ctx : Bytes) (t : Tape) :=
  (build frame ctx t).map digest

/-- One-shot specification. The counter is a mathematical position and
is included before increment, independent of the stored effect ordinal. -/
def fold (frame : Effect → Bytes) : Nat → Hash → Tape → Hash
  | _, h, [] => h
  | n, h, e :: es => fold frame (n+1) (link stepTag h n (hash effectTag (frame e))) es

def source (frame : Effect → Bytes) (ctx : Bytes) (t : Tape) :=
  link sourceTag (hash contextTag ctx) t.length (fold frame 0 (HashWriter.new payment emptyTag) t)

def Contiguous (n : Nat) (t : Tape) :=
  ∀ i e, t[i]? = some e → e.ordinal.toNat = n+i

theorem contiguous (n : Nat) (e : Effect) (es : Tape) :
    Contiguous n (e :: es) ↔ e.ordinal.toNat = n ∧ Contiguous (n+1) es := by
  constructor
  · intro h
    refine ⟨h 0 _ rfl,fun i x hit => ?_⟩
    have pos := h (i+1) x (by simpa using hit)
    omega
  · rintro ⟨eq,rest⟩ (_|i) x hit
    · cases hit; exact eq
    · have pos := rest i x (by simpa using hit)
      omega

theorem count (j : Journal) (d : Hash) (fits : j.count.toNat + 1 < 2^32) :
    (advance j d).count.toNat = j.count.toNat + 1 := by
  simp only [advance,UInt32.toNat_add,UInt32.toNat_one,Nat.mod_eq_of_lt fits]

theorem split (frame : Effect → Bytes) (j : Journal) (xs ys : Tape) :
    scan frame j (xs ++ ys) = (scan frame j xs).bind fun k => scan frame k ys := by
  induction xs generalizing j with
  | nil => rfl
  | cons e es ih =>
    simp only [List.cons_append,scan]
    cases append frame j e with
    | none => rfl
    | some k => exact ih k

theorem fold_append (frame : Effect → Bytes) (n : Nat) (h : Hash) (xs ys : Tape) :
    fold frame n h (xs ++ ys) = fold frame (n+xs.length) (fold frame n h xs) ys := by
  induction xs generalizing n h with
  | nil => rfl
  | cons e es ih =>
    simp only [List.cons_append,fold,ih,List.length_cons,
      show n + 1 + es.length = n + (es.length + 1) by omega]

theorem succeeds (frame : Effect → Bytes) (j : Journal) (t : Tape) :
    (scan frame j t).isSome = true ↔
    Contiguous j.count.toNat t ∧ j.count.toNat + t.length < 2^32 := by
  induction t generalizing j with
  | nil =>
    have small := j.count.toNat_lt
    simp [scan,Contiguous,show j.count.toNat < 2^32 from small]
  | cons e es ih =>
    rw [scan,append,contiguous,List.length_cons]
    split
    · rename_i yes
      rw [Option.bind_some,ih,count _ _ yes.2]
      simp only [yes.1,true_and]
      rw [show j.count.toNat + 1 + es.length = j.count.toNat + (es.length + 1) by omega]
    · rename_i no
      simp only [Option.bind_none,Option.isSome_none,Bool.false_eq_true,false_iff]
      rintro ⟨⟨eq,_⟩,bound⟩
      exact no ⟨eq,by omega⟩

theorem scanned {frame : Effect → Bytes} {j out : Journal} {t : Tape}
    (ok : scan frame j t = some out) :
    out.context = j.context ∧ out.count.toNat = j.count.toNat + t.length ∧
    out.chain = fold frame j.count.toNat j.chain t := by
  induction t generalizing j with
  | nil => cases ok; exact ⟨rfl,rfl,rfl⟩
  | cons e es ih =>
    rw [scan,append] at ok
    split at ok
    · rename_i yes
      rw [Option.bind_some] at ok
      obtain ⟨same,number,chain⟩ := ih ok
      rw [count _ _ yes.2] at number chain
      refine ⟨same,by rw [List.length_cons]; omega,?_⟩
      simp only [chain,advance,chunks,fold]
    · contradiction

theorem chronology {t lim o} (pass : FundedTape.prepare t lim = some o) :
    Contiguous 0 t := by
  intro i e hit
  rw [Nat.zero_add]
  exact (FundedTape.selected pass hit).1

theorem prepared_iff (frame : Effect → Bytes) (ctx : Bytes) {t lim o}
    (pass : FundedTape.prepare t lim = some o) :
    (build frame ctx t).isSome = true ↔ t.length < 2^32 := by
  rw [build,succeeds]
  change Contiguous 0 t ∧ 0 + t.length < 2^32 ↔ _
  rw [Nat.zero_add,and_iff_right (chronology pass)]

theorem digested (j : Journal) :
    digest j = link sourceTag (hash contextTag j.context) j.count.toNat j.chain := by
  simp only [digest,chunks,HashWriter.marked,hash,List.flatten_cons,List.flatten_nil,List.append_nil]

theorem prepared (frame : Effect → Bytes) (ctx : Bytes) {t lim o}
    (pass : FundedTape.prepare t lim = some o) (fits : t.length < 2^32) :
    ∃ j, build frame ctx t = some j ∧ j.context = ctx ∧ j.count.toNat = t.length ∧
      digest j = source frame ctx t ∧ commit frame ctx t = some (source frame ctx t) := by
  obtain ⟨j,ok⟩ := Option.isSome_iff_exists.mp ((prepared_iff frame ctx pass).mpr fits)
  obtain ⟨same,number,chain⟩ := scanned ok
  change j.context = ctx at same
  change j.count.toNat = 0 + t.length at number
  rw [Nat.zero_add] at number
  have eq : digest j = source frame ctx t := by
    rw [digested,same,number,chain]
    rfl
  exact ⟨j,ok,same,number,eq,by rw [commit,ok,Option.map_some,eq]⟩

/-- Results of the two encoding routes for an immutable value. Scratch
has room for at most 1024 bytes. A miss or a scratch error takes the
writer route, whose chunks may include empty writes. The error type is
left generic so a codec failure keeps its original payload. -/
inductive Encoding (ε : Type) (raw : Bytes) where
  | scratch (unmeteredRoot : Bool) (fits : raw.length ≤ 1024)
  | stream (chunks : List Bytes) (complete : chunks.flatten = raw)
  | refused (partialWrites : List Bytes) (err : ε)

variable {ε : Type} {raw : Bytes}

def lengthResult : Encoding ε raw → Except ε (Option Nat)
  | .scratch root _ => .ok (if root then some raw.length else none)
  | .stream .. => .ok none
  | .refused _ err => .error err

def immutable (domain : Bytes) : Encoding ε raw → Except ε (Hash × Option Nat)
  | .scratch root _ =>
    .ok (HashWriter.newFromChunks payment [domain,raw],if root then some raw.length else none)
  | .stream parts _ =>
    (HashWriter.newFromWriter payment (domain::parts) (.ok () : Except ε Unit)).map
      fun h => (h,none)
  | .refused parts err =>
    (HashWriter.newFromWriter payment (domain::parts) (.error err)).map fun h => (h,none)

theorem encoded (domain : Bytes) (route : Encoding ε raw) :
    immutable domain route = (lengthResult route).map (fun len => (hash domain raw,len)) := by
  cases route with
  | scratch =>
    rw [immutable,HashWriter.marked]
    simp only [List.flatten_cons,List.flatten_nil,List.append_nil]
    rfl
  | stream parts complete =>
    rw [immutable,HashWriter.writer_success,List.flatten_cons,complete]
    rfl
  | refused => rfl

inductive Failure (ε : Type) where
  | nonCanonicalEncoding
  | lengthMismatch
  | framing (err : ε)

/-- Errors retain the complete input journal. Ordinal mismatch takes
precedence over overflow, which takes precedence over framing. -/
def appendMeasured (frame : Effect → Bytes) (j : Journal) (e : Effect)
    (route : Encoding ε (frame e)) : Journal × Except (Failure ε) (Option Nat) :=
  if e.ordinal ≠ j.count then (j,.error .nonCanonicalEncoding)
  else if j.count.toNat + 1 < 2^32 then
    match immutable effectTag route with
    | .error err => (j,.error (.framing err))
    | .ok (d,len) => (advance j d,.ok len)
  else (j,.error .lengthMismatch)

theorem mismatch (frame : Effect → Bytes) (j : Journal) (e : Effect)
    (route : Encoding ε (frame e)) (bad : e.ordinal ≠ j.count) :
    appendMeasured frame j e route = (j,.error .nonCanonicalEncoding) := by
  simp [appendMeasured,bad]

theorem overflow (frame : Effect → Bytes) (j : Journal) (e : Effect)
    (route : Encoding ε (frame e)) (same : e.ordinal = j.count)
    (full : j.count.toNat = 2^32 - 1) :
    appendMeasured frame j e route = (j,.error .lengthMismatch) := by
  simp [appendMeasured,same,full]

theorem framing (frame : Effect → Bytes) (j : Journal) (e : Effect)
    (parts : List Bytes) (err : ε) (same : e.ordinal = j.count)
    (fits : j.count.toNat + 1 < 2^32) :
    appendMeasured frame j e (.refused parts err) = (j,.error (.framing err)) := by
  simp [appendMeasured,same,fits,immutable,HashWriter.writer_refusal,Except.map]

theorem atomic {frame : Effect → Bytes} {j out : Journal} {e : Effect}
    {route : Encoding ε (frame e)} {err}
    (failed : appendMeasured frame j e route = (out,.error err)) : out = j := by
  unfold appendMeasured at failed
  split at failed
  · cases failed; rfl
  split at failed
  · cases h : immutable effectTag route with
    | error x => rw [h] at failed; cases failed; rfl
    | ok p => rw [h] at failed; cases failed
  cases failed; rfl

theorem measured (frame : Effect → Bytes) (j : Journal) (e : Effect)
    (route : Encoding ε (frame e)) (out : Journal) (len : Option Nat) :
    appendMeasured frame j e route = (out,.ok len) ↔
      append frame j e = some out ∧ lengthResult route = .ok len := by
  rw [appendMeasured,append,encoded]
  by_cases eq : e.ordinal = j.count
  · by_cases bound : j.count.toNat + 1 < 2^32
    · cases status : lengthResult route <;> simp [eq,bound,Except.map]
    · simp [eq,bound]
  · have ne : e.ordinal.toNat ≠ j.count.toNat := fun h => eq (UInt32.toNat_inj.mp h)
    simp [eq,ne]

def digestMeasured (j : Journal) (route : Encoding ε j.context) : Except ε Hash :=
  (immutable contextTag route).map (fun d => combine sourceTag d.1 j.count j.chain)

theorem context (j : Journal) (route : Encoding ε j.context) :
    digestMeasured j route = (lengthResult route).map (fun _ => digest j) := by
  rw [digestMeasured,encoded]
  cases lengthResult route with
  | error => rfl
  | ok =>
    simp only [digest,HashWriter.marked,List.flatten_cons,List.flatten_nil,List.append_nil]
    rfl

/-- `TryFrom` propagates the first error and discards the partial
journal. The route may vary across calls, including the context call. -/
def rebuild (frame : Effect → Bytes) (route : ∀ e, Encoding ε (frame e)) :
    Journal → Tape → Except (Failure ε) Journal
  | j, [] => .ok j
  | j, e::es =>
    match appendMeasured frame j e (route e) with
    | (_, .error err) => .error err
    | (k, .ok _) => rebuild frame route k es

theorem rebuilt (frame : Effect → Bytes) (route : ∀ e, Encoding ε (frame e))
    (j out : Journal) (t : Tape) :
    rebuild frame route j t = .ok out ↔ scan frame j t = some out ∧
      ∀ e ∈ t, ∃ len, lengthResult (route e) = .ok len := by
  induction t generalizing j with
  | nil => simp [rebuild,scan]
  | cons e es ih =>
    rw [rebuild,scan]
    constructor
    · intro h
      cases a : appendMeasured frame j e (route e) with
      | mk k result =>
        rw [a] at h
        cases result with
        | error => contradiction
        | ok len =>
          obtain ⟨step,size⟩ := (measured ..).mp a
          obtain ⟨rest,valid⟩ := (ih k).mp h
          refine ⟨by rw [step,Option.bind_some,rest],?_⟩
          intro x mem
          rcases List.mem_cons.mp mem with rfl|tail
          · exact ⟨len,size⟩
          exact valid _ tail
    · rintro ⟨h,valid⟩
      obtain ⟨k,step,rest⟩ := Option.bind_eq_some_iff.mp h
      obtain ⟨len,size⟩ := valid e List.mem_cons_self
      rw [(measured frame j e (route e) k len).mpr ⟨step,size⟩]
      exact (ih k).mpr ⟨rest,fun x m => valid x (List.mem_cons_of_mem e m)⟩

theorem complete (frame : Effect → Bytes) (ctx : Bytes) (routes : ∀ e, Encoding ε (frame e))
    (endRoute : Encoding ε ctx) {t lim o} (pass : FundedTape.prepare t lim = some o)
    (fits : t.length < 2^32) (written : ∀ e ∈ t, ∃ len, lengthResult (routes e) = .ok len)
    {size} (finalized : lengthResult endRoute = .ok size) :
    ∃ j, rebuild frame routes (new ctx) t = .ok j ∧ j.count.toNat = t.length ∧
      ∃ eq : ctx = j.context, digestMeasured j (eq ▸ endRoute) = .ok (source frame ctx t) := by
  obtain ⟨j,ok,same,number,value,_⟩ := prepared frame ctx pass fits
  refine ⟨j,(rebuilt ..).mpr ⟨ok,written⟩,number,same.symm,?_⟩
  rw [context]
  subst ctx
  rw [finalized]
  exact congrArg Except.ok value

end Fastpq.Security.EffectJournal
