package org.hyperledger.iroha.sdk.offline.petal

import java.nio.ByteBuffer
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** Ports of the reference `session` tests plus timeout and simulated-camera robustness checks. */
class PetalScanSessionTest {
    private fun payload(length: Int): ByteArray = PetalTestSupport.payload(length, 3)

    private fun render(encoder: PetalStreamEncoder, frame: Int): PetalRgb =
        PetalRenderer.render(encoder.cells(frame), PetalRenderOptions(512, 2))

    /** The bare square of frame [frame], 512 pixels on a side, for tests that paint over it. */
    private fun square(encoder: PetalStreamEncoder, frame: Int): PetalRgb =
        PetalRenderer.renderSquare(encoder.cells(frame), PetalRenderOptions(512, 2))

    private fun camera(rotationDeg: Double): PetalCaptureConfig = PetalCameraSimulator.fitToFrame(
        PetalCaptureConfig.modern().copy(width = 640, height = 480, rotationDeg = rotationDeg),
        4.0,
    )

    @Test
    fun aSteadyCameraIsTrackedAfterTheFirstFrame() {
        val encoder = PetalStreamEncoder(payload(3000), 2)
        val config = camera(8.0)
        val session = PetalScanSession()
        for (frame in 0 until 6) {
            val outcome = session.push(PetalCameraSimulator.capture(render(encoder, frame), config), frame * 100L)
            assertNull(outcome.error, "frame $frame")
        }
        assertEquals(6L, session.stats().readable)
        assertEquals(5L, session.stats().tracked, "every frame after the first follows the pose")
        // a pause longer than the tracking window forces a full search again
        val late = 5 * 100L + PetalScanSession.TRACK_WINDOW_MILLIS + 1
        session.push(PetalCameraSimulator.capture(render(encoder, 6), config), late)
        assertEquals(5L, session.stats().tracked)
        assertEquals(7L, session.stats().readable)
    }

    @Test
    fun aSessionReceivesAPayloadFromSimulatedCaptures() {
        val data = payload(5000)
        val encoder = PetalStreamEncoder(data, 2)
        val config = camera(20.0)
        val session = PetalScanSession()
        var done: PetalCompleted? = null
        for (frame in 0 until 40) {
            val outcome = session.push(PetalCameraSimulator.capture(render(encoder, frame), config), frame * 100L)
            if (outcome.completed != null) {
                done = outcome.completed
                break
            }
        }
        val completed = assertNotNull(done, "completed")
        assertContentEquals(data, completed.payload)
        assertEquals(2, completed.meta.kind)
        val stats = session.stats()
        assertTrue(stats.readable > 0 && stats.laneD > 0 && stats.fieldLanes > 0, "$stats")
        assertTrue(stats.turnLanes > 0, "$stats")
        // 5,000 bytes need 313 atoms: the field lanes and lane D alone carry them in 15 or 16
        // frames, the turn lanes on top in 9 or 10
        assertTrue(stats.frames <= 11, "$stats")
        assertTrue(session.progress().complete)
    }

    @Test
    fun aTurnLaneIsReadOncePerShownFrame() {
        val encoder = PetalStreamEncoder(payload(32_768), 2)
        val config = camera(12.0)
        val session = PetalScanSession()
        val shown = render(encoder, 5)
        val first = session.push(PetalCameraSimulator.capture(shown, config.copy(seed = 1)), 0)
        assertEquals("D0123", first.lanes)
        assertEquals("0123", first.turned)
        val again = session.push(PetalCameraSimulator.capture(shown, config.copy(seed = 2)), 33)
        assertEquals("D0123" to "", again.lanes to again.turned)
        assertEquals(4L, session.stats().turnLanes)
        // the next shown frame's turn lanes are new
        val next = session.push(PetalCameraSimulator.capture(render(encoder, 6), config.copy(seed = 3)), 83)
        assertEquals("0123", next.turned)
        assertEquals(8L, session.stats().turnTries)
        assertEquals(8L, session.stats().turnLanes)
        // the memory holds the four turn lanes of each of the last six shown frames (bare squares:
        // with no band to read, every capture tries its turn lanes)
        assertEquals(8, session.tried.size)
        for (frame in 7 until 13) session.push(square(encoder, frame).toLuma(), 83L + 33 * (frame - 6))
        assertEquals(PetalScanSession.TURN_MEMORY, session.tried.size)
        assertTrue(session.tried.all { it.header.frame >= 7 })
        session.reset()
        assertTrue(session.tried.isEmpty())
    }

    @Test
    fun triesThatReadNothingBackOff() {
        val encoder = PetalStreamEncoder(payload(32_768), 2)
        // unturned petals: every field lane reads, no turn lane ever does
        fun unturned(frame: Int): PetalRgb {
            val words = encoder.words(frame)
            val cells = PetalFrameCells.fromWords(
                words.laneView(PetalLane.D),
                List(PetalLayout.SECTORS) { words.laneView(PetalLane.field(it)) },
            )
            return PetalRenderer.render(cells, PetalRenderOptions(512, 2))
        }
        val config = camera(12.0)
        val session = PetalScanSession()
        val triedAt = ArrayList<Int>()
        for (frame in 1..30) {
            val before = session.stats().turnTries
            val outcome = session.push(PetalCameraSimulator.capture(unturned(frame), config.copy(seed = frame.toLong())), frame * 83L)
            assertTrue(outcome.lanes.endsWith("0123"), "frame $frame")
            assertEquals("", outcome.turned)
            if (session.stats().turnTries > before) triedAt += frame
        }
        // after the n-th try that reads nothing, the next min(n, 8) captures that would try are
        // passed over
        assertEquals(listOf(1, 3, 6, 10, 15, 21, 28), triedAt)
        // a try that reads a lane ends the back-off
        session.turnWait = 0
        assertEquals("0123", session.push(PetalCameraSimulator.capture(render(encoder, 31), config.copy(seed = 31)), 31 * 83L).turned)
        assertEquals(0, session.turnMisses)
        assertEquals("0123", session.push(PetalCameraSimulator.capture(render(encoder, 32), config.copy(seed = 32)), 32 * 83L).turned)
    }

    /** A phone held upright: landscape frames with the card turned a quarter. */
    private val upright = PetalCameraSimulator.fitToFrame(PetalCaptureConfig.modern().copy(rotationDeg = 92.0), 4.0)

    /** Card [frame] of [encoder] with its bands, 768 wide. */
    private fun card(encoder: PetalStreamEncoder, frame: Int): PetalRgb =
        PetalRenderer.render(encoder.cells(frame), PetalRenderOptions(768, 2))

    /** A session whose work costs what [costs] says, however long it took. */
    private fun costed(costs: (PetalWork) -> Double) = PetalScanSession(PetalScanLimits.DEFAULT) { work, _ -> costs(work) }

    @Test
    fun anUprightCameraReadsBothBandsOncePerShownFrame() {
        val encoder = PetalStreamEncoder(payload(3000), 2)
        // a fast decoder: every capture has time to spare for the turn lanes too
        val session = costed { 0.0 }
        val first = session.push(PetalCameraSimulator.capture(card(encoder, 1), upright), 0)
        assertEquals("P0K0P1K1" to "0123", first.kana to first.turned)
        // a second capture of the same shown frame tries no band and no turn lane again
        val again = session.push(PetalCameraSimulator.capture(card(encoder, 1), upright), 33)
        assertEquals("" to "", again.kana to again.turned)
        val next = session.push(PetalCameraSimulator.capture(card(encoder, 2), upright), 83)
        assertEquals("P0K0P1K1" to "0123", next.kana to next.turned)
        val stats = session.stats()
        assertEquals(4L to 8L, stats.kanaTries to stats.kanaLanes)
        assertEquals(8L to 2L, stats.turnLanes to stats.spareTurns)
    }

    // Pixel 6 held to its Cortex-A55 cores, matching the reference simulator's model.
    private fun slowSession() = costed { work ->
        when (work) {
            PetalWork.Search -> 105.0
            PetalWork.Track -> 14.5
            PetalWork.Merge -> 10.0
            is PetalWork.Bands -> 15.0 * work.count
            PetalWork.Turns -> 75.0
        }
    }

    @Test
    fun aFiveHzCameraCanReuseItsBufferAcrossMissedCardsAndResolutionChanges() {
        val data = payload(3000)
        val encoder = PetalStreamEncoder(data, 2)
        val baseline = slowSession()
        val scanner = slowSession()
        val buffer = ByteBuffer.allocateDirect(960 * 540)
        for (index in 0 until 30) {
            val config = if (index < 3) camera(8.0) else camera(8.0).copy(width = 960, height = 540)
            val image = PetalCameraSimulator.capture(render(encoder, 2 * index), config)
            val now = index * 200L
            val expected = baseline.push(image, now)
            buffer.clear()
            buffer.put(image.data())
            buffer.flip()
            val result = scanner.pushPlane(buffer, image.width, image.height, image.width, 1, now)
            assertEquals(0, buffer.position())
            assertEquals(expected.progress, result.progress)
            assertEquals(baseline.stats(), scanner.stats())
            result.completed?.let {
                assertContentEquals(data, it.payload)
                assertTrue(index >= 3)
                return
            }
        }
        error("No completed payload after ${scanner.stats()}")
    }

    @Test
    fun invalidCameraPlanesLeaveTheSessionUntouched() {
        val session = PetalScanSession(PetalScanLimits(decode = PetalDecodeOptions(maxPixels = 64 * 64)))
        val plane = ByteBuffer.allocate(128 * 128)
        assertFailsWith<IllegalArgumentException> { session.pushPlane(plane, 128, 128, 128, 1, 0) }
        assertFailsWith<IllegalArgumentException> { session.pushPlane(plane, 64, 64, 63, 1, 0) }
        assertFailsWith<IllegalArgumentException> { session.pushPlane(plane, 64, 64, 64, 1, -1) }
        plane.limit(64 * 64 - 1)
        assertFailsWith<IllegalArgumentException> { session.pushPlane(plane, 64, 64, 64, 1, 0) }
        assertEquals(0L, session.stats().frames)
    }

    @Test
    fun aSlowDecoderLeavesTheTurnLanesToTheNextCapture() {
        val encoder = PetalStreamEncoder(payload(3000), 2)
        val session = slowSession()
        val first = session.push(PetalCameraSimulator.capture(card(encoder, 1), upright), 0)
        assertEquals("P0K0P1K1" to "", first.kana to first.turned)
        val again = session.push(PetalCameraSimulator.capture(card(encoder, 1), upright), 33)
        assertEquals("" to "0123", again.kana to again.turned)
        val next = session.push(PetalCameraSimulator.capture(card(encoder, 2), upright), 83)
        assertEquals("P0K0P1K1" to "", next.kana to next.turned)
        assertEquals(0L, session.stats().spareTurns)
    }

    @Test
    fun trackedSlowCapturesUseTwoGapsAndReturnImmediatelyToTheFastBudget() {
        val encoder = PetalStreamEncoder(payload(12_182), 2)
        val session = slowSession()
        fun read(index: Int, now: Long): Boolean {
            val outcome = session.push(PetalCameraSimulator.capture(card(encoder, index), upright), now)
            assertEquals("P0K0P1K1", outcome.kana)
            return outcome.turned == "0123"
        }
        val times = listOf(0L, 200L, 400L, 600L, 633L, 833L, 1033L)
        assertEquals(listOf(false, false, true, true, false, false, true), times.mapIndexed(::read))
        session.reset()
        assertEquals(listOf(false, false, true), listOf(1233L, 1433L, 1633L).mapIndexed(::read))
        assertEquals(4L, session.stats().spareTurns)
    }

    @Test
    fun threeSteadyIntervalsIncreaseTheBudgetWithinTheSameCap() {
        val session = PetalScanSession()
        val baseline = PetalScanSession.CAPTURE_BUDGET_MILLIS
        fun budget(at: Long) = session.observeCapture(at, tracked = true)
        assertEquals(baseline, budget(0))
        assertEquals(baseline, budget(100))
        assertEquals(90.0, budget(200))
        assertEquals(95.0, budget(300))
        assertEquals(93.0, budget(402))
        assertEquals(93.0, budget(502))
        assertEquals(90.0, budget(612))
        assertEquals(baseline, session.observeCapture(712, tracked = false))
        assertEquals(90.0, budget(812))
        assertEquals(95.0, budget(912))
        assertEquals(baseline, budget(912))
        assertEquals(baseline, budget(900))
        assertEquals(baseline, budget(1501))
        assertEquals(baseline, budget(1801))
        assertEquals(180.0, budget(2101))
        assertEquals(180.0, budget(2401))
        session.reset()
        assertEquals(baseline, budget(2501))
        assertEquals(baseline, budget(2601))
        assertEquals(90.0, budget(2701))
    }

    @Test
    fun steadyTenHzCamerasCanAffordTheLongerParityRead() {
        val encoder = PetalStreamEncoder(payload(12_182), 2)
        val cards = (0..4).map { PetalCameraSimulator.capture(card(encoder, it), upright) }
        val session = costed { work ->
            when (work) {
                PetalWork.Search -> 105.0
                PetalWork.Track -> 14.5
                PetalWork.Merge -> 10.0
                is PetalWork.Bands -> 16.5 * work.count
                PetalWork.Turns -> 90.0
            }
        }
        // Repeating the first card measures the turn cost. The longer read fits
        // after three steady intervals and only if the previous capture skipped it.
        val times = listOf(0L, 33L, 133L, 233L, 333L, 433L)
        val reads = times.mapIndexed { i, now -> session.push(cards[maxOf(0, i - 1)], now).turned }
        assertEquals(listOf("", "0123", "", "", "0123", ""), reads)
        assertEquals(1L, session.stats().spareTurns)
    }

    @Test
    fun tenHzCapturesCanSpreadOneTurnReadOverTwoBudgets() {
        val encoder = PetalStreamEncoder(payload(12_182), 2)
        val session = slowSession()
        val reads = (0..6).map { index ->
            val outcome = session.push(PetalCameraSimulator.capture(card(encoder, index), upright), 100L * index)
            assertEquals("P0K0P1K1", outcome.kana)
            outcome.turned
        }
        assertEquals(listOf("", "", "0123", "", "0123", "", "0123"), reads)
        assertEquals(3L, session.stats().spareTurns)
    }

    @Test
    fun anExtraTurnReadMustRespectBothTheOverrunAndTheTwoCaptureLimit() {
        val encoder = PetalStreamEncoder(payload(12_182), 2)
        val captures = (0..2).map { PetalCameraSimulator.capture(card(encoder, it), upright) }
        fun read(spent: Double, turns: Double): String {
            val session = costed { work ->
                when (work) {
                    PetalWork.Search, PetalWork.Track -> spent
                    PetalWork.Turns -> turns
                    else -> 0.0
                }
            }
            // Reading the same card twice establishes a measured turn cost.
            assertEquals("", session.push(captures[0], 0).turned)
            assertEquals("0123", session.push(captures[0], 33).turned)
            assertEquals("", session.push(captures[1], 133).turned)
            return session.push(captures[2], 233).turned
        }
        // At 10 Hz the budget is 90 ms. The two bounds are 135 and 180 ms.
        assertEquals("0123", read(45.0, 90.0))
        assertEquals("", read(40.0, 96.0))
        assertEquals("", read(50.0, 81.0))
    }

    @Test
    fun verifiedCompletionSkipsRemainingAuxiliaryReaders() {
        for (length in listOf(100, 384)) {
            val data = payload(length)
            val encoder = PetalStreamEncoder(data, 2)
            val session = costed { 0.0 }
            val capture = PetalCameraSimulator.capture(card(encoder, 0), upright)
            val outcome = session.push(capture, 0L)
            assertContentEquals(data, assertNotNull(outcome.completed).payload)
            assertEquals(if (length == 100) 0L else 2L, session.stats().kanaTries)
            assertEquals(0L, session.stats().turnTries)
            assertNull(session.push(capture, 200L).completed)
            assertEquals(0L, session.stats().turnTries)
        }
    }

    @Test
    fun theLastTurnTryTellsWhetherACaptureHasTimeToSpare() {
        val encoder = PetalStreamEncoder(payload(3000), 2)
        val session = costed { work ->
            when (work) {
                PetalWork.Search, PetalWork.Track -> 4.0
                is PetalWork.Bands -> 3.0 * work.count
                PetalWork.Merge -> 0.0
                PetalWork.Turns -> 30.0
            }
        }
        // 10 ms of work, and twice that for the turn lanes before any try: they fit
        val first = session.push(PetalCameraSimulator.capture(card(encoder, 1), upright), 0)
        assertEquals("P0K0P1K1" to "0123", first.kana to first.turned)
        // the try took 30 ms, which with the next capture's 10 ms does not fit
        val next = session.push(PetalCameraSimulator.capture(card(encoder, 2), upright), 83)
        assertEquals("P0K0P1K1" to "", next.kana to next.turned)
        val again = session.push(PetalCameraSimulator.capture(card(encoder, 2), upright), 116)
        assertEquals("" to "0123", again.kana to again.turned)
        assertEquals(1L, session.stats().spareTurns)
    }

    @Test
    fun bandTriesThatReadNothingBackOff() {
        val encoder = PetalStreamEncoder(payload(32_768), 2)
        // bare squares: every field lane reads, no band is in view
        val config = camera(12.0)
        val session = PetalScanSession()
        val triedAt = ArrayList<Int>()
        for (frame in 1..30) {
            val before = session.stats().kanaTries
            val outcome = session.push(PetalCameraSimulator.capture(square(encoder, frame), config.copy(seed = frame.toLong())), frame * 83L)
            assertTrue(outcome.lanes.endsWith("0123"), "frame $frame")
            assertEquals("", outcome.kana)
            if (session.stats().kanaTries > before) triedAt += frame
        }
        // after the n-th try that reads nothing, the next min(n, 8) captures that would try are
        // passed over; each try covers both bands
        assertEquals(listOf(1, 3, 6, 10, 15, 21, 28), triedAt)
        assertEquals(2L * triedAt.size, session.stats().kanaTries)
    }

    @Test
    fun idleSessionsForgetPartialStreams() {
        val encoder = PetalStreamEncoder(payload(12_000), 1)
        val session = PetalScanSession(PetalScanLimits(idleTimeoutMillis = 1_000))
        session.push(PetalCameraSimulator.capture(render(encoder, 0), camera(0.0)), 0)
        assertTrue(session.progress().rank > 0)
        // a frame much later with nothing readable resets the session first
        val outcome = session.push(PetalLuma(640, 480), 60_000)
        assertEquals(PetalDecodeError.NO_FINDERS, outcome.error)
        assertEquals(0, outcome.progress.rank)
        assertNull(outcome.progress.meta)
    }

    @Test
    fun locatedCountsCodesThatWereSeenButCouldNotBeRead() {
        val encoder = PetalStreamEncoder(payload(100), 1)
        val data = square(encoder, 1).data()
        // keep only the four blossoms: finders are located, no lane can be read
        val scale = 512.0 / 1024.0
        for (y in 0 until 512) {
            for (x in 0 until 512) {
                val nearFinder = (0 until 4).any { finder ->
                    val dx = x - PetalLayout.finderCenterX(finder) * scale
                    val dy = y - PetalLayout.finderCenterY(finder) * scale
                    Math.sqrt(dx * dx + dy * dy) < 34.0
                }
                if (!nearFinder) for (c in 0 until 3) data[(y * 512 + x) * 3 + c] = 0
            }
        }
        val finders = assertNotNull(PetalRgb.fromRaw(512, 512, data)).toLuma()
        val session = PetalScanSession()
        val outcome = session.push(finders, 0)
        assertEquals(PetalDecodeError.NO_ORIENTATION, outcome.error)
        assertEquals(PetalScanPhase.SYNCHRONIZING, outcome.phase)
        assertEquals(1L, session.stats().located)
        assertEquals(0L, session.stats().readable)
        // a frame with no code at all is not "located"
        session.push(PetalLuma(320, 240), 100)
        assertEquals(1L, session.stats().located)
        assertEquals(2L, session.stats().frames)
    }

    @Test
    fun scanFeedbackFollowsRankAndResetsTimersOnStreamChange() {
        val first = PetalStreamEncoder(payload(4000), 1)
        val next = PetalStreamEncoder(payload(5000), 2)
        val limits = PetalScanLimits(absoluteTimeoutMillis = 2_000)
        val session = PetalScanSession(limits)
        val blank = PetalLuma(320, 240)
        val image = square(first, 1).toLuma()
        assertEquals(PetalScanPhase.SEARCHING, session.push(blank, 0).phase)
        val lock = session.push(image, 10)
        assertEquals(PetalScanPhase.RECEIVING, lock.phase)
        assertEquals(first.meta.sourceAtoms, lock.progress.sourceAtoms)
        assertEquals(PetalScanPhase.RECEIVING, session.push(image, 1_509).phase)
        val stalled = session.push(image, 1_510)
        assertEquals(PetalScanPhase.STALLED, stalled.phase)
        assertTrue(stalled.phase.guidance.contains("angle"))
        assertEquals(PetalScanPhase.RECEIVING, session.push(square(first, 2).toLuma(), 1_550).phase)
        session.push(square(next, 0).toLuma(), 1_600)
        val switched = session.push(square(next, 1).toLuma(), 1_650)
        assertEquals(next.meta, switched.progress.meta)
        assertEquals(PetalScanPhase.RECEIVING, session.push(blank, 3_149).phase)
        assertEquals(PetalScanPhase.STALLED, session.push(blank, 3_150).phase)
        session.reset()
        val small = PetalStreamEncoder(payload(100), 3)
        assertEquals(PetalScanPhase.COMPLETE, session.push(square(small, 0).toLuma(), 3_200).phase)
        assertEquals(PetalScanPhase.COMPLETE, session.push(blank, 4_800).phase)
    }

    @Test
    fun unreadableFramesDoNotDisturbProgress() {
        val session = PetalScanSession()
        val outcome = session.push(PetalLuma(320, 240), 5)
        assertNull(outcome.completed)
        assertTrue(outcome.lanes.isEmpty())
        assertEquals(1L, session.stats().frames)
        assertEquals(0L, session.stats().located)
        assertFailsWith<IllegalArgumentException> { session.push(PetalLuma(320, 240), -1) }
        assertEquals(PetalDecodeError.UNSUPPORTED_IMAGE, session.push(PetalLuma(10, 10), 6).error)
    }

    /** The `one-pass` stream of the golden captures. */
    private fun onePass(): PetalStreamEncoder = PetalStreamEncoder(PetalTestSupport.payload(3000, 2), 2)

    @Test
    fun mergingRecoversFieldLanesThatNoSingleCaptureReads() {
        val encoder = onePass()
        val shown = render(encoder, 5)
        // a soft 480p camera in very dim light: every capture loses its field lanes to sensor
        // noise, which differs from capture to capture
        val config = PetalCameraSimulator.fitToFrame(
            PetalCaptureConfig.modern().copy(
                width = 640, height = 480, fill = 0.85, rotationDeg = 31.0, tiltXDeg = -7.0, blurSigma = 1.4, noise = 50.0,
            ),
            4.0,
        )
        val session = PetalScanSession()
        val merged = StringBuilder()
        var singles = 0
        for ((index, seed) in (1201L..1204L).withIndex()) {
            val image = PetalCameraSimulator.capture(shown, config.copy(seed = seed))
            val single = assertNotNull(PetalDecoder.decode(image).frame, "lane D reads")
            singles += single.fields.count { it != null }
            merged.append(session.push(image, 33L * index).merged)
        }
        assertTrue(singles <= 1, "the captures read $singles field lanes alone")
        assertTrue(merged.length >= 3, "merging recovered $merged")
        val stats = session.stats()
        assertEquals(merged.length.toLong(), stats.mergedLanes)
        assertTrue(stats.merges >= 1)
        // Frame 5's merged field beacon locks the stream before lane D repeats it.
        assertTrue(merged.contains('3'))
        assertEquals(encoder.meta, session.progress().meta)
        assertTrue(session.progress().atomsReceived >= 5L * merged.length - 1)
        val beacon = PetalCameraSimulator.capture(render(encoder, 4), config.copy(seed = 1205))
        session.push(beacon, 200)
        assertEquals(encoder.meta, session.progress().meta)
        assertTrue(session.progress().atomsReceived >= 5L * merged.length - 1)
    }

    /**
     * A clean capture of frame [petals] whose decoded lanes are replaced by lane `D` of frame
     * [rings], as if the rings showed another frame than the petal field.
     */
    private fun ringsOfAnotherFrame(encoder: PetalStreamEncoder, petals: Int, rings: Int, seed: Long): Pair<PetalLuma, PetalDecodedFrame> {
        val config = PetalCameraSimulator.fitToFrame(
            PetalCaptureConfig.modern().copy(width = 640, height = 480, rotationDeg = 25.0, seed = seed),
            4.0,
        )
        val image = PetalCameraSimulator.capture(render(encoder, petals), config)
        val frame = assertNotNull(PetalDecoder.decode(image).frame, "decodes")
        assertTrue(frame.fields.all { it != null })
        val replaced = PetalDecodedFrame(
            frame.pose,
            frame.rotation,
            frame.mirrored,
            PetalLaneResult(encoder.laneData(rings).d(), 0, 0),
            listOf(null, null, null, null),
            frame.inferredCorner,
        )
        return image to replaced
    }

    @Test
    fun aMergeNeverOffersAtomsOfAnotherShownFrame() {
        val encoder = onePass()
        val session = PetalScanSession()
        for (seed in 1L..3L) {
            val (image, frame) = ringsOfAnotherFrame(encoder, 11, 10, seed)
            assertEquals("", session.merge(image, frame), "capture $seed")
        }
        val stats = session.stats()
        assertEquals(2L, stats.merges)
        assertEquals(0L, stats.mergedLanes)
        assertEquals(0L, session.progress().atomsReceived)
        // what was refused: the merged field lanes name frame 11, not frame 10
        val held = session.held.first
        assertEquals(10, held.shown.frame)
        val merged = PetalDecoder.mergeFields(held.evidence, BooleanArray(PetalLayout.SECTORS), PetalWorkspace())
        val truth = encoder.laneData(11)
        for (sector in 0 until PetalLayout.SECTORS) assertContentEquals(truth.field(sector), merged[sector]?.data, "sector $sector")
    }

    @Test
    fun tornCapturesWhoseLanesNameDifferentFramesAreNotHeld() {
        val encoder = onePass()
        val session = PetalScanSession()
        val (image, frame) = ringsOfAnotherFrame(encoder, 11, 10, 1)
        val torn = PetalDecodedFrame(
            frame.pose,
            frame.rotation,
            frame.mirrored,
            frame.d,
            listOf(null, null, PetalLaneResult(encoder.laneData(11).field(2), 0, 0), null),
            frame.inferredCorner,
        )
        assertEquals("", session.merge(image, torn))
        assertTrue(session.held.isEmpty())
    }

    @Test
    fun theSessionHoldsAtMostFourCapturesOfSixShownFrames() {
        val encoder = onePass()
        val session = PetalScanSession()
        // refused merges never finish a shown frame, so its captures stay held
        for (seed in 1L..PetalScanSession.MERGE_CAPTURES + 2L) {
            val (image, frame) = ringsOfAnotherFrame(encoder, 11, 10, seed)
            session.merge(image, frame)
        }
        assertEquals(1, session.held.size)
        assertEquals(PetalScanSession.MERGE_CAPTURES, session.held.first.evidence.size)
        assertEquals(PetalScanSession.MERGE_CAPTURES + 1L, session.stats().merges)
        val (image, _) = ringsOfAnotherFrame(encoder, 11, 10, 1)
        for (rings in 12 until 12 + PetalScanSession.MERGE_WINDOW) {
            val (_, frame) = ringsOfAnotherFrame(encoder, 11, rings, 1)
            session.merge(image, frame)
        }
        assertEquals(PetalScanSession.MERGE_WINDOW, session.held.size)
        assertTrue(session.held.all { it.shown.frame >= 12 })
        session.reset()
        assertTrue(session.held.isEmpty())
    }

    private fun withoutFields(frame: PetalDecodedFrame) =
        PetalDecodedFrame(frame.pose, frame.rotation, frame.mirrored, frame.d, listOf(null, null, null, null), frame.inferredCorner)

    @Test
    fun switchingStreamsWithTheSameShortTagDiscardsOldMergeState() {
        fun encoder(last: Int): PetalStreamEncoder {
            val payload = ByteArray(100)
            payload[3] = last.toByte()
            return PetalStreamEncoder(payload, 2)
        }
        val old = encoder(49)
        val new = encoder(128)
        assertEquals(61, old.meta.tag)
        assertEquals(61, new.meta.tag)
        assertTrue(old.meta != new.meta)
        val oldImage = render(old, 0).toLuma()
        val newImage = render(new, 0).toLuma()
        val oldFull = assertNotNull(PetalDecoder.decode(oldImage).frame)
        val newPartial = withoutFields(assertNotNull(PetalDecoder.decode(newImage).frame))
        for (wasComplete in listOf(false, true)) {
            val session = PetalScanSession()
            val previous = if (wasComplete) oldFull else withoutFields(oldFull)
            session.absorb(previous)
            session.merge(oldImage, previous)
            assertTrue(session.held.isNotEmpty())
            assertEquals("0123", session.turn(oldImage, oldFull))
            session.absorb(newPartial)
            session.absorb(newPartial)
            assertEquals(old.meta, session.progress().meta, "a repeated counter is one sighting")
            session.absorb(withoutFields(assertNotNull(PetalDecoder.decode(render(new, 4).toLuma()).frame)))
            assertEquals(new.meta, session.progress().meta)
            assertTrue(session.held.isEmpty())
            assertTrue(session.tried.isEmpty(), "a new stream forgets the turn lanes tried")
            assertEquals("", session.merge(newImage, newPartial))
            assertEquals(1, session.held.first.evidence.size)
            assertTrue(session.held.first.done.none { it })
            assertEquals("0123", session.merge(newImage, newPartial))
        }
    }

    @Test
    fun theFirstBeaconPreservesEvidenceReceivedBeforeIt() {
        val encoder = onePass()
        val image = render(encoder, 1).toLuma()
        val partial = withoutFields(assertNotNull(PetalDecoder.decode(image).frame))
        val session = PetalScanSession()
        session.absorb(partial)
        session.merge(image, partial)
        assertNull(session.progress().meta)
        assertEquals(1, session.held.first.evidence.size)
        val beacon = withoutFields(assertNotNull(PetalDecoder.decode(render(encoder, 0).toLuma()).frame))
        session.absorb(beacon)
        assertEquals(encoder.meta, session.progress().meta)
        assertEquals(1, session.held.first.evidence.size)
        assertEquals("0123", session.merge(image, partial))
    }

    /** Frame [frame]'s square rendered at 512 pixels with the blossom of canonical corner [corner] painted over. */
    private fun hiddenBlossom(encoder: PetalStreamEncoder, frame: Int, corner: Int): PetalLuma {
        val rgb = square(encoder, frame)
        val n = rgb.width
        val scale = n / 1024.0
        val reach = 75.0 * scale
        val data = rgb.data()
        for (y in 0 until n) {
            for (x in 0 until n) {
                val dx = x + 0.5 - PetalLayout.finderCenterX(corner) * scale
                val dy = y + 0.5 - PetalLayout.finderCenterY(corner) * scale
                if (dx * dx + dy * dy <= reach * reach) for (c in 0 until 3) data[(y * n + x) * 3 + c] = 0
            }
        }
        return assertNotNull(PetalRgb.fromRaw(n, n, data)).toLuma()
    }

    @Test
    fun inferredCornersAreCountedAndResetForgetsThePose() {
        val encoder = PetalStreamEncoder(payload(2000), 1)
        val session = PetalScanSession()
        assertEquals("D0123", session.push(square(encoder, 0).toLuma(), 0).lanes)
        // a thumb arrives over the bottom-right blossom: tracking infers it
        assertEquals("D0123", session.push(hiddenBlossom(encoder, 1, 2), 125).lanes)
        assertEquals(1L, session.stats().tracked)
        assertEquals(1L, session.stats().inferred)
        // a full search infers it as well
        session.reset()
        assertEquals("D0123", session.push(hiddenBlossom(encoder, 2, 2), 250).lanes)
        assertEquals(1L, session.stats().tracked, "reset forgets the pose")
        assertEquals(2L, session.stats().inferred)
        assertEquals(3L, session.stats().readable)
    }

    @Test
    fun legacyCapturesStillDeliverThePayload() {
        val data = payload(3000)
        val encoder = PetalStreamEncoder(data, 1)
        val config = PetalCameraSimulator.fitToFrame(
            PetalCaptureConfig.legacy().copy(width = 960, height = 540, rotationDeg = 200.0, seed = 12),
            4.0,
        )
        val session = PetalScanSession()
        var done: PetalCompleted? = null
        for (frame in 0 until 40) {
            val outcome = session.push(PetalCameraSimulator.capture(render(encoder, frame), config.copy(seed = frame + 1L)), frame * 125L)
            assertTrue(outcome.lanes.all { it in "D0123" })
            if (outcome.completed != null) {
                done = outcome.completed
                break
            }
        }
        assertContentEquals(data, assertNotNull(done, "completed after ${session.stats()}").payload)
    }

    @Test
    fun overExposedCapturesStillReadEveryLane() {
        val data = payload(3000)
        val encoder = PetalStreamEncoder(data, 1)
        // an auto-exposure that blows a mostly black screen out three-fold, seen at an angle
        val config = PetalCameraSimulator.fitToFrame(
            PetalCaptureConfig.modern().copy(
                width = 960, height = 540, rotationDeg = 28.0, tiltXDeg = 12.0, tiltYDeg = -10.0, exposure = 3.0,
            ),
            4.0,
        )
        val session = PetalScanSession()
        var done: PetalCompleted? = null
        var pushed = 0
        for (frame in 0 until 12) {
            val outcome = session.push(PetalCameraSimulator.capture(render(encoder, frame), config.copy(seed = frame + 1L)), frame * 125L)
            pushed += 1
            assertEquals("D0123", outcome.lanes, "frame $frame")
            if (outcome.completed != null) {
                done = outcome.completed
                break
            }
        }
        assertContentEquals(data, assertNotNull(done, "completed after ${session.stats()}").payload)
        // 3,000 bytes are 188 atoms: ten frames of every lane
        assertTrue(pushed <= 10, "$pushed frames with every lane")
        assertEquals(4L * pushed, session.stats().fieldLanes)
    }

    @Test
    fun absoluteTimeoutForgetsStreamsThatNeverFinish() {
        val encoder = PetalStreamEncoder(payload(4000), 1)
        val limits = PetalScanLimits(idleTimeoutMillis = 10_000, absoluteTimeoutMillis = 2_000)
        // Make both sessions read the same supplemental lanes regardless of machine load.
        fun receiver() = PetalScanSession(limits) { _, _ -> 0.0 }
        val session = receiver()
        val first = session.push(render(encoder, 0).toLuma(), 0)
        assertEquals("D0123", first.lanes)
        assertTrue(session.push(render(encoder, 1).toLuma(), 1_500).progress.rank > first.progress.rank)
        // still progressing, but the stream started more than 2 s ago
        val late = session.push(render(encoder, 2).toLuma(), 2_600)
        assertEquals(null, late.error)
        val fresh = receiver().push(render(encoder, 2).toLuma(), 2_600)
        assertEquals(fresh.progress.rank, late.progress.rank)
        assertEquals(encoder.meta, late.progress.meta, "frame 2 immediately reacquires the field beacon")
    }

    @Test
    fun cleanFramesCountLanesAndDeliverExactlyOnce() {
        val data = payload(2000)
        val encoder = PetalStreamEncoder(data, 7)
        val session = PetalScanSession()
        var deliveries = 0
        for (frame in 0 until encoder.systematicFrames + 2) {
            val outcome = session.push(render(encoder, frame).toLuma(), frame * 100L)
            outcome.completed?.let {
                deliveries += 1
                assertContentEquals(data, it.payload)
            }
        }
        assertEquals(1, deliveries)
        val stats = session.stats()
        assertEquals(stats.frames, stats.located)
        assertEquals(stats.frames, stats.laneD)
        assertEquals(4 * stats.frames, stats.fieldLanes)
        assertEquals(0L, stats.merges)
        session.reset()
        assertNull(session.progress().meta)
    }
}
