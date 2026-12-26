package org.hyperledger.iroha.sdk.offline.petal

import android.graphics.ImageFormat
import android.media.Image
import java.nio.ByteBuffer

/**
 * Turns camera luma (Y) planes into [PetalLuma] images for [PetalScanSession].
 *
 * Dependency-free: the SDK does not ship CameraX, so apps call this from
 * whichever camera API they use. Petal decoding is rotation and mirror
 * invariant. For live scanning use [PetalScanSession.pushPlane] to reuse
 * one pixel buffer. Use this adapter to make an independent image, for
 * example when it must outlive the camera callback. Rotation costs a second copy.
 *
 * Camera setup (`specs/petal_stream.md` §8):
 * - Resolution: request about 1280×720 analysis frames wherever the device
 *   sustains at least 5 decoded frames per second, and fall back to 640×480
 *   only when it cannot. At 720p (about 7.5 px per petal) the camera can
 *   tolerate more blur and hand shake than at 480p (about 4.7 px per petal).
 * - Exposure: automatic exposure over-exposes a mostly black screen. Set the
 *   exposure compensation to about −1 EV (about −2 EV on old cameras) where the
 *   camera API offers it, or lock exposure once the code is seen. The decoder
 *   tolerates over-exposure and veiling light (it normalises every petal by the
 *   corner blossoms and re-reads a shadowed sector against its neighbours), but
 *   it should not be asked to.
 *
 * Use a single background analyzer and keep only the latest capture so a
 * slow decoder can skip stale frames. Keep the camera buffer valid through
 * the synchronous scan. For CameraX with YUV_420_888 use
 * ```kotlin
 * val session = PetalScanSession()
 * val imageAnalysis = ImageAnalysis.Builder()
 *     .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
 *     .build()
 * imageAnalysis.setAnalyzer(executor) { proxy ->
 *     try {
 *         val y = proxy.planes[0]
 *         val outcome = session.pushPlane(
 *             y.buffer, proxy.width, proxy.height, y.rowStride, y.pixelStride, SystemClock.elapsedRealtime(),
 *         )
 *         outcome.completed?.let { done -> deliver(done.payload) }
 *     } finally {
 *         proxy.close()
 *     }
 * }
 * ```
 *
 * Camera1 `PreviewCallback.onPreviewFrame(data, camera)` with the default NV21
 * format, whose first `width * height` bytes are the Y plane:
 * ```kotlin
 * val size = camera.parameters.previewSize
 * try {
 *     val outcome = session.pushPlane(
 *         ByteBuffer.wrap(data), size.width, size.height, size.width, 1, SystemClock.elapsedRealtime(),
 *     )
 *     outcome.completed?.let { done -> deliver(done.payload) }
 * } finally {
 *     camera.addCallbackBuffer(data)
 * }
 * ```
 *
 * For Camera2 use `ImageReader.acquireLatestImage()` with room for at least
 * two outstanding images. Pass plane 0 of a YUV_420_888 image as above and
 * close the image in `finally`.
 *
 * Push every analysed frame into the same [PetalScanSession]: after a frame
 * decodes, the session tracks the code from its pose (about a tenth of the
 * work of a full search) as long as frames keep arriving within
 * [PetalScanSession.TRACK_WINDOW_MILLIS]. A code with one corner blossom
 * covered by a thumb or cut off by the frame edge still reads; when a push
 * raises `stats().inferred`, a hint such as "one corner blossom is hidden"
 * helps the user uncover it.
 */
object PetalLumaAdapter {
    /**
     * Copies the Y plane of a `YUV_420_888` [image] (Camera2 `ImageReader`, or
     * CameraX `ImageProxy.image`). The image is not closed.
     */
    @JvmStatic
    @JvmOverloads
    fun fromImage(image: Image, rotationDegrees: Int = 0): PetalLuma {
        require(image.format == ImageFormat.YUV_420_888) { "Petal scanning needs YUV_420_888 camera images" }
        val plane = image.planes[0]
        return PetalLuma.fromPlane(
            plane.buffer,
            image.width,
            image.height,
            plane.rowStride,
            plane.pixelStride,
            rotationDegrees,
        )
    }

    /**
     * Copies a luma plane given as a [buffer] starting at its position, with
     * [rowStride] bytes between rows and [pixelStride] bytes between samples,
     * rotating it clockwise by [rotationDegrees] (`0`, `90`, `180` or `270`).
     */
    @JvmStatic
    @JvmOverloads
    fun fromYPlane(
        buffer: ByteBuffer,
        rowStride: Int,
        pixelStride: Int,
        width: Int,
        height: Int,
        rotationDegrees: Int = 0,
    ): PetalLuma = PetalLuma.fromPlane(buffer, width, height, rowStride, pixelStride, rotationDegrees)

    /** Copies the Y plane (the first `width * height` bytes) of an NV21 or NV12 preview frame. */
    @JvmStatic
    @JvmOverloads
    fun fromNv21(data: ByteArray, width: Int, height: Int, rotationDegrees: Int = 0): PetalLuma {
        require(width > 0 && height > 0 && width.toLong() * height.toLong() <= data.size.toLong()) {
            "preview frame is smaller than its Y plane"
        }
        return PetalLuma.fromPlane(ByteBuffer.wrap(data, 0, width * height), width, height, width, 1, rotationDegrees)
    }
}
