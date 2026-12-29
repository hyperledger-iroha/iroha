; Norito unit 00
source_filename = "norito.ce2a269a81efc7f8-cgu.00"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx11.0.0"
@_RNvNtCshHpovKjHpbg_6norito4core20DECODE_NESTING_DEPTH = constant ptr @_RNvYNCNvNtCshHpovKjHpbg_6norito4core20DECODE_NESTING_DEPTH0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTRNtB6_9DecodeTlsEE9call_onceB8_, align 8, !guid !3
@anon.38478deffb4a55908517574c4d1bfb53.4 = private unnamed_addr constant ptr @_RNvYNCNKNvNtCshHpovKjHpbg_6norito4core6DECODE0s_0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTINtNtBS_6option6OptionQIB1x_NtB8_9DecodeTlsEEEE9call_onceBa_, align 8, !guid !10
define internal noundef nonnull ptr @_RNvYNCNKNvNtCshHpovKjHpbg_6norito4core6DECODE0s_0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTINtNtBS_6option6OptionQIB1x_NtB8_9DecodeTlsEEEE9call_onceBa_(ptr noalias nofree readnone align 8 captures(none) %0) unnamed_addr #15 personality ptr @rust_eh_personality !guid !6097 {
  %2 = tail call noundef nonnull align 8 ptr @llvm.threadlocal.address.p0(ptr @_RNvNCNKNvNtCshHpovKjHpbg_6norito4core6DECODE0s_023___RUST_STD_INTERNAL_VAL)
  ret ptr %2
}
define internal noundef nonnull align 8 ptr @_RNvYNCNvNtCshHpovKjHpbg_6norito4core20DECODE_NESTING_DEPTH0INtNtNtCs3bJEMBXHbwl_4core3ops8function6FnOnceTRNtB6_9DecodeTlsEE9call_onceB8_(ptr nofree noundef nonnull readnone align 8 captures(ret: address, provenance) %0) unnamed_addr #15 personality ptr @rust_eh_personality !guid !6102 {
  %2 = getelementptr inbounds nuw i8, ptr %0, i64 48
  ret ptr %2
}
define void @_RNvMs4_NtCshHpovKjHpbg_6norito4coreNtB5_19DecodeBudgetContext3new(ptr dead_on_unwind noalias nofree noundef writable writeonly sret([72 x i8]) align 8 captures(none) dereferenceable(72) %0, ptr noalias nofree noundef readonly align 8 captures(none) dead_on_return dereferenceable(40) %1) unnamed_addr #0 personality ptr @rust_eh_personality !guid !3982 {
  %3 = alloca [56 x i8], align 8
  %4 = tail call noundef i64 @_RINvMs2_NtNtCsdnanKjkF2cC_3std6thread5localINtB6_8LocalKeyNtNtCshHpovKjHpbg_6norito4core9DecodeTlsE4withNCINvMs0_BW_INtBW_10DecodeCelljE4withjNvMs8_NtCs3bJEMBXHbwl_4core4cellINtB2m_4CelljE3getE0jEBY_(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8) @anon.38478deffb4a55908517574c4d1bfb53.4, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8) @_RNvNtCshHpovKjHpbg_6norito4core20DECODE_NESTING_DEPTH)
  call void @llvm.lifetime.start.p0(ptr nonnull %3), !noalias !3983
  tail call void @_RNvCs5fGHjzWXRav_7___rustc35___rust_no_alloc_shim_is_unstable_v2() #37, !noalias !3987
  %5 = tail call noundef align 8 dereferenceable_or_null(40) ptr @_RNvCs5fGHjzWXRav_7___rustc12___rust_alloc(i64 noundef range(i64 40, 737) 40, i64 noundef 8) #37, !noalias !3987
  %6 = icmp eq ptr %5, null
  br i1 %6, label %7, label %8, !prof !659

7:                                                ; preds = %2
  tail call void @_RNvNtCs8Hh7wWMBHrQ_5alloc5alloc18handle_alloc_error(i64 noundef 8, i64 noundef 40) #35, !noalias !3987
  unreachable

8:                                                ; preds = %2
  store i64 1, ptr %5, align 8, !noalias !3983
  %9 = getelementptr inbounds nuw i8, ptr %5, i64 8
  store i64 1, ptr %9, align 8, !noalias !3983
  %10 = getelementptr inbounds nuw i8, ptr %5, i64 16
  %11 = getelementptr inbounds nuw i8, ptr %3, i64 16
  tail call void @llvm.memset.p0.i64(ptr noundef nonnull align 8 dereferenceable(24) %10, i8 0, i64 24, i1 false), !noalias !3983
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(40) %11, ptr noundef nonnull readonly align 8 dereferenceable(40) %1, i64 40, i1 false), !noalias !3990
  store i64 0, ptr %3, align 8, !noalias !3983
  %12 = getelementptr inbounds nuw i8, ptr %3, i64 8
  store ptr %5, ptr %12, align 8, !noalias !3983
  invoke void @_RNvNtNtCshHpovKjHpbg_6norito4core14decode_attempt17note_fresh_budget(ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(16) %3)
          to label %18 unwind label %13, !noalias !3983

13:                                               ; preds = %8
  %14 = landingpad { ptr, i32 }
          cleanup
  invoke fastcc void @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core17DecodeBudgetLayerEBF_(ptr noalias nofree noundef align 8 dereferenceable(56) %3) #39
          to label %17 unwind label %15, !noalias !3983

15:                                               ; preds = %13
  %16 = landingpad { ptr, i32 }
          filter [0 x ptr] zeroinitializer
  call void @_RNvNtCs3bJEMBXHbwl_4core9panicking16panic_in_cleanup() #36, !noalias !3983
  unreachable

17:                                               ; preds = %13
  resume { ptr, i32 } %14

18:                                               ; preds = %8
  call void @llvm.memcpy.p0.p0.i64(ptr noundef nonnull align 8 dereferenceable(56) %0, ptr noundef nonnull align 8 dereferenceable(56) %3, i64 56, i1 false)
  call void @llvm.lifetime.end.p0(ptr nonnull %3), !noalias !3983
  %19 = getelementptr inbounds nuw i8, ptr %0, i64 56
  store i64 %4, ptr %19, align 8
  %20 = getelementptr inbounds nuw i8, ptr %0, i64 64
  store i64 %4, ptr %20, align 8
  ret void
}
define internal fastcc void @_RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshHpovKjHpbg_6norito4core17DecodeBudgetLayerEBF_(ptr noalias nofree noundef nonnull align 8 dereferenceable(56) %0) unnamed_addr #0 !guid !1158 {
  tail call void @llvm.experimental.noalias.scope.decl(metadata !1159)
  %2 = load i64, ptr %0, align 8, !range !642, !alias.scope !1159, !noundef !620
  %3 = getelementptr inbounds nuw i8, ptr %0, i64 8
  %4 = icmp eq i64 %2, 0
  br i1 %4, label %5, label %10

5:                                                ; preds = %1
  tail call void @llvm.experimental.noalias.scope.decl(metadata !1162)
  tail call void @llvm.experimental.noalias.scope.decl(metadata !1165)
  %6 = load ptr, ptr %3, align 8, !alias.scope !1168, !nonnull !620, !noundef !620
  %7 = atomicrmw sub ptr %6, i64 1 release, align 8, !noalias !1168
  %8 = icmp eq i64 %7, 1
  br i1 %8, label %9, label %11

9:                                                ; preds = %5
  fence acquire
  tail call void @_RNvMsn_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersE9drop_slowBK_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %3) #38
  br label %11

10:                                               ; preds = %1
  tail call void @_RNvXsj_NtCs6FMiyVk6nu0_16iroha_allocation6sharedINtB5_6SharedNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersNtB7_16AllocationChargeENtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4dropB11_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %3)
  br label %11

11:                                               ; preds = %10, %9, %5
  ret void
}
; Norito unit 09
define void @_RNvNtNtCshHpovKjHpbg_6norito4core14decode_attempt17note_fresh_budget(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(16) %0) unnamed_addr #2 !guid !2209 {
  tail call void @_RINvMs2_NtNtCsdnanKjkF2cC_3std6thread5localINtB6_8LocalKeyINtNtCs3bJEMBXHbwl_4core4cell7RefCellINtNtBZ_6option6OptionNtNtNtCshHpovKjHpbg_6norito4core14decode_attempt8ObserverEEE4withNCNvB1T_17note_fresh_budget0uEB1X_(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8) @anon.2d9c3489cfd047efd248f5beb77dbc56.0, ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(16) %0)
  ret void
}
; Norito unit 06
define hidden void @_RINvMs2_NtNtCsdnanKjkF2cC_3std6thread5localINtB6_8LocalKeyINtNtCs3bJEMBXHbwl_4core4cell7RefCellINtNtBZ_6option6OptionNtNtNtCshHpovKjHpbg_6norito4core14decode_attempt8ObserverEEE4withNCNvB1T_17note_fresh_budget0uEB1X_(ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(8) %0, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(16) %1) unnamed_addr #2 personality ptr @rust_eh_personality !guid !217 {
  %3 = load ptr, ptr %0, align 8, !nonnull !53, !noundef !53
  tail call void @llvm.experimental.noalias.scope.decl(metadata !218)
  %4 = tail call noundef ptr %3(ptr noalias nofree noundef align 8 dereferenceable_or_null(80) null), !noalias !218, !inline_history !221
  %5 = icmp eq ptr %4, null
  br i1 %5, label %63, label %6

6:                                                ; preds = %2
  tail call void @llvm.experimental.noalias.scope.decl(metadata !222)
  %7 = load i64, ptr %4, align 8, !noalias !225, !noundef !53
  %8 = icmp eq i64 %7, 0
  br i1 %8, label %9, label %13, !prof !151

9:                                                ; preds = %6
  store i64 -1, ptr %4, align 8, !noalias !225
  %10 = getelementptr inbounds nuw i8, ptr %4, i64 8
  %11 = load i64, ptr %10, align 8, !range !152, !noalias !225, !noundef !53
  %12 = icmp eq i64 %11, 2
  br i1 %12, label %64, label %14

13:                                               ; preds = %6
  tail call void @_RNvNtCs3bJEMBXHbwl_4core4cell22panic_already_borrowed(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24) @anon.389109887032fac80dfb0c48e56b6950.20) #29, !noalias !225
  unreachable

14:                                               ; preds = %9
  %15 = getelementptr inbounds nuw i8, ptr %4, i64 32
  %16 = load i64, ptr %15, align 8, !range !152, !noalias !225, !noundef !53
  %17 = icmp eq i64 %16, 2
  br i1 %17, label %18, label %64

18:                                               ; preds = %14
  %19 = load i64, ptr %1, align 8, !range !113, !alias.scope !225, !noundef !53
  %20 = getelementptr inbounds nuw i8, ptr %1, i64 8
  %21 = trunc nuw i64 %19 to i1
  br i1 %21, label %22, label %24

22:                                               ; preds = %18
  %23 = invoke noundef nonnull ptr @_RNvXsh_NtCs6FMiyVk6nu0_16iroha_allocation6sharedINtB5_6SharedNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersNtB7_16AllocationChargeENtNtCs3bJEMBXHbwl_4core5clone5Clone5cloneB11_(ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(8) %20)
          to label %31 unwind label %29

24:                                               ; preds = %18
  %25 = load ptr, ptr %20, align 8, !alias.scope !225, !nonnull !53, !noundef !53
  %26 = atomicrmw add ptr %25, i64 1 monotonic, align 8, !noalias !225
  %27 = icmp slt i64 %26, 0
  br i1 %27, label %28, label %33

28:                                               ; preds = %24
  tail call void @llvm.trap()
  unreachable

29:                                               ; preds = %22
  %30 = landingpad { ptr, i32 }
          cleanup
  br label %59

31:                                               ; preds = %22
  %32 = load ptr, ptr %20, align 8, !alias.scope !225
  br label %33

33:                                               ; preds = %31, %24
  %34 = phi ptr [ %32, %31 ], [ %25, %24 ]
  %35 = phi ptr [ %23, %31 ], [ %25, %24 ]
  %36 = phi i64 [ 8, %31 ], [ 16, %24 ]
  %37 = phi i64 [ 1, %31 ], [ 0, %24 ]
  %38 = getelementptr inbounds nuw i8, ptr %34, i64 %36
  %39 = load atomic i64, ptr %38 monotonic, align 8
  tail call void @llvm.experimental.noalias.scope.decl(metadata !226)
  %40 = load i64, ptr %15, align 8, !range !152, !alias.scope !226, !noalias !222, !noundef !53
  %41 = icmp eq i64 %40, 2
  br i1 %41, label %54, label %42

42:                                               ; preds = %33
  tail call void @llvm.experimental.noalias.scope.decl(metadata !229)
  tail call void @llvm.experimental.noalias.scope.decl(metadata !232)
  %43 = getelementptr inbounds nuw i8, ptr %4, i64 40
  %44 = icmp eq i64 %40, 0
  br i1 %44, label %45, label %50

45:                                               ; preds = %42
  tail call void @llvm.experimental.noalias.scope.decl(metadata !235)
  tail call void @llvm.experimental.noalias.scope.decl(metadata !238)
  %46 = load ptr, ptr %43, align 8, !alias.scope !241, !noalias !222, !nonnull !53, !noundef !53
  %47 = atomicrmw sub ptr %46, i64 1 release, align 8, !noalias !241
  %48 = icmp eq i64 %47, 1
  br i1 %48, label %49, label %54

49:                                               ; preds = %45
  fence acquire
  invoke void @_RNvMsn_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersE9drop_slowBK_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %43) #33
          to label %54 unwind label %51

50:                                               ; preds = %42
  invoke void @_RNvXsj_NtCs6FMiyVk6nu0_16iroha_allocation6sharedINtB5_6SharedNtNtCshHpovKjHpbg_6norito4core20DecodeBudgetCountersNtB7_16AllocationChargeENtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4dropB11_(ptr noalias nofree noundef nonnull align 8 dereferenceable(8) %43)
          to label %54 unwind label %51

51:                                               ; preds = %50, %49
  %52 = landingpad { ptr, i32 }
          cleanup
  store i64 %37, ptr %15, align 8, !noalias !222
  store ptr %35, ptr %43, align 8, !noalias !222
  %53 = getelementptr inbounds nuw i8, ptr %4, i64 48
  store i64 %39, ptr %53, align 8, !noalias !222
  br label %59

54:                                               ; preds = %50, %49, %45, %33
  store i64 %37, ptr %15, align 8, !noalias !222
  %55 = getelementptr inbounds nuw i8, ptr %4, i64 40
  store ptr %35, ptr %55, align 8, !noalias !222
  %56 = getelementptr inbounds nuw i8, ptr %4, i64 48
  store i64 %39, ptr %56, align 8, !noalias !222
  %57 = load i64, ptr %4, align 8, !noalias !222, !noundef !53
  %58 = add i64 %57, 1
  br label %64

59:                                               ; preds = %51, %29
  %60 = phi { ptr, i32 } [ %52, %51 ], [ %30, %29 ]
  %61 = load i64, ptr %4, align 8, !noalias !222, !noundef !53
  %62 = add i64 %61, 1
  store i64 %62, ptr %4, align 8, !noalias !222
  resume { ptr, i32 } %60

63:                                               ; preds = %2
  tail call void @_RNvNtNtCsdnanKjkF2cC_3std6thread5local18panic_access_error(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24) @anon.389109887032fac80dfb0c48e56b6950.2) #29
  unreachable

64:                                               ; preds = %54, %14, %9
  %65 = phi i64 [ %58, %54 ], [ 0, %9 ], [ 0, %14 ]
  store i64 %65, ptr %4, align 8, !noalias !222
  ret void
}
define hidden noundef i64 @_RINvMs2_NtNtCsdnanKjkF2cC_3std6thread5localINtB6_8LocalKeyNtNtCshHpovKjHpbg_6norito4core9DecodeTlsE4withNCINvMs0_BW_INtBW_10DecodeCelljE4withjNvMs8_NtCs3bJEMBXHbwl_4core4cellINtB2m_4CelljE3getE0jEBY_(ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(8) %0, ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(8) %1) unnamed_addr #2 personality ptr @rust_eh_personality !guid !441 {
  %3 = load ptr, ptr %0, align 8, !nonnull !53, !noundef !53
  %4 = load ptr, ptr %1, align 8
  %5 = tail call noundef ptr %3(ptr noalias nofree noundef align 8 dereferenceable_or_null(88) null), !inline_history !442
  %6 = icmp eq ptr %5, null
  br i1 %6, label %7, label %8

7:                                                ; preds = %2
  tail call void @_RNvNtNtCsdnanKjkF2cC_3std6thread5local18panic_access_error(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24) @anon.389109887032fac80dfb0c48e56b6950.2) #29
  unreachable

8:                                                ; preds = %2
  call void @llvm.assume(i1 true) [ "nonnull"(ptr %4) ]
  %9 = tail call noundef nonnull align 8 ptr %4(ptr noundef nonnull align 8 %5), !inline_history !443
  %10 = load i64, ptr %9, align 8, !noundef !53
  ret i64 %10
}
