import Sumeragi.AvailabilityScalarDecoder
import Sumeragi.AvailabilityAvx2
import Sumeragi.AvailabilityNeon

/-! Both SIMD kernels return the same complete bytes as the portable kernel.
Consequently the same final-row recovery theorem applies at any runtime dispatch. -/
namespace Sumeragi.Availability.Backend

inductive Kind where
  | scalar | neon | avx2

def kernel : Kind → ScalarDecoder.Kernel
  | .scalar => ScalarWrites.combine
  | .neon => fun ix c src dst => ScalarWrites.dispatch ix c src dst (fun group =>
      SimdLane.finishRow group c src false (dst.length / 32 * 16) dst (Neon.vectorByte group c src dst false))
  | .avx2 => fun ix c src dst =>
      ScalarWrites.dispatch ix c src dst (fun group => Avx2.applyRow group c src false dst)

/-- Dispatch guards reject malformed rows equally for all three modeled
backends. On valid inputs their vector prefixes and scalar tails agree. -/
theorem kernel_eq (kind : Kind) : kernel kind = ScalarWrites.combine := by
  funext ix c src dst
  by_cases even : dst.length % 2 = 0
  · by_cases sizes : ∀ i ∈ ix, c i ≠ 0 → (src i).length = dst.length
    · cases kind with
      | scalar => rfl
      | neon => exact Neon.combine_eq_scalar ix c src dst even sizes
      | avx2 => exact Avx2.combine_eq_scalar ix c src dst even sizes
    · have invalid : ((ix.filter fun i => c i != 0).all (fun i => (src i).length == dst.length)) = false := by
        apply Bool.eq_false_iff.mpr
        intro all
        exact sizes (fun i hi nz => beq_iff_eq.mp (List.all_eq_true.mp all i
          (List.mem_filter.mpr ⟨hi, bne_iff_ne.mpr nz⟩)))
      cases kind <;> simp [kernel, ScalarWrites.combine, ScalarWrites.dispatch, invalid, guard, failure]
  · cases kind <;> simp [kernel, ScalarWrites.combine, ScalarWrites.dispatch, even, guard, failure]

/-- Select the native kernel in both reconstruction passes, then apply the
original received-row, signed commitment, padding and payload hash checks. -/
theorem checked_eq (kind : Kind) (p : Primitives) (f : Frame) (h : Header) (g : Shape) (slots : Slots) :
    ScalarDecoder.checkedWith (kernel kind) p f h g slots = ScalarDecoder.checked p f h g slots := by
  rw [kernel_eq]

theorem last_row_recovery (kind : Kind) {p g src f h hist held c originalRows body}
    (layout : ScalarDecoder.Layout g) (acquired : Acquired (ScalarDecoder.primitives p) src f h g hist held)
    (last : Admits (ScalarDecoder.primitives p) src f g c) (fresh : held c.stripe c.index = none)
    (deficit : Frontier.countRows g.width held c.stripe + 1 = g.k)
    (others : ∀ s < g.stripes, s ≠ c.stripe → g.k ≤ Frontier.countRows g.width held s)
    (original : Progress.Original (ScalarDecoder.primitives p) f h g originalRows body)
    (encoded : Codec.Encoded (FieldDecoder.representation layout.cap) originalRows)
    (binding : Progress.RowBinding (ScalarDecoder.primitives p) g originalRows) :
    ScalarDecoder.checkedWith (kernel kind) p f h g held = none ∧
    ScalarDecoder.checkedWith (kernel kind) p f h g (putRow held c.stripe c.index c.bytes) = some body := by
  simp only [checked_eq]
  exact ScalarDecoder.last_row_recovery layout acquired last fresh deficit others original encoded binding

/-- Each receiver uses its own runtime-selected backend in both decoder passes. -/
noncomputable def primitives (kind : Kind) (p : Primitives) : Primitives :=
  {p with decode := ScalarDecoder.decodeWith (kernel kind)}

theorem primitives_eq (kind : Kind) (p : Primitives) :
    primitives kind p = ScalarDecoder.primitives p := by
  simp only [primitives, kernel_eq, ScalarDecoder.primitives, ScalarDecoder.decode]

/-- After a single checked delivery, every sufficiently served receiver eventually
delivers the same bytes, even when their CPU backends and row schedules differ. -/
theorem totality {g p src f h held body} (layout : ScalarDecoder.Layout g)
    (firstKind : Kind) (first : Delivered (primitives firstKind p) src f h g held body)
    (m : Nat) (width : g.width = g.k + m)
    (binding : ∀ s < g.stripes, ∀ i < g.width, ∀ row, RowMatches p f g s i row →
      ∀ bytes, p.rowHash bytes = p.rowHash row → bytes = row)
    {Peer : Type} (online : List Peer) (backend : Peer → Kind) (schedules : Peer → Nat → Progress.Turn)
    (network : ∀ peer ∈ online, Progress.RowService (primitives (backend peer) p) src f g (schedules peer))
    (worker : ∀ peer ∈ online, NativeBroadcast.WorkerService (primitives (backend peer) p) src f h g m (schedules peer)) :
    ∃ cut, ∀ peer ∈ online, ∀ u, cut ≤ u →
      (Progress.run (primitives (backend peer) p) src f h g (schedules peer) u).phase = .delivered body := by
  simp only [primitives_eq] at first network worker ⊢
  exact ScalarDecoder.totality layout first m width binding online schedules network worker

end Sumeragi.Availability.Backend
