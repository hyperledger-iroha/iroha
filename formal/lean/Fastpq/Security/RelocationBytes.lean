import Fastpq.Security.NativeLoading

/-! Decode the sparse Mach-O capture before using the linked-call theorems.
The object and bundle offsets below are absolute file offsets. The shared
name rows record a NUL-terminated symbol at both string table locations.
The replay checks both strings, all original and linked words, and the full
object relocation table for omitted records in the selected text. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn verification_payload_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(

namespace Fastpq.Security.Link.RelocationBytes
open Native LoadedImage
set_option maxRecDepth 8192
set_option maxHeartbeats 9000000

abbrev Bytes := List Nat
abbrev Records := List (Nat × Bytes)

def objectHeaders : Records :=
  [(0,[207,250,237,254,12,0,0,1,0,0,0,0,1,0,0,0,4,0,0,0,136,4,0,0,0,32,0,0,0,0,0,0]),
   (32,[25,0,0,0,8,4,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,56,119,87,0,0,0,0,0,168,4,0,0,0,0,0,0,0,119,87,0,0,0,0,0,7,0,0,0,7,0,0,0,12,0,0,0,0,0,0,0]),
   (104,[95,95,116,101,120,116,0,0,0,0,0,0,0,0,0,0,95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,20,135,59,0,0,0,0,0,168,4,0,0,2,0,0,0,168,123,87,0,30,14,2,0,0,4,0,128,0,0,0,0,0,0,0,0,0,0,0,0]),
   (1064,[50,0,0,0,24,0,0,0]),
   (1088,[2,0,0,0,24,0,0,0,240,134,111,0,173,117,0,0,192,225,118,0,200,115,82,0]),
   (1112,[11,0,0,0,80,0,0,0])]

def objectSymbols : Records :=
  [(7315536,[203,127,67,0,14,1,0,0,84,233,22,0,0,0,0,0]),
   (7315552,[49,127,67,0,14,1,0,0,88,235,22,0,0,0,0,0]),
   (7315888,[217,2,66,0,14,1,0,0,16,112,59,0,0,0,0,0]),
   (7319456,[210,108,68,0,14,1,0,0,12,73,2,0,0,0,0,0]),
   (7319472,[198,159,69,0,14,1,0,0,48,80,13,0,0,0,0,0]),
   (7319488,[28,108,68,0,14,1,0,0,132,73,2,0,0,0,0,0]),
   (7319504,[154,156,69,0,14,1,0,0,0,81,13,0,0,0,0,0]),
   (7347024,[222,173,67,0,14,1,0,0,84,231,22,0,0,0,0,0]),
   (7347040,[46,66,67,0,14,1,0,0,136,35,16,0,0,0,0,0]),
   (7347072,[70,173,67,0,14,1,0,0,88,233,22,0,0,0,0,0]),
   (7347088,[113,64,67,0,14,1,0,0,124,36,16,0,0,0,0,0]),
   (7373792,[192,12,15,0,14,1,0,0,172,47,26,0,0,0,0,0]),
   (7429344,[83,101,14,0,14,1,0,0,76,138,36,0,0,0,0,0]),
   (7513008,[151,175,51,0,15,1,0,0,16,123,1,0,0,0,0,0]),
   (7513024,[154,174,51,0,15,1,0,0,152,123,1,0,0,0,0,0]),
   (7513440,[96,39,50,0,15,1,0,0,92,141,1,0,0,0,0,0]),
   (7536192,[236,75,73,0,15,1,0,0,136,151,7,0,0,0,0,0]),
   (7647328,[18,191,52,0,15,1,0,0,152,12,26,0,0,0,0,0]),
   (7673744,[108,4,1,0,15,1,0,0,132,127,33,0,0,0,0,0]),
   (7673760,[195,104,1,0,15,1,0,0,108,128,33,0,0,0,0,0]),
   (7677216,[155,243,1,0,15,1,0,0,176,170,36,0,0,0,0,0]),
   (7770592,[186,41,0,0,1,0,0,0,0,0,0,0,0,0,0,0]),
   (7790784,[227,12,14,0,1,0,0,0,0,0,0,0,0,0,0,0]),
   (7790976,[247,6,0,0,1,0,0,0,0,0,0,0,0,0,0,0])]

def bundleHeaders : Records :=
  [(0,[207,250,237,254,12,0,0,1,0,0,0,0,8,0,0,0,14,0,0,0,120,6,0,0,133,0,0,0,0,0,0,0]),
   (32,[25,0,0,0,200,2,0,0,95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,64,79,0,0,0,0,0,0,0,0,0,0,0,0,0,0,64,79,0,0,0,0,0,5,0,0,0,5,0,0,0,8,0,0,0,0,0,0,0]),
   (104,[95,95,116,101,120,116,0,0,0,0,0,0,0,0,0,0,95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,200,6,0,0,0,0,0,0,20,135,59,0,0,0,0,0,200,6,0,0,2,0,0,0,0,0,0,0,0,0,0,0,0,4,0,128,0,0,0,0,0,0,0,0,0,0,0,0]),
   (744,[25,0,0,0,232,0,0,0]),
   (976,[25,0,0,0,56,1,0,0]),
   (1288,[25,0,0,0,72,0,0,0]),
   (1360,[34,0,0,128,48,0,0,0]),
   (1408,[2,0,0,0,24,0,0,0,184,57,121,0,65,90,0,0,72,23,127,0,192,167,77,0]),
   (1432,[11,0,0,0,80,0,0,0]),
   (1512,[27,0,0,0,24,0,0,0]),
   (1536,[50,0,0,0,32,0,0,0]),
   (1568,[42,0,0,0,16,0,0,0]),
   (1584,[12,0,0,0,56,0,0,0]),
   (1640,[38,0,0,0,16,0,0,0]),
   (1656,[41,0,0,0,16,0,0,0]),
   (1672,[29,0,0,0,16,0,0,0])]

def bundleSymbols : Records :=
  [(7944744,[73,3,72,0,14,1,0,0,212,79,2,0,0,0,0,0]),
   (7944760,[238,3,72,0,14,1,0,0,76,80,2,0,0,0,0,0]),
   (7946584,[252,82,72,0,14,1,0,0,144,223,12,0,0,0,0,0]),
   (7946600,[128,83,72,0,14,1,0,0,96,224,12,0,0,0,0,0]),
   (7947688,[152,122,72,0,14,1,0,0,232,178,15,0,0,0,0,0]),
   (7947704,[29,123,72,0,14,1,0,0,220,179,15,0,0,0,0,0]),
   (7949256,[34,187,72,0,14,1,0,0,180,118,22,0,0,0,0,0]),
   (7949272,[169,187,72,0,14,1,0,0,180,120,22,0,0,0,0,0]),
   (7949288,[50,188,72,0,14,1,0,0,184,120,22,0,0,0,0,0]),
   (7949304,[202,188,72,0,14,1,0,0,184,122,22,0,0,0,0,0]),
   (7962456,[21,58,74,0,14,1,0,0,12,191,25,0,0,0,0,0]),
   (7972632,[82,33,75,0,14,1,0,0,168,25,36,0,0,0,0,0]),
   (7982824,[42,105,76,0,14,1,0,0,108,255,58,0,0,0,0,0]),
   (8036264,[245,93,2,0,15,1,0,0,216,129,1,0,0,0,0,0]),
   (8036280,[225,94,2,0,15,1,0,0,96,130,1,0,0,0,0,0]),
   (8036696,[127,119,2,0,15,1,0,0,36,148,1,0,0,0,0,0]),
   (8059448,[105,121,9,0,15,1,0,0,232,38,7,0,0,0,0,0]),
   (8170584,[63,86,43,0,15,1,0,0,248,155,25,0,0,0,0,0]),
   (8197000,[231,201,49,0,15,1,0,0,228,14,33,0,0,0,0,0]),
   (8197016,[69,202,49,0,15,1,0,0,204,15,33,0,0,0,0,0]),
   (8200472,[28,72,50,0,15,1,0,0,12,58,36,0,0,0,0,0]),
   (8293848,[181,142,69,0,1,0,0,254,0,0,0,0,0,0,0,0]),
   (8314040,[136,249,71,0,1,0,0,254,0,0,0,0,0,0,0,0]),
   (8314232,[77,251,71,0,1,0,0,1,0,0,0,0,0,0,0,0])]

/-- Object string offset, linked nlist index, linked string offset, common name. -/

def names : List (Nat × Nat × Nat × String) :=
  [(11178327,5727,8484157,"__RINvMNtCs3bJEMBXHbwl_4core6resultINtB3_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16VerificationWorkRNtNtBO_5error5ErrorE7map_erruNCINvBK_16verify_committedNtNtBM_17compact_axt_batch21AxtTransferSegmentAirEs_0EBO_"),
   (11178074,5728,8484393,"__RINvMNtCs3bJEMBXHbwl_4core6resultINtB3_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16VerificationWorkRNtNtBO_5error5ErrorE7map_erruNCINvBK_16verify_committedNtNtBM_30compact_execution_effect_batch25ExecutionEffectSegmentAirEs_0EBO_"),
   (11077920,5754,8490695,"__RINvMNtCs3bJEMBXHbwl_4core6resultINtB3_6ResultRNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine17VerifiedDeepProofRNtNtBP_5error5ErrorE3mapNtBL_16VerificationWorkNvMBL_BJ_4workEBP_"),
   (12275346,7,13048465,"__RINvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend18compact_public_apiNtB3_12DeepVerifier22verify_frame_committedNtNtB5_17compact_axt_batch21AxtTransferSegmentAirEB7_"),
   (12275164,8,13048630,"__RINvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend18compact_public_apiNtB3_12DeepVerifier22verify_frame_committedNtNtB5_30compact_execution_effect_batch25ExecutionEffectSegmentAirEB7_"),
   (12594604,7176,8949937,"__RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtB4_6result6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine17VerifiedDeepProofNtNtB13_5error5ErrorEEB13_"),
   (12353926,122,13068868,"__RINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB4_17compact_axt_batch21AxtTransferSegmentAirEB6_"),
   (12353114,123,13069000,"__RINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB4_30compact_execution_effect_batch25ExecutionEffectSegmentAirEB6_"),
   (12198894,191,13079008,"__RINvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q7720observe_verificationNtNtB6_17compact_axt_batch21AxtTransferSegmentAirEB8_"),
   (12198449,192,13079141,"__RINvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q7720observe_verificationNtNtB6_30compact_execution_effect_batch25ExecutionEffectSegmentAirEB8_"),
   (12226462,289,13095530,"__RNCINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB6_17compact_axt_batch21AxtTransferSegmentAirE0B8_"),
   (12214667,290,13095665,"__RNCINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB6_17compact_axt_batch21AxtTransferSegmentAirEs_0B8_"),
   (12226310,291,13095802,"__RNCINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB6_30compact_execution_effect_batch25ExecutionEffectSegmentAirE0B8_"),
   (12214513,292,13095954,"__RNCINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB6_30compact_execution_effect_batch25ExecutionEffectSegmentAirEs_0B8_"),
   (11247826,14122,11169159,"__RNvMNtCs3bJEMBXHbwl_4core6resultINtB2_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine17VerifiedDeepProofNtNtBN_5error5ErrorE6as_refBN_"),
   (7801722,21826,12887549,"__RNvMNtCsfy0NPANxHkc_6norito4coreNtB2_12DecodeLimits3new"),
   (8777344,1114,13193565,"__RNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engineNtB2_17VerifiedDeepProof4work"),
   (7857708,15773,11591983,"__RNvMs_NtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q77NtB4_14VerifierLimits11for_segment"),
   (7883395,15774,11592077,"__RNvMs_NtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q77NtB4_14VerifierLimits5exact"),
   (8734483,1750,13252762,"__RNvNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof29decode_limits_with_allocation"),
   (7918939,15990,11624292,"__RNvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine26verification_payload_bytes"),
   (12117145,2387,13336690,"__RNvYNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engineNtB5_17VerifiedDeepProof4workINtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTRBX_EE9call_onceB9_"),
   (8711843,23088,13045968,"__RNvYjNtNtCs3bJEMBXHbwl_4core3cmp3Ord3minCs2UTXdTUnEJV_11toml_parser"),
   (7792823,23100,13046421,"_memcpy")]

/-- Object symbol index, first relocation index and record count. -/
def window : Slot → Nat × Nat × Nat
  | .charge => (23011,52400,0)
  | .limits => (7519,52745,2)
  | .segment => (22794,59956,3)
  | .exact => (22795,59954,2)
  | .entryAxt => (651,131102,3)
  | .entryEffect => (653,131099,3)
  | .commitAxt => (652,104859,7)
  | .commitEffect => (654,104850,7)
  | .borrow => (21143,77620,0)
  | .mapWork => (12775,132472,2)
  | .eraseAxt => (12748,132578,3)
  | .eraseEffect => (12749,132575,3)
  | .invokeWork => (428,190,1)
  | .readWork => (4047,77338,1)
  | .unitAxt => (406,85082,0)
  | .unitEffect => (407,85060,0)

def relocations : Records :=
  [(5734808,[36,112,59,0,207,15,0,45]),
   (6155248,[148,138,36,0,175,112,0,45]),
   (6155256,[108,138,36,0,157,117,0,45]),
   (6212920,[4,129,33,0,169,117,0,45]),
   (6212928,[192,128,33,0,227,89,0,45]),
   (6212936,[20,128,33,0,169,117,0,45]),
   (6212944,[200,127,33,0,169,117,0,45]),
   (6212952,[172,127,33,0,11,89,0,45]),
   (6351992,[208,47,26,0,169,117,0,45]),
   (6572088,[176,81,13,0,169,117,0,45]),
   (6572096,[152,81,13,0,74,9,0,45]),
   (6572104,[136,81,13,0,205,49,0,45]),
   (6572112,[120,81,13,0,231,49,0,45]),
   (6572120,[84,81,13,0,117,55,0,45]),
   (6572128,[64,81,13,0,151,82,0,45]),
   (6572136,[56,81,13,0,73,9,0,45]),
   (6572160,[224,80,13,0,169,117,0,45]),
   (6572168,[200,80,13,0,71,9,0,45]),
   (6572176,[184,80,13,0,204,49,0,45]),
   (6572184,[168,80,13,0,231,49,0,45]),
   (6572192,[132,80,13,0,117,55,0,45]),
   (6572200,[112,80,13,0,151,82,0,45]),
   (6572208,[104,80,13,0,70,9,0,45]),
   (6782080,[232,73,2,0,142,2,0,45]),
   (6782088,[208,73,2,0,10,89,0,45]),
   (6782096,[188,73,2,0,169,117,0,45]),
   (6782104,[112,73,2,0,140,2,0,45]),
   (6782112,[88,73,2,0,10,89,0,45]),
   (6782120,[68,73,2,0,169,117,0,45]),
   (6793064,[188,141,1,0,169,117,0,45]),
   (6793072,[164,141,1,0,172,1,0,45]),
   (6793888,[4,124,1,0,169,117,0,45]),
   (6793896,[240,123,1,0,169,117,0,45]),
   (6793904,[192,123,1,0,151,1,0,45]),
   (6793912,[124,123,1,0,169,117,0,45]),
   (6793920,[104,123,1,0,169,117,0,45]),
   (6793928,[56,123,1,0,150,1,0,45])]

def placeholders : Records :=
  [(98272,[0,0,0,148]),
   (98320,[0,0,0,148]),
   (98340,[0,0,0,148]),
   (98408,[0,0,0,148]),
   (98456,[0,0,0,148]),
   (98476,[0,0,0,148]),
   (102988,[0,0,0,148]),
   (103012,[0,0,0,148]),
   (151020,[0,0,0,148]),
   (151040,[0,0,0,148]),
   (151064,[0,0,0,148]),
   (151140,[0,0,0,148]),
   (151160,[0,0,0,148]),
   (151184,[0,0,0,148]),
   (873744,[0,0,0,148]),
   (873752,[0,0,0,148]),
   (873772,[0,0,0,148]),
   (873808,[0,0,0,148]),
   (873824,[0,0,0,148]),
   (873840,[0,0,0,148]),
   (873864,[0,0,0,148]),
   (873952,[0,0,0,148]),
   (873960,[0,0,0,148]),
   (873980,[0,0,0,148]),
   (874016,[0,0,0,148]),
   (874032,[0,0,0,148]),
   (874048,[0,0,0,148]),
   (874072,[0,0,0,148]),
   (1717368,[0,0,0,148]),
   (2196564,[0,0,0,148]),
   (2196592,[0,0,0,148]),
   (2196668,[0,0,0,148]),
   (2196840,[0,0,0,148]),
   (2196908,[0,0,0,148]),
   (2395924,[0,0,0,148]),
   (2395964,[0,0,0,148]),
   (3896524,[0,0,0,148])]

/-- Unsigned little-endian fields in length-checked records. -/
def field (bs : Bytes) (start : Nat) (width : Nat := 4) :=
  ((bs.drop start).take width).foldr (fun byte high => byte + 256 * high) 0

def record (table : Records) (pos size : Nat) : Option Bytes := do
  let bs ← table.lookup pos
  guard (bs.length == size && bs.all (· < 256))
  return bs

/-- Walk load-command headers by cmdsize, rejecting a repeated or absent
LC_SYMTAB and a count inconsistent with the end of the command block. -/
def commands (table : Records) (stop : Nat) : Nat → Nat → Option Nat → Option Nat
  | 0, pos, sym => if pos = stop then sym else none
  | n+1, pos, sym => do
    let raw ← table.lookup pos
    let len := field raw 4
    guard (8 ≤ raw.length ∧ 8 ≤ len ∧ pos + len ≤ stop)
    if field raw 0 = 2 then
      guard (sym.isNone && len == 24)
      commands table stop n (pos + len) (some pos)
    else commands table stop n (pos + len) sym

structure Layout where
  addr : Nat
  textSize : Nat
  raw : Nat
  rel : Nat
  nrel : Nat
  sym : Nat
  nsym : Nat
  str : Nat
  strSize : Nat
  deriving DecidableEq, Repr

/-- The selected files both begin with LC_SEGMENT_64 and __TEXT,__text. -/
def headers (table : Records) (kind : Nat) : Option Layout := do
  let header ← record table 0 32
  guard (field header 0 = 0xfeedfacf ∧ field header 4 = 0x100000c ∧ field header 12 = kind)
  let stop := 32 + field header 20
  let pos ← commands table stop (field header 16) 32 none
  let syms ← record table pos 24
  let seg ← record table 32 72
  guard (field seg 0 = 25 ∧ 0 < field seg 64 ∧ field seg 4 = 72 + 80 * field seg 64)
  let sec ← record table 104 80
  guard (field sec 0 16 = 0x747865745f5f ∧ field sec 16 16 = 0x545845545f5f)
  let q : Layout := ⟨field sec 32 8,field sec 40 8,field sec 48,field sec 56,field sec 60,
    field syms 8,field syms 12,field syms 16,field syms 20⟩
  guard (stop ≤ q.raw ∧ q.addr % 4 = 0)
  return q

def extent (q : Layout) :=
  max (max (q.raw + q.textSize) (q.rel + 8 * q.nrel))
      (max (q.sym + 16 * q.nsym) (q.str + q.strSize))

def parse (table : Records) (kind size : Nat) : Option Layout := do
  let q ← headers table kind
  if extent q ≤ size then some q else none

def obj : Layout := ⟨0,3901204,1192,5733288,134686,7309040,30125,7791040,5403592⟩
def exe : Layout := ⟨1736,3901204,1736,0,0,7944632,23105,8329032,5089216⟩

theorem object_layout : parse objectHeaders 1 13194632 = some obj := by rfl
/-- All referenced sections end at or before the end of the string table.
The length of the subsequent code signature varies with the linked filename. -/
theorem bundle_extent (size : Nat) :
    parse bundleHeaders 8 size = some exe ↔ 13418248 ≤ size := by
  have h : headers bundleHeaders 8 = some exe := by rfl
  have stop : extent exe = 13418248 := by rfl
  simp [parse,h,stop]

theorem bundle_layout : parse bundleHeaders 8 13418248 = some exe := by rfl

/-- String file position and optional address. Undefined external symbols
must have section zero and zero value. Defined symbols must lie in text. -/
def nlist (layout : Layout) (table : Records) (i : Nat) : Option (Nat × Option Nat) := do
  guard (i < layout.nsym)
  let row ← record table (layout.sym + 16*i) 16
  let off := field row 0
  guard (off < layout.strSize)
  let ty := field row 4 1
  let sect := field row 5 1
  let addr := field row 8 8
  if ty = 1 ∧ sect = 0 ∧ addr = 0 then return (layout.str + off,none)
  guard ((ty = 14 ∨ ty = 15) ∧ sect = 1 ∧ layout.addr ≤ addr ∧
    addr + 4 ≤ layout.addr + layout.textSize ∧ addr % 4 = 0)
  return (layout.str + off,some addr)

/-- Match an undefined nlist entry to the exact indirect symbol, by name
and by its linked symbol index. -/
def importedStub (idx : Nat) (name : String) : Option Nat := do
  let x ← [NativeLoading.Import.limits,.minimum,.copy].find? fun x =>
    NativeLoading.symbolIndex x == idx && NativeLoading.label x == name
  return NativeLoading.stub x

def resolve (src dest : Layout) (idx : Nat) : Option (Option Nat × Nat) := do
  let (oldName,fromAddr) ← nlist src objectSymbols idx
  let (j,str,name) ← names.lookup oldName
  let (newName,toAddr) ← nlist dest bundleSymbols j
  guard (newName = str)
  match fromAddr, toAddr with
  | some a, some b => return (some a,b)
  | none, none => return (none,← importedStub j name)
  | _, _ => none

/-- Little-endian relocation_info. The high byte 0x2d means a BRANCH26
with an external symbol index, four-byte instruction and PC-relative
addressing. This excludes scattered records and nonzero BL addends. -/
def readRel (src : Layout) (table : Records) (index : Nat) : Option (Nat × Nat) := do
  guard (index < src.nrel)
  let bytes ← record table (src.rel + 8*index) 8
  let loc := field bytes 0
  let info := field bytes 4
  guard (loc < 2^31 ∧ loc % 4 = 0 ∧ loc + 4 ≤ src.textSize ∧ info / 2^24 = 0x2d)
  let opcode ← record placeholders (src.raw + loc) 4
  guard (field opcode 0 = 0x94000000)
  return (loc, info % 2^24)

def readCall (src dest : Layout) (s : Slot) (base index : Nat) : Option (Nat × Nat) := do
  let (pos,idx) ← readRel src relocations index
  guard (base ≤ pos ∧ pos < base + (original s).words.length * 4)
  let i := (pos - base) / 4
  guard ((original s).words[i]? == some 0x94000000)
  let (_,target) ← resolve src dest idx
  let (id,_) ← symbols.lookup target
  return (i,id)

/-- Recover in increasing instruction order from the descending
relocation run. Reject an unresolved entry instead of dropping it. -/
def recover (src dest : Layout) (s : Slot) : Option (List (Nat × Nat)) := do
  let (idx,start,count) := window s
  let (some base,linked) ← resolve src dest idx | none
  guard (linked = address s ∧ base + 4 * (original s).words.length ≤ src.textSize ∧
    linked + 4 * (words s).length ≤ dest.addr + dest.textSize ∧ start + count ≤ src.nrel)
  (List.range count).reverse.mapM fun n => readCall src dest s base (start+n)

def decode (s : Slot) : Option (List (Nat × Nat)) := do
  let src ← parse objectHeaders 1 13194632
  let dest ← parse bundleHeaders 8 13418248
  recover src dest s

theorem decoded_eq (s : Slot) : decode s = some (fixups s) := by
  unfold decode
  rw [object_layout,bundle_layout]
  change recover obj exe s = _
  cases s <;> rfl

/-- Separating the high byte into the type, extern, length and PC-relative
fields is equivalent to the single byte test for a 32-bit info word. -/
theorem br26_iff (info : Nat) (width : info < 2^32) :
    info / 2^24 = 0x2d ↔
      info / 2^28 % 16 = 2 ∧ info / 2^27 % 2 = 1 ∧
      info / 2^25 % 4 = 2 ∧ info / 2^24 % 2 = 1 := by omega

/-- The recovered object records alone drive reconstruction of the linked
instruction words, with no linked word used as a patch operand. -/
def assemble (s : Slot) : Option (List Nat) := do
  let rels ← decode s
  (original s).words.zipIdx.mapM fun (w,i) => do
    match rels.lookup i with
    | none => return w
    | some id =>
      let (dest,_,_) ← symbols.find? fun row => row.2.1 == id
      patch (Live.pcAt s i) dest

theorem assembled_eq (s : Slot) : assemble s = some (words s) := by
  unfold assemble
  rw [decoded_eq]
  cases s <;> rfl

theorem every_record (offset : UInt64) (s : Slot) {i id : Nat}
    (site : (i,id) ∈ (decode s).getD []) :
    ∃ (word : UInt32) (target : UInt64) (kind : Call),
      fetch offset (pc offset s i) = some word ∧
      bl (pc offset s i) word = some (target,pc offset s (i+1)) ∧
      symbols.lookup (target - offset).toNat = some (id,kind) ∧
      (original s).calls.lookup i = some kind := by
  rw [decoded_eq] at site
  exact every_call offset s site

/-- End at the lazy-binding record or at a resolver-provided value for
the same pointer. No successful lookup or dispatch is a premise. -/
theorem imported_record (offset : UInt64) (ok : NativeLoading.placement offset)
    (s : Slot) (i : Nat) (x : NativeLoading.Import)
    (site : (i,NativeLoading.idOf x) ∈ (decode s).getD [])
    (resolver : NativeLoading.Import → UInt64) :
    ∃ word target cellAddr,
      fetch offset (pc offset s i) = some word ∧
      bl (pc offset s i) word = some (target,pc offset s (i+1)) ∧
      NativeLoading.loadAddress offset.toNat target.toNat = some cellAddr ∧
      NativeLoading.lazyRequest offset.toNat cellAddr =
        some (0x3be3a4 + (offset.toNat : Int),cellAddr,
          NativeLoading.scope x,(NativeLoading.label x).toList.map Char.toNat) ∧
      NativeLoading.bound resolver offset.toNat cellAddr = some (resolver x) := by
  rw [decoded_eq] at site
  obtain ⟨w,target,cell,fetched,taken,_,_,addr,_,_,request,_,resolved⟩ :=
    NativeLoading.imported offset ok s i x site resolver
  exact ⟨w,target,cell,fetched,taken,addr,request,resolved⟩

end Fastpq.Security.Link.RelocationBytes
