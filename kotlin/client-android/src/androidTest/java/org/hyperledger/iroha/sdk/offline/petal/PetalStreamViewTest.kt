// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline.petal

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.view.View.MeasureSpec
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.FutureTask
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

/** The card keeps its aspect ratio inside the padded area, even when the view cannot. */
@RunWith(AndroidJUnit4::class)
class PetalStreamViewTest {
    @Test
    fun wrapContentDerivesTheUnboundedAxisFromTheOtherLimit() = withView {
        val unbounded = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED)
        // A 320 px card needs 521.25 rows, plus the view's vertical padding.
        checkSize(exact(340), unbounded, 340, 552)
        checkSize(atMost(340), unbounded, 340, 552)
        checkSize(unbounded, exact(447), 276, 447)
        checkSize(unbounded, atMost(447), 276, 447)
        checkSize(unbounded, unbounded, 1044, 1698)
    }

    @Test
    fun exactBoundsAndPaddingRespectTheParent() = withView {
        checkSize(exact(340), atMost(447), 340, 447)
        checkSize(atMost(340), exact(850), 340, 850)
        checkSize(atMost(340), atMost(447), 276, 447)
        checkSize(atMost(10), atMost(12), 10, 12)
        checkSize(exact(340), exact(447), 340, 447)
        layout(0, 0, measuredWidth, measuredHeight)
        setStream(PetalStreamEncoder(ByteArray(128) { it.toByte() }, 2))
        // A 256 × 417 card centred in 320 × 417, with 7 px left and 11 px top padding.
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        try {
            draw(Canvas(bitmap))
            for (x in intArrayOf(39, 294)) {
                assertEquals(0, Color.alpha(bitmap.getPixel(x, 10)))
                assertEquals(255, Color.alpha(bitmap.getPixel(x, 11)))
                assertEquals(255, Color.alpha(bitmap.getPixel(x, 427)))
                assertEquals(0, Color.alpha(bitmap.getPixel(x, 428)))
            }
            assertEquals(0, Color.alpha(bitmap.getPixel(38, 219)))
            assertEquals(0, Color.alpha(bitmap.getPixel(295, 219)))
        } finally {
            bitmap.recycle()
        }
    }

    private fun exact(size: Int) = MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY)
    private fun atMost(size: Int) = MeasureSpec.makeMeasureSpec(size, MeasureSpec.AT_MOST)

    private fun PetalStreamView.checkSize(widthSpec: Int, heightSpec: Int, expectedWidth: Int, expectedHeight: Int) {
        measure(widthSpec, heightSpec)
        assertEquals(expectedWidth, measuredWidth)
        assertEquals(expectedHeight, measuredHeight)
    }

    private fun withView(test: PetalStreamView.() -> Unit) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        // Propagate assertion failures back to the test thread.
        val task = FutureTask {
            val view = PetalStreamView(instrumentation.targetContext)
            view.setPadding(7, 11, 13, 19)
            view.test()
        }
        instrumentation.runOnMainSync(task)
        task.get()
    }
}
