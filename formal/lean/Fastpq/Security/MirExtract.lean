import Fastpq.Security.MirBlocks

/-! Read normal MIR instructions as printed by rustc 1.99.1. Owners are
the reviewed monomorphic or generic declarations, with cleanup paths
excluded. An operand is a little-endian numeral of its ASCII characters.
Only fallible call sites carry a protocol interpretation. The destinations,
register numbers, return bits and switch arms come from the text. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits<

namespace Fastpq.Security.MirTranslation.Extract

inductive Owner where
  | frame | committed | body | decode | decoded | bound | canonical | slot | scope
  | scoped | field | header | payload | plain | archive | checksum | reencode
  deriving DecidableEq

/-- Pack each nonempty ASCII literal once at elaboration. The kernel reduces
the parser over the resulting base-256 numerals, including all operands. -/
macro "mir!" s:str : term => do
  let some txt := s.raw.isStrLit? | Lean.Macro.throwError "expected literal"
  unless txt.length > 0 && txt.length ≤ 2048 && txt.toList.all (fun c => 32 ≤ c.toNat && c.toNat < 127) do
    Lean.Macro.throwError "expected a single printable ASCII line"
  let val : Nat := txt.toList.foldr (fun c n => c.toNat + 256*n) 0
  return ⟨Lean.Syntax.mkNumLit (toString val)⟩

local macro "pat!" s:str : term => do
  let some txt := s.raw.isStrLit? | Lean.Macro.throwError "expected literal"
  let k := (256:Nat) ^ txt.toList.length
  let power : Lean.TSyntax `num := ⟨Lean.Syntax.mkNumLit (toString k)⟩
  `(($power, mir! $s))

abbrev Pattern := Nat × Nat

def trim (s : Pattern) (a : Nat) : Option Nat :=
  if a % s.1 == s.2 then some (a / s.1) else none

private def one : Nat := ((1 <<< (8*2048))-1)/255
private def high : Nat := 128*one

/-- Each operand consists of 7-bit ASCII bytes. XOR each byte with
the same 7-bit target. Adding 127 in each lane sets the high bit
precisely on a mismatch and cannot carry to an adjacent byte. -/
private def hits (a c : Nat) :=
  high ^^^ (((a ^^^ ((c%256)*one)) + 127*one) &&& high)

/-- Check complete tokens at candidates in increasing byte order. The
least set bit is 128 times the divisor for the first candidate. -/
private def scan (k token a : Nat) : Nat → Nat → Option Nat
  | 0, _ => none
  | count+1, flags =>
    if flags == 0 then none else
    let later := flags &&& (flags-1)
    let shifted := a / ((flags-later)/128)
    if shifted % k == token then some (shifted/k)
    else scan k token a count later

/-- Use up to three bytes to filter candidate positions. Full comparison
also checks the unfiltered suffix, including long generic type names. -/
def after (s : Pattern) (a : Nat) : Option Nat :=
  let t := s.2
  let first := hits a t
  let two := if s.1 > 256 then first &&& hits (a/256) (t/256) else first
  let flags := if s.1 > 65536 then two &&& hits (a/65536) (t/65536) else two
  scan s.1 t a 2048 flags

private def digits : Nat → Nat → Nat → Nat × Nat
  | 0, a, n => (n,a)
  | fuel+1, a, n =>
    let c := a % 256
    if 48 ≤ c ∧ c ≤ 57 then digits fuel (a/256) (10*n+c-48) else (n,a)

def number (a : Nat) : Option (Nat × Nat) :=
  if 48 ≤ a%256 ∧ a%256 ≤ 57 then some (digits 3 a 0) else none

def num (a : Nat) := (number a).map Prod.fst
def reg (a : Nat) := (trim (pat! "_") a).bind num

def called : Owner → Nat → Option (Site × Pattern)
  | .frame, 1 => some (.enter,pat! "verify_committed::<")
  | .committed, 0 => some (.callbackBody,pat! " as Fn<()>>::call(")
  | .body, 0 => some (.policy,pat! "deep_engine::preflight::<")
  | .body, 4 => some (.decoder,pat! "DecodedProof::decode(")
  | .body, 8 => some (.decoded,pat! "verify_decoded::<")
  | .decode, 1 => some (.size,pat! "deep_proof::limit(")
  | .decode, 7 => some (.canonical,pat! "decode_canonical_with_limits::<DeepProof>(")
  | .decode, 10 => some (.count,pat! "Vec::<RowOpening>::len(")
  | .decode, 20 => some (.shape,pat! "deep_proof::preflight(")
  | .decoded, 0 => some (.binding,pat! "Context::for_relation::<")
  | .decoded, 5 => some (.bound,pat! "deep_engine::verify_bound::<")
  | .bound, 3 => some (.first,pat! "Transcript::challenge(")
  | .bound, 8 => some (.dummy,pat! "Message as PartialEq>::ne(")
  | .bound, 16 => some (.row,pat! "Transcript::commit_root(")
  | .bound, 20 => some (.alpha,pat! "deep_engine::fields(")
  | .bound, 26 => some (.quotient,pat! "Transcript::commit_root(")
  | .bound, 30 => some (.z,pat! "deep_engine::fields(")
  | .bound, 40 => some (.answers,pat! "Transcript::commit_ood(")
  | .bound, 44 => some (.lambda,pat! "deep_engine::fields(")
  | .bound, 61 => some (.root,pat! "Transcript::commit_root(")
  | .bound, 65 => some (.beta,pat! "deep_engine::fields(")
  | .bound, 73 => some (.last,pat! "Transcript::commit_root(")
  | .bound, 77 => some (.challenge,pat! "Transcript::challenge(")
  | .bound, 89 => some (.plans,pat! "DecodedProof::plans_for(")
  | .bound, 92 => some (.geometry,pat! "DeepGeometry::new(")
  | .bound, 102 => some (.ood,pat! "DeepGeometry::check_ood(")
  | .bound, 105 => some (.authenticate,pat! " = authenticate(")
  | .bound, 111 => some (.chains,pat! " = check_chains(")
  | .canonical, 1 => some (.slot,pat! "decode_canonical_with_limits_into_slot::<")
  | .canonical, 5 => some (.value,pat! "::into_value(")
  | .slot, 0 => some (.header,pat! "checked_canonical_header(")
  | .slot, 7 => some (.outer,pat! "decode_canonical_with_scopes_into_slot::<")
  | .scope, 0 => some (.inner,pat! "CanonicalDecodeScope::<'_>::with::<")
  | .scoped, 2 => some (.payload,pat! "CanonicalDecodeScope::<'_>::with::<")
  | .scoped, 9 => some (.populated,pat! "::value(")
  | .scoped, 14 => some (.reencode,pat! "verify_exact_frame_with_layout_code::<")
  | .field, 0 => some (.plain,pat! "checked_uncompressed_payload::<")
  | .field, 7 => some (.typed,pat! "decode_field_canonical_into_slot::<")
  | .header, 0 => some (.read,pat! "Header::read::<")
  | .header, 4 => some (.compression,pat! "Compression as PartialEq>::ne(")
  | .header, 7 => some (.flags,pat! "validate_header_flags(")
  | .payload, 1 => some (.plain,pat! "Header::plain_payload::<")
  | .plain, 0 => some (.compression,pat! "Header::require_uncompressed(")
  | .plain, 4 => some (.schema,pat! "Header::check_schema::<")
  | .plain, 11 => some (.archive,pat! "Header::exact_payload(")
  | .archive, 1 => some (.verified,pat! "Header::verified_payload(")
  | .archive, 9 => some (.archiveLimit,pat! "check_validated_archive_limit(")
  | .checksum, 0 => some (.slice,pat! "::get::<")
  | .checksum, 5 => some (.length,pat! "len_u64_to_usize(")
  | .checksum, 9 => some (.padding,pat! "payload_without_leading_padding(")
  | .checksum, 13 => some (.crc,pat! "crc64(")
  | .reencode, 1 => some (.finish,pat! "::finish_exact(")
  | _, _ => none

def target (a : Nat) : Option Nat := do
  let s ← after (pat! " -> [return: bb") a <|> after (pat! " -> [success: bb") a <|> after (pat! " -> bb") a
  num s

abbrev Row := Nat × Block
abbrev Source := List (Nat × List Nat)

def branch (owner : Owner) (pc prev term : Nat) : Option (List Row) := do
  let src ← num (← trim (pat! "switchInt(move _") term <|> trim (pat! "switchInt(copy _") term)
  let arms ← after (pat! ") -> [") term
  let other ← num (← after (pat! "otherwise: bb") arms)
  if let some tail := trim (pat! "4: bb") arms then
    guard (owner == .scoped && pc == 5)
    return [(pc,.compare .badCompression (← num tail) 256),
            (256,.compare .badEncoding (← num (← after (pat! "20: bb") arms)) other)]
  if let some tail := trim (pat! "2: bb") arms then
    guard (owner == .bound && reg prev == some src &&
      (after (pat! " = discriminant(_125);") prev).isSome)
    return [(pc,.compare .queries (← num tail) other)]
  let yes ← num (← after (pat! "0: bb") arms)
  if let some tail := after (pat! "1: bb") arms then
    guard (reg prev == some src)
    let r ← num (← after (pat! " = discriminant(_") prev)
    let no ← num tail
    if owner == .archive && pc == 5 then return [(pc,.compare .standard yes no)]
    return [(pc,.switch r yes no)]
  match owner,pc with
  | .scoped,10 => return [(pc,.compare .badTag yes other)]
  | .scoped,24 => return [(pc,.compare .dropped yes other)]
  | .archive,7 => return [(pc,.compare .explicitLimit yes other)]
  | .decode,_ | .checksum,_ =>
    guard (reg prev == some src)
    return [(pc,.switch (← num (← after (pat! " = Ne(move _") prev)) yes other)]
  | _,_ => return [(pc,.switch src yes other)]

def transfer (pc term prev dest : Nat) : Option Block := do
  let out ← reg term
  if (after (pat! " as Iterator>::next(") term).isSome then return .next out dest
  if (after (pat! "::as_ref(") term).isSome || (after (pat! "::is_err(") term).isSome then
    guard (reg prev == (after (pat! "(move _") term).bind num)
    return .relay (← num (← after (pat! " = &_") prev)) out dest
  if (after (pat! " as Try>::branch(") term).isSome || (after (pat! "::map_err::<") term).isSome ||
      (after (pat! "::ok_or::<") term).isSome ||
      (pc == 2 && (after (pat! ", VerifiedDeepProof::work)") term).isSome) then
    return .relay (← num (← after (pat! "(move _") term <|> after (pat! "(copy _") term)) out dest
  none

def parse (owner : Owner) (label : Nat) (ops : List Nat) : Option (List Row) := do
  let (pc,rest) ← number (← trim (pat! "bb") label)
  guard (rest == mir! ": {" && pc < 256)
  let term::earlier := ops.reverse | none
  let t := term
  let prev := earlier.headD 0
  if t == mir! "unreachable;" then return [(pc,.invalid)]
  if t == mir! "return;" then
    if owner == .committed then
      let r ← num (← trim (pat! "_0 = move _") prev)
      return [(pc,.relay r 0 256),(256,.ret)]
    return [(pc,.ret)]
  if (trim (pat! "switchInt(") t).isSome then return ← branch owner pc prev t
  let dest ← target t
  if let some (site,callee) := called owner pc then
    guard (after callee t).isSome
    return [(pc,.call site (← reg t) dest)]
  if let some b := transfer pc t prev dest then return [(pc,b)]
  if let some w := ops.find? (fun s => (trim (pat! "_0 = ") s).isSome) then
    let op := w
    if (after (pat! "::Ok(") op).isSome then return [(pc,.write true dest)]
    guard ((after (pat! "::Err(") op).isSome || (after (pat! "::from_residual(") op).isSome)
    return [(pc,.write false dest)]
  return [(pc,.jump dest)]

def read (owner : Owner) : Source → Option (List Row)
  | [] => some []
  | (lab,ops)::xs => do return (← parse owner lab ops) ++ (← read owner xs)

def lookup (rows : List Row) (pc : Nat) : Block := (rows.lookup pc).getD .invalid

def extracted (owner : Owner) (text : Source) (pc : Nat) : Block :=
  match read owner text with
  | some rows => lookup rows pc
  | none => .invalid

end Fastpq.Security.MirTranslation.Extract
