import Fastpq.Security.BodyLink
import Fastpq.Security.BodyDecision

/-! Read the entire report-construction region of both linked verify_bound
instances. Offsets are byte offsets except for the instruction index.
Direct calls use the destination in the linked word. The replay checks
the two short helper bodies in the object and the bundle. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn proof(&self)
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerifiedDeepProof {

namespace Fastpq.Security.ReportCode
open Native.Abi BodyLink BodyDecoder BodyImage
set_option maxRecDepth 16384
set_option maxHeartbeats 9000000

def accessor : Nat → List Nat
  | 2147068 => [0xd65f03c0]
  | 2131684 => [0xf9400800,0xd65f03c0]
  | _ => []

/-- The only instructions in these leaf routines are LDR X0,[X0,#imm]
and RET. Reading an absent cell or falling off the end is a fault. -/
def helper {α : Type} (load : α → Nat → Option α) : List Nat → α → Option α
  | [],_ => none
  | w::ws,x =>
    if w = 0xd65f03c0 then some x
    else if w / 2^22 = 0x3e5 ∧ w % 1024 = 0 then
      (load x (8*(w / 1024 % 4096))).bind (helper load ws)
    else none

theorem proof_address {α : Type} (load : α → Nat → Option α) (x : α) :
    helper load (accessor 2147068) x = some x := by rfl

theorem terminal_count {α : Type} (load : α → Nat → Option α) (x : α) :
    helper load (accessor 2131684) x = load x 16 := by
  change (load x 16).bind _ = _
  cases load x 16 <;> rfl

def atIndex (r : Relation) (i : Nat) : Option Nat :=
  (boundWords[i]?).map (linked r)

def called (r : Relation) (i : Nat) := do
  let w ← atIndex r i
  guard (w / 2^26 = 37)
  return Link.branch (base r .bound + 4*i) w

theorem callees (r : Relation) :
    called r 15 = some 2147068 ∧ called r 1053 = some 2131684 ∧
    called r 1095 = some 3924864 ∧ called r 1101 = some 3924864 := by
  cases r <;> exact ⟨rfl,rfl,rfl,rfl⟩

theorem fetch (r : Relation) (slide : UInt64) {i w : Nat}
    (ok : atIndex r i = some w) :
    BodyLink.fetch slide (pc slide r .bound i) = some w.toUInt32 := by
  obtain ⟨a,ha,rfl⟩ := Option.map_eq_some_iff.mp ok
  exact BodyLink.fetch_word slide r .bound ha

inductive Op where
  | ldr (rt rn off : Nat)
  | str (rt rn off : Nat)
  | ldrQ (rt rn off : Nat)
  | strQ (rt rn off : Nat)
  | mov (rd rm : Nat)
  | imm (rd data : Nat)
  | add (rd rn rm : Nat)
  | plus (rd rn inc : Nat)
  | subs (rd rn rm : Nat)
  | below (dest : Nat)
  | jump (dest : Nat)
  | call (dest : Nat)
  | page
  | other
  deriving Repr, DecidableEq

/-- Decode the subset used between the final successful Try branch
and the write of the result discriminant. Unsupported words have no
normal successor. Page address materialization occurs only on panic paths. -/
def decode (pos i w : Nat) : Op :=
  let d := w % 32
  let a := w / 32 % 32
  let b := w / 65536 % 32
  let j := w / 1024 % 4096
  let tag := w / 2^22
  if tag = 0x3e5 then .ldr d a (8*j)
  else if tag = 0x3e4 then .str d a (8*j)
  else if tag = 0xf7 then .ldrQ d a (16*j)
  else if tag = 0xf6 then .strQ d a (16*j)
  else if w = 0x3cc08100 then .ldrQ 0 8 8
  else if w / 2^21 = 0x294 then .imm d (w / 32 % 65536)
  else if w / 2^21 = 0x550 ∧ w / 32 % 2048 = 31 then .mov d b
  else if w / 2^21 = 0x458 ∧ j % 64 = 0 then .add d a b
  else if w / 2^21 = 0x758 ∧ j % 64 = 0 then .subs d a b
  else if tag = 0x244 then .plus d a j
  else if tag = 0x245 then .plus d a (4096*j)
  else if w / 2^24 = 0x54 ∧ d = 3 then .below (target i (w/32 % 2^19) 19)
  else if w / 2^26 = 5 then .jump (target i (w % 2^26) 26)
  else if w / 2^26 = 37 then .call (Link.branch pos w)
  else if w / 2^31 = 1 ∧ w / 2^24 % 32 = 16 ∧ d = 0 then .page
  else .other

def region := boundWords.drop 991

def code (r : Relation) (i : Nat) :=
  if i < 991 then none else
  (region[i-991]?).map (fun w => decode (base r .bound + 4*i) i (linked r w))

theorem code_at (r : Relation) (i : Nat) (h : 991 ≤ i) :
    code r i = (atIndex r i).map (decode (base r .bound + 4*i) i) := by
  simp only [code,region,if_neg (Nat.not_lt.mpr h),List.getElem?_drop,
    Nat.add_sub_of_le h,atIndex,Option.map_map,Function.comp_def]

theorem fetched (r : Relation) (slide : UInt64) {i : Nat} {op : Op}
    (ok : code r i = some op) :
    ∃ w : Nat, BodyLink.fetch slide (pc slide r .bound i) = some w.toUInt32 ∧
      decode (base r .bound + 4*i) i w = op ∧ w < 2^32 := by
  have ge : 991 ≤ i := by
    by_cases h : i < 991
    · simp [code,h] at ok
    · omega
  rw [code_at r i ge] at ok
  obtain ⟨w,hw,rfl⟩ := Option.map_eq_some_iff.mp ok
  refine ⟨w,fetch r slide hw,rfl,?_⟩
  have valid : boundWords.all (fun v => decide (linked r v < 2^32)) = true := by
    cases r <;> rfl
  obtain ⟨a,ha,rfl⟩ := Option.map_eq_some_iff.mp hw
  exact of_decide_eq_true (List.all_eq_true.mp valid _ (List.mem_of_getElem? ha))

/-- A taken B.LO loads the source location, then calls the nonreturning
overflow handler through its stub. -/
def panic (p : Nat → Option Op) (i : Nat) : Bool :=
  match p i,p (i+1),p (i+2) with
  | some .page,some (.plus 0 0 _),some (.call 3915600) => true
  | _,_,_ => false

theorem overflows (r : Relation) :
    [(1006,1015),(1013,1027),(1025,1037),(1035,1047),(1045,1056)].all
      (fun (i,j) => code r i == some (.below j) && panic (code r) j) = true := by
  cases r <;> decide +kernel

end Fastpq.Security.ReportCode
