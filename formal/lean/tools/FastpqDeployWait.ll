; ModuleID = '<stdin>'
source_filename = "rayon_core.1695e7f6a1eccedb-cgu.1"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx11.0.0"

; Function Attrs: cold uwtable
define void @_RNvMs8_NtCs1WdN9asNwUh_10rayon_core8registryNtB5_12WorkerThread15wait_until_cold(ptr noundef nonnull align 128 %0, ptr noundef nonnull align 8 %1) unnamed_addr #0 personality ptr @rust_eh_personality !guid !4 {
  %3 = alloca [0 x i8], align 1
  %4 = alloca [24 x i8], align 8
  %5 = alloca [24 x i8], align 8
  %6 = load atomic i64, ptr %1 acquire, align 8
  %7 = icmp eq i64 %6, 3
  br i1 %7, label %45, label %8

8:                                                ; preds = %2
  %9 = getelementptr inbounds nuw i8, ptr %0, i64 280
  %10 = getelementptr inbounds nuw i8, ptr %0, i64 312
  %11 = getelementptr inbounds nuw i8, ptr %4, i64 8
  %12 = getelementptr inbounds nuw i8, ptr %4, i64 16
  %13 = getelementptr inbounds nuw i8, ptr %0, i64 272
  %14 = getelementptr inbounds nuw i8, ptr %0, i64 256
  %15 = getelementptr inbounds nuw i8, ptr %5, i64 16
  %16 = getelementptr inbounds nuw i8, ptr %5, i64 8
  br label %27

17:                                               ; preds = %80, %79, %77, %74, %62
  %18 = landingpad { ptr, i32 }
          cleanup
  br label %25

19:                                               ; preds = %32
  %20 = landingpad { ptr, i32 }
          cleanup
  br label %25

21:                                               ; preds = %92, %84, %50, %27
  %22 = landingpad { ptr, i32 }
          cleanup
  br label %25

23:                                               ; preds = %95
  %24 = landingpad { ptr, i32 }
          cleanup
  br label %25

25:                                               ; preds = %23, %21, %19, %17
  %26 = phi { ptr, i32 } [ %18, %17 ], [ %20, %19 ], [ %22, %21 ], [ %24, %23 ]
  invoke void @_RNvXNtCs1WdN9asNwUh_10rayon_core6unwindNtB2_12AbortIfPanicNtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4drop(ptr noalias nofree noundef nonnull %3)
          to label %106 unwind label %104

27:                                               ; preds = %59, %8
  %28 = invoke { ptr, ptr } @_RNvMs4_NtCsg3vGguT9ozP_15crossbeam_deque5dequeINtB5_6WorkerNtNtCs1WdN9asNwUh_10rayon_core3job6JobRefE3popBZ_(ptr noundef nonnull align 8 %9)
          to label %29 unwind label %21

29:                                               ; preds = %27
  %30 = extractvalue { ptr, ptr } %28, 0
  %31 = icmp eq ptr %30, null
  br i1 %31, label %32, label %46

32:                                               ; preds = %39, %29
  call void @llvm.lifetime.start.p0(ptr nonnull %4)
  invoke void @_RNvMs8_NtCsg3vGguT9ozP_15crossbeam_deque5dequeINtB5_7StealerNtNtCs1WdN9asNwUh_10rayon_core3job6JobRefE5stealB10_(ptr noalias nofree noundef nonnull sret([24 x i8]) align 8 captures(none) dereferenceable(24) %4, ptr noalias nofree noundef nonnull readonly align 8 captures(address, read_provenance) dereferenceable(16) %10)
          to label %33 unwind label %19

33:                                               ; preds = %32
  %34 = load i64, ptr %4, align 8, !range !5, !noundef !6
  switch i64 %34, label %35 [
    i64 0, label %40
    i64 1, label %36
    i64 2, label %39
  ]

35:                                               ; preds = %33
  unreachable

36:                                               ; preds = %33
  %37 = load ptr, ptr %11, align 8, !nonnull !6, !noundef !6
  %38 = load ptr, ptr %12, align 8, !noundef !6
  br label %40

39:                                               ; preds = %33
  call void @llvm.lifetime.end.p0(ptr nonnull %4)
  br label %32

40:                                               ; preds = %36, %33
  %41 = phi ptr [ %38, %36 ], [ undef, %33 ]
  %42 = phi ptr [ %37, %36 ], [ null, %33 ]
  call void @llvm.lifetime.end.p0(ptr nonnull %4)
  %43 = insertvalue { ptr, ptr } poison, ptr %42, 0
  %44 = insertvalue { ptr, ptr } %43, ptr %41, 1
  br label %46

45:                                               ; preds = %103, %59, %2
  ret void

46:                                               ; preds = %40, %29
  %47 = phi { ptr, ptr } [ %28, %29 ], [ %44, %40 ]
  %48 = extractvalue { ptr, ptr } %47, 0
  %49 = icmp eq ptr %48, null
  br i1 %49, label %52, label %50

50:                                               ; preds = %46
  %51 = extractvalue { ptr, ptr } %47, 1
  invoke void %48(ptr noundef %51)
          to label %59 unwind label %21

52:                                               ; preds = %46
  call void @llvm.lifetime.start.p0(ptr nonnull %5)
  %53 = load ptr, ptr %13, align 16, !nonnull !6, !noundef !6
  %54 = load i64, ptr %14, align 128, !noundef !6
  %55 = getelementptr inbounds nuw i8, ptr %53, i64 504
  %56 = atomicrmw add ptr %55, i64 65536 seq_cst, align 8
  store i64 %54, ptr %5, align 8
  store i32 0, ptr %15, align 8
  store i64 -1, ptr %16, align 8
  %57 = load atomic i64, ptr %1 acquire, align 8
  %58 = icmp eq i64 %57, 3
  br i1 %58, label %95, label %62

59:                                               ; preds = %94, %50
  %60 = load atomic i64, ptr %1 acquire, align 8
  %61 = icmp eq i64 %60, 3
  br i1 %61, label %45, label %27

62:                                               ; preds = %81, %52
  %63 = invoke fastcc { ptr, ptr } @_RNvMs8_NtCs1WdN9asNwUh_10rayon_core8registryNtB5_12WorkerThread9find_work(ptr noundef nonnull align 128 %0)
          to label %64 unwind label %17

64:                                               ; preds = %62
  %65 = extractvalue { ptr, ptr } %63, 0
  %66 = icmp eq ptr %65, null
  br i1 %66, label %67, label %84

67:                                               ; preds = %64
  %68 = load ptr, ptr %13, align 16, !nonnull !6, !noundef !6
  %69 = getelementptr inbounds nuw i8, ptr %68, i64 480
  %70 = load i32, ptr %15, align 8, !alias.scope !7, !noundef !6
  %71 = icmp ult i32 %70, 32
  br i1 %71, label %74, label %72

72:                                               ; preds = %67
  %73 = icmp eq i32 %70, 32
  br i1 %73, label %77, label %80, !prof !10

74:                                               ; preds = %67
  invoke void @_RNvNtNtCsdnanKjkF2cC_3std6thread9functions9yield_now()
          to label %75 unwind label %17

75:                                               ; preds = %74
  %76 = add nuw nsw i32 %70, 1
  store i32 %76, ptr %15, align 8, !alias.scope !7
  br label %81

77:                                               ; preds = %72
  %78 = invoke noundef i64 @_RNvMNtCs1WdN9asNwUh_10rayon_core5sleepNtB2_5Sleep15announce_sleepy(ptr noundef nonnull align 8 %69)
          to label %79 unwind label %17

79:                                               ; preds = %77
  store i64 %78, ptr %16, align 8, !alias.scope !7
  store i32 33, ptr %15, align 8, !alias.scope !7
  invoke void @_RNvNtNtCsdnanKjkF2cC_3std6thread9functions9yield_now()
          to label %81 unwind label %17

80:                                               ; preds = %72
  invoke void @_RINvMNtCs1WdN9asNwUh_10rayon_core5sleepNtB3_5Sleep5sleepNCNvMs8_NtB5_8registryNtB10_12WorkerThread15wait_until_cold0EB5_(ptr noundef nonnull align 8 %69, ptr noalias nofree noundef nonnull align 8 dereferenceable(24) %5, ptr noundef nonnull align 8 %1, ptr noundef nonnull align 128 %0)
          to label %81 unwind label %17

81:                                               ; preds = %80, %79, %75
  %82 = load atomic i64, ptr %1 acquire, align 8
  %83 = icmp eq i64 %82, 3
  br i1 %83, label %95, label %62

84:                                               ; preds = %64
  %85 = load ptr, ptr %13, align 16, !nonnull !6, !noundef !6
  %86 = getelementptr inbounds nuw i8, ptr %85, i64 504
  %87 = atomicrmw sub ptr %86, i64 65536 seq_cst, align 8
  %88 = and i64 %87, 65535
  %89 = call noundef i64 @llvm.umin.i64(i64 %88, i64 2)
  %90 = getelementptr inbounds nuw i8, ptr %85, i64 480
  %91 = trunc nuw nsw i64 %89 to i32
  invoke void @_RNvMNtCs1WdN9asNwUh_10rayon_core5sleepNtB2_5Sleep16wake_any_threads(ptr noundef nonnull align 8 %90, i32 noundef %91)
          to label %92 unwind label %21

92:                                               ; preds = %84
  %93 = extractvalue { ptr, ptr } %63, 1
  invoke void %65(ptr noundef %93)
          to label %94 unwind label %21

94:                                               ; preds = %92
  call void @llvm.lifetime.end.p0(ptr nonnull %5)
  br label %59

95:                                               ; preds = %81, %52
  %96 = load ptr, ptr %13, align 16, !nonnull !6, !noundef !6
  %97 = getelementptr inbounds nuw i8, ptr %96, i64 504
  %98 = atomicrmw sub ptr %97, i64 65536 seq_cst, align 8
  %99 = and i64 %98, 65535
  %100 = call noundef i64 @llvm.umin.i64(i64 %99, i64 2)
  %101 = getelementptr inbounds nuw i8, ptr %96, i64 480
  %102 = trunc nuw nsw i64 %100 to i32
  invoke void @_RNvMNtCs1WdN9asNwUh_10rayon_core5sleepNtB2_5Sleep16wake_any_threads(ptr noundef nonnull align 8 %101, i32 noundef %102)
          to label %103 unwind label %23

103:                                              ; preds = %95
  call void @llvm.lifetime.end.p0(ptr nonnull %5)
  br label %45

104:                                              ; preds = %25
  %105 = landingpad { ptr, i32 }
          filter [0 x ptr] zeroinitializer
  call void @_RNvNtCs3bJEMBXHbwl_4core9panicking16panic_in_cleanup() #6
  unreachable

106:                                              ; preds = %25
  resume { ptr, i32 } %26
}

; Function Attrs: uwtable
declare hidden fastcc { ptr, ptr } @_RNvMs8_NtCs1WdN9asNwUh_10rayon_core8registryNtB5_12WorkerThread9find_work(ptr noundef nonnull align 128) unnamed_addr #1

; Function Attrs: nounwind uwtable
declare noundef range(i32 0, 10) i32 @rust_eh_personality(i32 noundef, i32 noundef, i64 noundef, ptr noundef, ptr noundef) unnamed_addr #2

; Function Attrs: cold uwtable
declare hidden noundef i64 @_RNvMNtCs1WdN9asNwUh_10rayon_core5sleepNtB2_5Sleep15announce_sleepy(ptr noundef nonnull align 8) unnamed_addr #0

; Function Attrs: uwtable
declare void @_RNvNtNtCsdnanKjkF2cC_3std6thread9functions9yield_now() unnamed_addr #1

; Function Attrs: cold uwtable
declare hidden void @_RINvMNtCs1WdN9asNwUh_10rayon_core5sleepNtB3_5Sleep5sleepNCNvMs8_NtB5_8registryNtB10_12WorkerThread15wait_until_cold0EB5_(ptr noundef nonnull align 8, ptr noalias nofree noundef align 8 dereferenceable(24), ptr noundef nonnull align 8, ptr noundef nonnull align 128) unnamed_addr #0

; Function Attrs: nocallback nofree nosync nounwind willreturn memory(argmem: readwrite)
declare void @llvm.lifetime.start.p0(ptr captures(none)) #3

; Function Attrs: nocallback nofree nosync nounwind willreturn memory(argmem: readwrite)
declare void @llvm.lifetime.end.p0(ptr captures(none)) #3

; Function Attrs: cold minsize noinline noreturn nounwind optsize uwtable
declare void @_RNvNtCs3bJEMBXHbwl_4core9panicking16panic_in_cleanup() unnamed_addr #4

; Function Attrs: uwtable
declare void @_RNvXNtCs1WdN9asNwUh_10rayon_core6unwindNtB2_12AbortIfPanicNtNtNtCs3bJEMBXHbwl_4core3ops4drop4Drop4drop(ptr noalias nofree noundef nonnull) unnamed_addr #1

; Function Attrs: cold uwtable
declare void @_RNvMNtCs1WdN9asNwUh_10rayon_core5sleepNtB2_5Sleep16wake_any_threads(ptr noundef nonnull align 8, i32 noundef) unnamed_addr #0

; Function Attrs: uwtable
declare hidden { ptr, ptr } @_RNvMs4_NtCsg3vGguT9ozP_15crossbeam_deque5dequeINtB5_6WorkerNtNtCs1WdN9asNwUh_10rayon_core3job6JobRefE3popBZ_(ptr noundef nonnull align 8) unnamed_addr #1

; Function Attrs: uwtable
declare hidden void @_RNvMs8_NtCsg3vGguT9ozP_15crossbeam_deque5dequeINtB5_7StealerNtNtCs1WdN9asNwUh_10rayon_core3job6JobRefE5stealB10_(ptr dead_on_unwind noalias nofree noundef writable sret([24 x i8]) align 8 captures(none) dereferenceable(24), ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(16)) unnamed_addr #1

; Function Attrs: nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none)
declare i64 @llvm.umin.i64(i64, i64) #5

attributes #0 = { cold uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #1 = { uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #2 = { nounwind uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #3 = { nocallback nofree nosync nounwind willreturn memory(argmem: readwrite) }
attributes #4 = { cold minsize noinline noreturn nounwind optsize uwtable "frame-pointer"="non-leaf" "probe-stack"="inline-asm" "target-cpu"="apple-m1" }
attributes #5 = { nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none) }
attributes #6 = { cold noreturn nounwind }

!llvm.module.flags = !{!0, !1, !2}
!llvm.ident = !{!3}

!0 = !{i32 8, !"PIC Level", i32 2}
!1 = !{i32 7, !"uwtable", i32 2}
!2 = !{i32 7, !"frame-pointer", i32 1}
!3 = !{!"rustc version 1.99.1 (58cf8f9c3 2026-10-13)"}
!4 = !{i64 2267880746131528385}
!5 = !{i64 0, i64 3}
!6 = !{}
!7 = !{!8}
!8 = distinct !{!8, !9, !"_RINvMNtCs1WdN9asNwUh_10rayon_core5sleepNtB3_5Sleep13no_work_foundNCNvMs8_NtB5_8registryNtB19_12WorkerThread15wait_until_cold0EB5_: argument 0"}
!9 = distinct !{!9, !"_RINvMNtCs1WdN9asNwUh_10rayon_core5sleepNtB3_5Sleep13no_work_foundNCNvMs8_NtB5_8registryNtB19_12WorkerThread15wait_until_cold0EB5_"}
!10 = !{!"branch_weights", !"expected", i32 1, i32 2000}
