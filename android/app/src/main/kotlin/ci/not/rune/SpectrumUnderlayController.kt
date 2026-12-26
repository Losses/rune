package ci.not.rune

import android.app.Activity
import android.util.Log
import android.view.Gravity
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.widget.FrameLayout
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

class SpectrumUnderlayController(
    private val activity: Activity,
    messenger: BinaryMessenger
) : SurfaceHolder.Callback {

    companion object {
        private const val TAG = "SpectrumUnderlay"
        private const val CHANNEL_NAME = "ci.not.rune/spectrum_underlay"

        private val libraryLoaded: Boolean = try {
            System.loadLibrary("rune_gl_texture_android")
            true
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to load rune_gl_texture_android", t)
            false
        }

        @JvmStatic
        private external fun nativeAttachSurface(surface: Surface, widthPx: Int, heightPx: Int)

        @JvmStatic
        private external fun nativeDetachSurface()

        @JvmStatic
        private external fun nativeConfigure(
            widthPx: Int,
            heightPx: Int,
            dpr: Float,
            bgArgb: Int,
            glowArgb: Int,
            targetFps: Int,
            active: Boolean,
            mild: Boolean,
            parentWidthDp: Float,
            parentHeightDp: Float,
            bleedDp: Float
        )
    }

    private val channel = MethodChannel(messenger, CHANNEL_NAME)
    private var surfaceView: SurfaceView? = null
    private var lastLeftPx = -1
    private var lastTopPx = -1
    private var lastWidthPx = -1
    private var lastHeightPx = -1
    private var currentActive = false

    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "configure" -> {
                    if (!libraryLoaded) {
                        result.success(false)
                        return@setMethodCallHandler
                    }
                    val leftPx = (call.argument<Number>("leftPx")?.toInt() ?: 0)
                    val topPx = (call.argument<Number>("topPx")?.toInt() ?: 0)
                    val widthPx = (call.argument<Number>("widthPx")?.toInt() ?: 0)
                    val heightPx = (call.argument<Number>("heightPx")?.toInt() ?: 0)
                    val dpr = (call.argument<Number>("dpr")?.toFloat() ?: 1f)
                    val bgArgb = (call.argument<Number>("bgArgb")?.toLong() ?: 0xFF000000L).toInt()
                    val glowArgb = (call.argument<Number>("glowArgb")?.toLong() ?: 0xFFFFFFFFL).toInt()
                    val targetFps = (call.argument<Number>("targetFps")?.toInt() ?: 60)
                    val active = call.argument<Boolean>("active") ?: false
                    val mild = call.argument<Boolean>("mild") ?: false
                    val parentWidthDp = (call.argument<Number>("parentWidthDp")?.toFloat() ?: 0f)
                    val parentHeightDp = (call.argument<Number>("parentHeightDp")?.toFloat() ?: 80f)
                    val bleedDp = (call.argument<Number>("bleedDp")?.toFloat() ?: 0f)

                    activity.runOnUiThread {
                        applyConfig(
                            leftPx = leftPx,
                            topPx = topPx,
                            widthPx = widthPx,
                            heightPx = heightPx,
                            dpr = dpr,
                            bgArgb = bgArgb,
                            glowArgb = glowArgb,
                            targetFps = targetFps,
                            active = active,
                            mild = mild,
                            parentWidthDp = parentWidthDp,
                            parentHeightDp = parentHeightDp,
                            bleedDp = bleedDp
                        )
                    }
                    result.success(true)
                }
                "isAvailable" -> result.success(libraryLoaded)
                else -> result.notImplemented()
            }
        }
    }

    fun ensureAttached() {
        activity.runOnUiThread { installOrAttachSurfaceView() }
    }

    private fun installOrAttachSurfaceView(): SurfaceView? {
        val root = activity.findViewById<FrameLayout>(android.R.id.content) ?: return null
        val sv = surfaceView ?: SurfaceView(activity).apply {
            setZOrderOnTop(false)
            setZOrderMediaOverlay(false)
            visibility = View.GONE
            holder.addCallback(this@SpectrumUnderlayController)
        }.also {
            surfaceView = it
        }
        if (sv.parent !== root) {
            (sv.parent as? android.view.ViewGroup)?.removeView(sv)
            val lp = if (lastWidthPx > 0 && lastHeightPx > 0) {
                FrameLayout.LayoutParams(lastWidthPx, lastHeightPx).apply {
                    gravity = Gravity.TOP or Gravity.START
                    leftMargin = lastLeftPx
                    topMargin = lastTopPx
                }
            } else {
                FrameLayout.LayoutParams(1, 1).apply {
                    gravity = Gravity.TOP or Gravity.START
                }
            }
            root.addView(sv, 0, lp)
        }
        return sv
    }

    private fun applyConfig(
        leftPx: Int,
        topPx: Int,
        widthPx: Int,
        heightPx: Int,
        dpr: Float,
        bgArgb: Int,
        glowArgb: Int,
        targetFps: Int,
        active: Boolean,
        mild: Boolean,
        parentWidthDp: Float,
        parentHeightDp: Float,
        bleedDp: Float
    ) {
        val sv = installOrAttachSurfaceView() ?: return

        currentActive = active
        nativeConfigure(
            widthPx = widthPx,
            heightPx = heightPx,
            dpr = dpr,
            bgArgb = bgArgb,
            glowArgb = glowArgb,
            targetFps = targetFps,
            active = active,
            mild = mild,
            parentWidthDp = parentWidthDp,
            parentHeightDp = parentHeightDp,
            bleedDp = bleedDp
        )

        if (active && widthPx > 0 && heightPx > 0) {
            if (leftPx != lastLeftPx || topPx != lastTopPx ||
                widthPx != lastWidthPx || heightPx != lastHeightPx
            ) {
                lastLeftPx = leftPx
                lastTopPx = topPx
                lastWidthPx = widthPx
                lastHeightPx = heightPx
                val lp = FrameLayout.LayoutParams(widthPx, heightPx).apply {
                    gravity = Gravity.TOP or Gravity.START
                    leftMargin = leftPx
                    topMargin = topPx
                }
                sv.layoutParams = lp
            }
            if (sv.visibility != View.VISIBLE) {
                sv.visibility = View.VISIBLE
            }
        } else {
            if (sv.visibility != View.GONE) {
                sv.visibility = View.GONE
            }
        }
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        if (!libraryLoaded) return
        val frame = holder.surfaceFrame
        val w = if (frame.width() > 0) frame.width() else lastWidthPx
        val h = if (frame.height() > 0) frame.height() else lastHeightPx
        nativeAttachSurface(holder.surface, w, h)
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        if (!libraryLoaded) return
        nativeAttachSurface(holder.surface, width, height)
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        if (!libraryLoaded) return
        nativeDetachSurface()
    }

    fun detach() {
        channel.setMethodCallHandler(null)
        if (libraryLoaded) {
            nativeDetachSurface()
        }
        val sv = surfaceView
        surfaceView = null
        if (sv != null) {
            sv.holder.removeCallback(this)
            activity.runOnUiThread {
                val parent = sv.parent as? FrameLayout
                parent?.removeView(sv)
            }
        }
    }
}
