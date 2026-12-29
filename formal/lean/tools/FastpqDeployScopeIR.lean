import Lean

/-! The arm64 deploy instantiation of Norito's decode scope in FASTPQ unit 00.
The language is specific to this function. Each constructor stands for one
complete basic block, including the SSA wiring and fixed call operands below.
Printing the program must reproduce the entire llvm-dis definition. This
checks the spelling of the target, the attributes and all successor labels
in the retained excerpt. The block semantics are in FastpqDeployScope.

TODO: verify the bitcode reader and the LLVM meaning of metadata, provenance,
landing pads and the ABI independently of these fixed instruction templates. -/

-- Rust: crates/norito/src/core.rs::pub fn with_decode_limits_scope
namespace Fastpq.Security.DeployScope
set_option maxRecDepth 4096
set_option maxHeartbeats 750000

inductive Block where
  | enter (depth count normal unwind : Nat)
  | drop (resumeAt panicAt : Nat)
  | owner (field tag arc shared : Nat)
  | release (amount last slow next : Nat)
  | acquire (next : Nat)
  | charged (next : Nat)
  | finish
  | abort
  | resume

def program : List (Nat × Block) := [
  (3, .enter 64 1 9 7),
  (7, .drop 22 20),
  (9, .owner 8 0 13 18),
  (13, .release 1 1 17 19),
  (17, .acquire 19),
  (18, .charged 19),
  (19, .finish),
  (20, .abort),
  (22, .resume)]

def render : Nat × Block → List String
  | (3, .enter depth count normal unwind) =>
    ["define hidden void @_RINvNtCshHpovKjHpbg_6norito4core24with_decode_limits_scopeINtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend23compact_model_statement18candidate_artifact16VerifiedArtifactNtB1y_13ArtifactErrorENCNvNtB1y_16execution_effect6verify0EB1E_(ptr dead_on_unwind noalias nofree noundef writable sret([472 x i8]) align 8 captures(none) dereferenceable(472) %0, ptr noalias nofree noundef align 8 captures(address) dead_on_return dereferenceable(40) %1, ptr noalias nofree noundef readonly align 8 captures(none) dead_on_return dereferenceable(56) %2) unnamed_addr #0 personality ptr @rust_eh_personality !guid !1333 {\n  %4 = alloca [72 x i8], align 8\n  call void @llvm.lifetime.start.p0(ptr nonnull %4)\n  call void @_RNvMs4_NtCshHpovKjHpbg_6norito4coreNtB5_19DecodeBudgetContext3new(ptr noalias nofree noundef nonnull sret([72 x i8]) align 8 captures(none) dereferenceable(72) %4, ptr noalias nofree noundef nonnull align 8 captures(address) dereferenceable(40) %1)\n  %5 = getelementptr inbounds nuw i8, ptr %4, i64 ",
    toString depth,
    "\n  %6 = load i64, ptr %5, align 8, !noundef !232\n  invoke void @_RINvNtNtCshHpovKjHpbg_6norito4core12budget_scope11with_layersINtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend23compact_model_statement18candidate_artifact16VerifiedArtifactNtB1B_13ArtifactErrorENCNvNtB1B_16execution_effect6verify0EB1H_(ptr noalias nofree noundef nonnull sret([472 x i8]) align 8 captures(none) dereferenceable(472) %0, ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) %4, i64 noundef ",
    toString count,
    ", i64 noundef %6, ptr noalias nofree noundef nonnull readonly align 8 captures(none) dereferenceable(56) %2)\n          to label %",
    toString normal,
    " unwind label %",
    toString unwind,
    "\n\n"]
  | (7, .drop resumeAt panicAt) =>
    ["7:                                                ; preds = %3\n  %8 = landingpad { ptr, i32 }\n          cleanup\n  invoke fastcc void @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core19DecodeBudgetContextECshkt6DMuYGDK_13fastpq_prover(ptr noalias nofree noundef align 8 dereferenceable(72) %4) #21\n          to label %",
    toString resumeAt,
    " unwind label %",
    toString panicAt,
    "\n\n"]
  | (9, .owner field tag arc shared) =>
    ["9:                                                ; preds = %3\n  call void @llvm.experimental.noalias.scope.decl(metadata !1334)\n  call void @llvm.experimental.noalias.scope.decl(metadata !1337)\n  call void @llvm.experimental.noalias.scope.decl(metadata !1340)\n  call void @llvm.experimental.noalias.scope.decl(metadata !1343)\n  %10 = load i64, ptr %4, align 8, !range !674, !alias.scope !1346, !noundef !232\n  %11 = getelementptr inbounds nuw i8, ptr %4, i64 ",
    toString field,
    "\n  %12 = icmp eq i64 %10, ",
    toString tag,
    "\n  br i1 %12, label %",
    toString arc,
    ", label %",
    toString shared,
    "\n\n"]
  | (13, .release amount last slow next) =>
    ["13:                                               ; preds = %9\n  call void @llvm.experimental.noalias.scope.decl(metadata !1347)\n  call void @llvm.experimental.noalias.scope.decl(metadata !1350)\n  %14 = load ptr, ptr %11, align 8, !alias.scope !1353, !nonnull !232, !noundef !232\n  %15 = atomicrmw sub ptr %14, i64 ",
    toString amount,
    " release, align 8, !noalias !1353\n  %16 = icmp eq i64 %15, ",
    toString last,
    "\n  br i1 %16, label %",
    toString slow,
    ", label %",
    toString next,
    "\n\n"]
  | (17, .acquire next) =>
    ["17:                                               ; preds = %13\n  fence acquire\n  call void @_RNvMsn_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersE9drop_slowBK_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %11) #22\n  br label %",
    toString next,
    "\n\n"]
  | (18, .charged next) =>
    ["18:                                               ; preds = %9\n  call void @_RNvXsj_NtCs6FMiyVk6nu0_16iroha_allocation6sharedINtB5_6SharedNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersNtB7_16AllocationChargeENtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4dropCshkt6DMuYGDK_13fastpq_prover(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %11)\n  br label %",
    toString next,
    "\n\n"]
  | (19, .finish) =>
    ["19:                                               ; preds = %18, %17, %13\n  call void @llvm.lifetime.end.p0(ptr nonnull %4)\n  ret void\n\n"]
  | (20, .abort) =>
    ["20:                                               ; preds = %7\n  %21 = landingpad { ptr, i32 }\n          filter [0 x ptr] zeroinitializer\n  call void @_RNvNtCs3bJEMBXHbwl_4core9panicking16panic_in_cleanup() #20\n  unreachable\n\n"]
  | (22, .resume) =>
    ["22:                                               ; preds = %7\n  resume { ptr, i32 } %8\n}\n"]

  | _ => ["invalid block label"]

/-- Read the retained definition in chunks. The lengths select fixed text.
A zero asks for the next decimal operand. The reader neither supplies
numbers nor interprets the instructions. Each token is a literal in the
kernel equality. Check the complete input independently below. -/
private def lengths : List (List Nat) :=
  [[1060, 0, 539, 0, 129, 0, 15, 0, 2],
   [339, 0, 15, 0, 2],
   [460, 0, 26, 0, 21, 0, 9, 0, 2],
   [315, 0, 59, 0, 21, 0, 9, 0, 2],
   [288, 0, 2],
   [367, 0, 2],
   [136],
   [226],
   [90]]

open Lean Elab Term in
elab "scopeTokens" : term => do
  let mut input := (include_str "FastpqDeployScope.ll").toList
  let mut result : List (List String) := []
  for widths in lengths do
    let mut row := []
    for width in widths do
      let chunk := if width = 0 then input.takeWhile Char.isDigit else input.take width
      row := String.ofList chunk :: row
      input := input.drop chunk.length
    result := row.reverse :: result
  unless input.isEmpty do throwError "unconsumed scope text"
  return toExpr result.reverse

def tokens : List (List String) := scopeTokens

#guard String.join tokens.flatten == (include_str "FastpqDeployScope.ll")

theorem exactIR : program.map render = tokens := by rfl

#print axioms exactIR
end Fastpq.Security.DeployScope
