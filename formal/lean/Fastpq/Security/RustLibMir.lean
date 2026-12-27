import Fastpq.Security.RustLib
import Fastpq.Security.MirDecision

/-! Interpret the reviewed q77 registers with values. Operation selection
uses the original MIR owner and block number. The operand checker explores
both arms of every unknown discriminant. It resolves a zip switch only
from the proved iterator state. A bad input register or exhausted fuel
does not count as a normal error return. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits<
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits_into_slot<
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_scopes_into_slot<
-- Rust: crates/norito/src/lib.rs::fn checked_canonical_header(
-- Rust: crates/norito/src/lib.rs::fn checked_uncompressed_payload<
-- Rust: crates/norito/src/lib.rs::fn verify_exact_frame_with_layout_code<
-- Rust: crates/norito/src/core.rs::fn plain_payload<
-- Rust: crates/norito/src/core.rs::fn exact_payload<
-- Rust: crates/norito/src/core.rs::fn verified_payload<

namespace Fastpq.Security.RustLib
open MirTranslation MirTranslation.Blocks

inductive Owner where
  | frame | committed | body | decoded | decode | bound
  | canonical | slot | scope | scoped | field | header | payload
  | plain | archive | checksum | reencode

def code : Owner → Code
  | .frame => frameCode
  | .committed => committedCode
  | .body => bodyCode
  | .decoded => decodedCode
  | .decode => decodeCode
  | .bound => boundCode
  | .canonical => canonicalCode
  | .slot => slotCode
  | .scope => scopeCode
  | .scoped => scopedCode
  | .field => fieldCode
  | .header => headerCode
  | .payload => payloadCode
  | .plain => plainCode
  | .archive => archiveCode
  | .checksum => checksumCode
  | .reencode => reencodeCode

/-- The remaining relays all call Result::branch. -/
def opAt : Owner → Nat → Op
  | .committed,1 => .asRef
  | .committed,2 => .work
  | .committed,3 => .erase
  | .committed,5 => .move
  | .decoded,1 => .mapErr
  | .bound,4 | .bound,17 | .bound,27 | .bound,41
  | .bound,62 | .bound,74 | .bound,80 => .mapErr
  | .header,8 => .isErr
  | .checksum,1 => .okOr
  | _,_ => .branch

def callKind : Owner → Site → Kind
  | .checksum,.slice => .slice
  | .checksum,.crc | .decode,.count | .header,.compression | .bound,.dummy => .flag
  | _,_ => .result

variable {A E : Type}

def operand (o : Owner) (c : Calls A E) (s : Site) (i : Nat) : Value A E :=
  match callKind o s with
  | .slice => .slice c.slice
  | .flag => .flag (c.ne s)
  | _ => .result (c.call s i)

theorem operand_kind (o : Owner) (c : Calls A E) (s : Site) (i : Nat) :
    kind (operand o c s i) = callKind o s := by
  have h : callKind o s = .result ∨ callKind o s = .flag ∨ callKind o s = .slice := by
    unfold callKind
    split <;> simp
  unfold operand
  rcases h with h | h | h <;> rw [h] <;> rfl

/-- Extra comparisons at these sites are local enum or integer tests,
separate from the fallible calls that fill a result register. -/
def observed (o : Owner) (c : Calls A E) : Inputs
  | .queries,i => c.compare .queries i
  | .badCompression,i => c.compare .badCompression i
  | .badEncoding,i => c.compare .badEncoding i
  | .badTag,i => c.compare .badTag i
  | .dropped,i => c.compare .dropped i
  | .standard,i => c.compare .standard i
  | .explicitLimit,i => c.compare .explicitLimit i
  | s,i => project (operand o c s i)

def comparison : Site → Bool
  | .queries | .badCompression | .badEncoding | .badTag
  | .dropped | .standard | .explicitLimit => true
  | _ => false

private theorem observed_call (o : Owner) (c : Calls A E) (s : Site) (i : Nat)
    (ok : comparison s = false) :
    observed o c s i = project (operand o c s i) := by
  cases s <;> first | rfl | contradiction

private theorem observed_cmp (o : Owner) (c : Calls A E) (s : Site) (i : Nat)
    (ok : comparison s = true) :
    observed o c s i = c.compare s i := by
  cases s <;> first | rfl | contradiction

def tag : Value A E → Nat
  | .result (.ok _) | .flow (.continueWith _) | .flag false
  | .slice none | .iterator none => 0
  | _ => 1

def forks (y z : Bool) : Option Kind → Bool
  | none | some .slice => false
  | some (.iterator ended) => if ended then y else z
  | _ => y && z

private theorem fork (y z : Bool) (v : Value A E) (h : forks y z (some (kind v)) = true) :
    (decide (tag v = 0) = project v) ∧ (if project v then y else z) = true := by
  cases v with
  | result r => cases r <;> exact ⟨rfl,by first | exact (Bool.and_eq_true_iff.mp h).1 | exact (Bool.and_eq_true_iff.mp h).2⟩
  | flow r => cases r <;> exact ⟨rfl,by first | exact (Bool.and_eq_true_iff.mp h).1 | exact (Bool.and_eq_true_iff.mp h).2⟩
  | flag r => cases r <;> exact ⟨rfl,by first | exact (Bool.and_eq_true_iff.mp h).1 | exact (Bool.and_eq_true_iff.mp h).2⟩
  | iterator r => cases r <;> exact ⟨rfl,h⟩
  | slice => contradiction

def types (o : Owner) : Nat → Nat → Nat → Bank Kind → Bool
  | 0,_,_,_ => false
  | n+1,pc,i,m =>
    match code o pc with
    | .jump k => types o n k i m
    | .call s d k => !comparison s && types o n k i (put m d (some (callKind o s)))
    | .relay a d k =>
      let v := (m a).bind (transferKind (opAt o pc))
      v.isSome && types o n k i (put m d v)
    | .write _ k => types o n k i (put m 0 (some .result))
    | .next d k => decide (i < 6) &&
      types o n k (i+1) (put m d (some (.iterator (decide (5 ≤ i)))))
    | .switch a y z => forks (types o n y i m) (types o n z i m) (m a)
    | .compare s y z => comparison s && (types o n y i m && types o n z i m)
    | .ret => decide (m 0 = some .result)
    | .invalid => false

set_option maxRecDepth 8192 in
set_option maxHeartbeats 8000000 in
theorem wellTyped (o : Owner) : types o 256 0 0 (fun _ => none) = true := by
  cases o <;> rfl

/-- The success payload and errors are opaque here. The source-level
entry point below instantiates them for the original Result and observer. -/
def write (c : Calls A E) (pc : Nat) : Bool → Value A E
  | true => .result (.ok (c.success pc))
  | false => .result (fromResidual id (.error (c.failure pc)))

def exec (o : Owner) (c : Calls A E) :
    Nat → Nat → Nat → Iterator → Bank (Value A E) → Option (Value A E)
  | 0,_,_,_,_ => none
  | n+1,pc,i,it,m =>
    match code o pc with
    | .jump k => exec o c n k i it m
    | .call s d k => exec o c n k i it (put m d (some (operand o c s i)))
    | .relay a d k => exec o c n k i it (put m d ((m a).bind (transfer c (opAt o pc))))
    | .write b k => exec o c n k i it (put m 0 (some (write c pc b)))
    | .next d k =>
      let r := next it
      exec o c n k (i+1) r.2 (put m d (some (.iterator r.1)))
    | .switch a y z => (m a).bind fun v => exec o c n (if tag v = 0 then y else z) i it m
    | .compare s y z => exec o c n (if c.compare s i then y else z) i it m
    | .ret => m 0
    | .invalid => none

def view {X Y : Type} (f : X → Y) (m : Bank X) : Bank Y := fun a => (m a).map f

theorem view_put {X Y : Type} (f : X → Y) (m : Bank X) (a : Nat) (r : Option X) :
    view f (put m a r) = put (view f m) a (r.map f) := by
  funext k
  simp only [view,put]
  split <;> rfl

private theorem relay (c : Calls A E) (op : Op) (v : Option (Value A E))
    (ok : ((v.map kind).bind (transferKind op)).isSome = true) :
    (v.bind (transfer c op)).map kind = (v.map kind).bind (transferKind op) ∧
    (v.bind (transfer c op)).map project = v.map project := by
  cases v with
  | none => contradiction
  | some v =>
    obtain ⟨k,h⟩ := Option.isSome_iff_exists.mp ok
    change transferKind op (kind v) = some k at h
    obtain ⟨t,b⟩ := transfer_exact c op v
    rw [h] at b
    exact ⟨t,b⟩

private theorem switch (c : Calls A E) (o : Owner) (n y z i a : Nat) (m : Bank (Value A E))
    (ih : ∀ pc i m, types o n pc i (view kind m) = true →
      (exec o c n pc i (iterAt i) m).map project =
      run (code o) (observed o c) n pc i (view project m))
    (ok : forks (types o n y i (view kind m)) (types o n z i (view kind m))
      (view kind m a) = true) :
    ((m a).bind fun v => exec o c n (if tag v = 0 then y else z) i (iterAt i) m).map project =
      (view project m a).bind fun b =>
        run (code o) (observed o c) n (if b then y else z) i (view project m) := by
  change forks _ _ ((m a).map kind) = true at ok
  change _ = ((m a).map project).bind _
  cases h : m a with
  | none => rfl
  | some v =>
    rw [h,Option.map_some] at ok
    obtain ⟨tagEq,safe⟩ := fork _ _ v ok
    have iffTag : tag v = 0 ↔ project v = true := by rw [← tagEq,decide_eq_true_eq]
    simp only [Option.bind_some,Option.map_some,iffTag]
    cases b : project v <;> rw [b] at safe <;> exact ih _ i m safe

/-- Erasing payloads commutes with execution. Static checking is
discharged for every registered program by wellTyped. -/
theorem erase (o : Owner) (c : Calls A E) (n pc i : Nat) (m : Bank (Value A E))
    (ok : types o n pc i (view kind m) = true) :
    (exec o c n pc i (iterAt i) m).map project =
      run (code o) (observed o c) n pc i (view project m) := by
  induction n generalizing pc i m with
  | zero => rfl
  | succ n ih =>
    rw [exec,run]
    rw [types] at ok
    cases h : code o pc <;> rw [h] at ok
    case invalid => rfl
    case ret => rfl
    case jump k => exact ih k i m ok
    case call s d k =>
      obtain ⟨site,safe⟩ := Bool.and_eq_true_iff.mp ok
      have step := ih k i (put m d (some (operand o c s i)))
      simp only [view_put,Option.map_some,operand_kind] at step
      simp only [observed_call o c s i (by simpa using site)]
      exact step safe
    case relay a d k =>
      obtain ⟨typed,safe⟩ := Bool.and_eq_true_iff.mp ok
      obtain ⟨shape,bit⟩ := relay c (opAt o pc) (m a) typed
      have step := ih k i (put m d ((m a).bind (transfer c (opAt o pc))))
      rw [view_put,shape,view_put,bit] at step
      exact step safe
    case write b k =>
      have step := ih k i (put m 0 (some (write c pc b)))
      rw [view_put,view_put] at step
      cases b <;> exact step ok
    case next d k =>
      obtain ⟨bound,safe⟩ := Bool.and_eq_true_iff.mp ok
      obtain ⟨_,_,state,stop,_⟩ := next_at i (of_decide_eq_true bound)
      have step := ih k (i+1) (put m d (some (.iterator (next (iterAt i)).1)))
      simp only [view_put,Option.map_some,kind,project,stop] at step
      simp only [state]
      exact step safe
    case switch a y z => exact switch c o n y z i a m ih ok
    case compare s y z =>
      obtain ⟨site,safe⟩ := Bool.and_eq_true_iff.mp ok
      obtain ⟨l,r⟩ := Bool.and_eq_true_iff.mp safe
      simp only [observed_cmp o c s i site]
      cases c.compare s i
      · exact ih z i m r
      · exact ih y i m l

def execute (o : Owner) (c : Calls A E) :=
  exec o c 256 0 0 (iterAt 0) fun _ => none

theorem projection (o : Owner) (c : Calls A E) :
    (execute o c).map project = start (code o) (observed o c) :=
  erase o c 256 0 0 (fun _ => none) (wellTyped o)

theorem lowered (o : Owner) (c : Calls A E) :
    (execute o c).map project = (compile (code o)).eval (observed o c) := by
  rw [projection,MirTranslation.execute]

theorem bound_return (c : Calls A E) :
    (execute .bound c).map project =
      some (passes (observed .bound c) transcript && passes (observed .bound c) finalChecks) := by
  rw [projection]
  exact MirTranslation.bound_return _


/-- Only an explicit return write in verify_bound can target _0.
Call results, transfer operations and zip entries use other registers. -/
def keepsReturn : Block → Bool
  | .call _ d _ | .relay _ d _ | .next d _ => d != 0
  | _ => true

set_option maxHeartbeats 2000000 in
theorem bound_writes (pc : Nat) : keepsReturn (code .bound pc) = true := by
  change keepsReturn (boundCode pc) = true
  unfold boundCode
  split <;> rfl

def payload : Option (Value A E) → Option A
  | some (.result (.ok a)) => some a
  | _ => none

def hasOutput (a : A) (v : Option (Value A E)) :=
  payload v = if v.map project == some true then some a else none

private theorem preserve (a : A) (m : Bank (Value A E)) (d : Nat)
    (v : Option (Value A E)) (hd : (d != 0) = true) (h : hasOutput a (m 0)) :
    hasOutput a (put m d v 0) := by
  have ne : 0 ≠ d := Ne.symm (by simpa using hd)
  simpa only [put,if_neg ne] using h

private theorem bound_output (c : Calls A E) (a : A) (success : ∀ pc, c.success pc = a)
    (n pc i : Nat) (it : Iterator) (m : Bank (Value A E)) (ok : hasOutput a (m 0)) :
    hasOutput a (exec .bound c n pc i it m) := by
  induction n generalizing pc i it m with
  | zero => rfl
  | succ n ih =>
    have kept := bound_writes pc
    rw [exec]
    cases h : code .bound pc <;> rw [h] at kept <;> dsimp only
    case invalid => rfl
    case ret => exact ok
    case jump => exact ih _ _ _ _ ok
    case compare => exact ih _ _ _ _ ok
    case call | relay | next => exact ih _ _ _ _ (preserve _ _ _ _ kept ok)
    case switch src y z =>
      cases m src with
      | none => rfl
      | some v => exact ih _ _ _ _ ok
    case write b k =>
      apply ih
      cases b with
      | false => rfl
      | true =>
        change some (c.success pc) = some a
        rw [success]

theorem verified_payload (c : Calls A E) (a : A) (success : ∀ pc, c.success pc = a) :
    payload (execute .bound c) =
      if start boundCode (observed .bound c) == some true then some a else none := by
  have h : hasOutput a (execute .bound c) :=
    bound_output c a success 256 0 0 (iterAt 0) (fun _ => none) rfl
  rw [hasOutput,projection] at h
  exact h

end Fastpq.Security.RustLib
