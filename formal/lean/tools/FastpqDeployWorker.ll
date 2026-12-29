source_filename = "iroha_core.dfe9b0a94caca17b-cgu.46"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx11.0.0"
@anon.8465d45dd38181407671efdaffa3b88f.486 = private unnamed_addr constant <{ ptr, [16 x i8], ptr, ptr, ptr }> <{ ptr @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtNtCsjdSJHq1J4rT_10iroha_core6fastpq4lane15RealProofEngineEBH_, [16 x i8] c"X\01\00\00\00\00\00\00\08\00\00\00\00\00\00\00", ptr @_RNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB5_15RealProofEngineNtB5_17FastpqProofEngine6limits, ptr @_RNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB5_15RealProofEngineNtB5_17FastpqProofEngine5prove, ptr @_RNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB5_15RealProofEngineNtB5_17FastpqProofEngine6verify }>, align 8, !guid !498
declare void @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtNtCsjdSJHq1J4rT_10iroha_core6fastpq4lane15RealProofEngineEBH_(ptr)
declare void @_RNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB5_15RealProofEngineNtB5_17FastpqProofEngine5prove(ptr, ptr, ptr, ptr, ptr, ptr)
define internal void @_RNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB5_15RealProofEngineNtB5_17FastpqProofEngine6limits(ptr dead_on_unwind noalias nofree noundef writable writeonly sret([336 x i8]) align 8 captures(none) dereferenceable(336) initializes((0, 336)) %0, ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(344) %1) unnamed_addr #4 !guid !49920 {
  %3 = getelementptr inbounds nuw i8, ptr %1, i64 272
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(72) %0, ptr noundef nonnull align 8 dereferenceable(72) %3, i64 72, i1 false)
  %4 = getelementptr inbounds nuw i8, ptr %0, i64 72
  tail call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(264) %4, ptr noundef nonnull align 8 dereferenceable(264) %1, i64 264, i1 false)
  ret void
}
define void @_RNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB5_15RealProofEngineNtB5_17FastpqProofEngine6verify(ptr dead_on_unwind noalias nofree noundef writable sret([472 x i8]) align 8 captures(address) dereferenceable(472) %0, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(344) %1, ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) %2, i64 noundef range(i64 0, -9223372036854775808) %3, ptr noalias nofree noundef readonly align 8 captures(address) dead_on_return dereferenceable(224) %4, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8) %5, ptr noalias nofree noundef align 8 dereferenceable(16) %6) unnamed_addr #3 !guid !49921 {
  %8 = alloca [48 x i8], align 8
  %9 = getelementptr inbounds nuw i8, ptr %1, i64 264
  %10 = load ptr, ptr %9, align 8, !nonnull !2106, !noundef !2106
  %11 = getelementptr inbounds nuw i8, ptr %10, i64 128
  call void @llvm.lifetime.start.p0(ptr nonnull %8)
  store ptr %2, ptr %8, align 8
  %12 = getelementptr inbounds nuw i8, ptr %8, i64 8
  store i64 %3, ptr %12, align 8
  %13 = getelementptr inbounds nuw i8, ptr %8, i64 16
  store ptr %4, ptr %13, align 8
  %14 = getelementptr inbounds nuw i8, ptr %8, i64 24
  store ptr %1, ptr %14, align 8
  %15 = getelementptr inbounds nuw i8, ptr %8, i64 32
  store ptr %5, ptr %15, align 8
  %16 = getelementptr inbounds nuw i8, ptr %8, i64 40
  store ptr %6, ptr %16, align 8
  call void @_RINvMs4_NtCs1WdN9asNwUh_10rayon_core8registryNtB6_8Registry9in_workerNCINvMNtB8_11thread_poolNtB1b_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB21_15RealProofEngineNtB21_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB4f_17VerificationErrorEE0B3B_EB25_(ptr noalias nofree noundef nonnull sret([472 x i8]) align 8 captures(address) dereferenceable(472) %0, ptr noundef nonnull align 128 %11, ptr noalias nofree noundef nonnull readonly align 8 captures(none) dereferenceable(48) %8)
  call void @llvm.lifetime.end.p0(ptr nonnull %8)
  ret void
}
declare void @llvm.lifetime.start.p0(ptr captures(none)) #34
declare void @llvm.lifetime.end.p0(ptr captures(none)) #34
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #34
declare hidden void @_RINvMs4_NtCs1WdN9asNwUh_10rayon_core8registryNtB6_8Registry9in_workerNCINvMNtB8_11thread_poolNtB1b_10ThreadPool7installNCNvXs5_NtNtCsjdSJHq1J4rT_10iroha_core6fastpq4laneNtB21_15RealProofEngineNtB21_17FastpqProofEngine6verify0INtNtCs3bJEMBXHbwl_4core6result6ResultNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compact16VerifiedArtifactNtB4f_17VerificationErrorEE0B3B_EB25_(ptr dead_on_unwind noalias nofree noundef writable sret([472 x i8]) align 8 captures(address) dereferenceable(472), ptr noundef nonnull align 128, ptr noalias nofree noundef readonly align 8 captures(none) dead_on_return dereferenceable(48)) unnamed_addr #3
attributes #3 = { uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #4 = { mustprogress nofree norecurse nosync nounwind willreturn memory(argmem: readwrite) uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #34 = { nocallback nofree nosync nounwind willreturn memory(argmem: readwrite) }
!498 = !{i64 -6661683997442421083}
!2106 = !{}
!49920 = !{i64 6887464860759675732}
!49921 = !{i64 -5878669225480298180}
; Constructor excerpt, successful Arc allocation path.
; define hidden void @_RNvXs0_NtNtNtCskem1SvF6Am_5tokio7runtime8blocking4taskINtB5_12BlockingTaskNCNCINvNtNtCsjdSJHq1J4rT_10iroha_core6fastpq4lane12spawn_workerNCNvB1h_18start_with_optionss_0E00ENtNtNtCs3bJEMBXHbwl_4core6future6future6Future4pollB1l_(ptr dead_on_unwind noalias nofree noundef writable writeonly sret([24 x i8]) align 8 captures(none) dereferenceable(24) %0, ptr noalias nofree noundef align 8 captures(none) dereferenceable(224) %1, ptr noalias nofree noundef readnone align 8 captures(none) dereferenceable(32) %2) unnamed_addr #3 personality ptr @rust_eh_personality !guid !49174 {
; 154:                                              ; preds = %153
;   %155 = getelementptr inbounds nuw i8, ptr %31, i64 200
;   %156 = load i64, ptr %155, align 8, !alias.scope !49185, !noalias !49175, !noundef !2106
;   %157 = call noundef i64 @llvm.umin.i64(i64 %156, i64 1048576)
;   call void @llvm.lifetime.start.p0(ptr nonnull %17), !noalias !49184
;   call void @llvm.lifetime.start.p0(ptr nonnull %16), !noalias !49184
;   %158 = getelementptr inbounds nuw i8, ptr %31, i64 160
;   %159 = load i64, ptr %158, align 8, !alias.scope !49185, !noalias !49175, !noundef !2106
;   invoke void @_RNvMNtNtNtCsjdSJHq1J4rT_10iroha_core6fastpq4lane10backgroundNtB2_17BackgroundWorkers3new(ptr noalias nofree noundef nonnull sret([16 x i8]) align 8 captures(none) dereferenceable(16) %16, i64 noundef %159)
;           to label %160 unwind label %314, !noalias !49186
;
; 160:                                              ; preds = %154
;   %161 = load i64, ptr %16, align 8, !range !2194, !noalias !49184, !noundef !2106
;   %162 = icmp eq i64 %161, -1
;   br i1 %162, label %163, label %230
;
; 163:                                              ; preds = %160
;   %164 = getelementptr inbounds nuw i8, ptr %16, i64 8
;   %165 = load ptr, ptr %164, align 8, !noalias !49184, !nonnull !2106, !noundef !2106
;   store ptr %165, ptr %17, align 8, !noalias !49184
;   call void @llvm.lifetime.end.p0(ptr nonnull %16), !noalias !49184
;   call void @llvm.lifetime.start.p0(ptr nonnull %11), !noalias !49184
;   invoke void @_RNvXs3_NtNtCshkt6DMuYGDK_13fastpq_prover7backend15offline_compactNtB5_13ProvingLimitsNtNtCs3bJEMBXHbwl_4core7default7Default7default(ptr noalias nofree noundef nonnull sret([72 x i8]) align 8 captures(none) dereferenceable(72) %11)
;           to label %166 unwind label %222, !noalias !49184
;
; 166:                                              ; preds = %163
;   %167 = getelementptr inbounds nuw i8, ptr %6, i64 288
;   call void @llvm.lifetime.start.p0(ptr nonnull %6), !noalias !49184
;   call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(40) %167, ptr noundef nonnull align 8 dereferenceable(40) %11, i64 40, i1 false), !noalias !49184
;   %168 = getelementptr inbounds nuw i8, ptr %11, i64 40
;   %169 = load i64, ptr %168, align 8, !noalias !49184, !noundef !2106
;   %170 = getelementptr inbounds nuw i8, ptr %11, i64 48
;   %171 = load i64, ptr %170, align 8, !noalias !49184, !noundef !2106
;   %172 = getelementptr inbounds nuw i8, ptr %11, i64 56
;   %173 = load i64, ptr %172, align 8, !noalias !49184, !noundef !2106
;   store i64 1, ptr %6, align 8, !noalias !49184
;   %174 = getelementptr inbounds nuw i8, ptr %6, i64 8
;   store i64 1, ptr %174, align 8, !noalias !49184
;   %175 = getelementptr inbounds nuw i8, ptr %6, i64 16
;   store i64 %157, ptr %175, align 8, !noalias !49184
;   %176 = getelementptr inbounds nuw i8, ptr %6, i64 24
;   store i64 1048576, ptr %176, align 8, !noalias !49184
;   %177 = getelementptr inbounds nuw i8, ptr %6, i64 32
;   store i64 20971520, ptr %177, align 8, !noalias !49184
;   %178 = getelementptr inbounds nuw i8, ptr %6, i64 40
;   store i64 20971520, ptr %178, align 8, !noalias !49184
;   %179 = getelementptr inbounds nuw i8, ptr %6, i64 48
;   store i64 26214400, ptr %179, align 8, !noalias !49184
;   %180 = getelementptr inbounds nuw i8, ptr %6, i64 56
;   store i64 100663296, ptr %180, align 8, !noalias !49184
;   %181 = getelementptr inbounds nuw i8, ptr %6, i64 64
;   store i64 32, ptr %181, align 8, !noalias !49184
;   %182 = getelementptr inbounds nuw i8, ptr %6, i64 72
;   store i64 128, ptr %182, align 8, !noalias !49184
;   %183 = getelementptr inbounds nuw i8, ptr %6, i64 80
;   store i64 256, ptr %183, align 8, !noalias !49184
;   %184 = getelementptr inbounds nuw i8, ptr %6, i64 88
;   store i64 262144, ptr %184, align 8, !noalias !49184
;   %185 = getelementptr inbounds nuw i8, ptr %6, i64 96
;   store i64 256, ptr %185, align 8, !noalias !49184
;   %186 = getelementptr inbounds nuw i8, ptr %6, i64 104
;   store i64 1024, ptr %186, align 8, !noalias !49184
;   %187 = getelementptr inbounds nuw i8, ptr %6, i64 112
;   store i64 2, ptr %187, align 8, !noalias !49184
;   %188 = getelementptr inbounds nuw i8, ptr %6, i64 120
;   store i64 1048576, ptr %188, align 8, !noalias !49184
;   %189 = getelementptr inbounds nuw i8, ptr %6, i64 128
;   store i64 1048576, ptr %189, align 8, !noalias !49184
;   %190 = getelementptr inbounds nuw i8, ptr %6, i64 136
;   store i64 524288, ptr %190, align 8, !noalias !49184
;   %191 = getelementptr inbounds nuw i8, ptr %6, i64 144
;   store i64 154, ptr %191, align 8, !noalias !49184
;   %192 = getelementptr inbounds nuw i8, ptr %6, i64 152
;   store i64 134217728, ptr %192, align 8, !noalias !49184
;   %193 = getelementptr inbounds nuw i8, ptr %6, i64 160
;   store i64 256, ptr %193, align 8, !noalias !49184
;   %194 = getelementptr inbounds nuw i8, ptr %6, i64 168
;   store i64 262144, ptr %194, align 8, !noalias !49184
;   %195 = getelementptr inbounds nuw i8, ptr %6, i64 176
;   store i64 500084, ptr %195, align 8, !noalias !49184
;   %196 = getelementptr inbounds nuw i8, ptr %6, i64 184
;   store i64 6, ptr %196, align 8, !noalias !49184
;   %197 = getelementptr inbounds nuw i8, ptr %6, i64 192
;   store i64 77, ptr %197, align 8, !noalias !49184
;   %198 = getelementptr inbounds nuw i8, ptr %6, i64 200
;   store i64 128, ptr %198, align 8, !noalias !49184
;   %199 = getelementptr inbounds nuw i8, ptr %6, i64 208
;   store i64 23, ptr %199, align 8, !noalias !49184
;   %200 = getelementptr inbounds nuw i8, ptr %6, i64 216
;   store i64 16, ptr %200, align 8, !noalias !49184
;   %201 = getelementptr inbounds nuw i8, ptr %6, i64 224
;   store i64 301, ptr %201, align 8, !noalias !49184
;   %202 = getelementptr inbounds nuw i8, ptr %6, i64 232
;   store i64 67108864, ptr %202, align 8, !noalias !49184
;   %203 = getelementptr inbounds nuw i8, ptr %6, i64 240
;   store i64 20971520, ptr %203, align 8, !noalias !49184
;   %204 = getelementptr inbounds nuw i8, ptr %6, i64 248
;   store i64 20971520, ptr %204, align 8, !noalias !49184
;   %205 = getelementptr inbounds nuw i8, ptr %6, i64 256
;   store i64 31457280, ptr %205, align 8, !noalias !49184
;   %206 = getelementptr inbounds nuw i8, ptr %6, i64 264
;   store i64 201326592, ptr %206, align 8, !noalias !49184
;   %207 = getelementptr inbounds nuw i8, ptr %6, i64 272
;   store i64 32, ptr %207, align 8, !noalias !49184
;   %208 = getelementptr inbounds nuw i8, ptr %6, i64 280
;   store ptr %165, ptr %208, align 8, !noalias !49184
;   %209 = getelementptr inbounds nuw i8, ptr %6, i64 328
;   store i64 %169, ptr %209, align 8, !noalias !49184
;   %210 = getelementptr inbounds nuw i8, ptr %6, i64 336
;   store i64 %171, ptr %210, align 8, !noalias !49184
;   %211 = getelementptr inbounds nuw i8, ptr %6, i64 344
;   store i64 %173, ptr %211, align 8, !noalias !49184
;   %212 = getelementptr inbounds nuw i8, ptr %6, i64 352
;   store i8 2, ptr %212, align 8, !noalias !49184
;   call void @_RNvCs5fGHjzWXRav_7___rustc35___rust_no_alloc_shim_is_unstable_v2() #60, !noalias !49190
;   %213 = call noundef align 8 dereferenceable_or_null(360) ptr @_RNvCs5fGHjzWXRav_7___rustc12___rust_alloc(i64 noundef range(i64 4, 4681) 360, i64 noundef range(i64 4, 129) 8) #60, !noalias !49190
;   %214 = icmp eq ptr %213, null
;   br i1 %214, label %215, label %221, !prof !2195
;
; 221:                                              ; preds = %166
;   call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(360) %213, ptr noundef nonnull align 8 dereferenceable(360) %6, i64 360, i1 false), !noalias !49184
;   call void @llvm.lifetime.end.p0(ptr nonnull %6), !noalias !49184
;   call void @llvm.lifetime.end.p0(ptr nonnull %11), !noalias !49184
;   call void @llvm.lifetime.end.p0(ptr nonnull %17), !noalias !49184
;   br label %318
