package org.hyperledger.iroha.sdk.offline.petal

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.hyperledger.iroha.sdk.offline.petal.PetalTestSupport.array
import org.hyperledger.iroha.sdk.offline.petal.PetalTestSupport.hexBytes
import org.hyperledger.iroha.sdk.offline.petal.PetalTestSupport.number
import org.hyperledger.iroha.sdk.offline.petal.PetalTestSupport.text

/**
 * Decodes the golden camera captures in `fixtures/petal/petal_captures_v6.json`.
 *
 * Every conforming decoder must read the lanes named in `must_decode`, the turn
 * lanes named in `must_turn` and the kana lanes named in `must_kana`, must never
 * report wrong data for any lane,
 * must report the recorded inferred corner, must follow each tracking pair from
 * its first frame into its second, must recover the `must_merge` field lanes of
 * every merge set from the merge of its captures, must never let a session offer
 * a lane of a mixed set, and must reject the negatives. This port mirrors the
 * reference arithmetic, so it must also read exactly the lanes, turn lanes and
 * kana lanes the reference read (`reference_decoded`, `reference_turned`,
 * `reference_kana`, `reference_tracked`, `reference_merged`). Two captures (`hidden-corner-540p`,
 * `cut-corner-720p`) only decode through an inferred corner, `shadow-band-540p`
 * needs the local read for one field lane and `barrel-480p` the lens distortion
 * search, so they prove that all three are implemented faithfully; the sharp,
 * mirrored, covered and cut-off captures and both tracking pairs read every turn
 * lane. The veiled capture recovers a single turn lane. The four upright
 * captures see both katakana bands: the sharp, older and soft 720p cameras read
 * all four kana lanes and the 480p one three.
 */
class PetalCaptureFixtureTest {
    private val doc: JsonObject = PetalTestSupport.loadFixture("petal_captures_v6.json")

    private fun lumaOf(entry: JsonObject, key: String = "luma_zlib_base64", sizes: JsonObject = entry): PetalLuma {
        val data = PetalTestSupport.inflateBase64(entry.text(key))
        return assertNotNull(PetalLuma.fromRaw(sizes.number("width").toInt(), sizes.number("height").toInt(), data))
    }

    /** The recorded `inferred_corner`: a canonical index, or `null`. */
    private fun inferredCornerOf(entry: JsonObject): Int? =
        entry.getValue("inferred_corner").jsonPrimitive.intOrNull

    /** The recorded data of every lane: lane `D`, then the four field lanes. */
    private fun truth(entry: JsonObject): Map<PetalLane, ByteArray> {
        val fields = entry.array("field_data")
        assertEquals(PetalLayout.SECTORS, fields.size)
        val lanes = linkedMapOf(PetalLane.D to entry.hexBytes("d_data"))
        for (lane in PetalLane.FIELDS) lanes[lane] = PetalTestSupport.hex(fields[lane.sector].jsonPrimitive.content)
        return lanes
    }

    /** Checks every decoded lane against the recorded data and returns the lane letters. */
    private fun readLanes(name: String, frame: PetalDecodedFrame, truth: Map<PetalLane, ByteArray>): String {
        for ((lane, expected) in truth) {
            frame.lane(lane)?.let { assertContentEquals(expected, it.data, "$name: lane ${lane.letter} data") }
        }
        return frame.lanes
    }

    /**
     * Reads the turn lanes of a decoded capture (no sector skipped), checks them against the
     * recorded data and the requirements, and returns their sector digits; their atoms go to
     * [assembler] when given.
     */
    private fun readTurnLanes(
        name: String,
        image: PetalLuma,
        frame: PetalDecodedFrame,
        entry: JsonObject,
        assembler: PetalStreamAssembler?,
    ): String {
        val expected = entry.array("turn_data").map { PetalTestSupport.hex(it.jsonPrimitive.content) }
        assertEquals(PetalLayout.SECTORS, expected.size)
        val letters = StringBuilder()
        val packets = ArrayList<PetalAtomPacket>()
        for ((sector, result) in PetalTurns.readTurns(image, frame).withIndex()) {
            if (result == null) continue
            assertContentEquals(expected[sector], result.data, "$name: turn lane $sector data")
            val field = assertNotNull(frame.field(sector), "$name: a turn lane rides on its field lane").data
            val header = PetalLaneHeader(field[0].toInt() and 0xFF, ((field[1].toInt() and 0xFF) shl 8) or (field[2].toInt() and 0xFF))
            packets += assertNotNull(PetalTurns.turnPacket(header, sector, result.data), "$name: turn check $sector")
            letters.append(PetalLane.field(sector).letter)
        }
        if (assembler != null) for (packet in packets) assembler.pushAtoms(packet)
        val must = entry.text("must_turn")
        assertTrue(must.all { it in letters }, "$name: turned $letters, must turn $must")
        assertEquals(entry.text("reference_turned"), letters.toString(), "$name: turn lanes read by the reference")
        return letters.toString()
    }

    /** The header a decoded capture's lanes name: its first atom packet's, or its beacon's. */
    private fun headerOf(frame: PetalDecodedFrame): PetalLaneHeader =
        frame.atomPackets().firstOrNull()?.header ?: assertNotNull(frame.beacon(), "a decoded capture names its frame").header

    /**
     * Reads the kana lanes of a decoded capture under the header its lanes name (no band skipped),
     * checks them against the recorded data and the requirements, and returns their names; their
     * atoms go to [assembler] when given.
     */
    private fun readKanaLanes(
        name: String,
        image: PetalLuma,
        frame: PetalDecodedFrame,
        entry: JsonObject,
        assembler: PetalStreamAssembler?,
    ): String {
        val expected = entry.array("kana_data").map { PetalTestSupport.hex(it.jsonPrimitive.content) }
        assertEquals(PetalKanaLane.ALL.size, expected.size)
        val names = StringBuilder()
        val packets = ArrayList<PetalAtomPacket>()
        for ((index, result) in PetalKana.readKana(image, frame, headerOf(frame)).withIndex()) {
            if (result == null) continue
            val lane = PetalKanaLane.ALL[index]
            assertContentEquals(expected[index], result.result.data, "$name: kana lane ${lane.name} data")
            packets += assertNotNull(PetalKana.kanaPacket(result.header, lane, result.result.data), "$name: kana check ${lane.name}")
            names.append(lane.name)
        }
        if (assembler != null) for (packet in packets) assembler.pushAtoms(packet)
        val must = entry["must_kana"]?.jsonPrimitive?.content ?: ""
        for (required in must.chunked(2)) {
            assertTrue(names.chunked(2).contains(required), "$name: kana $names, must read $must")
        }
        assertEquals(entry.text("reference_kana"), names.toString(), "$name: kana lanes read by the reference")
        return names.toString()
    }

    @Test
    fun turnWindowsAreReusedAfterBlurEarlyStopAndSpillRecovery() {
        val reader = PetalTurnReader()
        val results = arrayOfNulls<PetalLaneResult>(PetalLayout.SECTORS)
        val captures = doc.array("captures").associate { it.jsonObject.text("name") to it.jsonObject }
        fun read(name: String, requested: String = "0123") {
            val entry = captures.getValue(name)
            val image = lumaOf(entry)
            val frame = assertNotNull(PetalDecoder.decode(image).frame)
            val skip = BooleanArray(results.size) { it.digitToChar() !in requested }
            reader.read(image, frame, skip, results)
            val expected = entry.text("reference_turned").filter { it in requested }
            val data = entry.array("turn_data")
            for ((sector, result) in results.withIndex()) {
                if (sector.digitToChar() in expected) {
                    val bytes = PetalTestSupport.hex(data[sector].jsonPrimitive.content)
                    assertContentEquals(bytes, assertNotNull(result, "$name T$sector").data)
                } else {
                    assertNull(result, "$name T$sector")
                }
            }
        }

        // The blur fit samples future sectors even if no turns can be resolved.
        read("soft-480p-blur1.9")
        assertTrue(reader.cachedWindows in 1 until PetalTurns.TURN_CARRIERS * PetalLayout.SECTORS)
        read("upright-legacy-720p", "0")
        read("upright-soft-720p")
        val retained = reader.cachedWindows
        assertTrue(retained < PetalTurns.TURN_CARRIERS * PetalLayout.SECTORS)
        read("soft-480p-blur1.9")
        read("upright-legacy-720p", "0")
        read("upright-soft-720p")
        assertEquals(retained, reader.cachedWindows)
    }

    @Test
    fun goldenCapturesDecodeAsRecorded() {
        val assembler = PetalStreamAssembler()
        val report = StringBuilder(
            "Petal golden captures (Kotlin/JVM decode times of decodes 1, 2, 3 and the best of 6; turn and kana reads 1 and the best of 6):\n",
        )
        assertEquals(16, doc.array("captures").size)
        for (element in doc.array("captures")) {
            val capture = element.jsonObject
            val name = capture.text("name")
            val image = lumaOf(capture)
            val started = System.nanoTime()
            val result = PetalDecoder.decode(image)
            val first = (System.nanoTime() - started) / 1e6
            val decoded = assertNotNull(result.frame, "$name: ${result.error}")
            assertEquals(capture.getValue("mirrored").jsonPrimitive.boolean, decoded.mirrored, "$name: mirror flag")
            val read = readLanes(name, decoded, truth(capture))
            val must = capture.text("must_decode")
            assertTrue(must.all { it in read }, "$name: read $read, must read $must")
            assertEquals(capture.text("reference_decoded"), read, "$name: lanes read by the reference")
            assertEquals(inferredCornerOf(capture), decoded.inferredCorner, "$name: inferred corner")
            decoded.feed(assembler)
            val turnStarted = System.nanoTime()
            val turned = readTurnLanes(name, image, decoded, capture, assembler)
            val firstTurn = (System.nanoTime() - turnStarted) / 1e6
            val kanaStarted = System.nanoTime()
            val kana = readKanaLanes(name, image, decoded, capture, assembler)
            val firstKana = (System.nanoTime() - kanaStarted) / 1e6
            // timing: the JIT warms up over the first decodes
            val timings = DoubleArray(6)
            timings[0] = first
            for (run in 1 until timings.size) {
                val again = System.nanoTime()
                val repeated = PetalDecoder.decode(image)
                timings[run] = (System.nanoTime() - again) / 1e6
                assertEquals(decoded.lanes, assertNotNull(repeated.frame).lanes, "$name: decoding is deterministic")
            }
            val reader = PetalTurnReader()
            val results = arrayOfNulls<PetalLaneResult>(PetalLayout.SECTORS)
            var turnBest = Double.MAX_VALUE
            repeat(6) {
                val again = System.nanoTime()
                reader.read(image, decoded, BooleanArray(PetalLayout.SECTORS), results)
                turnBest = minOf(turnBest, (System.nanoTime() - again) / 1e6)
                assertEquals(turned, results.withIndex().filter { it.value != null }.joinToString("") { "${it.index}" }, "$name: deterministic")
            }
            val kanaReader = PetalKanaReader()
            val kanaResults = arrayOfNulls<PetalKanaResult>(PetalKanaLane.ALL.size)
            var kanaBest = Double.MAX_VALUE
            repeat(6) {
                val again = System.nanoTime()
                kanaReader.read(image, decoded, headerOf(decoded), BooleanArray(PetalLayout.KANA_BANDS), kanaResults)
                kanaBest = minOf(kanaBest, (System.nanoTime() - again) / 1e6)
                val names = kanaResults.withIndex().filter { it.value != null }.joinToString("") { PetalKanaLane.ALL[it.index].name }
                assertEquals(kana, names, "$name: kana reading is deterministic")
            }
            report.append(
                String.format(
                    "  %-22s %4dx%-4d lanes %-5s (reference %-5s, required %-5s) turned %-4s kana %-8s  " +
                        "#1 %6.1f ms  #2 %6.1f ms  #3 %6.1f ms  best %6.1f ms  turns #1 %6.1f ms  best %6.1f ms  " +
                        "kana #1 %6.1f ms  best %6.1f ms%n",
                    name, image.width, image.height, decoded.lanes, capture.text("reference_decoded"), must, turned, kana,
                    timings[0], timings[1], timings[2], timings.minOrNull()!!, firstTurn, turnBest, firstKana, kanaBest,
                ),
            )
        }
        println(report)
        // captures of different frames of the same stream accumulate in one assembler
        assertTrue(assembler.progress().atomsReceived > 100)
    }

    @Test
    fun goldenTracksFollowThePoseIntoTheNextFrame() {
        val tracks = doc.array("tracks")
        assertEquals(2, tracks.size)
        val report = StringBuilder("Petal golden tracks (Kotlin/JVM, second frame: best of 6 full decodes vs best of 6 tracks):\n")
        for (element in tracks) {
            val pair = element.jsonObject
            val name = pair.text("name")
            val from = lumaOf(pair, "from_luma_zlib_base64")
            val to = lumaOf(pair, "to_luma_zlib_base64")
            val first = PetalDecoder.decode(from)
            val previous = assertNotNull(first.frame, "$name: first frame: ${first.error}")
            val followed = assertNotNull(PetalDecoder.track(to, previous), "$name: tracking lost the code")
            val read = readLanes(name, followed, truth(pair))
            val must = pair.text("must_track")
            assertTrue(must.all { it in read }, "$name: tracked $read, must track $must")
            assertEquals(pair.text("reference_tracked"), read, "$name: lanes the reference tracked")
            assertEquals(inferredCornerOf(pair), followed.inferredCorner, "$name: inferred corner")
            assertEquals(previous.rotation, followed.rotation, "$name: tracking keeps the orientation")
            assertEquals(previous.mirrored, followed.mirrored, "$name: tracking keeps the mirror flag")
            val turned = readTurnLanes(name, to, followed, pair, null)
            readKanaLanes(name, to, followed, pair, null)
            // timing: tracking skips the finder search
            var decodeBest = Double.MAX_VALUE
            var trackBest = Double.MAX_VALUE
            repeat(6) {
                var started = System.nanoTime()
                PetalDecoder.decode(to)
                decodeBest = minOf(decodeBest, (System.nanoTime() - started) / 1e6)
                started = System.nanoTime()
                assertEquals(followed.lanes, assertNotNull(PetalDecoder.track(to, previous)).lanes, "$name: deterministic")
                trackBest = minOf(trackBest, (System.nanoTime() - started) / 1e6)
            }
            report.append(
                String.format(
                    "  %-22s lanes %-5s (reference %-5s) turned %-4s inferred %-4s  decode %6.1f ms  track %6.1f ms%n",
                    name, followed.lanes, pair.text("reference_tracked"), turned, followed.inferredCorner, decodeBest, trackBest,
                ),
            )
        }
        println(report)
    }

    /**
     * Decodes every capture of a merge set as recorded and pushes it through a fresh session (30 fps);
     * returns the merge of their field evidence, the lanes the session merged and its counters.
     */
    private fun mergeSet(set: JsonObject): Triple<Array<PetalLaneResult?>, String, PetalScanStats> {
        val name = set.text("name")
        val truth = truth(set)
        val evidence = ArrayList<PetalDecoder.FieldEvidence>()
        val session = PetalScanSession()
        val merged = StringBuilder()
        for ((index, element) in set.array("captures").withIndex()) {
            val capture = element.jsonObject
            val image = lumaOf(capture, sizes = set)
            val decoded = assertNotNull(PetalDecoder.decode(image).frame, "$name capture $index")
            val read = readLanes("$name capture $index", decoded, truth)
            val must = capture.text("must_decode")
            assertTrue(must.all { it in read }, "$name capture $index: read $read, must read $must")
            assertEquals(capture.text("reference_decoded"), read, "$name capture $index: lanes read alone")
            evidence += assertNotNull(
                PetalDecoder.fieldEvidence(image, decoded, PetalDecodeOptions.DEFAULT, null),
                "$name capture $index: field evidence",
            )
            merged.append(session.push(image, index * 33L).merged)
        }
        val results = PetalDecoder.mergeFields(evidence, BooleanArray(PetalLayout.SECTORS), PetalWorkspace())
        return Triple(results, merged.toString(), session.stats())
    }

    /** Checks merged field lanes against the recorded data and returns their sector digits. */
    private fun mergedLetters(name: String, results: Array<PetalLaneResult?>, set: JsonObject): String {
        val truth = truth(set)
        val letters = StringBuilder()
        for (lane in PetalLane.FIELDS) {
            val result = results[lane.sector] ?: continue
            assertContentEquals(truth.getValue(lane), result.data, "$name: merged lane ${lane.letter} data")
            letters.append(lane.letter)
        }
        return letters.toString()
    }

    private fun mergedCounts(results: Array<PetalLaneResult?>): String =
        PetalLane.FIELDS.joinToString(" ") { lane ->
            "${lane.letter}:" + (results[lane.sector]?.let { "${it.corrected}/${it.erasures}" } ?: "-")
        }

    @Test
    fun goldenMergeSetsRecoverLanesNoCaptureReadsAlone() {
        val merges = doc.array("merges")
        assertEquals(1, merges.size)
        for (element in merges) {
            val set = element.jsonObject
            val name = set.text("name")
            val (results, sessionMerged, stats) = mergeSet(set)
            assertEquals(set.text("reference_merged"), mergedLetters(name, results, set), "$name: merged lanes")
            for (letter in set.text("must_merge")) {
                assertTrue(letter in sessionMerged, "$name: the session did not recover lane $letter (merged $sessionMerged)")
            }
            assertTrue(stats.merges > 0, "$name: no merge")
            // Rust recovers 013 after two captures and 2 after three. No further
            // attempt is needed when the fourth capture arrives.
            assertEquals(referenceMerges.getValue(name), mergedCounts(results), "$name: corrected/erasures of the merge")
            assertEquals(referenceSessionMerges.getValue(name), sessionMerged, "$name: lanes the session merged")
            assertEquals(2L, stats.merges, name)
            assertEquals(sessionMerged.length.toLong(), stats.mergedLanes, name)
            // merged lanes are not single-capture reads: no turn lane rides on them
            assertEquals(0L, stats.turnLanes, name)
        }
    }

    @Test
    fun goldenMixedSetsNeverOfferTheOtherFramesLanes() {
        val mixed = doc.array("mixed_merges")
        assertEquals(1, mixed.size)
        for (element in mixed) {
            val set = element.jsonObject
            val name = set.text("name")
            val (results, sessionMerged, stats) = mergeSet(set)
            // the merge itself reads the petal field, which shows another frame than the rings
            val ringsFrame = set.hexBytes("d_data").copyOfRange(1, 3)
            for (result in results.filterNotNull()) {
                assertTrue(!result.data.copyOfRange(1, 3).contentEquals(ringsFrame), "$name: a merged lane names the rings' frame")
            }
            assertEquals(set.number("petals_frame"), set.number("frame") + 1, name)
            assertEquals(set.text("reference_merged"), mergedLetters(name, results, set), "$name: merged lanes")
            assertEquals(referenceMerges.getValue(name), mergedCounts(results), "$name: corrected/erasures of the merge")
            assertTrue(stats.merges > 0, "$name: no merge was tried")
            assertEquals("", sessionMerged, "$name: the session offered another frame's lanes")
            assertEquals(0L, stats.mergedLanes, name)
        }
    }

    /**
     * What the Rust reference read from a capture: the `decode` pose (homography and distortion
     * bits), the orientation, corrected/erasures per lane and per turn lane (`read_turns` with no
     * sector skipped), the blur its turn reader fitted (an index into [PetalTurns.TURN_BLURS]),
     * corrected/erasures per kana lane (`read_kana` with no band skipped) and per band what
     * `observe_band` saw: the blur it chose (an index into [PetalKana.KANA_BLURS]), the pilots it
     * found and the data tiles it read, or `-`.
     */
    private class ReferenceReading(
        val homographyBits: List<String>,
        val distortionBits: String,
        val rotation: Int,
        val mirrored: Boolean,
        val lanes: String,
        val turnLanes: String,
        val fittedBlur: Int,
        val kanaLanes: String,
        val kanaBands: String,
    )

    /**
     * Intermediates dumped from the Rust reference (`iroha_petal::decode::decode`, `track` and
     * `turns::read_turns` on these captures, macOS/arm64). The spec does not require
     * bit-identical intermediates across platforms; this port follows the reference's IEEE double
     * order of operations with deterministic `StrictMath`, and pinning the values guards it
     * against arithmetic drift. (The turn reader's tables use `exp`, whose last bit can differ
     * between libraries: one of the 36 template probes differs by one ulp, and no decision does.)
     */
    private val referenceReadings = mapOf(
        "clean-512" to ReferenceReading(
            listOf(
                "3fe00005259388e5", "3ef24cb73c10f14b", "bf54964e2393876f",
                "bb7950cc89835c48", "3fe0005a2d889eac", "40641ee29f012451",
                "baef15e3688984d0", "3e724cb73c11014a", "3ff0000000000000",
            ),
            "0000000000000000", 0, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:0/0 1:0/0 2:0/0 3:0/0", 0,
            "P0:0/0 K0:0/0 P1:0/0 K1:0/0", "0:0/8/298 1:0/8/298",
        ),
        "modern-720p-rotated" to ReferenceReading(
            listOf(
                "3fd9e02655bf6573", "bfd06566557dc13b", "4082f5090db9fbfc",
                "3fd31e6b2bebac4a", "3fd90bc23a84a170", "401f9fb765105a06",
                "3f053420721d9187", "3f09529c95202550", "3ff0000000000000",
            ),
            "0000000000000000", 0, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:0/0 1:0/0 2:0/0 3:0/0", 2,
            "P0:13/13 K0:- P1:3/0 K1:7/0", "0:1/6/234 1:2/7/286",
        ),
        "legacy-540p-tilted" to ReferenceReading(
            listOf(
                "bfd552fc29ffb223", "3fca4468e45c17b0", "408340e240daf5b7",
                "bfbd1e9be0887c93", "bfd5ee9f220f2f5b", "40806d2ae30b9ccd",
                "3f1815b280a65df0", "3f1c8ddcb2ea0042", "3ff0000000000000",
            ),
            "0000000000000000", 2, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:- 1:- 2:- 3:-", 3,
            "P0:- K0:- P1:8/0 K1:-", "0:3/5/188 1:3/6/255",
        ),
        "soft-480p-blur1.9" to ReferenceReading(
            listOf(
                "bfc215044d3c15a0", "bfd473c2b716d0e7", "408062b44ce597c1",
                "3fd121bbe8b8bd9e", "bfc1449a730742a1", "40628e3cad3c4895",
                "bf1c314289982493", "bf1635527c3cb678", "3ff0000000000000",
            ),
            "3f8eb851eb851eb8", 1, false, "D:0/0 0:2/0 1:8/0 2:11/0 3:10/0", "0:- 1:- 2:- 3:-", 5,
            "P0:12/8 K0:- P1:15/13 K1:-", "0:4/5/285 1:4/4/242",
        ),
        "small-480p" to ReferenceReading(
            listOf(
                "3fb74aed2da319b8", "3fd5b98fd680cef7", "4058e722a6f8981b",
                "bfd5b9fb399e9d08", "3fb745a9e1469d31", "4076f419bddc139e",
                "3e7ecbbb1f80190e", "be893fd25d74bf8f", "3ff0000000000000",
            ),
            "0000000000000000", 3, false, "D:0/0 0:1/0 1:0/0 2:0/0 3:0/0", "0:- 1:- 2:- 3:-", 4,
            "P0:2/0 K0:7/7 P1:0/0 K1:9/7", "0:4/6/294 1:4/6/294",
        ),
        "selfie-mirrored-540p" to ReferenceReading(
            listOf(
                "bfd8d099aeccb78a", "3fb60e525c121639", "40838bb4f09b2f3a",
                "3fba9a8f89de2f77", "3fd82007785bd8b4", "4032ceb075934198",
                "3e6c80cbf20b78df", "bf031cee168e39fc", "3ff0000000000000",
            ),
            "0000000000000000", 1, true, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:0/0 1:0/0 2:0/0 3:0/0", 2,
            "P0:- K0:- P1:- K1:-", "0:2/5/145 1:2/4/110",
        ),
        "overexposed-540p" to ReferenceReading(
            listOf(
                "3fd64b402383df5d", "bfc420c478b713cd", "4079b04d85e00c94",
                "3fc7ba07bd7e3988", "3fd5d6f76bf82ae6", "4015385f25bc3b09",
                "3f01fb2eb3ddf703", "3f06439e40742f88", "3ff0000000000000",
            ),
            "0000000000000000", 0, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:23/9 1:23/9 2:10/0 3:14/0", 3,
            "P0:- K0:- P1:12/8 K1:28/23", "0:2/5/207 1:2/6/250",
        ),
        "veiled-720p" to ReferenceReading(
            listOf(
                "bfc03635ecb20745", "3fe3387767d01f94", "407ed855ea988194",
                "bfdf4bfd0be64507", "bfc0ac05061c9428", "40861c34dd026cc5",
                "3f18f916b4a7b13f", "3f1d6e12910a4cdc", "3ff0000000000000",
            ),
            "0000000000000000", 3, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:- 1:- 2:20/4 3:-", 3,
            "P0:6/0 K0:16/0 P1:0/0 K1:10/0", "0:2/6/283 1:2/8/298",
        ),
        "shadow-band-540p" to ReferenceReading(
            listOf(
                "3fdc6a26037d2696", "bfafc521f7a13eb1", "4071c7e38786782f",
                "3fafee22fdd5c0f6", "3fdc6b07e1e64cda", "4025a58f3a79ac97",
                "be78066918199379", "3e9ef3a63aef5ee6", "3ff0000000000000",
            ),
            "0000000000000000", 0, false, "D:- 0:1/0 1:13/5 2:11/0 3:10/0", "0:7/0 1:5/0 2:1/0 3:8/0", 2,
            "P0:- K0:- P1:- K1:-", "0:1/3/44 1:1/3/44",
        ),
        "hidden-corner-540p" to ReferenceReading(
            listOf(
                "bfd7b3c07b10e12c", "bfbd8d28bc554ba6", "40876e65221b5c12",
                "3fc352f29756d02d", "bfd800b873acf197", "4078c998e2aa7964",
                "3f0342f020050770", "3f09e3b31e296719", "3ff0000000000000",
            ),
            "0000000000000000", 2, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:0/0 1:0/0 2:0/0 3:0/0", 2,
            "P0:- K0:- P1:- K1:-", "0:2/5/146 1:2/5/184",
        ),
        "cut-corner-720p" to ReferenceReading(
            listOf(
                "3fd64347e1528e42", "bfd6450226308aea", "4084cce662da3b3f",
                "3fd6448c07877001", "3fd6464f2c18d576", "4056833b88312f7b",
                "be84702523ba9ac8", "3e759fe0c2df88bc", "3ff0000000000000",
            ),
            "0000000000000000", 1, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:0/0 1:0/0 2:0/0 3:0/0", 1,
            "P0:1/0 K0:1/0 P1:- K1:-", "0:1/7/296 1:1/4/179",
        ),
        "barrel-480p" to ReferenceReading(
            listOf(
                "3fd4bded61c6df62", "bfba57a6059a2969", "406acb308089b68a",
                "3fbe336f235c712d", "3fd56612f44dc1a1", "402c1eb8fc8573b6",
                "3e730691cad1459a", "3f0830afd429ed4e", "3ff0000000000000",
            ),
            "bfbeb851eb851eb8", 0, false, "D:0/0 0:2/0 1:0/0 2:0/0 3:0/0", "0:- 1:- 2:- 3:-", 3,
            "P0:- K0:- P1:15/13 K1:-", "0:3/4/191 1:3/5/224",
        ),
        "upright-720p" to ReferenceReading(
            listOf(
                "bf5b7f17169ef932", "bfe305adfb995aa6", "408f2dd549d9b1d2",
                "3fe4dab16c990645", "bf9f9b5c42346562", "404c20cbebe70da7",
                "3f10fca3e9e84ed6", "3f0c2797409d504f", "3ff0000000000000",
            ),
            "0000000000000000", 1, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:0/0 1:0/0 2:0/0 3:0/0", 1,
            "P0:0/0 K0:0/0 P1:0/0 K1:0/0", "0:1/8/298 1:1/8/298",
        ),
        "upright-legacy-720p" to ReferenceReading(
            listOf(
                "bf73354c75bef4ba", "3fe61e9a247b10cb", "407880c400c8cead",
                "bfe255640ecf3e13", "bf8145209dfbfa3c", "4085a0a9fba126fe",
                "3f1b9b5650552013", "3f2041e993d8d7ab", "3ff0000000000000",
            ),
            "0000000000000000", 3, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:14/0 1:3/0 2:0/0 3:1/0", 2,
            "P0:0/0 K0:15/0 P1:0/0 K1:10/0", "0:2/8/298 1:2/8/298",
        ),
        "upright-soft-720p" to ReferenceReading(
            listOf(
                "3fb670923f1fde5b", "bfe2ed6a3fc993c5", "408b60b17a220ea7",
                "3fe1b2f9769ca6bd", "3fb020d23e134ac4", "40402d0a09c0f411",
                "3e77e38023d6efd4", "bf116f1c9540c5dd", "3ff0000000000000",
            ),
            "0000000000000000", 1, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:12/7 1:17/9 2:21/9 3:-", 3,
            "P0:0/0 K0:0/0 P1:2/0 K1:6/0", "0:3/8/298 1:3/6/290",
        ),
        "upright-480p" to ReferenceReading(
            listOf(
                "3f8dc1e177699592", "3fdc2b5d131e9d11", "40593c5231011436",
                "bfda94e6cd0fdc04", "3fa1c7e0e6bfef1c", "407bd463c11ed862",
                "3e6caaf438674604", "3f1626796129fed2", "3ff0000000000000",
            ),
            "0000000000000000", 3, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:- 1:- 2:- 3:-", 3,
            "P0:12/8 K0:- P1:0/0 K1:0/0", "0:3/5/205 1:3/8/298",
        ),
    )

    private val referenceTracks = mapOf(
        "steady-hand-540p" to ReferenceReading(
            listOf(
                "3fd3fe3ad1862f3a", "bfc6d70cbd1cdc60", "407ab768b4856768",
                "3fc8fc502c88e419", "3fd483076a84ea7d", "401d0506e89a307c",
                "3e566318696b5bf5", "3f017f33525d588b", "3ff0000000000000",
            ),
            "0000000000000000", 0, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:0/0 1:0/0 2:1/0 3:1/0", 2,
            "P0:14/13 K0:- P1:13/13 K1:31/29", "0:2/6/219 1:2/6/243",
        ),
        "thumb-arrives-540p" to ReferenceReading(
            listOf(
                "3fd4e786561bd70c", "bfc6cf905f37c54c", "407976ee071bcf15",
                "3fc922185e86cef5", "3fd573017e92f9b4", "4016185c4f58b072",
                "3e9aa596b29ff90a", "3f0370e79c43662d", "3ff0000000000000",
            ),
            "0000000000000000", 0, false, "D:0/0 0:0/0 1:0/0 2:0/0 3:0/0", "0:1/0 1:0/0 2:0/0 3:0/0", 2,
            "P0:- K0:- P1:13/13 K1:-", "0:2/5/214 1:2/6/225",
        ),
    )

    /** The four-capture merge of each merge set as the Rust reference reads it (`merge_fields`). */
    private val referenceMerges = mapOf(
        "noisy-480p" to "0:6/0 1:9/0 2:9/0 3:6/0",
        "mixed-frames-480p" to "0:2/0 1:6/0 2:10/0 3:9/0",
    )

    /** The lanes a reference `ScanSession` merges from the noisy set, in the order it offers them. */
    private val referenceSessionMerges = mapOf("noisy-480p" to "0132")

    private fun bits(value: Double): String = String.format("%016x", java.lang.Double.doubleToRawLongBits(value))

    private fun laneCounts(frame: PetalDecodedFrame): String =
        PetalLane.ALL.joinToString(" ") { lane ->
            "${lane.letter}:" + (frame.lane(lane)?.let { "${it.corrected}/${it.erasures}" } ?: "-")
        }

    private fun turnCounts(results: List<PetalLaneResult?>): String =
        results.withIndex().joinToString(" ") { (sector, result) ->
            "$sector:" + (result?.let { "${it.corrected}/${it.erasures}" } ?: "-")
        }

    private fun kanaCounts(results: List<PetalKanaResult?>): String =
        results.withIndex().joinToString(" ") { (index, result) ->
            "${PetalKanaLane.ALL[index].name}:" + (result?.let { "${it.result.corrected}/${it.result.erasures}" } ?: "-")
        }

    private fun bandReadings(image: PetalLuma, frame: PetalDecodedFrame): String =
        (0 until PetalLayout.KANA_BANDS).joinToString(" ") { band ->
            val reading = PetalKana.observeBand(image, frame, band)
            "$band:" + if (reading == null) {
                "-"
            } else {
                "${PetalKana.KANA_BLURS.indexOf(reading.blur)}/${reading.pilots}/${reading.tiles.count { it != null }}"
            }
        }

    private fun assertReading(name: String, expected: ReferenceReading, image: PetalLuma, frame: PetalDecodedFrame) {
        assertEquals(expected.homographyBits, frame.pose.homography.toArray().map(::bits), "$name: homography")
        assertEquals(expected.distortionBits, bits(frame.pose.distortion), "$name: lens distortion")
        assertEquals(expected.rotation, frame.rotation, "$name: rotation")
        assertEquals(expected.mirrored, frame.mirrored, "$name: mirrored")
        assertEquals(expected.lanes, laneCounts(frame), "$name: corrected/erasures per lane")
        assertEquals(expected.turnLanes, turnCounts(PetalTurns.readTurns(image, frame)), "$name: corrected/erasures per turn lane")
        val observed = assertNotNull(PetalTurns.observedTurns(image, frame), "$name: carriers")
        assertEquals(PetalTurns.TURN_BLURS[expected.fittedBlur], observed.blur, "$name: fitted blur")
        val carriers = frame.fields.withIndex().sumOf { (sector, field) ->
            val word = PetalLanes.encodeLane(PetalLane.field(sector), assertNotNull(field).data)
            val lit = word.sumOf { Integer.bitCount(it.toInt() and 0xFF) }
            if (lit < 360) 0 else minOf(lit / 4, 106) * 4
        }
        assertEquals(carriers, observed.carriers.size, "$name: carriers")
        assertEquals(expected.kanaLanes, kanaCounts(PetalKana.readKana(image, frame, headerOf(frame))), "$name: corrected/erasures per kana lane")
        assertEquals(expected.kanaBands, bandReadings(image, frame), "$name: kana blur, pilots and tiles read per band")
    }

    @Test
    fun decoderArithmeticMatchesTheReferenceBitForBit() {
        for (element in doc.array("captures")) {
            val capture = element.jsonObject
            val name = capture.text("name")
            val image = lumaOf(capture)
            assertReading(name, referenceReadings.getValue(name), image, assertNotNull(PetalDecoder.decode(image).frame, name))
        }
        for (element in doc.array("tracks")) {
            val pair = element.jsonObject
            val name = pair.text("name")
            val previous = assertNotNull(PetalDecoder.decode(lumaOf(pair, "from_luma_zlib_base64")).frame, name)
            val to = lumaOf(pair, "to_luma_zlib_base64")
            assertReading(name, referenceTracks.getValue(name), to, assertNotNull(PetalDecoder.track(to, previous), name))
        }
        // the lens distortion search found the barrel
        assertTrue(referenceReadings.getValue("barrel-480p").distortionBits != bits(0.0))
    }

    @Test
    fun theLocalReadRescuesWhatTheLevelReadLoses() {
        val workspace = PetalWorkspace()
        for (element in doc.array("captures")) {
            val capture = element.jsonObject
            val name = capture.text("name")
            val image = lumaOf(capture)
            val decoded = assertNotNull(PetalDecoder.decode(image).frame, name)
            val reference = assertNotNull(
                PetalDecoder.referenceLevels(image, decoded.pose, decoded.inferredCorner ?: PetalDecoder.NO_CORNER),
                "$name: reference levels",
            )
            val levels = DoubleArray(PetalLayout.FIELD_CELLS)
            PetalDecoder.fieldLevels(image, decoded.pose, reference, levels)
            val level = arrayOfNulls<PetalLaneResult>(PetalLayout.SECTORS)
            PetalDecoder.readSectors(levels, 0, level, workspace)
            val levelLanes = PetalLane.FIELDS.filter { level[it.sector] != null }.joinToString("") { it.letter.toString() }
            // what the Rust reference's level read alone decodes under the decoded pose
            val expected = if (name == "shadow-band-540p") "012" else "0123"
            assertEquals(expected, levelLanes, "$name: lanes of the level read")
            // decode keeps every lane the level read has and takes the others from the local read
            for (lane in PetalLane.FIELDS) {
                level[lane.sector]?.let { assertEquals(it, decoded.lane(lane), "$name: $lane from the level read") }
            }
        }
    }

    @Test
    fun negativeCapturesAreRejected() {
        val negatives = doc.array("negatives")
        assertEquals(2, negatives.size)
        for (element in negatives) {
            val negative = element.jsonObject
            val result = PetalDecoder.decode(lumaOf(negative))
            assertNull(result.frame, negative.text("name"))
            assertEquals(PetalDecodeError.NO_FINDERS, result.error, negative.text("name"))
        }
    }

    @Test
    fun recordedLaneDataIsAValidCodewordOfItsStream() {
        val payload = PetalTestSupport.hex(doc.text("payload_hex"))
        val encoder = PetalStreamEncoder(payload, doc.number("payload_kind").toInt())
        val stream = PetalTestSupport.loadFixture("petal_stream_v6.json").array("streams")
            .map { it.jsonObject }.single { it.text("name") == "one-pass" }
        assertContentEquals(stream.hexBytes("payload_hex"), payload)
        fun checkTurns(name: String, entry: JsonObject, data: PetalFrameLanes) {
            val turns = entry.array("turn_data").map { PetalTestSupport.hex(it.jsonPrimitive.content) }
            for (sector in 0 until PetalLayout.SECTORS) {
                assertContentEquals(turns[sector], data.turn(sector), "$name T$sector")
                val word = PetalTurns.encodeTurnLane(sector, turns[sector])
                assertContentEquals(turns[sector], PetalTurns.decodeTurnLaneCounted(sector, word).data)
            }
        }
        fun checkKana(name: String, entry: JsonObject, data: PetalFrameLanes) {
            val kana = entry.array("kana_data").map { PetalTestSupport.hex(it.jsonPrimitive.content) }
            for (lane in PetalKanaLane.ALL) {
                assertContentEquals(kana[lane.ordinal], data.kana(lane), "$name ${lane.name}")
                val word = PetalKana.encodeKanaLane(lane, kana[lane.ordinal])
                assertContentEquals(kana[lane.ordinal], PetalKana.decodeKanaLaneCounted(lane, word).data)
            }
        }
        for (element in doc.array("captures")) {
            val capture = element.jsonObject
            val data = encoder.laneData(capture.number("frame").toInt())
            for ((lane, expected) in truth(capture)) {
                assertContentEquals(expected, data.lane(lane), "${capture.text("name")} $lane")
                assertContentEquals(expected, PetalLanes.decodeLane(lane, PetalLanes.encodeLane(lane, expected)))
            }
            checkTurns(capture.text("name"), capture, data)
            checkKana(capture.text("name"), capture, data)
        }
        // the lane data of a tracking pair is that of its second frame
        for (element in doc.array("tracks")) {
            val pair = element.jsonObject
            assertEquals(pair.number("from_frame") + 1, pair.number("to_frame"))
            val data = encoder.laneData(pair.number("to_frame").toInt())
            for ((lane, expected) in truth(pair)) assertContentEquals(expected, data.lane(lane), "${pair.text("name")} $lane")
            checkTurns(pair.text("name"), pair, data)
            checkKana(pair.text("name"), pair, data)
        }
        // a merge set records the lanes of its shown frame; a mixed set its rings' frame and petals' frame
        for (element in doc.array("merges")) {
            val set = element.jsonObject
            val data = encoder.laneData(set.number("frame").toInt())
            for ((lane, expected) in truth(set)) assertContentEquals(expected, data.lane(lane), "${set.text("name")} $lane")
        }
        for (element in doc.array("mixed_merges")) {
            val set = element.jsonObject
            val truth = truth(set)
            assertContentEquals(encoder.laneData(set.number("frame").toInt()).d(), truth.getValue(PetalLane.D))
            val petals = encoder.laneData(set.number("petals_frame").toInt())
            for (lane in PetalLane.FIELDS) assertContentEquals(petals.lane(lane), truth.getValue(lane), "${set.text("name")} $lane")
            assertNotEquals(set.number("frame"), set.number("petals_frame"))
        }
    }
}
