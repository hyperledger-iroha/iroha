import Kotodama.Soundness

/-!
# Examples

Obligations with certificates that Lean's kernel checks, certificates that the checker rejects, and
obligations that are not valid.

The first part is the output of the exporter (`kotodama_verify::lean::export`); the native kernel
found and checked the same certificates.
-/

namespace Kotodama.Examples

/-! ### `Savings::move_between` conserves the total, also when source and destination are equal -/

/-! `moveBetween`

0: total : Rat
1: balances : map of nonnegative Rat
2: sum(#1)
3: #0 + -1*#2 = 0
4: amount : Rat
5: source : Int
6: #1[#5]
7: #4 + -1*#6 <= 0
8: #4 <= 0
9: not #8
10: #1[#5 := -1*#4 + #6]
11: destination : Int
12: #10[#11]
13: #10[#11 := #4 + #12]
14: sum(#13)
15: #0 + -1*#14 = 0

assumptions [3, 7, 9], goal 15 -/

noncomputable def moveBetween.nodes0_16 : Kotodama.Tree Kotodama.Node :=
  (.node 8 (.node 4 (.node 2 (.node 1 (.leaf (.var .rat 0)) (.leaf (.mapVar .rat true 1))) (.node 3
    (.leaf (.sum 1)) (.leaf (.eq (.cons (.ofNat 1) [0] (.cons (.negSucc 0) [2] (.const (.ofNat
    0)))))))) (.node 6 (.node 5 (.leaf (.var .rat 2)) (.leaf (.var .int 3))) (.node 7 (.leaf
    (.select 1 [⟨(.cons (.ofNat 1) [5] (.const (.ofNat 0))), 0⟩])) (.leaf (.le (.cons (.ofNat 1) [4]
    (.cons (.negSucc 0) [6] (.const (.ofNat 0))))))))) (.node 12 (.node 10 (.node 9 (.leaf (.le
    (.cons (.ofNat 1) [4] (.const (.ofNat 0))))) (.leaf (.not 8))) (.node 11 (.leaf (.store 1
    [⟨(.cons (.ofNat 1) [5] (.const (.ofNat 0))), 0⟩] ⟨(.cons (.negSucc 0) [4] (.cons (.ofNat 1) [6]
    (.const (.ofNat 0)))), 0⟩)) (.leaf (.var .int 4)))) (.node 14 (.node 13 (.leaf (.select 10
    [⟨(.cons (.ofNat 1) [11] (.const (.ofNat 0))), 0⟩])) (.leaf (.store 10 [⟨(.cons (.ofNat 1) [11]
    (.const (.ofNat 0))), 0⟩] ⟨(.cons (.ofNat 1) [4] (.cons (.ofNat 1) [12] (.const (.ofNat 0)))),
    0⟩))) (.node 15 (.leaf (.sum 13)) (.leaf (.eq (.cons (.ofNat 1) [0] (.cons (.negSucc 0) [14]
    (.const (.ofNat 0))))))))))

noncomputable def moveBetween.obligation : Kotodama.Obligation :=
  ⟨moveBetween.nodes0_16, 16, [3, 7, 9], 15⟩

noncomputable def moveBetween.certificate : Kotodama.Certificate :=
  ⟨(.node 18 (.node 17 (.leaf (.sum 10)) (.leaf (.eq (.cons (.ofNat 1) [4] (.cons (.negSucc 0) [14]
    (.cons (.ofNat 1) [16] (.const (.ofNat 0)))))))) (.node 19 (.leaf (.eq (.cons (.negSucc 0) [2]
    (.cons (.ofNat 1) [4] (.cons (.ofNat 1) [16] (.const (.ofNat 0))))))) (.node 20 (.leaf (.le
    (.cons (.negSucc 0) [0] (.cons (.ofNat 1) [14] (.const (.ofNat 0)))))) (.leaf (.le (.cons
    (.ofNat 1) [0] (.cons (.negSucc 0) [14] (.const (.ofNat 0))))))))), [5, 11], (.leaf 0), (.node 1
    (.leaf (.sumStore 14 (.node 12) (.node 16) (.pos 17))) (.node 2 (.leaf (.sumStore 16 (.node 6)
    (.node 2) (.pos 18))) (.leaf (.trichotomy 15 (.neg 19) (.neg 20))))), 8, (.node 3 (.node 1
    (.leaf ([])) (.node 2 (.leaf ([0])) (.leaf ([14])))) (.node 4 (.leaf ([2])) (.node 5 (.leaf
    ([4])) (.leaf ([16]))))), (.node 2 (.node 1 (.leaf (.le false 20 [1, 2] 256 65536 2)) (.leaf
    (.eq 3 [1, 3] 256 16777216 2))) (.node 3 (.leaf (.eq 17 [4, 2, 5] 1103806595072 65536 3)) (.node
    4 (.leaf (.eq 18 [3, 4, 5] 1103806595072 16777216 3)) (.leaf (.le false 19 [1, 2] 65536 256
    2))))), 2, (.split' 3 (.hyp 3) (.split 15 .goal (.split' 17 (.lem 0) (.split' 18 (.lem 1)
    (.split' 19 (.farkas (.pos 4 1 (.neg 1 1 (.neg 2 1 (.pos 3 1 .nil))))) (.split 20 (.lem 2)
    (.farkas (.pos 0 1 (.pos 1 1 (.pos 2 1 (.neg 3 1 .nil)))))))))))⟩

theorem moveBetween : Kotodama.Valid moveBetween.obligation :=
  Kotodama.check_sound _ moveBetween.certificate (by decide +kernel)

/-! ### Integer tightening: `1 < 4x < 4`, and `2x + 3y = 1` with `0 ≤ x, y` -/

/-! `tightening`

0: x : Int
1: -1*#0 + 1 <= 0
2: #0 <= 0
3: #1 and #2
4: y : Int
5: 2*#0 + 3*#4 + -1 = 0
6: -1*#0 <= 0
7: -1*#4 <= 0
8: #5 and #6 and #7
9: #3 or #8
10: false

assumptions [9], goal 10 -/

noncomputable def tightening.nodes0_11 : Kotodama.Tree Kotodama.Node :=
  (.node 5 (.node 2 (.node 1 (.leaf (.var .int 0)) (.leaf (.le (.cons (.negSucc 0) [0] (.const
    (.ofNat 1)))))) (.node 3 (.leaf (.le (.cons (.ofNat 1) [0] (.const (.ofNat 0))))) (.node 4
    (.leaf (.and [1, 2])) (.leaf (.var .int 1))))) (.node 8 (.node 6 (.leaf (.eq (.cons (.ofNat 2)
    [0] (.cons (.ofNat 3) [4] (.const (.negSucc 0)))))) (.node 7 (.leaf (.le (.cons (.negSucc 0) [0]
    (.const (.ofNat 0))))) (.leaf (.le (.cons (.negSucc 0) [4] (.const (.ofNat 0))))))) (.node 9
    (.leaf (.and [5, 6, 7])) (.node 10 (.leaf (.or [3, 8])) (.leaf (.ff))))))

noncomputable def tightening.obligation : Kotodama.Obligation :=
  ⟨tightening.nodes0_11, 11, [9], 10⟩

noncomputable def tightening.certificate : Kotodama.Certificate :=
  ⟨(.leaf (.le (.cons (.ofNat 1) [4] (.const (.ofNat 0))))), [0, 1, 2, 4, 6, 7, 11], (.leaf 0),
    (.leaf .trivial), 8, (.node 1 (.leaf ([])) (.node 2 (.leaf ([0])) (.leaf ([4])))), (.node 3
    (.node 1 (.leaf (.le true 2 [1] 256 0 1)) (.node 2 (.leaf (.le true 1 [1] 1 256 2)) (.leaf (.eq
    5 [1, 2] 197120 1 6)))) (.node 4 (.leaf (.le true 7 [2] 0 65536 1)) (.node 5 (.leaf (.le true 11
    [2] 65536 0 1)) (.leaf (.le true 6 [1] 0 256 1))))), 3, (.split 1 (.split 2 (.farkas (.pos 0 1
    (.pos 1 1 .nil))) (.split' 5 (.hyp 9) (.split 7 (.farkas (.pos 2 1 (.pos 1 2 (.pos 3 3 .nil))))
    (.hyp 9)))) (.split' 5 (.hyp 9) (.split' 6 (.hyp 9) (.split 11 (.farkas (.pos 4 3 (.pos 1 2
    (.neg 2 1 .nil)))) (.farkas (.pos 4 3 (.pos 5 2 (.pos 2 1 .nil))))))))⟩

theorem tightening : Kotodama.Valid tightening.obligation :=
  Kotodama.check_sound _ tightening.certificate (by decide +kernel)

/-! ### A universal assumption is instantiated, and a universal goal is refuted at its witness -/

/-! `universal`

0: m : map of Rat
1: bound variable 0 : Int
2: #0[#1]
3: -1*#2 <= 0
4: for all [0]: #3
5: amount : Rat
6: -1*#5 <= 0
7: owner : Int
8: #0[#7]
9: #0[#7 := #5 + #8]
10: bound variable 2 : Int
11: #9[#10]
12: -1*#11 <= 0
13: for all [2]: #12

assumptions [4, 6], goal 13 -/

noncomputable def universal.nodes0_14 : Kotodama.Tree Kotodama.Node :=
  (.node 7 (.node 3 (.node 1 (.leaf (.mapVar .rat false 0)) (.node 2 (.leaf (.bound 0)) (.leaf
    (.select 0 [⟨(.cons (.ofNat 1) [1] (.const (.ofNat 0))), 0⟩])))) (.node 5 (.node 4 (.leaf (.le
    (.cons (.negSucc 0) [2] (.const (.ofNat 0))))) (.leaf (.all [0] 3))) (.node 6 (.leaf (.var .rat
    1)) (.leaf (.le (.cons (.negSucc 0) [5] (.const (.ofNat 0)))))))) (.node 10 (.node 8 (.leaf
    (.var .int 2)) (.node 9 (.leaf (.select 0 [⟨(.cons (.ofNat 1) [7] (.const (.ofNat 0))), 0⟩]))
    (.leaf (.store 0 [⟨(.cons (.ofNat 1) [7] (.const (.ofNat 0))), 0⟩] ⟨(.cons (.ofNat 1) [5] (.cons
    (.ofNat 1) [8] (.const (.ofNat 0)))), 0⟩)))) (.node 12 (.node 11 (.leaf (.bound 2)) (.leaf
    (.select 9 [⟨(.cons (.ofNat 1) [10] (.const (.ofNat 0))), 0⟩]))) (.node 13 (.leaf (.le (.cons
    (.negSucc 0) [11] (.const (.ofNat 0))))) (.leaf (.all [2] 12))))))

noncomputable def universal.ext14_23 : Kotodama.Tree Kotodama.Node :=
  (.node 18 (.node 16 (.node 15 (.leaf (.witness 13 2)) (.leaf (.select 9 [⟨(.cons (.ofNat 1) [14]
    (.const (.ofNat 0))), 0⟩]))) (.node 17 (.leaf (.le (.cons (.negSucc 0) [15] (.const (.ofNat
    0))))) (.leaf (.eq (.cons (.ofNat 1) [7] (.cons (.negSucc 0) [14] (.const (.ofNat 0))))))))
    (.node 20 (.node 19 (.leaf (.eq (.cons (.ofNat 1) [5] (.cons (.ofNat 1) [8] (.cons (.negSucc 0)
    [15] (.const (.ofNat 0))))))) (.leaf (.select 0 [⟨(.cons (.ofNat 1) [14] (.const (.ofNat 0))),
    0⟩]))) (.node 21 (.leaf (.eq (.cons (.ofNat 1) [15] (.cons (.negSucc 0) [19] (.const (.ofNat
    0)))))) (.node 22 (.leaf (.le (.cons (.negSucc 0) [8] (.const (.ofNat 0))))) (.leaf (.le (.cons
    (.negSucc 0) [19] (.const (.ofNat 0)))))))))

noncomputable def universal.obligation : Kotodama.Obligation :=
  ⟨universal.nodes0_14, 14, [4, 6], 13⟩

noncomputable def universal.certificate : Kotodama.Certificate :=
  ⟨universal.ext14_23, [1, 7, 10, 14], (.node 14 (.node 7 (.node 3 (.node 1 (.leaf 0) (.leaf 1))
    (.node 5 (.node 4 (.leaf 1) (.leaf 0)) (.leaf 0))) (.node 10 (.leaf 0) (.node 12 (.leaf 4)
    (.node 13 (.leaf 4) (.leaf 0))))) (.leaf 0)), (.node 2 (.node 1 (.leaf (.witness 13 [(2, 14)]
    [⟨10, .val ⟨(.cons (.ofNat 1) [14] (.const (.ofNat 0))), 0⟩⟩, ⟨11, .term 15⟩, ⟨12, .prop 16⟩]
    16)) (.leaf (.selectStore 15 [(.pos 17)] (.pos 18) (.node 19) (.pos 20)))) (.node 3 (.leaf
    (.inst 4 [(0, ⟨(.cons (.ofNat 1) [7] (.const (.ofNat 0))), 0⟩)] [⟨1, .val ⟨(.cons (.ofNat 1) [7]
    (.const (.ofNat 0))), 0⟩⟩, ⟨2, .term 8⟩, ⟨3, .prop 21⟩] 21)) (.leaf (.inst 4 [(0, ⟨(.cons
    (.ofNat 1) [14] (.const (.ofNat 0))), 0⟩)] [⟨1, .val ⟨(.cons (.ofNat 1) [14] (.const (.ofNat
    0))), 0⟩⟩, ⟨2, .term 19⟩, ⟨3, .prop 22⟩] 22)))), 8, (.node 2 (.node 1 (.leaf ([])) (.leaf
    ([8]))) (.node 3 (.leaf ([5])) (.node 4 (.leaf ([15])) (.leaf ([19]))))), (.node 3 (.node 1
    (.leaf (.le false 21 [1] 0 256 1)) (.node 2 (.leaf (.le false 6 [2] 0 65536 1)) (.leaf (.le
    false 16 [3] 0 16777216 1)))) (.node 4 (.leaf (.eq 18 [2, 1, 3] 65792 16777216 3)) (.node 5
    (.leaf (.le false 22 [4] 0 4294967296 1)) (.leaf (.eq 20 [3, 4] 16777216 4294967296 2))))), 1,
    (.split' 4 (.hyp 4) (.split' 6 (.hyp 6) (.split 13 .goal (.split 16 (.lem 0) (.split 17 (.split'
    18 (.lem 1) (.split 21 (.farkas (.pos 0 1 (.pos 1 1 (.pos 2 1 (.pos 3 1 .nil))))) (.lem 2)))
    (.split' 20 (.lem 1) (.split 22 (.farkas (.pos 4 1 (.pos 2 1 (.neg 5 1 .nil)))) (.lem 3))))))))⟩

theorem universal : Kotodama.Valid universal.obligation :=
  Kotodama.check_sound _ universal.certificate (by decide +kernel)

/-! ### The product of nonnegative numbers is nonnegative -/

/-! `product`

0: x : Rat
1: -1*#0 <= 0
2: y : Rat
3: -1*#2 <= 0
4: -1*#0*#2 <= 0

assumptions [1, 3], goal 4 -/

noncomputable def product.obligation : Kotodama.Obligation :=
  ⟨(.node 2 (.node 1 (.leaf (.var .rat 0)) (.leaf (.le (.cons (.negSucc 0) [0] (.const (.ofNat
    0)))))) (.node 3 (.leaf (.var .rat 1)) (.node 4 (.leaf (.le (.cons (.negSucc 0) [2] (.const
    (.ofNat 0))))) (.leaf (.le (.cons (.negSucc 0) [0, 2] (.const (.ofNat 0)))))))), 5, [1, 3], 4⟩

noncomputable def product.certificate : Kotodama.Certificate :=
  ⟨(.leaf .tt), [], (.leaf 0), (.leaf (.product (.cons (.negSucc 0) [0] (.const (.ofNat 0))) (.cons
    (.negSucc 0) [2] (.const (.ofNat 0))) (.pos 1) (.pos 3) (.pos 4))), 8, (.leaf ([])), (.leaf
    .none), 1, (.split' 1 (.hyp 1) (.split' 3 (.hyp 3) (.split 4 .goal (.lem 0))))⟩

theorem product : Kotodama.Valid product.obligation :=
  Kotodama.check_sound _ product.certificate (by decide +kernel)

/-! ### Truncated division -/

/-! `division`

0: d : Int
1: -1*#0 + 1 <= 0
2: n : Int
3: -1*#2 <= 0
4: (#2) rem (#0)
5: -1*#0 + #4 + 1 <= 0
6: (#2) div (#0)
7: -1*#6 <= 0
8: -1*#0*#6 + #2 + -1*#4 = 0
9: #5 and #7 and #8

assumptions [1, 3], goal 9 -/

noncomputable def division.nodes0_10 : Kotodama.Tree Kotodama.Node :=
  (.node 5 (.node 2 (.node 1 (.leaf (.var .int 0)) (.leaf (.le (.cons (.negSucc 0) [0] (.const
    (.ofNat 1)))))) (.node 3 (.leaf (.var .int 1)) (.node 4 (.leaf (.le (.cons (.negSucc 0) [2]
    (.const (.ofNat 0))))) (.leaf (.rem ⟨(.cons (.ofNat 1) [2] (.const (.ofNat 0))), 0⟩ ⟨(.cons
    (.ofNat 1) [0] (.const (.ofNat 0))), 0⟩))))) (.node 7 (.node 6 (.leaf (.le (.cons (.negSucc 0)
    [0] (.cons (.ofNat 1) [4] (.const (.ofNat 1)))))) (.leaf (.div ⟨(.cons (.ofNat 1) [2] (.const
    (.ofNat 0))), 0⟩ ⟨(.cons (.ofNat 1) [0] (.const (.ofNat 0))), 0⟩))) (.node 8 (.leaf (.le (.cons
    (.negSucc 0) [6] (.const (.ofNat 0))))) (.node 9 (.leaf (.eq (.cons (.negSucc 0) [0, 6] (.cons
    (.ofNat 1) [2] (.cons (.negSucc 0) [4] (.const (.ofNat 0))))))) (.leaf (.and [5, 7, 8]))))))

noncomputable def division.ext10_20 : Kotodama.Tree Kotodama.Node :=
  (.node 15 (.node 12 (.node 11 (.leaf (.eq (.cons (.ofNat 1) [0] (.const (.ofNat 0))))) (.leaf (.le
    (.cons (.negSucc 0) [4] (.const (.ofNat 0)))))) (.node 13 (.leaf (.le (.cons (.ofNat 1) [2]
    (.const (.ofNat 0))))) (.node 14 (.leaf (.le (.cons (.ofNat 1) [4] (.const (.ofNat 0))))) (.leaf
    (.le (.cons (.negSucc 0) [0] (.cons (.negSucc 0) [4] (.const (.ofNat 1))))))))) (.node 17 (.node
    16 (.leaf (.le (.cons (.ofNat 1) [0] (.const (.ofNat 1))))) (.leaf (.le (.cons (.ofNat 1) [0]
    (.cons (.ofNat 1) [4] (.const (.ofNat 1))))))) (.node 18 (.leaf (.le (.cons (.ofNat 1) [0]
    (.cons (.negSucc 0) [4] (.const (.ofNat 1)))))) (.node 19 (.leaf (.le (.cons (.ofNat 1) [0]
    (.cons (.ofNat 1) [0, 6] (.cons (.negSucc 0) [6] (.const (.negSucc 0))))))) (.leaf (.le (.cons
    (.ofNat 1) [6] (.const (.ofNat 1)))))))))

noncomputable def division.obligation : Kotodama.Obligation :=
  ⟨division.nodes0_10, 10, [1, 3], 9⟩

noncomputable def division.certificate : Kotodama.Certificate :=
  ⟨division.ext10_20, [0, 1, 2, 3, 4, 5, 6, 7, 11, 12, 13, 14, 15, 16, 17, 18, 19], (.leaf 0),
    (.node 1 (.leaf (.division 6 4 (.pos 10) (.pos 8) (.pos 3) (.pos 11) (.pos 12) (.pos 13) (.pos
    1) (.pos 5) (.pos 14) (.pos 15) (.pos 16) (.pos 17))) (.node 2 (.leaf (.product (.cons (.negSucc
    0) [0] (.const (.ofNat 1))) (.cons (.ofNat 1) [6] (.const (.ofNat 1))) (.pos 1) (.pos 19) (.pos
    18))) (.leaf (.division 6 4 (.pos 10) (.pos 8) (.pos 3) (.pos 11) (.pos 12) (.pos 13) (.pos 1)
    (.pos 5) (.pos 14) (.pos 15) (.pos 16) (.pos 17))))), 8, (.node 3 (.node 1 (.leaf ([])) (.node 2
    (.leaf ([0])) (.leaf ([0, 6])))) (.node 4 (.leaf ([6])) (.node 5 (.leaf ([2])) (.leaf ([4]))))),
    (.node 4 (.node 2 (.node 1 (.leaf (.eq 10 [1] 256 0 1)) (.leaf (.le true 1 [1] 1 256 2))) (.node
    3 (.leaf (.le true 18 [1, 2, 3] 65792 16777217 4)) (.leaf (.le true 3 [4] 0 4294967296 1))))
    (.node 6 (.node 5 (.leaf (.le true 5 [1, 5] 1099511627777 256 3)) (.leaf (.le true 7 [3] 0
    16777216 1))) (.node 7 (.leaf (.eq 8 [2, 4, 5] 4294967296 1099511693312 3)) (.leaf (.le true 19
    [3] 16777217 0 2))))), 2, (.split' 1 (.hyp 1) (.split' 3 (.hyp 3) (.split' 5 (.split 10 (.farkas
    (.pos 0 1 (.pos 1 1 .nil))) (.lem 0)) (.split 7 (.split 8 .goal (.split 10 (.farkas (.pos 0 1
    (.pos 1 1 .nil))) (.lem 0))) (.split 10 (.farkas (.pos 0 1 (.pos 1 1 .nil))) (.split' 8 (.lem 0)
    (.split' 19 (.farkas (.pos 7 1 (.pos 5 1 .nil))) (.split 18 (.farkas (.pos 2 1 (.pos 3 1 (.pos 4
    1 (.pos 5 1 (.pos 6 1 .nil)))))) (.lem 1)))))))))⟩

theorem division : Kotodama.Valid division.obligation :=
  Kotodama.check_sound _ division.certificate (by decide +kernel)

/-! ### Two entries of a nonnegative map are at most its sum -/

/-! `sumBound`

0: k : Int
1: j : Int
2: #0 + -1*#1 = 0
3: not #2
4: m : map of nonnegative Rat
5: #4[#0]
6: #4[#1]
7: sum(#4)
8: #5 + #6 + -1*#7 <= 0

assumptions [3], goal 8 -/

noncomputable def sumBound.nodes0_9 : Kotodama.Tree Kotodama.Node :=
  (.node 4 (.node 2 (.node 1 (.leaf (.var .int 0)) (.leaf (.var .int 1))) (.node 3 (.leaf (.eq
    (.cons (.ofNat 1) [0] (.cons (.negSucc 0) [1] (.const (.ofNat 0)))))) (.leaf (.not 2)))) (.node
    6 (.node 5 (.leaf (.mapVar .rat true 2)) (.leaf (.select 4 [⟨(.cons (.ofNat 1) [0] (.const
    (.ofNat 0))), 0⟩]))) (.node 7 (.leaf (.select 4 [⟨(.cons (.ofNat 1) [1] (.const (.ofNat 0))),
    0⟩])) (.node 8 (.leaf (.sum 4)) (.leaf (.le (.cons (.ofNat 1) [5] (.cons (.ofNat 1) [6] (.cons
    (.negSucc 0) [7] (.const (.ofNat 0)))))))))))

noncomputable def sumBound.obligation : Kotodama.Obligation :=
  ⟨sumBound.nodes0_9, 9, [3], 8⟩

noncomputable def sumBound.certificate : Kotodama.Certificate :=
  ⟨(.leaf .tt), [0, 1], (.leaf 0), (.leaf (.sumBound 4 [5, 6] [[(.pos 2)]] 7 (.pos 8))), 8, (.leaf
    ([])), (.leaf .none), 2, (.split 2 (.hyp 3) (.split 8 .goal (.lem 0)))⟩

theorem sumBound : Kotodama.Valid sumBound.obligation :=
  Kotodama.check_sound _ sumBound.certificate (by decide +kernel)

/-! ### Functions and predicates of equal arguments are equal -/

/-! `congruence`

0: x : Int
1: y : Int
2: #0 + -1*#1 = 0
3: hash(#0)
4: verify(#3)
5: hash(#1)
6: verify(#5)

assumptions [2, 4], goal 6 -/

noncomputable def congruence.obligation : Kotodama.Obligation :=
  ⟨(.node 3 (.node 1 (.leaf (.var .int 0)) (.node 2 (.leaf (.var .int 1)) (.leaf (.eq (.cons (.ofNat
    1) [0] (.cons (.negSucc 0) [1] (.const (.ofNat 0)))))))) (.node 5 (.node 4 (.leaf (.app .int 0
    [⟨(.cons (.ofNat 1) [0] (.const (.ofNat 0))), 0⟩])) (.leaf (.pred 1 [⟨(.cons (.ofNat 1) [3]
    (.const (.ofNat 0))), 0⟩]))) (.node 6 (.leaf (.app .int 0 [⟨(.cons (.ofNat 1) [1] (.const
    (.ofNat 0))), 0⟩])) (.leaf (.pred 1 [⟨(.cons (.ofNat 1) [5] (.const (.ofNat 0))), 0⟩]))))), 7,
    [2, 4], 6⟩

noncomputable def congruence.certificate : Kotodama.Certificate :=
  ⟨(.leaf (.eq (.cons (.ofNat 1) [3] (.cons (.negSucc 0) [5] (.const (.ofNat 0)))))), [0, 1, 3, 5],
    (.leaf 0), (.node 1 (.leaf (.congrPred 4 6 [(.pos 7)])) (.leaf (.congr 3 5 [(.pos 2)] (.pos
    7)))), 8, (.leaf ([])), (.leaf .none), 1, (.split' 2 (.hyp 2) (.split' 4 (.hyp 4) (.split 6
    .goal (.split 7 (.lem 0) (.lem 1)))))⟩

theorem congruence : Kotodama.Valid congruence.obligation :=
  Kotodama.check_sound _ congruence.certificate (by decide +kernel)

/-! ### Conditional terms and maps, with rational coefficients -/

/-! `conditional`

0: flag : Bool
1: m : map of nonnegative Rat
2: k : Int
3: #1[#2 := (1)/2]
4: if #0 then #3 else #1
5: #4[#2]
6: if #0 then 2*#5 else 1
7: #6 + -1 = 0

assumptions [], goal 7 -/

noncomputable def conditional.obligation : Kotodama.Obligation :=
  ⟨(.node 4 (.node 2 (.node 1 (.leaf (.bool 0)) (.leaf (.mapVar .rat true 1))) (.node 3 (.leaf (.var
    .int 2)) (.leaf (.store 1 [⟨(.cons (.ofNat 1) [2] (.const (.ofNat 0))), 0⟩] ⟨(.const (.ofNat
    1)), 1⟩)))) (.node 6 (.node 5 (.leaf (.mapIte 0 3 1)) (.leaf (.select 4 [⟨(.cons (.ofNat 1) [2]
    (.const (.ofNat 0))), 0⟩]))) (.node 7 (.leaf (.ite 0 ⟨(.cons (.ofNat 2) [5] (.const (.ofNat
    0))), 0⟩ ⟨(.const (.ofNat 1)), 0⟩)) (.leaf (.eq (.cons (.ofNat 1) [6] (.const (.negSucc
    0)))))))), 8, [], 7⟩

noncomputable def conditional.certificate : Kotodama.Certificate :=
  ⟨(.node 11 (.node 9 (.leaf (.eq (.cons (.ofNat 2) [5] (.cons (.negSucc 0) [6] (.const (.ofNat
    0)))))) (.node 10 (.leaf (.select 1 [⟨(.cons (.ofNat 1) [2] (.const (.ofNat 0))), 0⟩])) (.leaf
    (.eq (.cons (.ofNat 2) [5] (.const (.negSucc 0))))))) (.node 12 (.leaf (.eq (.cons (.ofNat 1)
    [5] (.cons (.negSucc 0) [9] (.const (.ofNat 0)))))) (.node 13 (.leaf (.le (.cons (.negSucc 0)
    [6] (.const (.ofNat 1))))) (.leaf (.le (.cons (.ofNat 1) [6] (.const (.negSucc 0)))))))), [2],
    (.leaf 0), (.node 1 (.leaf (.ite 6 (.pos 8) (.pos 7))) (.node 2 (.leaf (.selectIte 5 .stored
    (.pos 10) (.node 9) (.pos 11))) (.leaf (.trichotomy 7 (.neg 12) (.neg 13))))), 8, (.node 1
    (.leaf ([])) (.node 2 (.leaf ([6])) (.leaf ([5])))), (.node 2 (.node 1 (.leaf (.le false 13 [1]
    256 1 2)) (.leaf (.eq 10 [2] 131072 1 3))) (.node 3 (.leaf (.eq 8 [2, 1] 131072 256 3)) (.leaf
    (.le false 12 [1] 1 256 2)))), 1, (.split 7 .goal (.split' 0 (.lem 0) (.split' 8 (.lem 0)
    (.split' 10 (.lem 1) (.split' 12 (.farkas (.pos 3 1 (.neg 1 1 (.pos 2 1 .nil)))) (.split 13
    (.lem 2) (.farkas (.pos 0 1 (.pos 1 1 (.neg 2 1 .nil))))))))))⟩

theorem conditional : Kotodama.Valid conditional.obligation :=
  Kotodama.check_sound _ conditional.certificate (by decide +kernel)


/-! ## Models exist, and not everything is valid -/

/-- A model in which everything is zero, empty or false. -/
def model : Model where
  intConst _ := 0
  ratConst _ := 0
  intFun _ _ := 0
  ratFun _ _ := 0
  bool _ := False
  pred _ _ := False
  map _ _ _ := .empty
  map_int _ _ _ := .zero
  map_nonneg _ _ _ := Rat.le_refl
  div a b := Int.tdiv a.num b.num
  rem a b := Int.tmod a.num b.num
  div_eq _ _ _ := rfl
  rem_eq _ _ _ := rfl

/-- Falsity does not follow from nothing. -/
theorem falsity_not_valid : ¬ Valid ⟨.leaf .ff, 1, [], 0⟩ :=
  fun h => h model Env.zero fun a ha => by simp at ha

/-- `∀ k. ¬ ∀ k. k ≤ 0` does not imply falsity: the inner quantifier binds its own variable. -/
noncomputable def shadow : Obligation :=
  ⟨.node 3 (.node 1 (.leaf (.bound 0)) (.node 2 (.leaf (.le (.cons (.ofNat 1) [0] (.const (.ofNat 0)))))
    (.leaf (.all [0] 1)))) (.node 4 (.leaf (.not 2)) (.node 5 (.leaf (.all [0] 3)) (.leaf .ff))),
    6, [4], 5⟩

theorem shadow_not_valid : ¬ Valid shadow := by
  intro h
  refine h model Env.zero fun a ha => ?_
  have ha : a = 4 := by simpa [shadow] using ha
  subst ha
  show ∀ v : Env, ¬ ∀ w : Env,
    ((1 : Int) : Rat) * ((((Env.zero.override [0] v).override [0] w).val 0) * 1) + ((0 : Int) : Rat) ≤ 0
  intro v hw
  have h1 := hw ⟨fun _ => 1, fun _ _ => ⟨1, rfl⟩⟩
  have e : (((Env.zero.override [0] v).override [0]
      ⟨fun _ => 1, fun _ _ => ⟨1, rfl⟩⟩).val 0) = 1 := by simp [Env.override]
  rw [e] at h1
  push_cast at h1
  grind

/-! ## Rejected certificates -/

/-- The table and the free variables of `shadow`, and an instance with `k := 0`. -/
noncomputable def shadowTable : Tree Node := .node 6 shadow.nodes (.leaf .tt)

noncomputable def shadowFree : Tree Nat :=
  .node 6 (.node 3 (.node 1 (.leaf 1) (.node 2 (.leaf 1) (.leaf 0))) (.leaf 0)) (.leaf 0)

noncomputable def shadowInstance (steps : List Step) (g : Nat) : Bool :=
  (Lemma.inst 4 [(0, ⟨.const (.ofNat 0), 0⟩)] steps g).ok shadowTable 1 shadowFree

example : freeOk shadowFree shadowTable shadowFree = true := by decide +kernel

/-- The inner quantifier is closed, so the body is its own instance, -/
example : shadowInstance [] 3 = true := by decide +kernel

/-- and nothing else is, -/
example : shadowInstance [] 5 = false := by decide +kernel

/-- whatever the substitution claims about the inner body. -/
example : shadowInstance
    [⟨0, .val ⟨.const (.ofNat 0), 0⟩⟩, ⟨1, .prop 6⟩, ⟨2, .prop 6⟩, ⟨3, .prop 5⟩] 5 = false := by
  decide +kernel

/-- Without the invariant the transfer proves nothing. -/
example : check { moveBetween.obligation with assumptions := [7, 9] } moveBetween.certificate
    = false := by decide +kernel

/-- Too few bits per slot: the packed sums could overflow. -/
example : check moveBetween.obligation { moveBetween.certificate with width := 2 } = false := by
  decide +kernel

/-- A rational variable cannot be declared an integer, so its bounds are not tightened:
`x < 1` does not imply `x ≤ 0`. -/
noncomputable def strict (s : Srt) : Obligation :=
  ⟨.node 2 (.node 1 (.leaf (.var s 0)) (.leaf (.le (.cons (.negSucc 0) [0] (.const (.ofNat 1))))))
    (.node 3 (.leaf (.not 1)) (.leaf (.le (.cons (.ofNat 1) [0] (.const (.ofNat 0)))))), 4, [2], 3⟩

/-- `1 - x ≤ 0` is false and `x ≤ 0` is false. -/
noncomputable def strictCertificate : Certificate :=
  ⟨.leaf .tt, [0, 1, 3], .leaf 0, .leaf .trivial, 8, .node 1 (.leaf []) (.leaf [0]),
    .node 1 (.leaf (.le true 1 [1] 1 256 2)) (.leaf (.le true 3 [1] 256 0 1)), 2,
    .split 1 (.hyp 2) (.split 3 .goal (.farkas (.pos 0 1 (.pos 1 1 .nil))))⟩

theorem strict_int : Valid (strict .int) := check_sound _ strictCertificate (by decide +kernel)

example : check (strict .rat) strictCertificate = false := by decide +kernel

/-- A multiplier of an inequality is not negative. -/
example : check (strict .int) { strictCertificate with
    proof := .split 1 (.hyp 2) (.split 3 .goal (.farkas (.neg 0 1 (.pos 1 1 .nil)))) } = false := by
  decide +kernel

/-! ## Axioms -/

/-- info: 'Kotodama.check_sound' depends on axioms: [propext, Classical.choice, Quot.sound] -/
#guard_msgs in #print axioms check_sound

/-- info: 'Kotodama.Examples.moveBetween' depends on axioms: [propext, Classical.choice, Quot.sound] -/
#guard_msgs in #print axioms moveBetween

end Kotodama.Examples
