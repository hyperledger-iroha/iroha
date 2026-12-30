import FastpqDeployBindFetch

/-! Fetch a branch instruction at its caller's slid PC. The same file
and mapped text supply the caller, branch islands and symbol stubs. -/
namespace Fastpq.Security.DeployBind
open DeployMach (fileSize image endVM)
open DeployFile (Text within fetch encode)
open DeployReloc (updateEntry update)
open DeployHash (padEntry pad)
open WideStack (Stack)
set_option maxRecDepth 24000
set_option maxHeartbeats 1200000

variable {disk m : Stack} {slide : Nat}

private theorem siteWord (text : Text disk slide m)
    (page : slide%16384 = 0) (fits : slide+endVM ≤ 2^64)
    {base site w : Nat} {ws : List Nat}
    (source : DeployVerify.contents disk base ws = true)
    (cap : within image.code base (4*ws.length)) (aligned : base%4 = 0)
    (width : ∀ x ∈ ws, x < 2^32) (raw : ws[site]? = some w) :
    fetch m slide (slide+base+4*site) = some w := by
  obtain ⟨hi,rfl⟩ := List.getElem?_eq_some_iff.mp raw
  have eq := text.region (.inl rfl) (p:=base) (b:=encode ws)
    (by rw [DeployFile.width];exact cap) (eq_of_beq source)
  have low : image.text.vm ≤ image.code.vm := by decide
  have top : image.code.vm+image.code.size ≤ image.text.vm+image.text.size := by decide
  have upper : image.text.vm+image.text.size ≤ endVM := by decide
  unfold within at cap
  rw [fetch,DeployStrictExit.selected ⟨rfl,by omega,by omega,by omega,by omega⟩,
    DeployFile.slice eq _ _ (by rw [DeployFile.width];omega),
    DeployFile.extraction ws site hi,DeployFile.decode _ (width _ (List.getElem_mem hi))]

theorem callWord (ok : check fileSize disk = true) (text : Text disk slide m)
    (page : slide%16384 = 0) (fits : slide+endVM ≤ 2^64) {base site w : Nat}
    (known : base = updateEntry ∨ base = padEntry)
    (raw : (if base = updateEntry then update else pad)[site]? = some w) :
    fetch m slide (slide+base+4*site) = some w := by
  simp only [check,DeployHash.check,DeployVerify.check,Bool.and_eq_true] at ok
  obtain ⟨⟨⟨⟨⟨⟨_,u⟩,_⟩,p⟩,_⟩,_⟩,_⟩ := ok
  rcases known with rfl | rfl
  · rw [DeployStrictExit.selected rfl] at raw
    exact siteWord text page fits u (by rw [DeployReloc.sizes.2];decide) (by decide)
      DeployReloc.widths.2 raw
  · rw [show (if padEntry = updateEntry then update else pad) = pad by rfl] at raw
    obtain ⟨_,_,_,cap,_,_,width,_⟩ := DeployHash.lengths
    exact siteWord text page fits p cap (by decide) width raw

#print axioms callWord
end Fastpq.Security.DeployBind
