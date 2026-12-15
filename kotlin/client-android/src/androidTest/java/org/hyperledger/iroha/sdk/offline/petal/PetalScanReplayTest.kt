// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline.petal

import android.os.Debug
import android.os.SystemClock
import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import java.nio.ByteBuffer
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Measure the Android decoder against changing cards without camera or display variability.
 * Capture timestamps select real playback counters. This replay measures each synchronous
 * push on the device, without sleeping or timing card rendering. The PetalReplay log
 * reports microseconds for the first push and subsequent pushes, plus separate counts for
 * the glyph and polarity of each band. It does not measure optics.
 */
@RunWith(AndroidJUnit4::class)
class PetalScanReplayTest {
    @Test
    fun legacy720pAtTenFps() = replay(1280, 720, 640, 10)

    @Test
    fun compact480pAtFiveFps() = replay(640, 480, 376, 5)

    private fun replay(width: Int, height: Int, cardWidth: Int, fps: Int) {
        val payload = ByteArray(8192) { (it * 0x9E3779B1L ushr 11).toByte() }
        val encoder = PetalStreamEncoder(payload, 2)
        val options = PetalRenderOptions(cardWidth, 2)
        val session = PetalScanSession()
        val stride = width + 32
        val plane = ByteBuffer.allocateDirect(stride * height)
        val row = ByteArray(PetalRenderer.cardHeightPx(cardWidth))
        val start = ((height - cardWidth) / 2) * stride + (width - row.size) / 2
        val cpu = LongArray(64)
        val elapsed = LongArray(cpu.size)
        val reads = ArrayList<String>(cpu.size)

        fun render(timestamp: Long): Int {
            val index = encoder.playback.frameAt(timestamp / 1000.0)
            val counter = encoder.playback.counterAt(index)
            val cells = encoder.cells(counter)
            val card = PetalRenderer.render(cells, options).toLuma().data()
            // Upright card seen by a landscape sensor. Keep the padded Y plane across frames.
            for (y in 0 until cardWidth) {
                for (x in row.indices) row[row.lastIndex - x] = card[x * cardWidth + y]
                plane.position(start + y * stride)
                plane.put(row)
            }
            plane.rewind()
            return counter
        }

        var rank = 0
        for (capture in cpu.indices) {
            val timestamp = 1000L * capture / fps
            render(timestamp)

            val cpuStart = Debug.threadCpuTimeNanos()
            val startNanos = SystemClock.elapsedRealtimeNanos()
            val outcome = session.pushPlane(plane, width, height, stride, 1, timestamp)
            elapsed[capture] = SystemClock.elapsedRealtimeNanos() - startNanos
            val cpuEnd = Debug.threadCpuTimeNanos()
            cpu[capture] = if (cpuStart < 0 || cpuEnd < 0) -1L else cpuEnd - cpuStart

            val progress = outcome.progress
            assertEquals(0, plane.position())
            assertEquals(0L, progress.integrityFailures)
            assertTrue(progress.rank >= rank)
            rank = progress.rank
            reads.add(outcome.kana)
            val completed = outcome.completed ?: continue
            assertEquals(encoder.meta, completed.meta)
            assertArrayEquals(payload, completed.payload)
            assertEquals(progress.sourceAtoms, rank)
            val stats = session.stats()
            assertTrue(stats.tracked > 0)
            val counts = PetalKanaLane.ALL.associateWith { lane -> reads.count { lane.name in it } }
            Log.i(
                "PetalReplay",
                "${width}x$height fps=$fps CPU us ${timings(cpu, capture)} " +
                    "elapsed us ${timings(elapsed, capture)} $counts $stats",
            )
            // The session can finish from the square alone. Both bands are fully visible in
            // these clean renders, so require one glyph lane per attempted band, even when
            // the last capture finishes the transfer before it gets to the bands.
            assertTrue(stats.kanaTries > 0)
            for (lane in listOf(PetalKanaLane.K0, PetalKanaLane.K1)) {
                assertEquals(lane.name, stats.kanaTries, 2L * counts.getValue(lane))
            }

            // The session only exposes lane names. Repeat the same planes after timing,
            // following the pose, to verify each reported lane's exact frame and bytes.
            var previous: PetalDecodedFrame? = null
            for ((i, names) in reads.withIndex()) {
                val counter = render(1000L * i / fps)
                val image = PetalLuma.fromPlane(plane, width, height, stride)
                val frame = previous?.let { PetalDecoder.track(image, it) }
                    ?: checkNotNull(PetalDecoder.decode(image).frame)
                previous = frame
                if (names.isEmpty()) continue
                val header = PetalLaneHeader(encoder.meta.tag, counter)
                assertEquals(header, frame.beacon()?.header)
                val results = PetalKana.readKana(image, frame, header)
                val expected = encoder.laneData(counter)
                for (lane in PetalKanaLane.ALL) {
                    if (lane.name !in names) continue
                    val result = checkNotNull(results[lane.ordinal]) { "Missing $lane in frame $counter" }
                    assertEquals(lane.name, header, result.header)
                    assertArrayEquals("$lane in frame $counter", expected.kana(lane), result.result.data)
                }
            }
            return
        }
        throw AssertionError("No verified payload at ${width}x$height fps=$fps, rank=$rank, ${session.stats()}")
    }

    /** First push separately, then nearest-rank percentiles over all remaining pushes. */
    private fun timings(nanos: LongArray, last: Int): String {
        if ((0..last).any { nanos[it] < 0 }) return "unavailable"
        val steady = nanos.copyOfRange(1, last + 1).apply { sort() }
        return "first=${nanos[0] / 1000} p50=${steady[(last - 1) / 2] / 1000} " +
            "p95=${steady[(95 * last - 1) / 100] / 1000}"
    }
}
