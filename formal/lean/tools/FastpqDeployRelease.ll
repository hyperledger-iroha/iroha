; FASTPQ unit 00, followed by the Arc slow path in Norito unit 04.
source_filename = "fastpq_prover.c9dae1c9ba600e0a-cgu.00"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx11.0.0"
define internal fastcc void @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core19DecodeBudgetContextECshkt6DMuYGDK_13fastpq_prover(ptr noalias nofree noundef nonnull align 8 dereferenceable(72) %0) unnamed_addr #0 !guid !664 {
  tail call void @llvm.experimental.noalias.scope.decl(metadata !665)
  tail call void @llvm.experimental.noalias.scope.decl(metadata !668)
  tail call void @llvm.experimental.noalias.scope.decl(metadata !671)
  %2 = load i64, ptr %0, align 8, !range !674, !alias.scope !675, !noundef !232
  %3 = getelementptr inbounds nuw i8, ptr %0, i64 8
  %4 = icmp eq i64 %2, 0
  br i1 %4, label %5, label %10

5:                                                ; preds = %1
  tail call void @llvm.experimental.noalias.scope.decl(metadata !676)
  tail call void @llvm.experimental.noalias.scope.decl(metadata !679)
  %6 = load ptr, ptr %3, align 8, !alias.scope !682, !nonnull !232, !noundef !232
  %7 = atomicrmw sub ptr %6, i64 1 release, align 8, !noalias !682
  %8 = icmp eq i64 %7, 1
  br i1 %8, label %9, label %11

9:                                                ; preds = %5
  fence acquire
  tail call void @_RNvMsn_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersE9drop_slowBK_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %3) #22
  br label %11

10:                                               ; preds = %1
  tail call void @_RNvXsj_NtCs6FMiyVk6nu0_16iroha_allocation6sharedINtB5_6SharedNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersNtB7_16AllocationChargeENtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4dropCshkt6DMuYGDK_13fastpq_prover(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %3)
  br label %11

11:                                               ; preds = %10, %9, %5
  ret void
}
define void @_RNvMsn_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersE9drop_slowBK_(ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(8) %0) unnamed_addr #9 personality ptr @rust_eh_personality !guid !802 {
  %2 = load ptr, ptr %0, align 8, !nonnull !353, !noundef !353
  %3 = icmp eq ptr %2, inttoptr (i64 -1 to ptr)
  br i1 %3, label %9, label %4

4:                                                ; preds = %1
  %5 = getelementptr inbounds nuw i8, ptr %2, i64 8
  %6 = atomicrmw sub ptr %5, i64 1 release, align 8
  %7 = icmp eq i64 %6, 1
  br i1 %7, label %8, label %9

8:                                                ; preds = %4
  fence acquire
  tail call void @_RNvCs5fGHjzWXRav_7___rustc14___rust_dealloc(ptr noundef nonnull %2, i64 noundef range(i64 1, 0) 40, i64 noundef 8) #33
  br label %9

9:                                                ; preds = %8, %4, %1
  ret void
}
declare hidden void @_RNvXsj_NtCs6FMiyVk6nu0_16iroha_allocation6sharedINtB5_6SharedNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersNtB7_16AllocationChargeENtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4dropCshkt6DMuYGDK_13fastpq_prover(ptr noalias nofree noundef align 8 dereferenceable(8)) unnamed_addr #0
declare void @llvm.experimental.noalias.scope.decl(metadata) #18
attributes #0 = { uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #18 = { nocallback nofree nosync nounwind willreturn memory(inaccessiblemem: readwrite) }
attributes #22 = { noinline }
!232 = !{}
!664 = !{i64 -7233491331694401906}
!665 = !{!666}
!666 = distinct !{!666, !667, !"_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core23ActiveDecodeBudgetLayerECshkt6DMuYGDK_13fastpq_prover: argument 0"}
!667 = distinct !{!667, !"_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core23ActiveDecodeBudgetLayerECshkt6DMuYGDK_13fastpq_prover"}
!668 = !{!669}
!669 = distinct !{!669, !670, !"_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core17DecodeBudgetLayerECshkt6DMuYGDK_13fastpq_prover: argument 0"}
!670 = distinct !{!670, !"_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core17DecodeBudgetLayerECshkt6DMuYGDK_13fastpq_prover"}
!671 = !{!672}
!672 = distinct !{!672, !673, !"_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtNtCshHpovKjHpbg_6norito4core12budget_scope12CounterOwnerECshkt6DMuYGDK_13fastpq_prover: argument 0"}
!673 = distinct !{!673, !"_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtNtCshHpovKjHpbg_6norito4core12budget_scope12CounterOwnerECshkt6DMuYGDK_13fastpq_prover"}
!674 = !{i64 0, i64 2}
!675 = !{!672, !669, !666}
!676 = !{!677}
!677 = distinct !{!677, !678, !"_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtCs8Hh7wWMBHrQ_5alloc4sync3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersEECshkt6DMuYGDK_13fastpq_prover: argument 0"}
!678 = distinct !{!678, !"_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtCs8Hh7wWMBHrQ_5alloc4sync3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersEECshkt6DMuYGDK_13fastpq_prover"}
!679 = !{!680}
!680 = distinct !{!680, !681, !"_RNvXsE_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersENtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4dropCshkt6DMuYGDK_13fastpq_prover: argument 0"}
!681 = distinct !{!681, !"_RNvXsE_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersENtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4dropCshkt6DMuYGDK_13fastpq_prover"}
!682 = !{!680, !677, !672, !669, !666}
declare noundef range(i32 0, 10) i32 @rust_eh_personality(i32 noundef, i32 noundef, i64 noundef, ptr noundef, ptr noundef) unnamed_addr #4
declare void @_RNvCs5fGHjzWXRav_7___rustc14___rust_dealloc(ptr allocptr noundef nonnull captures(address), i64 noundef, i64 noundef range(i64 1, -9223372036854775807)) unnamed_addr #25
attributes #4 = { nounwind uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #9 = { noinline nounwind uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #25 = { nounwind allockind("free") uwtable "alloc-family"="__rust_alloc" "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #33 = { nounwind }
!353 = !{}
!802 = !{i64 2964487269593633342}
