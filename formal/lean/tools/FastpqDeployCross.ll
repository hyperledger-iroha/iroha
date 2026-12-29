source_filename = "iroha_core.dfe9b0a94caca17b-cgu.32"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx11.0.0"
; Omitted internal definitions and diagnostic location.
declare void @_RNvXs2_NtCs1WdN9asNwUh_10rayon_core3jobINtB5_8StackJobNtNtB7_5latch9SpinLatchNCINvMs4_NtB7_8registryNtB1m_8Registry15in_worker_crossNCINvMNtB7_11thread_poolNtB2c_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB32_15RealProofEngineNtB32_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB5g_17VerificationErrorEE0B4C_E0B4C_ENtB5_3Job7executeB36_(ptr)
declare fastcc void @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtCs1WdN9asNwUh_10rayon_core3job9JobResultINtNtB4_6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB1I_17VerificationErrorEEECsjdSJHq1J4rT_10iroha_core(ptr)
@anon.893297760ca58359ab06dd9a16f2e4b8.1229 = external constant [24 x i8]
define internal fastcc void @_RINvMs4_NtCs1WdN9asNwUh_10rayon_core8registryNtB6_8Registry15in_worker_crossNCINvMNtB8_11thread_poolNtB1i_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB28_15RealProofEngineNtB28_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB4m_17VerificationErrorEE0B3I_EB2c_(ptr dead_on_unwind noalias nofree noundef nonnull writable writeonly align 8 captures(none) dereferenceable(472) %0, ptr noundef nonnull align 128 %1, ptr noundef nonnull align 128 %2, ptr noalias nofree noundef nonnull readonly align 8 captures(none) dead_on_return dereferenceable(48) %3) unnamed_addr #2 personality ptr @rust_eh_personality !guid !6387 {
  %5 = alloca [552 x i8], align 8
  %6 = getelementptr inbounds nuw i8, ptr %2, i64 272
  %7 = getelementptr inbounds nuw i8, ptr %2, i64 256
  %8 = load i64, ptr %7, align 128, !noundef !3238
  call void @llvm.lifetime.start.p0(ptr nonnull %5)
  %9 = getelementptr inbounds nuw i8, ptr %5, i64 520
  store ptr %6, ptr %9, align 8
  %10 = getelementptr inbounds nuw i8, ptr %5, i64 528
  store i64 0, ptr %10, align 8
  %11 = getelementptr inbounds nuw i8, ptr %5, i64 536
  store i64 %8, ptr %11, align 8
  %12 = getelementptr inbounds nuw i8, ptr %5, i64 544
  store i8 1, ptr %12, align 8
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(48) %5, ptr noundef nonnull align 8 dereferenceable(48) %3, i64 48, i1 false)
  %13 = getelementptr inbounds nuw i8, ptr %5, i64 48
  store i64 -9223372036854775808, ptr %13, align 8
  invoke void @_RNvMs4_NtCs1WdN9asNwUh_10rayon_core8registryNtB5_8Registry6inject(ptr noundef nonnull align 128 %1, ptr noundef nonnull @_RNvXs2_NtCs1WdN9asNwUh_10rayon_core3jobINtB5_8StackJobNtNtB7_5latch9SpinLatchNCINvMs4_NtB7_8registryNtB1m_8Registry15in_worker_crossNCINvMNtB7_11thread_poolNtB2c_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB32_15RealProofEngineNtB32_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB5g_17VerificationErrorEE0B4C_E0B4C_ENtB5_3Job7executeB36_, ptr noundef nonnull %5)
          to label %14 unwind label %37

14:                                               ; preds = %4
  %15 = load atomic i64, ptr %10 acquire, align 8
  %16 = icmp eq i64 %15, 3
  br i1 %16, label %18, label %17, !prof !4282

17:                                               ; preds = %14
  invoke void @_RNvMs8_NtCs1WdN9asNwUh_10rayon_core8registryNtB5_12WorkerThread15wait_until_cold(ptr noundef nonnull align 128 %2, ptr noundef nonnull align 8 %10)
          to label %18 unwind label %37

18:                                               ; preds = %17, %14
  %19 = load i64, ptr %13, align 8
  %20 = getelementptr inbounds nuw i8, ptr %5, i64 56
  %21 = load ptr, ptr %20, align 8
  %22 = getelementptr inbounds nuw i8, ptr %5, i64 64
  %23 = load ptr, ptr %22, align 8
  %24 = icmp ne i64 %19, -9223372036854775807
  call void @llvm.assume(i1 %24)
  %25 = xor i64 %19, -9223372036854775808
  %26 = icmp ult i64 %25, 3
  %27 = select i1 %26, i64 %25, i64 1
  switch i64 %27, label %28 [
    i64 0, label %29
    i64 1, label %31
    i64 2, label %30
  ], !prof !5260

28:                                               ; preds = %18
  unreachable

29:                                               ; preds = %18
  call void @_RNvNtCs3bJEMBXHbwl_4core9panicking5panic(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @anon.893297760ca58359ab06dd9a16f2e4b8.153, i64 noundef 40, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24) @anon.893297760ca58359ab06dd9a16f2e4b8.1229) #57
  unreachable

30:                                               ; preds = %18
  call void @llvm.assume(i1 true) [ "nonnull"(ptr %21) ]
  call void @llvm.assume(i1 true) [ "nonnull"(ptr %23) ]
  call void @_RNvNtCs1WdN9asNwUh_10rayon_core6unwind16resume_unwinding(ptr noundef nonnull %21, ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(32) %23) #55
  unreachable

31:                                               ; preds = %18
  %32 = getelementptr inbounds nuw i8, ptr %5, i64 72
  store i64 %19, ptr %0, align 8, !alias.scope !6388, !noalias !6394
  %33 = getelementptr inbounds nuw i8, ptr %0, i64 8
  store ptr %21, ptr %33, align 8, !alias.scope !6388, !noalias !6394
  %34 = getelementptr inbounds nuw i8, ptr %0, i64 16
  store ptr %23, ptr %34, align 8, !alias.scope !6388, !noalias !6394
  %35 = getelementptr inbounds nuw i8, ptr %0, i64 24
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(448) %35, ptr noundef nonnull align 8 dereferenceable(448) %32, i64 448, i1 false)
  call void @llvm.lifetime.end.p0(ptr nonnull %5)
  ret void

36:                                               ; preds = %37
  resume { ptr, i32 } %38

37:                                               ; preds = %17, %4
  %38 = landingpad { ptr, i32 }
          cleanup
  invoke fastcc void @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtCs1WdN9asNwUh_10rayon_core3job9JobResultINtNtB4_6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB1I_17VerificationErrorEEECsjdSJHq1J4rT_10iroha_core(ptr noalias nofree noundef nonnull align 8 dereferenceable(472) %13)
          to label %36 unwind label %39

39:                                               ; preds = %37
  %40 = landingpad { ptr, i32 }
          filter [0 x ptr] zeroinitializer
  call void @_RNvNtCs3bJEMBXHbwl_4core9panicking16panic_in_cleanup() #52
  unreachable
}
@anon.893297760ca58359ab06dd9a16f2e4b8.153 = private unnamed_addr constant [40 x i8] c"internal error: entered unreachable code", align 1, !guid !153
declare noundef range(i32 0, 10) i32 @rust_eh_personality(i32 noundef, i32 noundef, i64 noundef, ptr noundef, ptr noundef) unnamed_addr #3
declare void @llvm.lifetime.start.p0(ptr captures(none)) #33
declare void @llvm.lifetime.end.p0(ptr captures(none)) #33
declare void @llvm.assume(i1 noundef) #34
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #33
declare void @_RNvNtCs3bJEMBXHbwl_4core9panicking16panic_in_cleanup() unnamed_addr #36
declare void @_RNvMs4_NtCs1WdN9asNwUh_10rayon_core8registryNtB5_8Registry6inject(ptr noundef nonnull align 128, ptr noundef nonnull, ptr noundef) unnamed_addr #1
declare void @_RNvMs8_NtCs1WdN9asNwUh_10rayon_core8registryNtB5_12WorkerThread15wait_until_cold(ptr noundef nonnull align 128, ptr noundef nonnull align 8) unnamed_addr #2
declare void @_RNvNtCs3bJEMBXHbwl_4core9panicking5panic(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance), i64 noundef, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24)) unnamed_addr #35
declare void @_RNvNtCs1WdN9asNwUh_10rayon_core6unwind16resume_unwinding(ptr noundef nonnull, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(32)) unnamed_addr #48
attributes #1 = { uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #2 = { cold uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #3 = { nounwind uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #33 = { nocallback nofree nosync nounwind willreturn memory(argmem: readwrite) }
attributes #34 = { nocallback nofree nosync nounwind willreturn memory(inaccessiblemem: write) }
attributes #35 = { cold noinline noreturn uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #36 = { cold minsize noinline noreturn nounwind optsize uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #48 = { noreturn uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #52 = { cold noreturn nounwind }
attributes #55 = { noreturn }
attributes #57 = { noinline noreturn }
!153 = !{i64 2778089823627868546}
!3238 = !{}
!4282 = !{!"branch_weights", !"expected", i32 2000, i32 1}
!5260 = !{!"branch_weights", i32 1, i32 1, i32 2000, i32 2000}
!6387 = !{i64 -5940542696361084238}
!6388 = !{!6389, !6391, !6392}
!6389 = distinct !{!6389, !6390, !"_RNvMs7_NtCs1WdN9asNwUh_10rayon_core3jobINtB5_9JobResultINtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB1v_17VerificationErrorEE17into_return_valueCsjdSJHq1J4rT_10iroha_core: argument 0"}
!6390 = distinct !{!6390, !"_RNvMs7_NtCs1WdN9asNwUh_10rayon_core3jobINtB5_9JobResultINtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB1v_17VerificationErrorEE17into_return_valueCsjdSJHq1J4rT_10iroha_core"}
!6391 = distinct !{!6391, !6390, !"_RNvMs7_NtCs1WdN9asNwUh_10rayon_core3jobINtB5_9JobResultINtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB1v_17VerificationErrorEE17into_return_valueCsjdSJHq1J4rT_10iroha_core: argument 1"}
!6392 = distinct !{!6392, !6393, !"_RNvMs1_NtCs1WdN9asNwUh_10rayon_core3jobINtB5_8StackJobNtNtB7_5latch9SpinLatchNCINvMs4_NtB7_8registryNtB1m_8Registry15in_worker_crossNCINvMNtB7_11thread_poolNtB2c_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB32_15RealProofEngineNtB32_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB5g_17VerificationErrorEE0B4C_E0B4C_E11into_resultB36_: argument 0"}
!6393 = distinct !{!6393, !"_RNvMs1_NtCs1WdN9asNwUh_10rayon_core3jobINtB5_8StackJobNtNtB7_5latch9SpinLatchNCINvMs4_NtB7_8registryNtB1m_8Registry15in_worker_crossNCINvMNtB7_11thread_poolNtB2c_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB32_15RealProofEngineNtB32_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB5g_17VerificationErrorEE0B4C_E0B4C_E11into_resultB36_"}
!6394 = !{!6395}
!6395 = distinct !{!6395, !6393, !"_RNvMs1_NtCs1WdN9asNwUh_10rayon_core3jobINtB5_8StackJobNtNtB7_5latch9SpinLatchNCINvMs4_NtB7_8registryNtB1m_8Registry15in_worker_crossNCINvMNtB7_11thread_poolNtB2c_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB32_15RealProofEngineNtB32_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB5g_17VerificationErrorEE0B4C_E0B4C_E11into_resultB36_: argument 1"}
