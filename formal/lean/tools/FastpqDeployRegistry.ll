define hidden void @_RINvMs4_NtCs1WdN9asNwUh_10rayon_core8registryNtB6_8Registry9in_workerNCINvMNtB8_11thread_poolNtB1b_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB21_15RealProofEngineNtB21_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB4f_17VerificationErrorEE0B3B_EB25_(ptr dead_on_unwind noalias nofree noundef writable sret([472 x i8]) align 8 captures(none) dereferenceable(472) %0, ptr noundef nonnull align 128 %1, ptr noalias nofree noundef readonly align 8 captures(none) dead_on_return dereferenceable(48) %2) unnamed_addr #1 personality ptr @rust_eh_personality !guid !6953 {
  %4 = alloca [224 x i8], align 8
  %5 = tail call noundef nonnull align 8 ptr @llvm.threadlocal.address.p0(ptr @_RNvNCNKNvNtCs1WdN9asNwUh_10rayon_core8registry19WORKER_THREAD_STATE0s_023___RUST_STD_INTERNAL_VAL)
  %6 = load ptr, ptr %5, align 8, !noalias !6954, !noundef !3238
  %7 = icmp eq ptr %6, null
  br i1 %7, label %13, label %8, !prof !3589

8:                                                ; preds = %3
  %9 = getelementptr inbounds nuw i8, ptr %6, i64 272
  %10 = load ptr, ptr %9, align 16, !nonnull !3238, !noundef !3238
  %11 = getelementptr inbounds nuw i8, ptr %10, i64 128
  %12 = icmp eq ptr %11, %1
  br i1 %12, label %14, label %26, !prof !4282

13:                                               ; preds = %3
  tail call fastcc void @_RINvMs4_NtCs1WdN9asNwUh_10rayon_core8registryNtB6_8Registry14in_worker_coldNCINvMNtB8_11thread_poolNtB1h_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB27_15RealProofEngineNtB27_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB4l_17VerificationErrorEE0B3H_EB2b_(ptr noalias nofree noundef align 8 captures(address) dereferenceable(472) %0, ptr noundef nonnull align 128 %1, ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(48) %2)
  br label %27

14:                                               ; preds = %8
  %15 = load ptr, ptr %2, align 8, !nonnull !3238, !noundef !3238
  %16 = getelementptr inbounds nuw i8, ptr %2, i64 8
  %17 = load i64, ptr %16, align 8
  %18 = getelementptr inbounds nuw i8, ptr %2, i64 16
  %19 = load ptr, ptr %18, align 8, !nonnull !3238, !noundef !3238
  %20 = getelementptr inbounds nuw i8, ptr %2, i64 24
  %21 = load ptr, ptr %20, align 8, !nonnull !3238, !noundef !3238
  %22 = getelementptr inbounds nuw i8, ptr %2, i64 32
  %23 = load ptr, ptr %22, align 8, !nonnull !3238, !noundef !3238
  %24 = getelementptr inbounds nuw i8, ptr %2, i64 40
  %25 = load ptr, ptr %24, align 8, !nonnull !3238, !noundef !3238
  call void @llvm.lifetime.start.p0(ptr nonnull %4), !noalias !6957
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(224) %4, ptr noundef nonnull align 8 dereferenceable(224) %19, i64 224, i1 false), !noalias !6957
  call void @_RNvNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16execution_effect33verify_quantity_ordinary_artifact(ptr noalias nofree noundef nonnull sret([472 x i8]) align 8 captures(none) dereferenceable(472) %0, ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) %15, i64 noundef %17, ptr noalias nofree noundef nonnull align 8 captures(address) dereferenceable(224) %4, ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(264) %21, ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(8) %23, ptr noalias nofree noundef nonnull align 8 dereferenceable(16) %25), !noalias !6964
  call void @llvm.lifetime.end.p0(ptr nonnull %4), !noalias !6957
  br label %27

26:                                               ; preds = %8
  tail call fastcc void @_RINvMs4_NtCs1WdN9asNwUh_10rayon_core8registryNtB6_8Registry15in_worker_crossNCINvMNtB8_11thread_poolNtB1i_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB28_15RealProofEngineNtB28_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB4m_17VerificationErrorEE0B3I_EB2c_(ptr noalias nofree noundef align 8 captures(address) dereferenceable(472) %0, ptr noundef nonnull align 128 %1, ptr noundef nonnull align 128 %6, ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(48) %2)
  br label %27

27:                                               ; preds = %26, %14, %13
  ret void
}
