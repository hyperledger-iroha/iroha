import FastpqDeployResult

/-! Norito's decode context constructor, deploy build at e3ab3bf1dc1a.
The excerpts in FastpqDeployContext.ll follow the constructor in unit 00,
the note_fresh_budget forwarding call in unit 09 and both TLS callbacks
in unit 06. The raw snippets preserve each unit’s own metadata numbering.
Offsets count bytes in disjoint objects. A pointer store records its
64-bit address, with pointer provenance left to the memory model.

TODO: prove the extraction from LLVM, allocator and TLS runtime contracts,
pointer provenance and disjointness, and the machine implementation of
the atomic operations. These results start at the indicated IR operations. -/

-- Rust: crates/norito/src/core.rs::impl DecodeBudgetContext
-- Rust: crates/norito/src/core.rs::impl DecodeBudgetLayer
-- Rust: crates/norito/src/core/decode_attempt.rs::pub(super) fn note_fresh_budget(
namespace Fastpq.Security.DeployContext
open DeployResult (Image)
set_option maxHeartbeats 1600000
set_option maxRecDepth 4096

/-- Operands shared by the IR printer and byte semantics. The other
operands, SSA wiring and successor labels are fixed in this template. -/
structure Layout where
  depthCell : Nat
  heapBytes : Nat
  heapAlign : Nat
  strongInit : Nat
  weakOffset : Nat
  weakInit : Nat
  countersOffset : Nat
  limitOffset : Nat
  zeroBytes : Nat
  limitSize : Nat
  ownedTag : Nat
  pointerOffset : Nat
  layerSize : Nat
  baseOffset : Nat
  scopeOffset : Nat
  releaseCount : Nat
  lastOwner : Nat
  borrowFree : Nat
  observerOffset : Nat
  absentTag : Nat
  familyOffset : Nat
  cloneCount : Nat
  familyPtrOffset : Nat
  attemptOffset : Nat
  borrowRelease : Nat

def program : Layout where
  depthCell := 48
  heapBytes := 40
  heapAlign := 8
  strongInit := 1
  weakOffset := 8
  weakInit := 1
  countersOffset := 16
  limitOffset := 16
  zeroBytes := 24
  limitSize := 40
  ownedTag := 0
  pointerOffset := 8
  layerSize := 56
  baseOffset := 56
  scopeOffset := 64
  releaseCount := 1
  lastOwner := 1
  borrowFree := 0
  observerOffset := 8
  absentTag := 2
  familyOffset := 32
  cloneCount := 1
  familyPtrOffset := 40
  attemptOffset := 48
  borrowRelease := 1

def render (p : Layout) : String :=
  String.join [
    "; Norito unit 00\nsource_filename = \"norito.ce2a269a81efc7f8-cgu.00\"\ntarget datalayout = \"e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32\"\ntarget triple = \"arm64-apple-macosx11.0.0\"\n@_RNvNtCshHpovKjHpbg_6norito4core20DECODE_NESTING_DEPTH = constant ptr @_RNvYNCNvNtCshHpovKjHpbg_6norito4core20DECODE_NESTING_DEPTH0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTRNtB6_9DecodeTlsEE9call_onceB8_, align 8, !guid !3\n@anon.38478deffb4a55908517574c4d1bfb53.4 = private unnamed_addr constant ptr @_RNvYNCNKNvNtCshHpovKjHpbg_6norito4core6DECODE0s_0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTINtNtBS_6option6OptionQIB1x_NtB8_9DecodeTlsEEEE9call_onceBa_, align 8, !guid !10\ndefine internal noundef nonnull ptr @_RNvYNCNKNvNtCshHpovKjHpbg_6norito4core6DECODE0s_0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTINtNtBS_6option6OptionQIB1x_NtB8_9DecodeTlsEEEE9call_onceBa_(ptr noalias nofree readnone align 8 captures(none) %0) unnamed_addr #15 personality ptr @rust_eh_personality !guid !6097 {\n  %2 = tail call noundef nonnull align 8 ptr @llvm.threadlocal.address.p0(ptr @_RNvNCNKNvNtCshHpovKjHpbg_6norito4core6DECODE0s_023___RUST_STD_INTERNAL_VAL)\n  ret ptr %2\n}\ndefine internal noundef nonnull align 8 ptr @_RNvYNCNvNtCshHpovKjHpbg_6norito4core20DECODE_NESTING_DEPTH0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTRNtB6_9DecodeTlsEE9call_onceB8_(ptr nofree noundef nonnull readnone align 8 captures(ret: address, provenance) %0) unnamed_addr #15 personality ptr @rust_eh_personality !guid !6102 {\n  %2 = getelementptr inbounds nuw i8, ptr %0, i64 ",
    toString p.depthCell,
    "\n  ret ptr %2\n}\ndefine void @_RNvMs4_NtCshHpovKjHpbg_6norito4coreNtB5_19DecodeBudgetContext3new(ptr dead_on_unwind noalias nofree noundef writable writeonly sret([72 x i8]) align 8 captures(none) dereferenceable(72) %0, ptr noalias nofree noundef readonly align 8 captures(none) dead_on_return dereferenceable(40) %1) unnamed_addr #0 personality ptr @rust_eh_personality !guid !3982 {\n  %3 = alloca [56 x i8], align 8\n  %4 = tail call noundef i64 @_RINvMs2_NtNtCsdnanKjkF2cC_3std6thread5localINtB6_8LocalKeyNtNtCshHpovKjHpbg_6norito4core9DecodeTlsE4withNCINvMs0_BW_INtBW_10DecodeCelljE4withjNvMs8_NtCs3bJEMBXHbwl_4core4cellINtB2m_4CelljE3getE0jEBY_(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8) @anon.38478deffb4a55908517574c4d1bfb53.4, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8) @_RNvNtCshHpovKjHpbg_6norito4core20DECODE_NESTING_DEPTH)\n  call void @llvm.lifetime.start.p0(ptr nonnull %3), !noalias !3983\n  tail call void @_RNvCs5fGHjzWXRav_7___rustc35___rust_no_alloc_shim_is_unstable_v2() #37, !noalias !3987\n  %5 = tail call noundef align 8 dereferenceable_or_null(40) ptr @_RNvCs5fGHjzWXRav_7___rustc12___rust_alloc(i64 noundef range(i64 40, 737) ",
    toString p.heapBytes,
    ", i64 noundef ",
    toString p.heapAlign,
    ") #37, !noalias !3987\n  %6 = icmp eq ptr %5, null\n  br i1 %6, label %7, label %8, !prof !659\n\n7:                                                ; preds = %2\n  tail call void @_RNvNtCs8Hh7wWMBHrQ_5alloc5alloc18handle_alloc_error(i64 noundef ",
    toString p.heapAlign,
    ", i64 noundef ",
    toString p.heapBytes,
    ") #35, !noalias !3987\n  unreachable\n\n8:                                                ; preds = %2\n  store i64 ",
    toString p.strongInit,
    ", ptr %5, align 8, !noalias !3983\n  %9 = getelementptr inbounds nuw i8, ptr %5, i64 ",
    toString p.weakOffset,
    "\n  store i64 ",
    toString p.weakInit,
    ", ptr %9, align 8, !noalias !3983\n  %10 = getelementptr inbounds nuw i8, ptr %5, i64 ",
    toString p.countersOffset,
    "\n  %11 = getelementptr inbounds nuw i8, ptr %3, i64 ",
    toString p.limitOffset,
    "\n  tail call void @llvm.memset.p0.i64(ptr noundef nonnull align 8 dereferenceable(24) %10, i8 0, i64 ",
    toString p.zeroBytes,
    ", i1 false), !noalias !3983\n  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(40) %11, ptr noundef nonnull readonly align 8 dereferenceable(40) %1, i64 ",
    toString p.limitSize,
    ", i1 false), !noalias !3990\n  store i64 ",
    toString p.ownedTag,
    ", ptr %3, align 8, !noalias !3983\n  %12 = getelementptr inbounds nuw i8, ptr %3, i64 ",
    toString p.pointerOffset,
    "\n  store ptr %5, ptr %12, align 8, !noalias !3983\n  invoke void @_RNvNtNtCshHpovKjHpbg_6norito4core14decode_attempt17note_fresh_budget(ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(16) %3)\n          to label %18 unwind label %13, !noalias !3983\n\n13:                                               ; preds = %8\n  %14 = landingpad { ptr, i32 }\n          cleanup\n  invoke fastcc void @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core17DecodeBudgetLayerEBF_(ptr noalias nofree noundef align 8 dereferenceable(56) %3) #39\n          to label %17 unwind label %15, !noalias !3983\n\n15:                                               ; preds = %13\n  %16 = landingpad { ptr, i32 }\n          filter [0 x ptr] zeroinitializer\n  call void @_RNvNtCs3bJEMBXHbwl_4core9panicking16panic_in_cleanup() #36, !noalias !3983\n  unreachable\n\n17:                                               ; preds = %13\n  resume { ptr, i32 } %14\n\n18:                                               ; preds = %8\n  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(56) %0, ptr noundef nonnull align 8 dereferenceable(56) %3, i64 ",
    toString p.layerSize,
    ", i1 false)\n  call void @llvm.lifetime.end.p0(ptr nonnull %3), !noalias !3983\n  %19 = getelementptr inbounds nuw i8, ptr %0, i64 ",
    toString p.baseOffset,
    "\n  store i64 %4, ptr %19, align 8\n  %20 = getelementptr inbounds nuw i8, ptr %0, i64 ",
    toString p.scopeOffset,
    "\n  store i64 %4, ptr %20, align 8\n  ret void\n}\ndefine internal fastcc void @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core17DecodeBudgetLayerEBF_(ptr noalias nofree noundef nonnull align 8 dereferenceable(56) %0) unnamed_addr #0 !guid !1158 {\n  tail call void @llvm.experimental.noalias.scope.decl(metadata !1159)\n  %2 = load i64, ptr %0, align 8, !range !642, !alias.scope !1159, !noundef !620\n  %3 = getelementptr inbounds nuw i8, ptr %0, i64 ",
    toString p.pointerOffset,
    "\n  %4 = icmp eq i64 %2, ",
    toString p.ownedTag,
    "\n  br i1 %4, label %5, label %10\n\n5:                                                ; preds = %1\n  tail call void @llvm.experimental.noalias.scope.decl(metadata !1162)\n  tail call void @llvm.experimental.noalias.scope.decl(metadata !1165)\n  %6 = load ptr, ptr %3, align 8, !alias.scope !1168, !nonnull !620, !noundef !620\n  %7 = atomicrmw sub ptr %6, i64 ",
    toString p.releaseCount,
    " release, align 8, !noalias !1168\n  %8 = icmp eq i64 %7, ",
    toString p.lastOwner,
    "\n  br i1 %8, label %9, label %11\n\n9:                                                ; preds = %5\n  fence acquire\n  tail call void @_RNvMsn_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersE9drop_slowBK_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %3) #38\n  br label %11\n\n10:                                               ; preds = %1\n  tail call void @_RNvXsj_NtCs6FMiyVk6nu0_16iroha_allocation6sharedINtB5_6SharedNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersNtB7_16AllocationChargeENtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4dropB11_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %3)\n  br label %11\n\n11:                                               ; preds = %10, %9, %5\n  ret void\n}\n",
    "; Norito unit 09\ndefine void @_RNvNtNtCshHpovKjHpbg_6norito4core14decode_attempt17note_fresh_budget(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(16) %0) unnamed_addr #2 !guid !2209 {\n  tail call void @_RINvMs2_NtNtCsdnanKjkF2cC_3std6thread5localINtB6_8LocalKeyINtNtCs3bJEMBXHbwl_4core4cell7RefCellINtNtBZ_6option6OptionNtNtNtCshHpovKjHpbg_6norito4core14decode_attempt8ObserverEEE4withNCNvB1T_17note_fresh_budget0uEB1X_(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8) @anon.2d9c3489cfd047efd248f5beb77dbc56.0, ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(16) %0)\n  ret void\n}\n",
    "; Norito unit 06\ndefine hidden void @_RINvMs2_NtNtCsdnanKjkF2cC_3std6thread5localINtB6_8LocalKeyINtNtCs3bJEMBXHbwl_4core4cell7RefCellINtNtBZ_6option6OptionNtNtNtCshHpovKjHpbg_6norito4core14decode_attempt8ObserverEEE4withNCNvB1T_17note_fresh_budget0uEB1X_(ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(8) %0, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(16) %1) unnamed_addr #2 personality ptr @rust_eh_personality !guid !217 {\n  %3 = load ptr, ptr %0, align 8, !nonnull !53, !noundef !53\n  tail call void @llvm.experimental.noalias.scope.decl(metadata !218)\n  %4 = tail call noundef ptr %3(ptr noalias nofree noundef align 8 dereferenceable_or_null(80) null), !noalias !218, !inline_history !221\n  %5 = icmp eq ptr %4, null\n  br i1 %5, label %63, label %6\n\n6:                                                ; preds = %2\n  tail call void @llvm.experimental.noalias.scope.decl(metadata !222)\n  %7 = load i64, ptr %4, align 8, !noalias !225, !noundef !53\n  %8 = icmp eq i64 %7, ",
    toString p.borrowFree,
    "\n  br i1 %8, label %9, label %13, !prof !151\n\n9:                                                ; preds = %6\n  store i64 -1, ptr %4, align 8, !noalias !225\n  %10 = getelementptr inbounds nuw i8, ptr %4, i64 ",
    toString p.observerOffset,
    "\n  %11 = load i64, ptr %10, align 8, !range !152, !noalias !225, !noundef !53\n  %12 = icmp eq i64 %11, ",
    toString p.absentTag,
    "\n  br i1 %12, label %64, label %14\n\n13:                                               ; preds = %6\n  tail call void @_RNvNtCs3bJEMBXHbwl_4core4cell22panic_already_borrowed(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24) @anon.389109887032fac80dfb0c48e56b6950.20) #29, !noalias !225\n  unreachable\n\n14:                                               ; preds = %9\n  %15 = getelementptr inbounds nuw i8, ptr %4, i64 ",
    toString p.familyOffset,
    "\n  %16 = load i64, ptr %15, align 8, !range !152, !noalias !225, !noundef !53\n  %17 = icmp eq i64 %16, ",
    toString p.absentTag,
    "\n  br i1 %17, label %18, label %64\n\n18:                                               ; preds = %14\n  %19 = load i64, ptr %1, align 8, !range !113, !alias.scope !225, !noundef !53\n  %20 = getelementptr inbounds nuw i8, ptr %1, i64 ",
    toString p.pointerOffset,
    "\n  %21 = trunc nuw i64 %19 to i1\n  br i1 %21, label %22, label %24\n\n22:                                               ; preds = %18\n  %23 = invoke noundef nonnull ptr @_RNvXsh_NtCs6FMiyVk6nu0_16iroha_allocation6sharedINtB5_6SharedNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersNtB7_16AllocationChargeENtNtCs3bJEMBXHbwl_4core5clone5Clone5cloneB11_(ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(8) %20)\n          to label %31 unwind label %29\n\n24:                                               ; preds = %18\n  %25 = load ptr, ptr %20, align 8, !alias.scope !225, !nonnull !53, !noundef !53\n  %26 = atomicrmw add ptr %25, i64 ",
    toString p.cloneCount,
    " monotonic, align 8, !noalias !225\n  %27 = icmp slt i64 %26, 0\n  br i1 %27, label %28, label %33\n\n28:                                               ; preds = %24\n  tail call void @llvm.trap()\n  unreachable\n\n29:                                               ; preds = %22\n  %30 = landingpad { ptr, i32 }\n          cleanup\n  br label %59\n\n31:                                               ; preds = %22\n  %32 = load ptr, ptr %20, align 8, !alias.scope !225\n  br label %33\n\n33:                                               ; preds = %31, %24\n  %34 = phi ptr [ %32, %31 ], [ %25, %24 ]\n  %35 = phi ptr [ %23, %31 ], [ %25, %24 ]\n  %36 = phi i64 [ 8, %31 ], [ ",
    toString p.countersOffset,
    ", %24 ]\n  %37 = phi i64 [ 1, %31 ], [ ",
    toString p.ownedTag,
    ", %24 ]\n  %38 = getelementptr inbounds nuw i8, ptr %34, i64 %36\n  %39 = load atomic i64, ptr %38 monotonic, align 8\n  tail call void @llvm.experimental.noalias.scope.decl(metadata !226)\n  %40 = load i64, ptr %15, align 8, !range !152, !alias.scope !226, !noalias !222, !noundef !53\n  %41 = icmp eq i64 %40, ",
    toString p.absentTag,
    "\n  br i1 %41, label %54, label %42\n\n42:                                               ; preds = %33\n  tail call void @llvm.experimental.noalias.scope.decl(metadata !229)\n  tail call void @llvm.experimental.noalias.scope.decl(metadata !232)\n  %43 = getelementptr inbounds nuw i8, ptr %4, i64 40\n  %44 = icmp eq i64 %40, 0\n  br i1 %44, label %45, label %50\n\n45:                                               ; preds = %42\n  tail call void @llvm.experimental.noalias.scope.decl(metadata !235)\n  tail call void @llvm.experimental.noalias.scope.decl(metadata !238)\n  %46 = load ptr, ptr %43, align 8, !alias.scope !241, !noalias !222, !nonnull !53, !noundef !53\n  %47 = atomicrmw sub ptr %46, i64 1 release, align 8, !noalias !241\n  %48 = icmp eq i64 %47, 1\n  br i1 %48, label %49, label %54\n\n49:                                               ; preds = %45\n  fence acquire\n  invoke void @_RNvMsn_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersE9drop_slowBK_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %43) #33\n          to label %54 unwind label %51\n\n50:                                               ; preds = %42\n  invoke void @_RNvXsj_NtCs6FMiyVk6nu0_16iroha_allocation6sharedINtB5_6SharedNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersNtB7_16AllocationChargeENtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4dropB11_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %43)\n          to label %54 unwind label %51\n\n51:                                               ; preds = %50, %49\n  %52 = landingpad { ptr, i32 }\n          cleanup\n  store i64 %37, ptr %15, align 8, !noalias !222\n  store ptr %35, ptr %43, align 8, !noalias !222\n  %53 = getelementptr inbounds nuw i8, ptr %4, i64 48\n  store i64 %39, ptr %53, align 8, !noalias !222\n  br label %59\n\n54:                                               ; preds = %50, %49, %45, %33\n  store i64 %37, ptr %15, align 8, !noalias !222\n  %55 = getelementptr inbounds nuw i8, ptr %4, i64 ",
    toString p.familyPtrOffset,
    "\n  store ptr %35, ptr %55, align 8, !noalias !222\n  %56 = getelementptr inbounds nuw i8, ptr %4, i64 ",
    toString p.attemptOffset,
    "\n  store i64 %39, ptr %56, align 8, !noalias !222\n  %57 = load i64, ptr %4, align 8, !noalias !222, !noundef !53\n  %58 = add i64 %57, ",
    toString p.borrowRelease,
    "\n  br label %64\n\n59:                                               ; preds = %51, %29\n  %60 = phi { ptr, i32 } [ %52, %51 ], [ %30, %29 ]\n  %61 = load i64, ptr %4, align 8, !noalias !222, !noundef !53\n  %62 = add i64 %61, 1\n  store i64 %62, ptr %4, align 8, !noalias !222\n  resume { ptr, i32 } %60\n\n63:                                               ; preds = %2\n  tail call void @_RNvNtNtCsdnanKjkF2cC_3std6thread5local18panic_access_error(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24) @anon.389109887032fac80dfb0c48e56b6950.2) #29\n  unreachable\n\n64:                                               ; preds = %54, %14, %9\n  %65 = phi i64 [ %58, %54 ], [ 0, %9 ], [ 0, %14 ]\n  store i64 %65, ptr %4, align 8, !noalias !222\n  ret void\n}\ndefine hidden noundef i64 @_RINvMs2_NtNtCsdnanKjkF2cC_3std6thread5localINtB6_8LocalKeyNtNtCshHpovKjHpbg_6norito4core9DecodeTlsE4withNCINvMs0_BW_INtBW_10DecodeCelljE4withjNvMs8_NtCs3bJEMBXHbwl_4core4cellINtB2m_4CelljE3getE0jEBY_(ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(8) %0, ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(8) %1) unnamed_addr #2 personality ptr @rust_eh_personality !guid !441 {\n  %3 = load ptr, ptr %0, align 8, !nonnull !53, !noundef !53\n  %4 = load ptr, ptr %1, align 8\n  %5 = tail call noundef ptr %3(ptr noalias nofree noundef align 8 dereferenceable_or_null(88) null), !inline_history !442\n  %6 = icmp eq ptr %5, null\n  br i1 %6, label %7, label %8\n\n7:                                                ; preds = %2\n  tail call void @_RNvNtNtCsdnanKjkF2cC_3std6thread5local18panic_access_error(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24) @anon.389109887032fac80dfb0c48e56b6950.2) #29\n  unreachable\n\n8:                                                ; preds = %2\n  call void @llvm.assume(i1 true) [ \"nonnull\"(ptr %4) ]\n  %9 = tail call noundef nonnull align 8 ptr %4(ptr noundef nonnull align 8 %5), !inline_history !443\n  %10 = load i64, ptr %9, align 8, !noundef !53\n  ret i64 %10\n}\n"]

-- The elaborator compares the entire rendering. Kernel proofs below use the numeric fields directly.
#guard render program == (include_str "FastpqDeployContext.ll")

/-- Encode a word from its least significant byte. Only the first eight
bytes of a stored word are read. Undefined input bytes are copied verbatim. -/
def encode (n : Nat) : Image
  | 0 => some (UInt8.ofNat n)
  | i+1 => encode (n / 256) i

def read (x : Image) (offset : Nat) : Nat → Nat
  | 0 => 0
  | k+1 => ((x offset).getD 0).toNat + 256 * read x (offset+1) k

abbrev read64 (x : Image) (offset : Nat) := read x offset 8

/-- A word read is used only after a full-width write. For uninitialized
memory the placeholder result of `getD` carries no hardware interpretation. -/
theorem readWritten (x : Image) (off width n : Nat)
    (written : ∀ i, i < width → x (off + i) = encode n i)
    (fits : n < 256 ^ width) : read x off width = n := by
  induction width generalizing n off with
  | zero => simp at fits; simp [read, fits]
  | succ width ih =>
    have low := written 0 (by omega)
    simp only [Nat.add_zero, encode] at low
    have high (i : Nat) (hi : i < width) : x (off + 1 + i) = encode (n / 256) i := by
      rw [show off + 1 + i = off + (i + 1) by omega, written (i + 1) (by omega), encode]
    rw [Nat.pow_succ] at fits
    have hn : n / 256 < 256 ^ width := by omega
    rw [read, low, ih (off+1) _ high hn]
    simp only [Option.getD_some]
    exact Nat.mod_add_div n 256

/-- One bounded write to an object in the byte model. -/
def write (dst : Image) (off len : Nat) (src : Image) : Image :=
  fun i => if off ≤ i ∧ i < off + len then src (i-off) else dst i

/-- Unit 00, block 8 before the call to note_fresh_budget. %5 points
to a fresh ArcInner. The two count stores precede the zero fill. -/
def initializeArc (fresh : Image) : Image :=
  let strong := write fresh 0 8 (encode program.strongInit)
  let weak := write strong program.weakOffset 8 (encode program.weakInit)
  write weak program.countersOffset program.zeroBytes (fun _ => some 0)

/-- The local layer %3 holds an owned counter, then the limits from %1. -/
def layer (limits : Image) (ptr : Nat) : Image :=
  let copied := write (fun _ => none) program.limitOffset program.limitSize limits
  let owned := write copied 0 8 (encode program.ownedTag)
  write owned program.pointerOffset 8 (encode ptr)

/-- Block 18 follows the normal return from note_fresh_budget, which
borrows the counter owner read-only. %4 was captured before allocation. -/
def construct (old limits : Image) (depth ptr : Nat) : Image :=
  let copied := write old 0 program.layerSize (layer limits ptr)
  let base := write copied program.baseOffset 8 (encode depth)
  write base program.scopeOffset 8 (encode depth)

theorem tag (old limits : Image) (depth ptr : Nat) :
    read64 (construct old limits depth ptr) 0 = 0 := by
  apply readWritten _ _ _ _ _ (by decide)
  intro i hi
  simp [construct, layer, write, program, hi, show i < 56 by omega,
    show ¬ 64 ≤ i by omega, show ¬ 56 ≤ i by omega, show ¬ 8 ≤ i by omega]

theorem pointer (old limits : Image) (depth ptr : Nat) (h : ptr < 2^64) :
    read64 (construct old limits depth ptr) 8 = ptr := by
  apply readWritten _ _ _ _ _ h
  intro i hi
  simp [construct, layer, write, program, show 8+i < 56 by omega,
    show ¬ 64 ≤ 8+i by omega, show ¬ 56 ≤ 8+i by omega, show 8+i < 16 by omega]

theorem limitBytes (old limits : Image) (depth ptr i : Nat) (h : i < 40) :
    construct old limits depth ptr (16 + i) = limits i := by
  simp [construct, layer, write, program, show 16+i < 56 by omega, show ¬ 16+i < 16 by omega,
    show ¬ 16+i < 8 by omega, show ¬ 64 ≤ 16+i by omega, show ¬ 56 ≤ 16+i by omega]

theorem baseDepth (old limits : Image) (depth ptr : Nat) (h : depth < 2^64) :
    read64 (construct old limits depth ptr) 56 = depth := by
  apply readWritten _ _ _ _ _ h
  intro i hi
  simp [construct, write, program, show ¬ 64 ≤ 56+i by omega, show 56+i < 64 by omega]

theorem scopeDepth (old limits : Image) (depth ptr : Nat) (h : depth < 2^64) :
    read64 (construct old limits depth ptr) 64 = depth := by
  apply readWritten _ _ _ _ _ h
  intro i hi
  simp [construct, write, program, show 64+i < 72 by omega]

theorem outputFrame (old limits : Image) (depth ptr i : Nat) (h : 72 ≤ i) :
    construct old limits depth ptr i = old i := by
  simp [construct, write, program, show ¬ i < 72 by omega, show ¬ i < 64 by omega,
    show ¬ i < 56 by omega]

theorem arcCounts (fresh : Image) :
    read64 (initializeArc fresh) 0 = 1 ∧ read64 (initializeArc fresh) 8 = 1 := by
  constructor
  · apply readWritten _ _ _ _ _ (by decide)
    intro i hi
    simp [initializeArc, write, program, hi, show ¬ 16 ≤ i by omega, show ¬ 8 ≤ i by omega]
  · apply readWritten _ _ _ _ _ (by decide)
    intro i hi
    simp [initializeArc, write, program, show ¬ 16 ≤ 8+i by omega, show 8+i < 16 by omega]

theorem countersZero (fresh : Image) (i : Nat) (h : i < 24) :
    initializeArc fresh (16 + i) = some 0 := by
  simp [initializeArc, write, program, show 16+i < 40 by omega]

theorem arcFrame (fresh : Image) (i : Nat) (h : 40 ≤ i) :
    initializeArc fresh i = fresh i := by
  simp [initializeArc, write, program, show ¬ i < 40 by omega, show ¬ i < 16 by omega,
    show ¬ i < 8 by omega]

theorem layerOwner (limits : Image) (ptr : Nat) :
    read64 (layer limits ptr) 0 = 0 := by
  apply readWritten _ _ _ _ _ (by decide)
  intro i hi
  simp [layer, write, hi, program, show ¬ 8 ≤ i by omega]

theorem layerAddress (limits : Image) (ptr : Nat) (hp : ptr < 2^64) :
    read64 (layer limits ptr) 8 = ptr := by
  apply readWritten _ _ _ _ _ hp
  intro i hi
  simp [layer, write, program, show 8+i < 16 by omega]

theorem freshAttempt (fresh : Image) : read64 (initializeArc fresh) 16 = 0 := by
  simp [read64, read, initializeArc, write, program]

/-- Word loads in the two distinct TLS objects take byte offsets.
Unit 00 passes the address of DECODE_NESTING_DEPTH's selector. The
callback in unit 06 dereferences it and loads the selected word. -/
abbrev Words := Nat → Nat

def captured (tls : Words) := tls program.depthCell

def store (w : Words) (off v : Nat) : Words := fun i => if i = off then v else w i

/-- The RefCell is free before the exclusive borrow. The words at +8 and
+32 encode the two nested options. Only the first empty family acquires
a new Arc reference. Keep that reference distinct from the local layer. -/
def adopted (w : Words) (ptr : Nat) : Words :=
  fun i => if i = 32 then 0 else if i = 40 then ptr else if i = 48 then 0 else w i

def clonedArc (fresh : Image) := write (initializeArc fresh) 0 8 (encode 2)

inductive Note where
  | done (observer : Words) (arc : Image)
  | busy
  | charged
  | overflow
  | replace

/-- Unit 09 forwards the owner pointer to unit 06. Interpret the latter's
borrow, branch and monotonic fetch-add. The old count supplies the sign
test. Only the owned path is reachable with a freshly constructed layer.
A TLS access panic happens before this function, in the null branch.
The new Arc is private between its allocation and this first publication. -/
def observe (w : Words) (owner arc : Image) : Note :=
  if w 0 ≠ program.borrowFree then .busy
  else
    let locked := store w 0 (2^64 - 1)
    if locked program.observerOffset = program.absentTag then
      .done (store locked 0 0) arc
    else if locked program.familyOffset ≠ program.absentTag then
      .done (store locked 0 0) arc
    else if read64 owner 0 % 2 = 1 then .charged
    else
      let ptr := read64 owner program.pointerOffset
      let strong := read64 arc 0
      let next := write arc 0 8 (encode ((strong + program.cloneCount) % 2^64))
      if strong ≥ 2^63 then .overflow
      else
        let attempt := read64 next program.countersOffset
        if locked program.familyOffset ≠ program.absentTag then .replace
        else
          let family := store locked program.familyOffset program.ownedTag
          let kept := store family program.familyPtrOffset ptr
          let updated := store kept program.attemptOffset attempt
          .done (store updated 0 ((updated 0 + program.borrowRelease) % 2^64)) next

theorem clonedHeader (fresh : Image) :
    read64 (clonedArc fresh) 0 = 2 ∧ read64 (clonedArc fresh) 8 = 1 ∧
    read64 (clonedArc fresh) 16 = 0 ∧
    ∀ i, 8 ≤ i → clonedArc fresh i = initializeArc fresh i := by
  refine ⟨?_,?_,?_,?_⟩
  · apply readWritten _ _ _ _ _ (by decide)
    intro i hi
    simp [clonedArc, write, hi]
  · simp [clonedArc, read64, read, write, initializeArc, program, encode]
  · simp [clonedArc, read64, read, write, initializeArc, program]
  · intro i hi
    simp [clonedArc, write, Nat.not_lt.mpr hi]

theorem restored (w : Words) (free : w 0 = 0) :
    store (store w 0 (2^64-1)) 0 0 = w := by
  funext i
  by_cases h : i = 0 <;> simp [store, h, free]

theorem observerBusy (w : Words) (owner arc : Image) (busy : w 0 ≠ 0) :
    observe w owner arc = .busy := by
  simp [observe, program, busy]

theorem observerUnchanged (w : Words) (owner arc : Image) (free : w 0 = 0)
    (skip : w 8 = 2 ∨ w 32 ≠ 2) :
    observe w owner arc = .done w arc := by
  have obs : store w 0 (2^64-1) 8 = w 8 := rfl
  have family : store w 0 (2^64-1) 32 = w 32 := rfl
  rcases skip with noObserver | hasFamily
  · simp [observe, program, free, obs, noObserver, restored w free]
  · by_cases noObserver : w 8 = 2 <;>
      simp [observe, program, free, obs, family, noObserver, hasFamily, restored w free]

theorem observerRetains (w : Words) (limits fresh : Image) (ptr : Nat)
    (free : w 0 = 0) (present : w 8 ≠ 2) (vacant : w 32 = 2) (hp : ptr < 2^64) :
    observe w (layer limits ptr) (initializeArc fresh) =
      .done (adopted w ptr) (clonedArc fresh) := by
  have obs : store w 0 (2^64-1) 8 = w 8 := rfl
  have family : store w 0 (2^64-1) 32 = w 32 := rfl
  have attempt : read64 (write (initializeArc fresh) 0 8 (encode 2)) 16 = 0 :=
    (clonedHeader fresh).2.2.1
  simp [observe, program, free, obs, present, family, vacant, layerOwner,
    layerAddress limits ptr hp, (arcCounts fresh).1, attempt]
  refine ⟨?_, rfl⟩
  funext i
  by_cases h : i = 0
  · simp [h, store, adopted, free]
  · by_cases hi : i = 32
    · simp [hi, store, adopted]
    · by_cases hj : i = 40
      · simp [hj, store, adopted]
      · simp [store, adopted, h, hi, hj]

/-- The allocator request uses size, alignment. Its error handler receives
the arguments in the opposite order. The caller supplies the return
address from this request, with zero denoting allocation refusal. -/
def request := (program.heapBytes, program.heapAlign)

/-- A panic handler may terminate the process or unwind. -/
inductive PanicFlow where
  | terminate
  | unwind

inductive Exit where
  | returned (result arc : Image) (observer : Words)
  | handleAllocError (align bytes : Nat)
  | terminated
  | resume (arcPtr remaining : Nat)
  | outsideFreshPath

/-- Constructor blocks 13, 15 and 17. The layer's drop glue decrements
the strong count with release ordering. The fresh Arc is unique on this
edge, so the last reference takes the acquire fence and calls drop_slow.
In Norito unit 04 (FastpqDeployRelease.ll) its definition is nounwind.
The owned path therefore resumes the first exception if the drop returns.
The panic_in_cleanup edge is only relevant to a destructor that unwinds. -/
def cleanup (owner arc : Image) (flow : PanicFlow) : Exit :=
  if let .terminate := flow then .terminated
  else if read64 owner 0 ≠ program.ownedTag then .outsideFreshPath
  else
    let ptr := read64 owner program.pointerOffset
    let strong := read64 arc 0
    let remaining := (strong + 2^64 - program.releaseCount) % 2^64
    if strong = program.lastOwner then .resume ptr remaining
    else .outsideFreshPath

/-- The observer callback receives a read-only borrow of the owner.
Its TLS key can return null. A busy borrow and a null lookup both
enter panic handlers before the clone, so cleanup sees a unique Arc.
This model starts with a live depth TLS and a completed allocator call.
For an observer key it covers lookups returning a pointer or null. -/
def run (old limits fresh : Image) (tls : Words) (ptr : Nat)
    (observer : Option Words) (flow : PanicFlow) : Exit :=
  let depth := captured tls
  if ptr = 0 then .handleAllocError request.2 request.1
  else
    let arc := initializeArc fresh
    let owner := layer limits ptr
    match observer with
    | none => cleanup owner arc flow
    | some w =>
      match observe w owner arc with
      | .done w' arc' => .returned (construct old limits depth ptr) arc' w'
      | .busy => cleanup owner arc flow
      | _ => .outsideFreshPath

theorem refused (old limits fresh : Image) (tls : Words)
    (observer : Option Words) (flow : PanicFlow) :
    request = (40,8) ∧ run old limits fresh tls 0 observer flow = .handleAllocError 8 40 :=
  ⟨rfl, rfl⟩

def afterPanic (ptr : Nat) : PanicFlow → Exit
  | .terminate => .terminated
  | .unwind => .resume ptr 0

theorem uniqueCleanup (limits fresh : Image) (ptr : Nat) (flow : PanicFlow) (hp : ptr < 2^64) :
    cleanup (layer limits ptr) (initializeArc fresh) flow = afterPanic ptr flow := by
  cases flow <;> simp [cleanup, afterPanic, program, layerOwner, layerAddress limits ptr hp,
    (arcCounts fresh).1]

theorem panicBeforeClone (old limits fresh : Image) (tls : Words) (ptr : Nat)
    (observer : Option Words) (flow : PanicFlow) (live : ptr ≠ 0) (hp : ptr < 2^64)
    (failed : ∀ w, observer = some w → w 0 ≠ 0) :
    run old limits fresh tls ptr observer flow = afterPanic ptr flow := by
  cases observer with
  | none => simp [run, live, uniqueCleanup limits fresh ptr flow hp]
  | some w =>
    simp [run, live, observerBusy w _ _ (failed w rfl), uniqueCleanup limits fresh ptr flow hp]

def takesReference (w : Words) := decide (w 8 ≠ 2 ∧ w 32 = 2)

theorem normal (old limits fresh : Image) (tls : Words) (ptr : Nat) (w : Words)
    (flow : PanicFlow) (live : ptr ≠ 0) (hp : ptr < 2^64) (free : w 0 = 0) :
    run old limits fresh tls ptr (some w) flow =
      .returned (construct old limits (tls 48) ptr)
        (if takesReference w then clonedArc fresh else initializeArc fresh)
        (if takesReference w then adopted w ptr else w) := by
  by_cases present : w 8 = 2
  · have same := observerUnchanged w (layer limits ptr) (initializeArc fresh) free (.inl present)
    simp [run, live, same, takesReference, present, captured, program]
  by_cases vacant : w 32 = 2
  · have retained := observerRetains w limits fresh ptr free present vacant hp
    simp [run, live, retained, takesReference, present, vacant, captured, program]
  · have same := observerUnchanged w (layer limits ptr) (initializeArc fresh) free (.inr vacant)
    simp [run, live, same, takesReference, vacant, captured, program]

/-- A fresh owned context never reaches a charged clone, an overflow,
a replacement of an occupied family, or cleanup of a nonunique owner. -/
theorem accounted (old limits fresh : Image) (tls : Words) (ptr : Nat)
    (observer : Option Words) (flow : PanicFlow) (hp : ptr < 2^64) :
    run old limits fresh tls ptr observer flow ≠ .outsideFreshPath := by
  by_cases null : ptr = 0
  · subst ptr
    rw [(refused old limits fresh tls observer flow).2]
    intro h
    contradiction
  cases observer with
  | none =>
    rw [panicBeforeClone old limits fresh tls ptr none flow null hp (by intro _ h; contradiction)]
    cases flow <;> intro h <;> contradiction
  | some w =>
    by_cases free : w 0 = 0
    · rw [normal old limits fresh tls ptr w flow null hp free]
      intro h
      contradiction
    · rw [panicBeforeClone old limits fresh tls ptr (some w) flow null hp
        (by intro _ h; cases h; exact free)]
      cases flow <;> intro h <;> contradiction

/-- Exhaustive characterization of a returned constructor. In particular
the unwinding, panic, shared and overflow alternatives cannot produce a
caller-visible context. The count is measured before with_layers runs. -/
theorem onReturn (old limits fresh : Image) (tls : Words) (ptr : Nat)
    (observer : Option Words) (flow : PanicFlow) (result arc : Image) (out : Words)
    (hp : ptr < 2^64) (success : run old limits fresh tls ptr observer flow =
      .returned result arc out) :
    ptr ≠ 0 ∧ result = construct old limits (tls 48) ptr ∧
    ∃ w, observer = some w ∧ w 0 = 0 ∧ out 0 = 0 ∧
      read64 arc 0 = (if takesReference w then 2 else 1) ∧ read64 arc 8 = 1 ∧
      (∀ i, i < 24 → arc (16+i) = some 0) := by
  by_cases null : ptr = 0
  · subst ptr
    rw [(refused old limits fresh tls observer flow).2] at success
    contradiction
  by_cases failed : ∀ w, observer = some w → w 0 ≠ 0
  · rw [panicBeforeClone old limits fresh tls ptr observer flow null hp failed] at success
    cases flow <;> contradiction
  have available : ∃ w, observer = some w ∧ w 0 = 0 := by
    cases observer with
    | none => exact False.elim (failed (by intro _ h; contradiction))
    | some w =>
      by_cases free : w 0 = 0
      · exact ⟨w, rfl, free⟩
      · exact False.elim (failed (by intro _ h; cases h; exact free))
  obtain ⟨w, rfl, free⟩ := available
  rw [normal old limits fresh tls ptr w flow null hp free] at success
  cases success
  refine ⟨null, rfl, w, rfl, free, ?_⟩
  cases retained : takesReference w with
  | false => exact ⟨free, (arcCounts fresh).1, (arcCounts fresh).2, countersZero fresh⟩
  | true =>
    refine ⟨free, (clonedHeader fresh).1, (clonedHeader fresh).2.1, ?_⟩
    intro i hi
    exact ((clonedHeader fresh).2.2.2 (16+i) (by omega)).trans (countersZero fresh i hi)

/-- A limit word may be selected at any in-bounds byte offset. -/
theorem limitWord (old limits : Image) (depth ptr i : Nat) (h : i + 8 ≤ 40) :
    read64 (construct old limits depth ptr) (16+i) = read64 limits i := by
  suffices wide : ∀ k j, j + k ≤ 40 →
      read (construct old limits depth ptr) (16+j) k = read limits j k from wide 8 i h
  intro k
  induction k with
  | zero => intros; rfl
  | succ k ih =>
    intro j hj
    rw [read, read, limitBytes old limits depth ptr j (by omega),
      Nat.add_assoc, ih (j+1) (by omega)]

def initialized (x : Image) (size : Nat) := ∀ i, i < size → (x i).isSome = true

theorem encoded (x i : Nat) : (encode x i).isSome = true := by
  induction i generalizing x with
  | zero => rfl
  | succ i ih => exact ih (x / 256)

/-- Neither the tag, pointer nor depth words require bytes from the
incoming destination. There is no padding gap between the five ranges. -/
theorem full (old limits : Image) (depth ptr : Nat) :
    initialized (construct old limits depth ptr) 72 ↔ initialized limits 40 := by
  constructor
  · intro output i hi
    rw [← limitBytes old limits depth ptr i hi]
    exact output (16+i) (by omega)
  · intro input i hi
    by_cases top : 64 ≤ i
    · simp [construct, program, write, top, hi, encoded]
    by_cases base : 56 ≤ i
    · simp [construct, program, write, top, base, show i < 64 by omega, encoded]
    by_cases data : 16 ≤ i
    · rw [show i = 16 + (i-16) by omega, limitBytes _ _ _ _ _ (by omega)]
      exact input _ (by omega)
    by_cases addr : 8 ≤ i
    · simp [construct, program, write, layer, top, base, addr,
        show i < 56 by omega, show i < 16 by omega, encoded]
    · simp [construct, program, write, layer, top, base, addr,
        show i < 56 by omega, show i < 8 by omega, encoded]

#print axioms readWritten
#print axioms tag
#print axioms pointer
#print axioms limitBytes
#print axioms baseDepth
#print axioms scopeDepth
#print axioms outputFrame
#print axioms arcCounts
#print axioms countersZero
#print axioms arcFrame
#print axioms layerOwner
#print axioms layerAddress
#print axioms freshAttempt
#print axioms clonedHeader
#print axioms restored
#print axioms observerBusy
#print axioms observerUnchanged
#print axioms observerRetains
#print axioms refused
#print axioms uniqueCleanup
#print axioms panicBeforeClone
#print axioms normal
#print axioms accounted
#print axioms onReturn
#print axioms limitWord
#print axioms encoded
#print axioms full
end Fastpq.Security.DeployContext
