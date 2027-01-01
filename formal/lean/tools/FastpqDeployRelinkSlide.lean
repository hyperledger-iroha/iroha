import FastpqDeployRelink
set_option Elab.async false

/-! Shifting both the code and the selected symbols by a page-aligned
slide leaves each relocation unchanged. The argument also covers
unsuccessful encodings within the address bounds. -/
namespace Fastpq.Security.DeployRelink

theorem encode_shift {slide pc dst : Nat} (page : slide % 4096 = 0)
    (code : slide + pc < 2^64) (data : slide + dst < 2^64)
    (kind sym w : Nat) :
    encode (slide + pc) (slide + dst) kind sym w = encode pc dst kind sym w := by
  have oldPC : pc < 2^64 := by omega
  have oldDst : dst < 2^64 := by omega
  have pc4 : (slide + pc) % 4 = pc % 4 := by omega
  have dst4 : (slide + dst) % 4 = dst % 4 := by omega
  have dst16 : (slide + dst) % 16 = dst % 16 := by omega
  have off : (slide + dst) % 4096 = dst % 4096 := by omega
  have p : (slide + pc) / 4096 = slide / 4096 + pc / 4096 := by omega
  have d : (slide + dst) / 4096 = slide / 4096 + dst / 4096 := by omega
  simp only [encode,code,data,oldPC,oldDst,pc4,dst4,dst16,off,p,d,
    Nat.add_assoc, Nat.add_le_add_iff_left,Nat.add_lt_add_iff_left,Nat.add_sub_add_left]

def shift (slide : Nat) (targets : Nat → Option Nat) (i : Nat) :=
  (targets i).map (slide + ·)

variable {slide entry : Nat} {targets : Nat → Option Nat}
    (page : slide % 4096 = 0)
    (fits : ∀ i d, targets i = some d → slide + d < 2^64)

include page fits in
private theorem patch_shift {ws t : List Nat} {r : Nat × Nat}
    (room : slide + entry + 4 * ws.length ≤ 2^64)
    (done : patch entry targets ws r = some t) :
    patch (slide + entry) (shift slide targets) ws r = some t ∧
    t.length = ws.length := by
  simp only [patch,bind,Option.bind_eq_some_iff,pure,Option.some.injEq] at done ⊢
  obtain ⟨u,ok,w,get,d,hit,v,enc,rfl⟩ := done
  have small : index r < ws.length := (List.getElem?_eq_some_iff.mp get).choose
  have cap : slide + (entry + 4 * index r) < 2^64 := by omega
  refine ⟨⟨u,ok,w,get,slide + d,?_,v,?_,rfl⟩,List.length_set⟩
  · rw [shift,hit,Option.map_some]
  · rw [Nat.add_assoc,encode_shift page cap (fits _ _ hit),enc]

include page fits in
private theorem steps {ws t : List Nat} {rows : List (Nat × Nat)}
    (room : slide + entry + 4 * ws.length ≤ 2^64)
    (done : rows.foldlM (patch entry targets) ws = some t) :
    rows.foldlM (patch (slide + entry) (shift slide targets)) ws = some t := by
  induction rows generalizing ws with
  | nil => rw [List.foldlM_nil] at done ⊢; exact done
  | cons r rs ih =>
    rw [List.foldlM_cons] at done ⊢
    obtain ⟨x,h,next⟩ := Option.bind_eq_some_iff.mp done
    obtain ⟨e,len⟩ := patch_shift page fits room h
    exact Option.bind_eq_some_iff.mpr ⟨x,e,ih (by rw [len]; exact room) next⟩

include page fits in
theorem linkAt_shift {ws t : List Nat} {rows : List (Nat × Nat)}
    (room : slide + entry + 4 * ws.length ≤ 2^64)
    (done : linkAt entry targets ws rows = some t) :
    linkAt (slide + entry) (shift slide targets) ws rows = some t := by
  have cap : entry + 4 * ws.length ≤ 2^64 := by omega
  simp only [linkAt,room,cap,bind,Option.bind_eq_some_iff] at done ⊢
  obtain ⟨u,p,v,q,w,k,x,m,e⟩ := done
  exact ⟨u,p,v,q,w,k,x,m,steps page fits room e⟩

private theorem within {i d : Nat} (h : resolve i = some d) : d < 0x118d08000 := by
  unfold resolve at h
  split at h <;> cases h <;> decide

theorem slid {slide : Nat} (page : slide % 16384 = 0)
    (fits : slide + 0x118d08000 ≤ 2^64) :
    linkAt (slide + DeployReloc.entry) (fun i => (resolve i).map (slide + ·)) object records =
      some DeployReloc.body := by
  have aligned : slide % 4096 = 0 := by omega
  have bound : ∀ i d, resolve i = some d → slide + d < 2^64 := by
    intro i d h
    exact Nat.lt_of_lt_of_le (Nat.add_lt_add_left (within h) slide) fits
  have room : slide + DeployReloc.entry + 4 * object.length ≤ 2^64 := by
    rw [extent.2.2.2.2.2.2.2.2.1, Nat.add_assoc]
    exact Nat.le_trans (Nat.add_le_add_left (by decide) slide) fits
  exact linkAt_shift (entry := DeployReloc.entry) (targets := resolve)
    (ws := object) (rows := records) (t := DeployReloc.body) aligned bound room linked

#print axioms encode_shift
#print axioms linkAt_shift
#print axioms slid
end Fastpq.Security.DeployRelink
